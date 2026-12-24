//! Source package discovery, dependency resolution and `fugue.lock`.
//!
//! A package directory has a `fugue.toml` manifest with a name, a semantic
//! version, exported modules and optional dependencies. Package dependencies
//! are resolved against the packages discovered from the source directory,
//! `--package-root`, `--package` and the standard-library locations. The lock
//! records the exact version and source path of every discovered package.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use fugue_lang_core::compiler::ast::Item;
use fugue_lang_core::compiler::{PackageRegistry, ValidatorDeclaration, parse};
use fugue_lang_core::ir::SourceSpan;
use fugue_lang_core::sdk::NativeModuleDescriptor;
use semver::{Version, VersionReq};
use toml::Value;

const MANIFEST: &str = "fugue.toml";
const LOCKFILE: &str = "fugue.lock";
const LOCK_VERSION: i64 = 2;

#[derive(Clone, Debug, Default)]
pub struct PackageOptions {
    pub specs: Vec<String>,
    pub roots: Vec<String>,
    pub lockfile: Option<String>,
    pub locked: bool,
}

/// A package manifest, lock, dependency or native-module failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageDiagnostic {
    pub code: &'static str,
    pub message: String,
    /// Manifest or lock file path when the failure belongs to one.
    pub file: Option<String>,
    pub location: Option<SourceSpan>,
}

impl PackageDiagnostic {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            code: "E_PACKAGE",
            message: message.into(),
            file: None,
            location: None,
        }
    }

    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }

    pub fn with_location(mut self, location: Option<SourceSpan>) -> Self {
        if let Some(location) = &location {
            self.file = Some(location.file.clone());
        }
        self.location = location;
        self
    }
}

impl std::fmt::Display for PackageDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PackageDiagnostic {}

impl From<String> for PackageDiagnostic {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<PackageDiagnostic> for String {
    fn from(diagnostic: PackageDiagnostic) -> Self {
        diagnostic.message
    }
}

/// One source package held entirely in memory.
///
/// A directory package supplies `fugue.toml` separately from its source
/// files, which are keyed by path relative to `root`. A single-file package
/// sets `name` and one entry in `files` without a manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryPackage {
    /// Logical package root used in diagnostics and error messages.
    pub root: String,
    /// `fugue.toml` contents for a directory package.
    pub manifest: Option<String>,
    /// Explicit package name for a single-file package without a manifest.
    pub name: Option<String>,
    /// Source files keyed by path relative to `root`.
    pub files: BTreeMap<String, String>,
}

impl MemoryPackage {
    /// A directory package with a `fugue.toml` manifest and `.fugue` files.
    pub fn directory<K, V, I>(
        root: impl Into<String>,
        manifest: impl Into<String>,
        files: I,
    ) -> Self
    where
        K: Into<String>,
        V: Into<String>,
        I: IntoIterator<Item = (K, V)>,
    {
        Self {
            root: root.into(),
            manifest: Some(manifest.into()),
            name: None,
            files: files
                .into_iter()
                .map(|(path, source)| (path.into(), source.into()))
                .collect(),
        }
    }

    /// A single-file package without a manifest, like `--package NAME=FILE`.
    pub fn file(
        name: impl Into<String>,
        path: impl Into<String>,
        source: impl Into<String>,
    ) -> Self {
        let path = path.into();
        let mut files = BTreeMap::new();
        files.insert(path.clone(), source.into());
        Self {
            root: path,
            manifest: None,
            name: Some(name.into()),
            files,
        }
    }
}

trait PackageDeclaration {
    fn declared_name(&self) -> &str;
    fn declared_version(&self) -> &Version;
    fn source_label(&self) -> String;
    fn dependency_reqs(&self) -> &BTreeMap<String, VersionReq>;
    fn native_reqs(&self) -> &BTreeMap<String, VersionReq>;
}

#[derive(Clone, Debug)]
enum CandidateFile {
    Path(PathBuf),
    Embedded {
        relative: String,
        display: String,
        contents: String,
    },
}

impl CandidateFile {
    fn read(&self) -> Result<String, String> {
        match self {
            Self::Path(path) => std::fs::read_to_string(path)
                .map_err(|error| format!("cannot read `{}`: {error}", path.display())),
            Self::Embedded { contents, .. } => Ok(contents.clone()),
        }
    }

    fn display(&self) -> String {
        match self {
            Self::Path(path) => path.display().to_string(),
            Self::Embedded { display, .. } => display.clone(),
        }
    }
}

#[derive(Clone, Debug)]
struct Candidate {
    name: String,
    version: Version,
    /// Directory package root, explicit `.fugue` source file or embedded label.
    source: PathBuf,
    embedded: bool,
    embedded_manifest: Option<String>,
    files: Vec<CandidateFile>,
    modules: Vec<String>,
    dependencies: BTreeMap<String, VersionReq>,
    native: BTreeMap<String, VersionReq>,
    validators: Vec<ValidatorDeclaration>,
}

impl PackageDeclaration for Candidate {
    fn declared_name(&self) -> &str {
        &self.name
    }

    fn declared_version(&self) -> &Version {
        &self.version
    }

    fn source_label(&self) -> String {
        self.source.display().to_string()
    }

    fn dependency_reqs(&self) -> &BTreeMap<String, VersionReq> {
        &self.dependencies
    }

    fn native_reqs(&self) -> &BTreeMap<String, VersionReq> {
        &self.native
    }
}

#[derive(Clone, Debug)]
struct MemoryCandidate {
    name: String,
    version: Version,
    source: String,
    dependencies: BTreeMap<String, VersionReq>,
    native: BTreeMap<String, VersionReq>,
    validators: Vec<ValidatorDeclaration>,
    files: Vec<(String, String)>,
}

impl PackageDeclaration for MemoryCandidate {
    fn declared_name(&self) -> &str {
        &self.name
    }

    fn declared_version(&self) -> &Version {
        &self.version
    }

    fn source_label(&self) -> String {
        self.source.clone()
    }

    fn dependency_reqs(&self) -> &BTreeMap<String, VersionReq> {
        &self.dependencies
    }

    fn native_reqs(&self) -> &BTreeMap<String, VersionReq> {
        &self.native
    }
}

