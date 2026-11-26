//! Content-addressed assets and manifests (DESIGN.md §11, LANGUAGE_SPEC §8).
//!
//! The store is deliberately local-disk only in this slice. Identity is the
//! BLAKE3 digest of the encoded bytes, so a path is never an identity. Writes
//! go to a temporary file, are synced and renamed into place; reads verify the
//! digest and remove a corrupt object. Pinning protects objects from quota
//! eviction.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssetId([u8; 32]);

impl AssetId {
    pub fn digest(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        let mut output = String::with_capacity(64);
        for byte in self.0 {
            output.push(HEX[(byte >> 4) as usize] as char);
            output.push(HEX[(byte & 0x0f) as usize] as char);
        }
        output
    }

    pub fn from_hex(value: &str) -> Result<Self, AssetError> {
        if value.len() != 64 {
            return Err(AssetError::InvalidId(format!(
                "expected 64 hex characters, got {}",
                value.len()
            )));
        }
        let bytes = value.as_bytes();
        let mut id = [0u8; 32];
        for (index, slot) in id.iter_mut().enumerate() {
            let high = nibble(bytes[index * 2])?;
            let low = nibble(bytes[index * 2 + 1])?;
            *slot = (high << 4) | low;
        }
        Ok(Self(id))
    }
}

impl fmt::Display for AssetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for AssetId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for AssetId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::from_hex(&value).map_err(serde::de::Error::custom)
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn nibble(byte: u8) -> Result<u8, AssetError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        other => Err(AssetError::InvalidId(format!(
            "invalid hex character `{}`",
            other as char
        ))),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Audio,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetManifest {
    pub id: AssetId,
    pub kind: AssetKind,
    pub codec: String,
    pub byte_size: u64,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub duration_ns: Option<i64>,
    pub decoder: Option<String>,
}

