//! The deployment bundle format (`docs/DISTRIBUTED.md` §11).
//!
//! A bundle is a directory tree: payload files plus `fugue-bundle.json`, the
//! manifest that lists every one of them with its size and BLAKE3 digest. For
//! transfer the tree is packed into one file:
//!
//! ```text
//! "FUGB"  container_version:u32  manifest_len:u32
//! manifest
//! payload bytes, in manifest order
//! ```
//!
//! Integers are little-endian. The container adds no names or metadata of its
//! own, so everything it holds is covered by the manifest.
//!
//! This crate only knows the format. Compiling the show inside a bundle
//! belongs to `fugue-host`.

mod manifest;

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

pub use manifest::{
    BundleRef, Digest, Entry, Manifest, NativeEntry, NodeEntry, PackageEntry, Role, ValidatorEntry,
    check_path,
};

pub const MANIFEST_PATH: &str = "fugue-bundle.json";
pub const MANIFEST_VERSION: u32 = 1;
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
pub const MAX_ENTRIES: usize = 4096;
pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
/// Bytes a packed bundle has in front of its manifest.
pub const HEADER_BYTES: u64 = 12;

const MAGIC: &[u8; 4] = b"FUGB";
const CONTAINER_VERSION: u32 = 1;
const COPY_BUFFER: usize = 64 * 1024;

/// The code of a [`BundleError`] caused by the local filesystem rather than by
/// the bundle.
pub const STORAGE_CODE: &str = "E_DEPLOY_STORAGE";

/// Why a bundle was refused. `code` is one of `docs/DISTRIBUTED.md` §16.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleError {
    pub code: &'static str,
    pub message: String,
}

impl BundleError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn storage(action: &str, path: &Path, error: impl fmt::Display) -> Self {
        Self::new(
            STORAGE_CODE,
            format!("cannot {action} `{}`: {error}", path.display()),
        )
    }
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)
    }
}

impl std::error::Error for BundleError {}

pub(crate) fn fail<T>(code: &'static str, message: impl Into<String>) -> Result<T, BundleError> {
    Err(BundleError::new(code, message))
}

/// A verified bundle on disk: every declared file is present with the right
/// content, and there is nothing else.
#[derive(Clone, Debug)]
pub struct Bundle {
    root: PathBuf,
    manifest: Manifest,
}

impl Bundle {
    /// Turn a directory of payload files into a bundle by writing its
    /// manifest. `roles` names every file; `entries` and `content_hash` in
    /// `manifest` are replaced.
    pub fn create(
        root: &Path,
        mut manifest: Manifest,
        roles: &BTreeMap<String, Role>,
    ) -> Result<Self, BundleError> {
        manifest.entries = roles
            .iter()
            .map(|(path, role)| {
                check_path(path)?;
                let file = root.join(path);
                let (size, blake3) = File::open(&file)
                    .and_then(|file| copy_hashed(&mut BufReader::new(file), &mut io::sink()))
                    .map_err(|error| BundleError::storage("read", &file, error))?;
                Ok(Entry {
                    path: path.clone(),
                    role: *role,
                    size,
                    blake3,
                })
            })
            .collect::<Result<_, BundleError>>()?;
        manifest.content_hash = manifest.compute_hash();
        let path = root.join(MANIFEST_PATH);
        fs::write(&path, manifest.to_bytes())
            .map_err(|error| BundleError::storage("write", &path, error))?;
        Self::open(root)
    }

    /// Open and verify a bundle directory.
    pub fn open(root: &Path) -> Result<Self, BundleError> {
        let manifest_path = root.join(MANIFEST_PATH);
        let metadata = fs::symlink_metadata(&manifest_path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                BundleError::new(
                    "E_BUNDLE_MANIFEST",
                    format!("`{}` has no {MANIFEST_PATH}", root.display()),
                )
            } else {
                BundleError::storage("read", &manifest_path, error)
            }
        })?;
        if metadata.len() > MAX_MANIFEST_BYTES {
            return fail("E_BUNDLE_LIMIT", "bundle manifest is over 1 MiB");
        }
        let bytes = fs::read(&manifest_path)
            .map_err(|error| BundleError::storage("read", &manifest_path, error))?;
        let manifest = Manifest::parse(&bytes)?;

        let mut found = Vec::new();
        list_files(root, "", &mut found)?;
        let mut declared = manifest
            .entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry))
            .collect::<BTreeMap<_, _>>();
        for path in &found {
            let Some(entry) = declared.remove(path.as_str()) else {
                return fail(
                    "E_BUNDLE_PATH",
                    format!("bundle contains `{path}`, which its manifest does not list"),
                );
            };
            let file = root.join(path);
            let (size, digest) = File::open(&file)
                .and_then(|file| copy_hashed(&mut BufReader::new(file), &mut io::sink()))
                .map_err(|error| BundleError::storage("read", &file, error))?;
            check_content(entry, size, digest)?;
        }
        if let Some(path) = declared.keys().next() {
            return fail(
                "E_BUNDLE_INCOMPLETE",
                format!("bundle lists `{path}` but does not contain it"),
            );
        }
        Ok(Self {
            root: root.to_path_buf(),
            manifest,
        })
    }

    /// Verify a packed bundle and extract it into `root`, which must not exist
    /// yet. On failure `root` may hold a partial tree for the caller to
    /// delete; nothing outside it is ever written.
    pub fn unpack(packed: &Path, root: &Path) -> Result<Self, BundleError> {
        let manifest = read_packed(packed, Some(root))?;
        Ok(Self {
            root: root.to_path_buf(),
            manifest,
        })
    }

    /// Write the bundle as one file.
    pub fn pack(&self, packed: &Path) -> Result<(), BundleError> {
        let write = || -> io::Result<()> {
            let manifest = fs::read(self.root.join(MANIFEST_PATH))?;
            let mut out = BufWriter::new(File::create(packed)?);
            out.write_all(MAGIC)?;
            out.write_all(&CONTAINER_VERSION.to_le_bytes())?;
            out.write_all(&(manifest.len() as u32).to_le_bytes())?;
            out.write_all(&manifest)?;
            for entry in &self.manifest.entries {
                io::copy(&mut File::open(self.root.join(&entry.path))?, &mut out)?;
            }
            out.into_inner()?.sync_all()
        };
        write().map_err(|error| BundleError::storage("write", packed, error))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn text(&self, path: &str) -> Result<String, BundleError> {
        let file = self.root.join(path);
        let bytes = fs::read(&file).map_err(|error| BundleError::storage("read", &file, error))?;
        String::from_utf8(bytes).map_err(|_| {
            BundleError::new(
                "E_BUNDLE_COMPILE",
                format!("bundle file `{path}` is not UTF-8"),
            )
        })
    }
}

