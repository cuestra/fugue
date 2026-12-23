//! The bundle manifest: its fields, canonical form and validity rules.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Component, Path};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bundle::{
    BundleError, MANIFEST_PATH, MANIFEST_VERSION, MAX_ENTRIES, MAX_FILE_BYTES, MAX_MANIFEST_BYTES,
    MAX_TOTAL_BYTES, fail,
};

const MAX_PATH_BYTES: usize = 512;
const MAX_SEGMENT_BYTES: usize = 255;
const ID_PREFIX: &str = "blake3:";

/// A BLAKE3 digest, written as 64 lowercase hex characters.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Digest([u8; 32]);

impl Digest {
    pub(crate) fn from_hash(hash: blake3::Hash) -> Self {
        Self(*hash.as_bytes())
    }

    pub fn of(bytes: &[u8]) -> Self {
        Self::from_hash(blake3::hash(bytes))
    }

    /// The `blake3:<hex>` form used as a bundle id.
    pub fn id(&self) -> String {
        format!("{ID_PREFIX}{self}")
    }

    /// Parse the `blake3:<hex>` form.
    pub fn parse_id(id: &str) -> Result<Self, BundleError> {
        id.strip_prefix(ID_PREFIX)
            .ok_or_else(|| {
                BundleError::new(
                    "E_BUNDLE_HASH",
                    format!("bundle id `{id}` does not start with `{ID_PREFIX}`"),
                )
            })?
            .parse()
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Digest {
    type Err = BundleError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let lowercase = value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        blake3::Hash::from_hex(value)
            .ok()
            .filter(|_| lowercase)
            .map(Self::from_hash)
            .ok_or_else(|| {
                BundleError::new(
                    "E_BUNDLE_HASH",
                    format!("`{value}` is not a 64-character lowercase hex digest"),
                )
            })
    }
}

impl TryFrom<String> for Digest {
    type Error = BundleError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<Digest> for String {
    fn from(value: Digest) -> Self {
        value.to_string()
    }
}

/// How people and commands refer to a bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleRef {
    pub name: String,
    pub version: String,
    /// `blake3:<content_hash>`.
    pub digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub manifest_version: u32,
    pub name: String,
    pub version: String,
    /// Semver requirement on the node's Fugue version.
    pub runtime: String,
    pub entry: String,
    #[serde(default = "default_asset_root")]
    pub asset_root: String,
    pub nodes: Vec<NodeEntry>,
    pub packages: Vec<PackageEntry>,
    pub native: Vec<NativeEntry>,
    pub validators: Vec<ValidatorEntry>,
    pub entries: Vec<Entry>,
    pub content_hash: Digest,
    /// Reserved for signing. Not part of `content_hash`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<Value>,
}

fn default_asset_root() -> String {
    "assets".to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeEntry {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageEntry {
    pub name: String,
    pub version: String,
    /// The package's directory.
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeEntry {
    pub name: String,
    pub version: String,
    /// 16 lowercase hex characters.
    pub interface_digest: String,
    #[serde(rename = "crate", default, skip_serializing_if = "Option::is_none")]
    pub krate: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValidatorEntry {
    pub package: String,
    pub name: String,
    pub function: String,
    pub order: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub path: String,
    pub role: Role,
    pub size: u64,
    pub blake3: Digest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Source,
    Package,
    Asset,
    Venue,
    Binding,
    Lock,
}

impl Manifest {
    /// Parse a manifest and check every rule that does not need the payload.
    pub fn parse(bytes: &[u8]) -> Result<Self, BundleError> {
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return fail("E_BUNDLE_LIMIT", "bundle manifest is over 1 MiB");
        }
        let invalid = |error: serde_json::Error| {
            BundleError::new("E_BUNDLE_MANIFEST", format!("invalid manifest: {error}"))
        };
        let value: Value = serde_json::from_slice(bytes).map_err(invalid)?;
        // Checked first, so a newer manifest is not reported as malformed.
        match value.get("manifest_version").and_then(Value::as_u64) {
            Some(version) if version == u64::from(MANIFEST_VERSION) => {}
            Some(version) => {
                return fail(
                    "E_BUNDLE_VERSION",
                    format!("manifest version {version} is not supported"),
                );
            }
            None => return fail("E_BUNDLE_MANIFEST", "manifest has no manifest_version"),
        }
        let hash = value.get("content_hash").and_then(Value::as_str);
        if let Some(hash) = hash {
            hash.parse::<Digest>()?;
        }
        let manifest: Self = serde_json::from_value(value).map_err(invalid)?;
        manifest.check()?;
        Ok(manifest)
    }

    /// The canonical form, including `content_hash`.
    pub fn to_bytes(&self) -> Vec<u8> {
        canonical(&serde_json::to_value(self).expect("a manifest is serializable")).into_bytes()
    }

    pub fn compute_hash(&self) -> Digest {
        let mut value = serde_json::to_value(self).expect("a manifest is serializable");
        let object = value.as_object_mut().expect("a manifest is an object");
        object.remove("content_hash");
        object.remove("signature");
        Digest::of(canonical(&value).as_bytes())
    }

    pub fn reference(&self) -> BundleRef {
        BundleRef {
            name: self.name.clone(),
            version: self.version.clone(),
            digest: self.content_hash.id(),
        }
    }

    /// The single node a version-1 bundle targets.
    pub fn node(&self) -> &NodeEntry {
        &self.nodes[0]
    }

    pub fn payload_bytes(&self) -> u64 {
        self.entries.iter().map(|entry| entry.size).sum()
    }

    pub fn has(&self, path: &str, role: Role) -> bool {
        self.entries
            .binary_search_by(|entry| entry.path.as_str().cmp(path))
            .is_ok_and(|index| self.entries[index].role == role)
    }

    fn check(&self) -> Result<(), BundleError> {
        let malformed = |message: String| fail("E_BUNDLE_MANIFEST", message);
        if self.name.trim().is_empty() {
            return malformed("bundle name is empty".to_owned());
        }
        if let Err(error) = semver::Version::parse(&self.version) {
            return malformed(format!("bundle version `{}`: {error}", self.version));
        }
        if let Err(error) = semver::VersionReq::parse(&self.runtime) {
            return malformed(format!("runtime requirement `{}`: {error}", self.runtime));
        }
        if self.nodes.len() != 1 {
            return malformed(format!(
                "bundle targets {} nodes; this version supports exactly one",
                self.nodes.len()
            ));
        }
        if self.nodes[0].name.trim().is_empty() {
            return malformed("bundle node name is empty".to_owned());
        }
        if !self.packages.is_sorted_by(|a, b| a.name < b.name)
            || !self.native.is_sorted_by(|a, b| a.name < b.name)
        {
            return malformed("packages and native modules must be sorted and unique".to_owned());
        }
        let validator_key = |entry: &ValidatorEntry| {
            (
                entry.package.clone(),
                entry.name.clone(),
                entry.function.clone(),
                entry.order,
            )
        };
        if !self.validators.is_sorted_by_key(validator_key) {
            return malformed("validators must be sorted".to_owned());
        }
        if let Some(native) = self.native.iter().find(|native| {
            native.interface_digest.len() != 16
                || !native
                    .interface_digest
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        }) {
            return malformed(format!(
                "native module `{}` has an invalid interface digest",
                native.name
            ));
        }
        self.check_entries()?;
        check_path(&self.asset_root)?;
        self.require(&self.entry, Role::Source)?;
        let node = self.node();
        if let Some(venue) = &node.venue {
            self.require(venue, Role::Venue)?;
        }
        if let Some(binding) = &node.binding {
            if node.venue.is_none() {
                return malformed("a binding needs a venue".to_owned());
            }
            self.require(binding, Role::Binding)?;
        }
        for package in &self.packages {
            check_path(&package.path)?;
            self.require(&format!("{}/fugue.toml", package.path), Role::Package)?;
        }
        if self.compute_hash() != self.content_hash {
            return fail(
                "E_BUNDLE_HASH",
                "the manifest does not match its content_hash",
            );
        }
        if self.signature.is_some() {
            return fail(
                "E_BUNDLE_SIGNATURE",
                "this version cannot check bundle signatures",
            );
        }
        Ok(())
    }

    fn check_entries(&self) -> Result<(), BundleError> {
        if self.entries.len() > MAX_ENTRIES {
            return fail(
                "E_BUNDLE_LIMIT",
                format!("bundle has more than {MAX_ENTRIES} files"),
            );
        }
        let mut total = 0u64;
        let mut folded = BTreeSet::new();
        for (index, entry) in self.entries.iter().enumerate() {
            check_path(&entry.path)?;
            if !folded.insert(entry.path.to_ascii_lowercase()) {
                return fail(
                    "E_BUNDLE_PATH",
                    format!("bundle path `{}` collides with another", entry.path),
                );
            }
            if index > 0 && self.entries[index - 1].path >= entry.path {
                return fail("E_BUNDLE_MANIFEST", "bundle entries are not sorted");
            }
            total = total.saturating_add(entry.size);
            if entry.size > MAX_FILE_BYTES || total > MAX_TOTAL_BYTES {
                return fail(
                    "E_BUNDLE_LIMIT",
                    format!("`{}` takes the bundle over its size limit", entry.path),
                );
            }
        }
        for path in &folded {
            for (index, _) in path.match_indices('/') {
                if folded.contains(&path[..index]) {
                    return fail(
                        "E_BUNDLE_PATH",
                        format!("`{}` is both a file and a directory", &path[..index]),
                    );
                }
            }
        }
        Ok(())
    }

    fn require(&self, path: &str, role: Role) -> Result<(), BundleError> {
        if self.has(path, role) {
            return Ok(());
        }
        fail(
            "E_BUNDLE_MANIFEST",
            format!("the manifest refers to `{path}` but does not list it as {role:?}"),
        )
    }
}

/// JSON with sorted keys and no whitespace. Written out here because
/// `serde_json` keeps insertion order when any crate in the build enables its
/// `preserve_order` feature.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(object) => {
            let mut keys = object.keys().collect::<Vec<_>>();
            keys.sort();
            let fields = keys
                .into_iter()
                .map(|key| {
                    let name = Value::String(key.clone());
                    format!("{name}:{}", canonical(&object[key]))
                })
                .collect::<Vec<_>>();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => {
            let items = items.iter().map(canonical).collect::<Vec<_>>();
            format!("[{}]", items.join(","))
        }
        scalar => scalar.to_string(),
    }
}

/// Accept only plain relative paths, so extracting a bundle cannot write
/// outside its directory.
pub fn check_path(path: &str) -> Result<(), BundleError> {
    let reason = if path.len() > MAX_PATH_BYTES
        || path.split('/').any(|part| part.len() > MAX_SEGMENT_BYTES)
    {
        "is too long"
    } else if path
        .chars()
        .any(|character| character.is_control() || character == '\\')
    {
        "contains a forbidden character"
    } else if path
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
        // Catches drive letters where the platform has them.
        || !Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        "is not a plain relative path"
    } else if path.eq_ignore_ascii_case(MANIFEST_PATH) {
        "is reserved for the manifest"
    } else {
        return Ok(());
    };
    fail("E_BUNDLE_PATH", format!("bundle path `{path}` {reason}"))
}