struct Resolution {
    candidates: BTreeMap<String, Candidate>,
    lock_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LockPackage {
    name: String,
    version: Version,
    source: String,
    dependencies: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LockNative {
    name: String,
    version: Version,
    interface_digest: String,
    krate: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LockFile {
    packages: BTreeMap<String, LockPackage>,
    native: BTreeMap<String, LockNative>,
}

/// Discover, resolve, check and load packages for one source file.
pub fn load(file: &str, options: &PackageOptions) -> Result<PackageRegistry, PackageDiagnostic> {
    load_with_modules(file, options, &[])
}

pub fn load_with_modules(
    file: &str,
    options: &PackageOptions,
    modules: &[NativeModuleDescriptor],
) -> Result<PackageRegistry, PackageDiagnostic> {
    let resolution = resolve(file, options, true, modules)?;
    let mut registry = PackageRegistry::stdlib();
    for candidate in resolution.candidates.values() {
        let files = read_candidate_files(candidate)?;
        registry
            .register_source_package_files(&candidate.name, &files)
            .map_err(|error| format!("package `{}`: {error}", candidate.name))?;
        registry.set_validators(&candidate.name, candidate.validators.clone());
    }
    Ok(registry)
}

/// Build a package registry from in-memory sources without touching the
/// filesystem.
///
/// Manifests, module files, dependency requirements and native-module
/// requirements are all resolved from the supplied [`MemoryPackage`] values.
pub fn load_memory(
    packages: &[MemoryPackage],
    modules: &[NativeModuleDescriptor],
) -> Result<PackageRegistry, PackageDiagnostic> {
    register_memory(&resolve_memory(packages, modules)?)
}

/// [`load_memory`], failing unless `lock` is exactly the lock these packages
/// and native modules produce.
pub fn load_memory_locked(
    packages: &[MemoryPackage],
    lock: &str,
    modules: &[NativeModuleDescriptor],
) -> Result<PackageRegistry, PackageDiagnostic> {
    let candidates = resolve_memory(packages, modules)?;
    let expected = memory_lock(&candidates, modules)?;
    let actual = LockFile::parse(lock, Path::new(LOCKFILE))
        .map_err(|message| PackageDiagnostic::new(message).with_file(LOCKFILE))?;
    if expected != actual {
        return Err(PackageDiagnostic::new(format!(
            "`{LOCKFILE}` does not match the packages: {}",
            lock_difference(&expected, &actual)
        ))
        .with_file(LOCKFILE));
    }
    register_memory(&candidates)
}

/// The `fugue.lock` text for in-memory packages. Sources are their `root`s.
pub fn lock_memory(
    packages: &[MemoryPackage],
    modules: &[NativeModuleDescriptor],
) -> Result<String, PackageDiagnostic> {
    Ok(memory_lock(&resolve_memory(packages, modules)?, modules)?.to_toml())
}

/// Resolve packages like [`load_with_modules`] and read them into memory,
/// each with `ROOT/NAME` as its root. A single-file package gets an equivalent
/// manifest, so every result is a directory package.
pub fn read_with_modules(
    file: &str,
    options: &PackageOptions,
    modules: &[NativeModuleDescriptor],
    root: &str,
) -> Result<Vec<MemoryPackage>, PackageDiagnostic> {
    let read = |path: &Path| {
        std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read `{}`: {error}", path.display()))
    };
    resolve(file, options, true, modules)?
        .candidates
        .into_values()
        .map(|candidate| {
            if candidate.embedded {
                let manifest = candidate.embedded_manifest.unwrap_or_default();
                let files = candidate
                    .files
                    .iter()
                    .map(|file| match file {
                        CandidateFile::Embedded {
                            relative, contents, ..
                        } => Ok((relative.clone(), contents.clone())),
                        CandidateFile::Path(path) => Ok((path.display().to_string(), read(path)?)),
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                return Ok(MemoryPackage::directory(
                    format!("{root}/{}", candidate.name),
                    manifest,
                    files,
                ));
            }
            let (base, manifest) = if candidate.source.is_dir() {
                let manifest = read(&candidate.source.join(MANIFEST))?;
                (candidate.source.as_path(), manifest)
            } else {
                let mut package = toml::value::Table::new();
                package.insert("name".to_owned(), Value::String(candidate.name.clone()));
                package.insert(
                    "version".to_owned(),
                    Value::String(candidate.version.to_string()),
                );
                let manifest =
                    toml::value::Table::from_iter([("package".to_owned(), Value::Table(package))]);
                (
                    candidate.source.parent().unwrap_or(Path::new("")),
                    toml::to_string(&manifest).expect("a manifest is TOML serializable"),
                )
            };
            let files = candidate
                .files
                .iter()
                .map(|file| match file {
                    CandidateFile::Path(path) => {
                        let relative = path
                            .strip_prefix(base)
                            .unwrap_or(path)
                            .components()
                            .map(|part| part.as_os_str().to_string_lossy())
                            .collect::<Vec<_>>()
                            .join("/");
                        Ok((relative, read(path)?))
                    }
                    CandidateFile::Embedded {
                        relative, contents, ..
                    } => Ok((relative.clone(), contents.clone())),
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(MemoryPackage::directory(
                format!("{root}/{}", candidate.name),
                manifest,
                files,
            ))
        })
        .collect()
}

/// The name and version in a directory package's manifest.
pub fn identity(package: &MemoryPackage) -> Result<(String, String), PackageDiagnostic> {
    let manifest = parse_manifest(
        package.manifest.as_deref().unwrap_or_default(),
        &package_manifest_display(&package.root),
    )?;
    Ok((manifest.name, manifest.version.to_string()))
}

fn resolve_memory(
    packages: &[MemoryPackage],
    modules: &[NativeModuleDescriptor],
) -> Result<BTreeMap<String, MemoryCandidate>, PackageDiagnostic> {
    let mut candidates: BTreeMap<String, MemoryCandidate> = BTreeMap::new();
    for package in packages {
        let candidate = memory_candidate(package)?;
        if let Some(existing) = candidates.get(&candidate.name) {
            return Err(format!(
                "package `{}` is defined twice in memory (`{}` and `{}`)",
                candidate.name, existing.source, candidate.source
            )
            .into());
        }
        candidates.insert(candidate.name.clone(), candidate);
    }
    validate_dependencies(&candidates)?;
    validate_native(&candidates, modules)?;
    Ok(candidates)
}

fn register_memory(
    candidates: &BTreeMap<String, MemoryCandidate>,
) -> Result<PackageRegistry, PackageDiagnostic> {
    let mut registry = PackageRegistry::stdlib();
    for candidate in candidates.values() {
        registry
            .register_source_package_files(&candidate.name, &candidate.files)
            .map_err(|error| format!("package `{}`: {error}", candidate.name))?;
        registry.set_validators(&candidate.name, candidate.validators.clone());
    }
    Ok(registry)
}

fn memory_candidate(package: &MemoryPackage) -> Result<MemoryCandidate, PackageDiagnostic> {
    if let Some(manifest_text) = &package.manifest {
        let manifest_path = package_manifest_display(&package.root);
        let manifest = parse_manifest(manifest_text, &manifest_path)?;
        let name = match &package.name {
            Some(expected) if expected != &manifest.name => {
                return Err(format!(
                    "package manifest `{manifest_path}` is named `{}`, not `{expected}`",
                    manifest.name
                )
                .into());
            }
            Some(expected) => expected.clone(),
            None => manifest.name.clone(),
        };
        let mut selected = Vec::new();
        if manifest.modules.is_empty() {
            for (path, source) in &package.files {
                if Path::new(path)
                    .extension()
                    .is_some_and(|extension| extension == "fugue")
                {
                    selected.push((path.clone(), source.clone()));
                }
            }
        } else {
            for module in &manifest.modules {
                let relative = if module.ends_with(".fugue") {
                    module.clone()
                } else {
                    format!("{module}.fugue")
                };
                let source = package.files.get(&relative).ok_or_else(|| {
                    format!(
                        "cannot read `{}`: no such file in memory",
                        package_source_display(&package.root, &relative)
                    )
                })?;
                selected.push((relative, source.clone()));
            }
        }
        selected.sort_by(|left, right| left.0.cmp(&right.0));
        if selected.is_empty() {
            return Err(format!(
                "package `{name}` in `{}` exports no `.fugue` files",
                package.root
            )
            .into());
        }
        let files = selected
            .into_iter()
            .map(|(relative, source)| (package_source_display(&package.root, &relative), source))
            .collect();
        Ok(MemoryCandidate {
            name,
            version: manifest.version,
            source: package.root.clone(),
            dependencies: manifest.dependencies,
            native: manifest.native,
            validators: manifest.validators,
            files,
        })
    } else {
        let name = package
            .name
            .clone()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| "in-memory package without `fugue.toml` needs a name".to_owned())?;
        let mut entries = package.files.iter();
        let Some((path, source)) = entries.next() else {
            return Err(format!(
                "package `{name}` in `{}` exports no `.fugue` files",
                package.root
            )
            .into());
        };
        if entries.next().is_some() {
            return Err(format!(
                "package `{name}` without `fugue.toml` must contain exactly one source file"
            )
            .into());
        }
        let source_label = if package.root.is_empty() {
            path.clone()
        } else {
            package.root.clone()
        };
        Ok(MemoryCandidate {
            name,
            version: Version::new(0, 0, 0),
            source: source_label.clone(),
            dependencies: BTreeMap::new(),
            native: BTreeMap::new(),
            validators: Vec::new(),
            files: vec![(source_label, source.clone())],
        })
    }
}

fn package_manifest_display(root: &str) -> String {
    if root.is_empty() {
        MANIFEST.to_owned()
    } else {
        format!("{}/{MANIFEST}", root.trim_end_matches('/'))
    }
}

fn package_source_display(root: &str, relative: &str) -> String {
    if root.is_empty() {
        relative.to_owned()
    } else {
        format!("{}/{}", root.trim_end_matches('/'), relative)
    }
}

/// A read-only package report for `fugue packages`.
#[derive(Clone, Debug)]
pub struct PackageSummary {
    pub name: String,
    pub version: String,
    pub source: String,
    pub modules: Vec<String>,
    pub dependencies: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockState {
    Missing,
    Current,
    Stale(String),
}

impl LockState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Current => "current",
            Self::Stale(_) => "stale",
        }
    }

    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Missing | Self::Current => None,
            Self::Stale(detail) => Some(detail),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PackageReport {
    pub packages: Vec<PackageSummary>,
    pub lock_path: Option<String>,
    pub lock_state: LockState,
}

/// Resolve packages without failing on a stale lock, for introspection.
pub fn report(file: &str, options: &PackageOptions) -> Result<PackageReport, PackageDiagnostic> {
    report_with_modules(file, options, &[])
}

pub fn report_with_modules(
    file: &str,
    options: &PackageOptions,
    modules: &[NativeModuleDescriptor],
) -> Result<PackageReport, PackageDiagnostic> {
    let candidates = discover(file, options)?;
    validate_dependencies(&candidates)?;
    validate_native(&candidates, modules)?;
    let lock_path = locate_lock(file, options, false);
    let lock_state = match &lock_path {
        Some(path) if path.is_file() => {
            let expected = lock_for(&candidates, path, modules)?;
            match LockFile::read(path) {
                Ok(actual) if expected == actual => LockState::Current,
                Ok(actual) => LockState::Stale(lock_difference(&expected, &actual)),
                Err(error) => LockState::Stale(error),
            }
        }
        Some(_) | None => LockState::Missing,
    };
    let lock_directory = lock_path
        .as_ref()
        .and_then(|path| path.parent())
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let packages = candidates
        .values()
        .map(|candidate| PackageSummary {
            name: candidate.name.clone(),
            version: candidate.version.to_string(),
            source: relative_source(&candidate.source, lock_directory),
            modules: candidate.modules.clone(),
            dependencies: candidate.dependencies.keys().cloned().collect(),
        })
        .collect();
    Ok(PackageReport {
        packages,
        lock_path: lock_path.map(|path| path.to_string_lossy().into_owned()),
        lock_state,
    })
}

/// Resolve packages and write or replace `fugue.lock`.
pub fn write_lock(file: &str, options: &PackageOptions) -> Result<PathBuf, PackageDiagnostic> {
    write_lock_with_modules(file, options, &[])
}

pub fn write_lock_with_modules(
    file: &str,
    options: &PackageOptions,
    modules: &[NativeModuleDescriptor],
) -> Result<PathBuf, PackageDiagnostic> {
    let resolution = resolve(file, options, false, modules)?;
    let lock_path = resolution.lock_path.clone().ok_or_else(|| {
        "cannot determine where to write fugue.lock; pass `--lockfile PATH`".to_owned()
    })?;
    let lock = lock_for(&resolution.candidates, &lock_path, modules)?;
    if let Some(parent) = lock_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create `{}`: {error}", parent.display()))?;
    }
    std::fs::write(&lock_path, lock.to_toml())
        .map_err(|error| format!("cannot write `{}`: {error}", lock_path.display()))?;
    Ok(lock_path)
}

fn resolve(
    file: &str,
    options: &PackageOptions,
    verify_lock: bool,
    modules: &[NativeModuleDescriptor],
) -> Result<Resolution, PackageDiagnostic> {
    let candidates = discover(file, options)?;
    validate_dependencies(&candidates)?;
    validate_native(&candidates, modules)?;
    let lock_path = locate_lock(file, options, !verify_lock);
    if verify_lock {
        if let Some(path) = &lock_path {
            let lock_file = path.to_string_lossy().into_owned();
            let expected = lock_for(&candidates, path, modules)
                .map_err(|message| PackageDiagnostic::new(message).with_file(&lock_file))?;
            let actual = LockFile::read(path)
                .map_err(|message| PackageDiagnostic::new(message).with_file(&lock_file))?;
            if expected != actual {
                return Err(PackageDiagnostic::new(format!(
                    "`{}` is out of date: {}\nrun `fugue lock` to update it",
                    path.display(),
                    lock_difference(&expected, &actual)
                ))
                .with_file(lock_file));
            }
        } else if options.locked {
            return Err("`--locked` requires a fugue.lock; run `fugue lock` first"
                .to_owned()
                .into());
        }
    }
    Ok(Resolution {
        candidates,
        lock_path,
    })
}

fn discover(
    file: &str,
    options: &PackageOptions,
) -> Result<BTreeMap<String, Candidate>, PackageDiagnostic> {
    let mut candidates = BTreeMap::new();
    let is_path = is_source_path(file);
    let mut bases = Vec::new();
    if is_path && let Some(parent) = Path::new(file).parent() {
        bases.push(parent.to_path_buf());
    }
    if let Ok(directory) = std::env::current_dir() {
        bases.push(directory);
    }
    if let Some(root) = option_env!("CARGO_MANIFEST_DIR") {
        bases.push(Path::new(root).join("../.."));
    }
    for base in bases {
        add_root(&base.join("lib/fugue"), &mut candidates, false, false)?;
    }
    add_embedded_packages(&mut candidates)?;
    for root in &options.roots {
        add_root(Path::new(root), &mut candidates, true, true)?;
    }
    for spec in &options.specs {
        let (name, path) = spec
            .split_once('=')
            .expect("package syntax is checked by the CLI");
        if path.is_empty() || name.is_empty() {
            return Err(format!("package `{spec}` must be NAME=FILE|DIR").into());
        }
        let path = Path::new(path);
        if path.is_dir() {
            add_package_dir(path, Some(name), true, &mut candidates)?;
        } else if path.is_file() {
            add_file_package(name, path, &mut candidates)?;
        } else {
            return Err(
                format!("package `{name}` path `{}` does not exist", path.display()).into(),
            );
        }
    }
    Ok(candidates)
}

/// Add a package root. A root with a manifest is one package; otherwise its
/// immediate child directories with manifests are packages. Missing optional
/// roots are ignored, matching automatic stdlib discovery.
fn add_root(
    root: &Path,
    candidates: &mut BTreeMap<String, Candidate>,
    required: bool,
    replace: bool,
) -> Result<(), PackageDiagnostic> {
    if root.join(MANIFEST).is_file() {
        add_package_dir(root, None, replace, candidates)?;
        for child in package_dirs(root, 3)? {
            add_package_dir(&child, None, replace, candidates)?;
        }
        return Ok(());
    }
    if !root.is_dir() {
        if required {
            return Err(format!("package root `{}` does not exist", root.display()).into());
        }
        return Ok(());
    }
    for child in package_dirs(root, 3)? {
        add_package_dir(&child, None, replace, candidates)?;
    }
    Ok(())
}

/// Find descendant package directories, bounded so a mistaken package root
/// cannot walk an entire filesystem.
fn package_dirs(root: &Path, depth: usize) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(root)
        .map_err(|error| format!("cannot read package root `{}`: {error}", root.display()))?;
    let mut dirs = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter(|path| {
            !path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with('.') || name == "target" || name == "node_modules"
                })
        })
        .collect::<Vec<_>>();
    dirs.sort();
    let mut packages = Vec::new();
    for dir in dirs {
        if dir.join(MANIFEST).is_file() {
            packages.push(dir.clone());
        }
        if depth > 1 {
            packages.extend(package_dirs(&dir, depth - 1)?);
        }
    }
    Ok(packages)
}

fn add_package_dir(
    directory: &Path,
    expected_name: Option<&str>,
    explicit: bool,
    candidates: &mut BTreeMap<String, Candidate>,
) -> Result<(), PackageDiagnostic> {
    let manifest = load_manifest(directory)?;
    let name = expected_name.unwrap_or(&manifest.name);
    if let Some(expected) = expected_name
        && expected != manifest.name
    {
        return Err(format!(
            "package manifest `{}` is named `{}`, not `{expected}`",
            directory.join(MANIFEST).display(),
            manifest.name
        )
        .into());
    }
    let files = package_files(directory, &manifest.modules)?
        .into_iter()
        .map(CandidateFile::Path)
        .collect::<Vec<_>>();
    if files.is_empty() {
        return Err(format!(
            "package `{name}` in `{}` exports no `.fugue` files",
            directory.display()
        )
        .into());
    }
    let modules = module_names(&files)?;
    Ok(insert_candidate(
        candidates,
        Candidate {
            name: name.to_owned(),
            version: manifest.version,
            source: directory.to_path_buf(),
            embedded: false,
            embedded_manifest: None,
            files,
            modules,
            dependencies: manifest.dependencies,
            native: manifest.native,
            validators: manifest.validators,
        },
        explicit,
    )?)
}

fn add_embedded_packages(
    candidates: &mut BTreeMap<String, Candidate>,
) -> Result<(), PackageDiagnostic> {
    for package in fugue_lang_library::stdlib::packages() {
        let source_label = if package.root.is_empty() {
            "fugue-stdlib".to_owned()
        } else {
            format!("fugue-stdlib/{}", package.root)
        };
        let manifest_path = format!("{source_label}/{MANIFEST}");
        let manifest_text = package
            .files
            .iter()
            .find(|file| file.path == MANIFEST)
            .map(|file| file.contents)
            .ok_or_else(|| {
                PackageDiagnostic::new(format!("bundled package `{source_label}` has no manifest"))
                    .with_file(&manifest_path)
            })?;
        let manifest = parse_manifest(manifest_text, &manifest_path)?;
        let selected = if manifest.modules.is_empty() {
            package
                .files
                .iter()
                .filter(|file| file.path.ends_with(".fugue"))
                .collect::<Vec<_>>()
        } else {
            manifest
                .modules
                .iter()
                .map(|module| {
                    let relative = if module.ends_with(".fugue") {
                        module.clone()
                    } else {
                        format!("{module}.fugue")
                    };
                    package
                        .files
                        .iter()
                        .find(|file| file.path == relative)
                        .ok_or_else(|| {
                            PackageDiagnostic::new(format!(
                                "cannot read `{source_label}/{relative}`: no such bundled file"
                            ))
                            .with_file(&manifest_path)
                        })
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        if selected.is_empty() {
            return Err(PackageDiagnostic::new(format!(
                "bundled package `{}` exports no `.fugue` files",
                manifest.name
            ))
            .with_file(&manifest_path));
        }
        let mut selected = selected.into_iter().collect::<Vec<_>>();
        selected.sort_by(|left, right| left.path.cmp(right.path));
        let files = selected
            .into_iter()
            .map(|file| CandidateFile::Embedded {
                relative: file.path.to_owned(),
                display: format!("{source_label}/{}", file.path),
                contents: file.contents.to_owned(),
            })
            .collect::<Vec<_>>();
        let modules = module_names(&files)
            .map_err(|message| PackageDiagnostic::new(message).with_file(&manifest_path))?;
        insert_candidate(
            candidates,
            Candidate {
                name: manifest.name.clone(),
                version: manifest.version,
                source: PathBuf::from(&source_label),
                embedded: true,
                embedded_manifest: Some(manifest_text.to_owned()),
                files,
                modules,
                dependencies: manifest.dependencies,
                native: manifest.native,
                validators: manifest.validators,
            },
            false,
        )?;
    }
    Ok(())
}

fn add_file_package(
    name: &str,
    file: &Path,
    candidates: &mut BTreeMap<String, Candidate>,
) -> Result<(), String> {
    if name.is_empty() {
        return Err(format!(
            "package source `{}` needs a non-empty name",
            file.display()
        ));
    }
    let files = vec![CandidateFile::Path(file.to_path_buf())];
    let modules = module_names(&files)?;
    insert_candidate(
        candidates,
        Candidate {
            name: name.to_owned(),
            version: Version::new(0, 0, 0),
            source: file.to_path_buf(),
            embedded: false,
            embedded_manifest: None,
            files,
            modules,
            dependencies: BTreeMap::new(),
            native: BTreeMap::new(),
            validators: Vec::new(),
        },
        true,
    )
}

fn insert_candidate(
    candidates: &mut BTreeMap<String, Candidate>,
    candidate: Candidate,
    replace: bool,
) -> Result<(), String> {
    if let Some(existing) = candidates.get(&candidate.name) {
        let existing_path = canonical(&existing.source);
        let new_path = canonical(&candidate.source);
        if existing_path == new_path {
            return Ok(());
        }
        if !replace {
            return Ok(());
        }
    }
    candidates.insert(candidate.name.clone(), candidate);
    Ok(())
}

struct Manifest {
    name: String,
    version: Version,
    modules: Vec<String>,
    dependencies: BTreeMap<String, VersionReq>,
    native: BTreeMap<String, VersionReq>,
    validators: Vec<ValidatorDeclaration>,
}

fn load_manifest(directory: &Path) -> Result<Manifest, PackageDiagnostic> {
    let path = directory.join(MANIFEST);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    parse_manifest(&text, &path.to_string_lossy())
}

fn parse_manifest(text: &str, path: &str) -> Result<Manifest, PackageDiagnostic> {
    parse_manifest_inner(text, path).map_err(|error| {
        if error.file.is_some() {
            error
        } else {
            error.with_file(path)
        }
    })
}

fn parse_manifest_inner(text: &str, path: &str) -> Result<Manifest, PackageDiagnostic> {
    let value: Value = toml::from_str(text).map_err(|error| {
        let location = error
            .span()
            .map(|span| manifest_location(path, text, span.start, span.end));
        PackageDiagnostic::new(format!("invalid `{path}`: {error}"))
            .with_file(path)
            .with_location(location)
    })?;
    let package = value
        .get("package")
        .and_then(Value::as_table)
        .ok_or_else(|| format!("`{path}` has no [package] table"))?;
    let name = package
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("`{path}` [package] has no name"))?
        .to_owned();
    if name.trim().is_empty() {
        return Err(format!("`{path}` [package].name must not be empty").into());
    }
    let version = package
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("`{path}` [package] has no version"))?;
    let version =
        Version::parse(version).map_err(|error| format!("`{path}` [package].version: {error}"))?;
    let modules = value
        .get("exports")
        .and_then(Value::as_table)
        .map(|exports| {
            let Some(modules) = exports.get("modules") else {
                return Ok(Vec::new());
            };
            let modules = modules
                .as_array()
                .ok_or_else(|| format!("`{path}` [exports].modules must be an array of strings"))?;
            modules
                .iter()
                .map(|module| {
                    module.as_str().map(str::to_owned).ok_or_else(|| {
                        format!("`{path}` [exports].modules must be an array of strings")
                    })
                })
                .collect::<Result<Vec<_>, String>>()
        })
        .transpose()?
        .unwrap_or_default();
    let dependencies = value
        .get("dependencies")
        .and_then(Value::as_table)
        .map(|dependencies| {
            dependencies
                .iter()
                .map(|(name, requirement)| {
                    let requirement = requirement.as_str().ok_or_else(|| {
                        format!(
                            "`{path}` [dependencies].{name} must be a version requirement string"
                        )
                    })?;
                    let requirement = VersionReq::parse(requirement)
                        .map_err(|error| format!("`{path}` [dependencies].{name}: {error}"))?;
                    Ok((name.clone(), requirement))
                })
                .collect::<Result<BTreeMap<_, _>, String>>()
        })
        .transpose()?
        .unwrap_or_default();
    let native = value
        .get("native")
        .and_then(Value::as_table)
        .map(|native| {
            native
                .iter()
                .map(|(name, spec)| {
                    let requirement = spec
                        .as_str()
                        .or_else(|| {
                            spec.as_table()
                                .and_then(|t| t.get("version"))
                                .and_then(Value::as_str)
                        })
                        .ok_or_else(|| {
                            format!("`{path}` [native].{name} needs a version requirement string")
                        })?;
                    let requirement = VersionReq::parse(requirement)
                        .map_err(|error| format!("`{path}` [native].{name}: {error}"))?;
                    Ok((name.clone(), requirement))
                })
                .collect::<Result<BTreeMap<_, _>, String>>()
        })
        .transpose()?
        .unwrap_or_default();
    let validators = parse_validators(&value, text, path, &name)?;
    Ok(Manifest {
        name,
        version,
        modules,
        dependencies,
        native,
        validators,
    })
}

fn manifest_location(path: &str, text: &str, offset: usize, end_offset: usize) -> SourceSpan {
    let line_col = |offset: usize| -> (u32, u32) {
        let offset = offset.min(text.len());
        let before = &text[..offset];
        let line = before.bytes().filter(|byte| *byte == b'\n').count() as u32 + 1;
        let line_start = before.rfind('\n').map_or(0, |index| index + 1);
        let column = text[line_start..offset].chars().count() as u32 + 1;
        (line, column)
    };
    let (line, column) = line_col(offset);
    let (end_line, end_column) = line_col(end_offset.max(offset));
    SourceSpan {
        file: path.to_owned(),
        line,
        column,
        end_line,
        end_column,
    }
}

fn parse_validators(
    manifest: &Value,
    text: &str,
    path: &str,
    package: &str,
) -> Result<Vec<ValidatorDeclaration>, PackageDiagnostic> {
    let Some(entries) = manifest.get("validators") else {
        return Ok(Vec::new());
    };
    let entries = entries.as_array().ok_or_else(|| {
        PackageDiagnostic::new(format!(
            "`{path}` [[validators]] must be an array of tables"
        ))
        .with_file(path)
    })?;
    let table_offsets = text
        .match_indices("[[validators]]")
        .map(|(offset, _)| offset)
        .collect::<Vec<_>>();
    let mut validators = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let source = table_offsets
            .get(index)
            .map(|offset| manifest_location(path, text, *offset, *offset + "[[validators]]".len()));
        let at = |message: String| {
            PackageDiagnostic::new(message)
                .with_file(path)
                .with_location(source.clone())
        };
        let table = entry
            .as_table()
            .ok_or_else(|| at(format!("`{path}` validators[{index}] must be a table")))?;
        let required = |field: &str| -> Result<String, String> {
            let value = table
                .get(field)
                .and_then(Value::as_str)
                .ok_or_else(|| format!("`{path}` validators[{index}] needs a string `{field}`"))?;
            if value.trim().is_empty() {
                return Err(format!(
                    "`{path}` validators[{index}].{field} must not be empty"
                ));
            }
            Ok(value.to_owned())
        };
        let optional = |field: &str| -> Result<Option<String>, String> {
            match table.get(field) {
                None => Ok(None),
                Some(value) => {
                    let value = value.as_str().ok_or_else(|| {
                        format!("`{path}` validators[{index}].{field} must be a string")
                    })?;
                    if value.trim().is_empty() {
                        return Err(format!(
                            "`{path}` validators[{index}].{field} must not be empty"
                        ));
                    }
                    Ok(Some(value.to_owned()))
                }
            }
        };
        let order = match table.get("order") {
            None => 100,
            Some(value) => value
                .as_integer()
                .ok_or_else(|| format!("`{path}` validators[{index}].order must be an integer"))?,
        };
        validators.push(ValidatorDeclaration {
            package: package.to_owned(),
            name: required("name").map_err(&at)?,
            function: required("function").map_err(&at)?,
            schema: optional("schema").map_err(&at)?,
            asset: optional("asset").map_err(&at)?,
            order,
            source,
        });
    }
    Ok(validators)
}

fn package_files(directory: &Path, modules: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut files = if modules.is_empty() {
        std::fs::read_dir(directory)
            .map_err(|error| format!("cannot read package `{}`: {error}", directory.display()))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "fugue")
            })
            .collect::<Vec<_>>()
    } else {
        modules
            .iter()
            .map(|module| {
                if module.ends_with(".fugue") {
                    directory.join(module)
                } else {
                    directory.join(format!("{module}.fugue"))
                }
            })
            .collect::<Vec<_>>()
    };
    files.sort();
    Ok(files)
}