/// Verify a packed bundle without extracting it.
pub fn verify_packed(packed: &Path) -> Result<Manifest, BundleError> {
    read_packed(packed, None)
}

fn read_packed(packed: &Path, root: Option<&Path>) -> Result<Manifest, BundleError> {
    let file = File::open(packed).map_err(|error| BundleError::storage("read", packed, error))?;
    let mut input = BufReader::with_capacity(COPY_BUFFER, file);
    let mut header = [0u8; HEADER_BYTES as usize];
    read_exact(&mut input, &mut header, packed)?;
    let word = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().expect("four bytes"));
    if &header[..4] != MAGIC {
        return fail("E_BUNDLE_MANIFEST", "file is not a Fugue bundle");
    }
    if word(4) != CONTAINER_VERSION {
        return fail(
            "E_BUNDLE_VERSION",
            format!("bundle container version {} is not supported", word(4)),
        );
    }
    let manifest_len = word(8);
    if u64::from(manifest_len) > MAX_MANIFEST_BYTES {
        return fail("E_BUNDLE_LIMIT", "bundle manifest is over 1 MiB");
    }
    let mut manifest_bytes = vec![0u8; manifest_len as usize];
    read_exact(&mut input, &mut manifest_bytes, packed)?;
    let manifest = Manifest::parse(&manifest_bytes)?;

    let create = |path: &Path| -> Result<File, BundleError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| BundleError::storage("create", parent, error))?;
        }
        File::create_new(path).map_err(|error| BundleError::storage("create", path, error))
    };
    if let Some(root) = root {
        let path = root.join(MANIFEST_PATH);
        create(&path)?
            .write_all(&manifest_bytes)
            .map_err(|error| BundleError::storage("write", &path, error))?;
    }
    for entry in &manifest.entries {
        let mut content = (&mut input).take(entry.size);
        let (size, digest) = match root {
            Some(root) => {
                let path = root.join(&entry.path);
                copy_hashed(&mut content, &mut create(&path)?)
                    .map_err(|error| BundleError::storage("extract", &path, error))?
            }
            None => copy_hashed(&mut content, &mut io::sink())
                .map_err(|error| BundleError::storage("read", packed, error))?,
        };
        check_content(entry, size, digest)?;
    }
    let extra = input
        .read(&mut [0u8; 1])
        .map_err(|error| BundleError::storage("read", packed, error))?;
    if extra != 0 {
        return fail(
            "E_BUNDLE_PATH",
            "bundle has content its manifest does not list",
        );
    }
    Ok(manifest)
}

fn check_content(entry: &Entry, size: u64, digest: Digest) -> Result<(), BundleError> {
    if size < entry.size {
        return fail(
            "E_BUNDLE_INCOMPLETE",
            format!("bundle file `{}` is truncated", entry.path),
        );
    }
    if size != entry.size || digest != entry.blake3 {
        return fail(
            "E_BUNDLE_HASH",
            format!("bundle file `{}` does not match its digest", entry.path),
        );
    }
    Ok(())
}

fn read_exact(input: &mut impl Read, bytes: &mut [u8], packed: &Path) -> Result<(), BundleError> {
    input.read_exact(bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            BundleError::new("E_BUNDLE_INCOMPLETE", "bundle ends inside its manifest")
        } else {
            BundleError::storage("read", packed, error)
        }
    })
}

fn copy_hashed(input: &mut impl Read, output: &mut impl Write) -> io::Result<(u64, Digest)> {
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; COPY_BUFFER];
    let mut size = 0;
    loop {
        let read = match input.read(&mut buffer) {
            Ok(0) => return Ok((size, Digest::from_hash(hasher.finalize()))),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.update(&buffer[..read]);
        output.write_all(&buffer[..read])?;
        size += read as u64;
    }
}

/// Payload files under `root`, refusing links and special files.
fn list_files(root: &Path, prefix: &str, found: &mut Vec<String>) -> Result<(), BundleError> {
    let directory = root.join(prefix);
    let storage = |error| BundleError::storage("read", &directory, error);
    for entry in fs::read_dir(&directory).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return fail(
                "E_BUNDLE_PATH",
                format!("`{}` is not a UTF-8 path", entry.path().display()),
            );
        };
        let path = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        let kind = entry.file_type().map_err(storage)?;
        if kind.is_dir() {
            list_files(root, &path, found)?;
        } else if !kind.is_file() {
            return fail(
                "E_BUNDLE_PATH",
                format!("bundle path `{path}` is not a regular file"),
            );
        } else if path != MANIFEST_PATH {
            found.push(path);
        }
        if found.len() > MAX_ENTRIES {
            return fail(
                "E_BUNDLE_LIMIT",
                format!("bundle has more than {MAX_ENTRIES} files"),
            );
        }
    }
    Ok(())
}