impl AssetManifest {
    pub fn audio(
        id: AssetId,
        codec: impl Into<String>,
        byte_size: u64,
        sample_rate: u32,
        channels: u16,
        duration_ns: i64,
    ) -> Self {
        Self {
            id,
            kind: AssetKind::Audio,
            codec: codec.into(),
            byte_size,
            sample_rate: Some(sample_rate),
            channels: Some(channels),
            duration_ns: Some(duration_ns),
            decoder: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedAsset {
    pub id: AssetId,
    pub path: PathBuf,
    pub byte_size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetError {
    Io(String),
    NotFound(AssetId),
    Corrupt {
        expected: AssetId,
        found: AssetId,
    },
    QuotaExceeded {
        needed: u64,
        quota: u64,
        current: u64,
    },
    InvalidId(String),
    Manifest(String),
    Quota(String),
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AssetError::Io(message) => write!(f, "asset io: {message}"),
            AssetError::NotFound(id) => write!(f, "asset `{id}` is not cached"),
            AssetError::Corrupt { expected, found } => {
                write!(f, "asset `{expected}` is corrupt (found `{found}`)")
            }
            AssetError::QuotaExceeded {
                needed,
                quota,
                current,
            } => write!(
                f,
                "asset needs {needed} bytes but the quota is {quota} with {current} in use"
            ),
            AssetError::InvalidId(message) => write!(f, "invalid asset id: {message}"),
            AssetError::Manifest(message) => write!(f, "invalid manifest: {message}"),
            AssetError::Quota(message) => write!(f, "invalid quota: {message}"),
        }
    }
}

impl std::error::Error for AssetError {}

impl From<std::io::Error> for AssetError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

#[derive(Serialize, Deserialize)]
struct QuotaFile {
    bytes: u64,
}

/// A local content-addressed store.
#[derive(Debug)]
pub struct AssetStore {
    root: PathBuf,
    quota: Option<u64>,
    pinned: BTreeSet<AssetId>,
    /// Last-access order used only for deterministic in-process eviction.
    access: BTreeMap<AssetId, u64>,
    clock: u64,
}

impl AssetStore {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, AssetError> {
        Self::open_with_quota(root, None)
    }

    pub fn open_with_quota(root: impl AsRef<Path>, quota: Option<u64>) -> Result<Self, AssetError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("objects"))?;
        fs::create_dir_all(root.join("manifests"))?;
        fs::create_dir_all(root.join("tmp"))?;

        let mut store = Self {
            root,
            quota: None,
            pinned: BTreeSet::new(),
            access: BTreeMap::new(),
            clock: 0,
        };
        if let Some(bytes) = quota {
            store.quota = Some(bytes);
            store.write_quota()?;
        } else {
            store.quota = store.load_quota()?;
        }
        store.load_pinned()?;
        for (id, _, _) in store.scan_objects()? {
            store.clock = store.clock.saturating_add(1);
            store.access.insert(id, store.clock);
        }
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn quota(&self) -> Option<u64> {
        self.quota
    }

    pub fn set_quota(&mut self, quota: Option<u64>) -> Result<(), AssetError> {
        let previous = self.quota;
        self.quota = quota;
        if let Err(error) = self.write_quota() {
            self.quota = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn object_path(&self, id: &AssetId) -> PathBuf {
        let hex = id.to_hex();
        self.root.join("objects").join(&hex[..2]).join(&hex[2..])
    }

    pub fn manifest_path(&self, id: &AssetId) -> PathBuf {
        self.root
            .join("manifests")
            .join(format!("{}.json", id.to_hex()))
    }

    pub fn quota_path(&self) -> PathBuf {
        self.root.join("quotas.json")
    }

    pub fn contains(&self, id: &AssetId) -> bool {
        self.object_path(id).is_file()
    }

    pub fn is_pinned(&self, id: &AssetId) -> bool {
        self.pinned.contains(id)
    }

    pub fn pinned_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.pinned.iter()
    }

    pub fn pin(&mut self, id: &AssetId) -> Result<(), AssetError> {
        if !self.contains(id) {
            return Err(AssetError::NotFound(*id));
        }
        if self.pinned.insert(*id) {
            self.write_pinned()?;
        }
        self.touch(*id);
        Ok(())
    }

    pub fn unpin(&mut self, id: &AssetId) -> Result<(), AssetError> {
        if self.pinned.remove(id) {
            self.write_pinned()?;
        }
        Ok(())
    }

    pub fn object_count(&self) -> Result<usize, AssetError> {
        Ok(self.scan_objects()?.len())
    }

    pub fn total_bytes(&self) -> Result<u64, AssetError> {
        Ok(self.scan_objects()?.iter().map(|(_, _, size)| *size).sum())
    }

    /// Store bytes and return their content identity. Existing identical
    /// content is reused; a corrupt existing object is replaced.
    pub fn put(&mut self, bytes: &[u8]) -> Result<AssetId, AssetError> {
        let id = AssetId::digest(bytes);
        let path = self.object_path(&id);
        if path.is_file() {
            match self.verify_file(&id, &path) {
                Ok(()) => {
                    self.touch(id);
                    return Ok(id);
                }
                Err(AssetError::Corrupt { .. }) => {
                    let _ = fs::remove_file(&path);
                    self.access.remove(&id);
                }
                Err(error) => return Err(error),
            }
        }

        self.ensure_capacity(bytes.len() as u64)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        self.write_atomic(&path, bytes)?;
        self.touch(id);
        Ok(id)
    }

    /// Verify and return an object. A corrupt object is removed.
    pub fn get(&mut self, id: &AssetId) -> Result<VerifiedAsset, AssetError> {
        let path = self.object_path(id);
        if !path.is_file() {
            return Err(AssetError::NotFound(*id));
        }
        match self.verify_file(id, &path) {
            Ok(()) => {
                self.touch(*id);
                let byte_size = fs::metadata(&path)?.len();
                Ok(VerifiedAsset {
                    id: *id,
                    path,
                    byte_size,
                })
            }
            Err(error) => {
                if matches!(error, AssetError::Corrupt { .. }) {
                    let _ = fs::remove_file(&path);
                    self.access.remove(id);
                }
                Err(error)
            }
        }
    }

    pub fn read(&self, asset: &VerifiedAsset) -> Result<Vec<u8>, AssetError> {
        Ok(fs::read(&asset.path)?)
    }

    pub fn put_manifest(&mut self, manifest: &AssetManifest) -> Result<(), AssetError> {
        let asset = self.get(&manifest.id)?;
        if asset.byte_size != manifest.byte_size {
            return Err(AssetError::Manifest(format!(
                "manifest says {} bytes, object has {}",
                manifest.byte_size, asset.byte_size
            )));
        }
        let json = serde_json::to_vec_pretty(manifest)
            .map_err(|error| AssetError::Manifest(error.to_string()))?;
        let path = self.manifest_path(&manifest.id);
        self.write_atomic(&path, &json)
    }

    pub fn manifest(&self, id: &AssetId) -> Result<Option<AssetManifest>, AssetError> {
        let path = self.manifest_path(id);
        if !path.is_file() {
            return Ok(None);
        }
        let bytes = fs::read(path)?;
        let manifest: AssetManifest = serde_json::from_slice(&bytes)
            .map_err(|error| AssetError::Manifest(error.to_string()))?;
        if manifest.id != *id {
            return Err(AssetError::Manifest(
                "manifest id does not match its filename".to_owned(),
            ));
        }
        Ok(Some(manifest))
    }

    /// Evict unpinned objects until the quota is satisfied. Returns the ids
    /// removed. Pinned objects are never removed.
    pub fn enforce_quota(&mut self) -> Result<Vec<AssetId>, AssetError> {
        let Some(quota) = self.quota else {
            return Ok(Vec::new());
        };
        let mut evicted = Vec::new();
        loop {
            let current = self.total_bytes()?;
            if current <= quota {
                break;
            }
            let Some(id) = self.oldest_unpinned()? else {
                break;
            };
            let path = self.object_path(&id);
            if path.is_file() {
                fs::remove_file(&path)?;
            }
            self.access.remove(&id);
            evicted.push(id);
        }
        Ok(evicted)
    }

    fn ensure_capacity(&mut self, needed: u64) -> Result<(), AssetError> {
        let Some(quota) = self.quota else {
            return Ok(());
        };
        let mut current = self.total_bytes()?;
        if needed > quota {
            return Err(AssetError::QuotaExceeded {
                needed,
                quota,
                current,
            });
        }
        while current.saturating_add(needed) > quota {
            let Some(id) = self.oldest_unpinned()? else {
                return Err(AssetError::QuotaExceeded {
                    needed,
                    quota,
                    current,
                });
            };
            let path = self.object_path(&id);
            if path.is_file() {
                fs::remove_file(&path)?;
            }
            self.access.remove(&id);
            current = self.total_bytes()?;
        }
        Ok(())
    }

    fn oldest_unpinned(&self) -> Result<Option<AssetId>, AssetError> {
        let objects = self.scan_objects()?;
        let mut candidate: Option<(u64, AssetId)> = None;
        for (id, _, _) in objects {
            if self.pinned.contains(&id) {
                continue;
            }
            let tick = self.access.get(&id).copied().unwrap_or(0);
            if candidate.as_ref().is_none_or(|(best, _)| tick < *best) {
                candidate = Some((tick, id));
            }
        }
        Ok(candidate.map(|(_, id)| id))
    }

    fn touch(&mut self, id: AssetId) {
        self.clock = self.clock.saturating_add(1);
        self.access.insert(id, self.clock);
    }

    fn verify_file(&self, expected: &AssetId, path: &Path) -> Result<(), AssetError> {
        let bytes = fs::read(path)?;
        let found = AssetId::digest(&bytes);
        if &found != expected {
            return Err(AssetError::Corrupt {
                expected: *expected,
                found,
            });
        }
        Ok(())
    }

    fn scan_objects(&self) -> Result<Vec<(AssetId, PathBuf, u64)>, AssetError> {
        let mut objects = Vec::new();
        let root = self.root.join("objects");
        if !root.exists() {
            return Ok(objects);
        }
        for prefix in fs::read_dir(root)? {
            let prefix = prefix?;
            if !prefix.file_type()?.is_dir() {
                continue;
            }
            let prefix_name = prefix.file_name().to_string_lossy().into_owned();
            for entry in fs::read_dir(prefix.path())? {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                let suffix = entry.file_name().to_string_lossy().into_owned();
                let Ok(id) = AssetId::from_hex(&format!("{prefix_name}{suffix}")) else {
                    continue;
                };
                let size = entry.metadata()?.len();
                objects.push((id, entry.path(), size));
            }
        }
        objects.sort_by_key(|(id, _, _)| *id);
        Ok(objects)
    }

    fn load_pinned(&mut self) -> Result<(), AssetError> {
        let path = self.root.join("pinned");
        if !path.is_file() {
            return Ok(());
        }
        let text = fs::read_to_string(path)?;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            self.pinned.insert(AssetId::from_hex(line)?);
        }
        Ok(())
    }

    fn write_pinned(&self) -> Result<(), AssetError> {
        let mut text = String::new();
        for id in &self.pinned {
            text.push_str(&id.to_hex());
            text.push('\n');
        }
        self.write_atomic(&self.root.join("pinned"), text.as_bytes())
    }

    fn load_quota(&self) -> Result<Option<u64>, AssetError> {
        let path = self.quota_path();
        if !path.is_file() {
            return Ok(None);
        }
        let bytes = fs::read(path)?;
        let quota: QuotaFile =
            serde_json::from_slice(&bytes).map_err(|error| AssetError::Quota(error.to_string()))?;
        Ok(Some(quota.bytes))
    }

    fn write_quota(&self) -> Result<(), AssetError> {
        let path = self.quota_path();
        match self.quota {
            Some(bytes) => {
                let json = serde_json::to_vec_pretty(&QuotaFile { bytes })
                    .map_err(|error| AssetError::Quota(error.to_string()))?;
                self.write_atomic(&path, &json)
            }
            None => {
                if path.is_file() {
                    fs::remove_file(path)?;
                }
                Ok(())
            }
        }
    }

    fn write_atomic(&self, target: &Path, bytes: &[u8]) -> Result<(), AssetError> {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = self.temp_path();
        {
            let mut file = File::create(&temp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        fs::rename(&temp, target).inspect_err(|_| {
            let _ = fs::remove_file(&temp);
        })?;
        Ok(())
    }

    fn temp_path(&self) -> PathBuf {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        self.root
            .join("tmp")
            .join(format!("{}-{counter}-{nanos}.tmp", std::process::id()))
    }
}