fn module_names(files: &[CandidateFile]) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for file in files {
        let source = file.read()?;
        if let Ok(program) = parse(&source) {
            for item in program.items {
                match item {
                    Item::Module(module) => names.push(module.name),
                    Item::Record(record) => names.push(record.name),
                    Item::Const(constant) => names.push(constant.name),
                    _ => {}
                }
            }
        }
    }
    names.sort();
    names.dedup();
    Ok(names)
}

fn validate_dependencies<C: PackageDeclaration>(
    candidates: &BTreeMap<String, C>,
) -> Result<(), String> {
    for package in candidates.values() {
        for (name, requirement) in package.dependency_reqs() {
            let Some(candidate) = candidates.get(name) else {
                return Err(format!(
                    "package `{}` depends on `{name}`, but no source package named `{name}` was found",
                    package.declared_name()
                ));
            };
            if !requirement.matches(candidate.declared_version()) {
                return Err(format!(
                    "package `{}` requires `{name} {requirement}`, but found `{name} {}` at `{}`",
                    package.declared_name(),
                    candidate.declared_version(),
                    candidate.source_label()
                ));
            }
        }
    }
    Ok(())
}

fn validate_native<C: PackageDeclaration>(
    candidates: &BTreeMap<String, C>,
    modules: &[NativeModuleDescriptor],
) -> Result<(), String> {
    for candidate in candidates.values() {
        for (name, requirement) in candidate.native_reqs() {
            let Some(module) = modules.iter().find(|module| &module.name == name) else {
                return Err(format!(
                    "E_NATIVE_MODULE_MISSING: package `{}` requires native module `{name}`",
                    candidate.declared_name()
                ));
            };
            let version = Version::parse(&module.version)
                .map_err(|error| format!("native module `{name}` has invalid version: {error}"))?;
            if !requirement.matches(&version) {
                return Err(format!(
                    "E_NATIVE_MODULE_VERSION: package `{}` requires native module `{name}` {requirement}, linked {version}",
                    candidate.declared_name()
                ));
            }
        }
    }
    Ok(())
}

fn read_candidate_files(candidate: &Candidate) -> Result<Vec<(String, String)>, String> {
    candidate
        .files
        .iter()
        .map(|file| Ok((file.display(), file.read()?)))
        .collect()
}

fn locate_lock(file: &str, options: &PackageOptions, for_write: bool) -> Option<PathBuf> {
    if let Some(path) = &options.lockfile {
        return Some(PathBuf::from(path));
    }
    let start = if is_source_path(file) {
        Path::new(file)
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    } else {
        Path::new(".")
    };
    for ancestor in start.ancestors() {
        let candidate = ancestor.join(LOCKFILE);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    for_write.then(|| start.join(LOCKFILE))
}

fn lock_for(
    candidates: &BTreeMap<String, Candidate>,
    lock_path: &Path,
    modules: &[NativeModuleDescriptor],
) -> Result<LockFile, String> {
    let lock_directory = lock_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    lock_from(candidates, modules, |candidate| {
        if candidate.embedded {
            candidate.source.display().to_string()
        } else {
            relative_source(&candidate.source, lock_directory)
        }
    })
}

fn memory_lock(
    candidates: &BTreeMap<String, MemoryCandidate>,
    modules: &[NativeModuleDescriptor],
) -> Result<LockFile, String> {
    lock_from(candidates, modules, |candidate| candidate.source.clone())
}

fn lock_from<C: PackageDeclaration>(
    candidates: &BTreeMap<String, C>,
    modules: &[NativeModuleDescriptor],
    source: impl Fn(&C) -> String,
) -> Result<LockFile, String> {
    let mut packages = BTreeMap::new();
    for candidate in candidates.values() {
        packages.insert(
            candidate.declared_name().to_owned(),
            LockPackage {
                name: candidate.declared_name().to_owned(),
                version: candidate.declared_version().clone(),
                source: source(candidate),
                dependencies: candidate.dependency_reqs().keys().cloned().collect(),
            },
        );
    }
    let mut native = BTreeMap::new();
    for candidate in candidates.values() {
        for name in candidate.native_reqs().keys() {
            if let Some(module) = modules.iter().find(|module| &module.name == name) {
                native.insert(
                    name.clone(),
                    LockNative {
                        name: name.clone(),
                        version: Version::parse(&module.version)
                            .map_err(|error| format!("native module `{name}` version: {error}"))?,
                        interface_digest: format!("{:016x}", module.interface_digest),
                        krate: module.crate_name.clone().unwrap_or_default(),
                    },
                );
            }
        }
    }
    Ok(LockFile { packages, native })
}

fn lock_difference(expected: &LockFile, actual: &LockFile) -> String {
    for name in expected.packages.keys().chain(actual.packages.keys()) {
        match (expected.packages.get(name), actual.packages.get(name)) {
            (Some(expected), Some(actual)) if expected == actual => {}
            (Some(expected), Some(actual)) => {
                return format!(
                    "package `{name}` resolves to {} at `{}`, but the lock has {} at `{}`",
                    expected.version, expected.source, actual.version, actual.source
                );
            }
            (Some(expected), None) => {
                return format!(
                    "package `{name}` {} at `{}` is missing from the lock",
                    expected.version, expected.source
                );
            }
            (None, Some(actual)) => {
                return format!(
                    "lock contains `{name}` {} at `{}`, which is no longer discovered",
                    actual.version, actual.source
                );
            }
            (None, None) => {}
        }
    }
    for name in expected.native.keys().chain(actual.native.keys()) {
        if expected.native.get(name) != actual.native.get(name) {
            return format!("native module `{name}` differs from the lock");
        }
    }
    "package sets differ".to_owned()
}

impl LockFile {
    fn to_toml(&self) -> String {
        let mut root = toml::value::Table::new();
        let version = if self.native.is_empty() {
            1
        } else {
            LOCK_VERSION
        };
        root.insert("lock_version".to_owned(), Value::Integer(version));
        let packages = self
            .packages
            .values()
            .map(|package| {
                let mut table = toml::value::Table::new();
                table.insert("name".to_owned(), Value::String(package.name.clone()));
                table.insert(
                    "version".to_owned(),
                    Value::String(package.version.to_string()),
                );
                table.insert("source".to_owned(), Value::String(package.source.clone()));
                table.insert(
                    "dependencies".to_owned(),
                    Value::Array(
                        package
                            .dependencies
                            .iter()
                            .map(|name| Value::String(name.clone()))
                            .collect(),
                    ),
                );
                Value::Table(table)
            })
            .collect();
        root.insert("package".to_owned(), Value::Array(packages));
        let native = self
            .native
            .values()
            .map(|module| {
                let mut table = toml::value::Table::new();
                table.insert("name".to_owned(), Value::String(module.name.clone()));
                table.insert(
                    "version".to_owned(),
                    Value::String(module.version.to_string()),
                );
                table.insert(
                    "interface_digest".to_owned(),
                    Value::String(module.interface_digest.clone()),
                );
                table.insert("crate".to_owned(), Value::String(module.krate.clone()));
                Value::Table(table)
            })
            .collect();
        root.insert("native".to_owned(), Value::Array(native));
        toml::to_string(&Value::Table(root)).expect("lock values are TOML serializable")
    }

    fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
        Self::parse(&text, path)
    }

    fn parse(text: &str, path: &Path) -> Result<Self, String> {
        let value: Value = toml::from_str(text)
            .map_err(|error| format!("invalid `{}`: {error}", path.display()))?;
        let version = value
            .get("lock_version")
            .and_then(Value::as_integer)
            .ok_or_else(|| format!("`{}` has no lock_version", path.display()))?;
        if !(1..=LOCK_VERSION).contains(&version) {
            return Err(format!(
                "`{}` uses lock_version {version}; this build understands 1–{LOCK_VERSION}",
                path.display()
            ));
        }
        let Some(packages) = value.get("package").and_then(Value::as_array) else {
            return Ok(Self {
                packages: BTreeMap::new(),
                native: BTreeMap::new(),
            });
        };
        let mut result = BTreeMap::new();
        for package in packages {
            let table = package
                .as_table()
                .ok_or_else(|| format!("`{}` [[package]] must be a table", path.display()))?;
            let name = table
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("`{}` [[package]] has no name", path.display()))?
                .to_owned();
            let version = table
                .get("version")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("`{}` package `{name}` has no version", path.display()))?;
            let version = Version::parse(version).map_err(|error| {
                format!("`{}` package `{name}` version: {error}", path.display())
            })?;
            let source = table
                .get("source")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("`{}` package `{name}` has no source", path.display()))?
                .to_owned();
            let dependencies = table
                .get("dependencies")
                .and_then(Value::as_array)
                .map(|dependencies| {
                    dependencies
                        .iter()
                        .map(|dependency| {
                            dependency.as_str().map(str::to_owned).ok_or_else(|| {
                                format!(
                                    "`{}` package `{name}` dependencies must be strings",
                                    path.display()
                                )
                            })
                        })
                        .collect::<Result<Vec<_>, String>>()
                })
                .transpose()?
                .unwrap_or_default();
            if result
                .insert(
                    name.clone(),
                    LockPackage {
                        name: name.clone(),
                        version,
                        source,
                        dependencies,
                    },
                )
                .is_some()
            {
                return Err(format!(
                    "`{}` lists package `{name}` more than once",
                    path.display()
                ));
            }
        }
        let mut native_result = BTreeMap::new();
        if let Some(entries) = value.get("native").and_then(Value::as_array) {
            for entry in entries {
                let table = entry
                    .as_table()
                    .ok_or_else(|| format!("`{}` [[native]] must be a table", path.display()))?;
                let name = table
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("`{}` [[native]] has no name", path.display()))?
                    .to_owned();
                let version =
                    Version::parse(table.get("version").and_then(Value::as_str).unwrap_or(""))
                        .map_err(|error| {
                            format!("`{}` native `{name}` version: {error}", path.display())
                        })?;
                let interface_digest = table
                    .get("interface_digest")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("`{}` native `{name}` has no digest", path.display()))?
                    .to_owned();
                let krate = table
                    .get("crate")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                native_result.insert(
                    name.clone(),
                    LockNative {
                        name,
                        version,
                        interface_digest,
                        krate,
                    },
                );
            }
        }
        Ok(Self {
            packages: result,
            native: native_result,
        })
    }
}

fn relative_source(source: &Path, base: &Path) -> String {
    let source = canonical(source);
    let base = canonical(base);
    let mut common = 0usize;
    let source_parts = source.components().collect::<Vec<_>>();
    let base_parts = base.components().collect::<Vec<_>>();
    while common < source_parts.len()
        && common < base_parts.len()
        && source_parts[common] == base_parts[common]
    {
        common += 1;
    }
    let mut relative = PathBuf::new();
    for _ in common..base_parts.len() {
        relative.push(Component::ParentDir.as_os_str());
    }
    for part in &source_parts[common..] {
        relative.push(part.as_os_str());
    }
    if relative.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        relative.to_string_lossy().into_owned()
    }
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn is_source_path(file: &str) -> bool {
    !file.starts_with('<') && file != "-"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_stdlib_packages_are_available_without_a_checkout() {
        let mut candidates = BTreeMap::new();
        add_embedded_packages(&mut candidates).unwrap();
        for name in [
            "check",
            "cue",
            "lighting",
            "presence",
            "rehearsal",
            "script",
            "spatial",
            "std",
            "time",
            "timeline",
            "ui",
            "venue",
        ] {
            assert!(candidates.contains_key(name), "missing package `{name}`");
        }
        let venue = candidates.get("venue").unwrap();
        assert!(venue.embedded);
        assert_eq!(venue.files.len(), 5);
        let files = read_candidate_files(venue).unwrap();
        assert!(
            files
                .iter()
                .all(|(path, _)| path.starts_with("fugue-stdlib/venue/"))
        );
        assert!(
            files
                .iter()
                .any(|(path, source)| path.ends_with("validation.fugue") && !source.is_empty())
        );
        let lock = lock_for(&candidates, Path::new("fugue.lock"), &[]).unwrap();
        assert_eq!(lock.packages["venue"].source, "fugue-stdlib/venue");
        assert_eq!(lock.packages["time"].source, "fugue-stdlib/std/time");

        validate_dependencies(&candidates).unwrap();
        validate_native(&candidates, &[]).unwrap();
        let mut registry = PackageRegistry::stdlib();
        for candidate in candidates.values() {
            let files = read_candidate_files(candidate).unwrap();
            registry
                .register_source_package_files(&candidate.name, &files)
                .unwrap();
        }
        for package in ["check", "presence", "std", "time", "venue"] {
            assert!(registry.has_package(package));
        }
    }
}
