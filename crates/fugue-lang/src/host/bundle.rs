//! Building a deployment bundle from a project, and preparing one to run
//! without that project (`docs/DISTRIBUTED.md` §11).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fugue_lang_core::bundle::{
    Bundle, BundleError, BundleRef, Digest, MANIFEST_VERSION, Manifest, NativeEntry, NodeEntry,
    PackageEntry, Role, ValidatorEntry, check_path,
};
use fugue_lang_core::compiler::{
    CompileDiagnostic, CompileOutput, CompiledAsset, PackageRegistry, ScheduledAction, SourceMap,
    compile_file_with_packages,
};
use fugue_lang_core::ir::{Graph, Severity};
use fugue_lang_core::sdk::Registry;
use fugue_lang_library::venue::ResolvedDeployment;

use crate::host::packages::{self, MemoryPackage, PackageOptions};
use crate::host::{asset_root_for, modules, sinks, validators};

/// The version bundles are built for and nodes compare against.
pub const RUNTIME_VERSION: &str = env!("CARGO_PKG_VERSION");

const LOCK: &str = "fugue.lock";
const PACKAGES: &str = "packages";
const PACKAGE_MANIFEST: &str = "fugue.toml";
const ASSETS: &str = "assets";

/// A project on disk.
#[derive(Clone, Debug, Default)]
pub struct Project {
    pub file: String,
    /// Bundle version. Display only; the content hash is the identity.
    pub version: Option<String>,
    /// Target node. Defaults to the node the show declares, or `default`.
    pub node: Option<String>,
    pub packages: PackageOptions,
    pub venue: Option<String>,
    pub deployment: Option<String>,
    pub asset_root: Option<String>,
}

/// Check a project and pack it into the file `out`.
///
/// Nothing is written unless the packed copy passes every check a node makes
/// before it switches shows. Those checks never look at the project folder, so
/// a bundle that depends on it fails here rather than on the node.
///
/// Returns the manifest and the compiler's warnings.
pub fn build(
    project: &Project,
    registry: &Registry,
    out: &Path,
) -> Result<(Manifest, Vec<String>), BundleError> {
    let scratch = Scratch::new()?;
    let mut tree = Tree {
        root: scratch.0.join("tree"),
        roles: BTreeMap::new(),
        origins: BTreeMap::new(),
    };
    let modules = modules(registry);

    let packages =
        packages::read_with_modules(&project.file, &project.packages, &modules, PACKAGES)
            .map_err(|error| BundleError::new("E_BUNDLE_PACKAGE", error))?;
    let package_registry = packages::load_memory(&packages, &modules)
        .map_err(|error| BundleError::new("E_BUNDLE_PACKAGE", error))?;
    let lock = packages::lock_memory(&packages, &modules)
        .map_err(|error| BundleError::new("E_BUNDLE_PACKAGE", error))?;
    let mut package_entries = Vec::new();
    for package in &packages {
        let manifest = package.manifest.as_deref().unwrap_or_default();
        let path = format!("{}/{PACKAGE_MANIFEST}", package.root);
        tree.add(&path, Role::Package, manifest.as_bytes())?;
        for (path, text) in &package.files {
            let path = format!("{}/{path}", package.root);
            tree.add(&path, Role::Package, text.as_bytes())?;
        }
        let (name, version) = packages::identity(package)
            .map_err(|error| BundleError::new("E_BUNDLE_PACKAGE", error))?;
        package_entries.push(PackageEntry {
            name,
            version,
            path: package.root.clone(),
        });
    }
    package_entries.sort_by(|a, b| a.name.cmp(&b.name));

    // `fugue run` resolves audio against the source file and other assets
    // against the asset root. In a bundle both share one directory.
    let asset_root = asset_root_for(&project.file, project.asset_root.as_deref());
    let audio_root = match &project.asset_root {
        Some(root) => PathBuf::from(root),
        None => Path::new(&project.file)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default(),
    };
    let mut add = |path: &str, directory: &str, role: Role| {
        let source =
            fs::read(path).map_err(|error| BundleError::storage("read", path.as_ref(), error))?;
        let name = Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                BundleError::new("E_BUNDLE_PATH", format!("`{path}` has no usable file name"))
            })?;
        let packed = format!("{directory}/{name}");
        tree.add(&packed, role, &source)?;
        let output = compile(
            path,
            &String::from_utf8_lossy(&source),
            registry,
            &package_registry,
        )?;
        for asset in &output.assets {
            let root = if asset.kind == "Audio" {
                &audio_root
            } else {
                &asset_root
            };
            tree.add_asset(asset, root)?;
        }
        Ok::<_, BundleError>((packed, output))
    };
    let (entry, output) = add(&project.file, "source", Role::Source)?;
    let venue = project
        .venue
        .as_ref()
        .map(|path| add(path, "venue", Role::Venue))
        .transpose()?;
    let binding = project
        .deployment
        .as_ref()
        .map(|path| add(path, "binding", Role::Binding))
        .transpose()?;
    if !packages.is_empty() || !modules.is_empty() {
        tree.add(LOCK, Role::Lock, lock.as_bytes())?;
    }

    let graph = graph_of(&output)?;
    let node = target_node(graph, project.node.as_deref())?;
    let mut native = graph
        .native_modules
        .iter()
        .map(|module| NativeEntry {
            name: module.name.clone(),
            version: module.version.clone(),
            interface_digest: format!("{:016x}", module.interface_digest),
            krate: modules
                .iter()
                .find(|linked| linked.name == module.name)
                .and_then(|linked| linked.crate_name.clone()),
        })
        .collect::<Vec<_>>();
    native.sort_by(|a, b| a.name.cmp(&b.name));

    let bundle = Bundle::create(
        &tree.root,
        Manifest {
            manifest_version: MANIFEST_VERSION,
            name: Path::new(&project.file)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default(),
            version: project.version.clone().unwrap_or("0.0.0".to_owned()),
            runtime: format!("^{RUNTIME_VERSION}"),
            entry,
            asset_root: ASSETS.to_owned(),
            nodes: vec![NodeEntry {
                name: node,
                venue: venue.map(|(path, _)| path),
                binding: binding.map(|(path, _)| path),
            }],
            packages: package_entries,
            native,
            validators: validator_entries(&package_registry),
            entries: Vec::new(),
            content_hash: Digest::of(b""),
            signature: None,
        },
        &tree.roles,
    )?;
    prepare(&bundle, registry)?;

    // Packed next to the target and renamed, so a failure leaves no partial
    // file and does not replace a good one.
    let mut partial = out.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    bundle
        .pack(&partial)
        .and_then(|()| {
            fs::rename(&partial, out).map_err(|error| BundleError::storage("write", out, error))
        })
        .inspect_err(|_| {
            let _ = fs::remove_file(&partial);
        })?;
    let notes = output
        .diagnostics
        .iter()
        .map(|diagnostic| describe(&output.source_map, diagnostic))
        .collect();
    Ok((bundle.manifest().clone(), notes))
}

/// A show that has passed every check and is ready to start.
#[derive(Clone, Debug)]
pub struct PreparedShow {
    pub bundle: BundleRef,
    pub graph: Graph,
    pub schedules: Vec<ScheduledAction>,
    pub assets: Vec<CompiledAsset>,
    pub deployment: Option<ResolvedDeployment>,
    pub asset_root: PathBuf,
}

/// Compile and check a verified bundle, in the order of §11.4. This opens no
/// device and writes nothing.
pub fn prepare(bundle: &Bundle, registry: &Registry) -> Result<PreparedShow, BundleError> {
    let manifest = bundle.manifest();
    check_runtime(&manifest.runtime)?;
    check_native(&manifest.native, registry)?;
    let packages = load_packages(bundle, registry)?;
    if validator_entries(&packages) != manifest.validators {
        return Err(BundleError::new(
            "E_BUNDLE_VALIDATOR",
            "the bundled packages declare different validators from the manifest",
        ));
    }

    let compile_entry = |path: &str| {
        let output = compile(path, &bundle.text(path)?, registry, &packages)?;
        for asset in &output.assets {
            let packed = format!("{}/{}", manifest.asset_root, asset.path);
            if !manifest.has(&packed, Role::Asset) {
                return Err(BundleError::new(
                    "E_BUNDLE_ASSET",
                    format!("asset `{}` is not in the bundle", asset.name),
                ));
            }
        }
        Ok(output)
    };
    let output = compile_entry(&manifest.entry)?;
    let graph = graph_of(&output)?;
    target_node(graph, Some(&manifest.node().name))?;

    // Before the validators, because some of them read assets and would
    // report a bad file as their own failure.
    let asset_root = bundle.root().join(&manifest.asset_root);
    check_assets(graph, &output.assets, &asset_root)?;
    let problems = validators::validate(&packages, graph, &output.assets, &asset_root);
    if !problems.is_empty() {
        return Err(BundleError::new("E_BUNDLE_VALIDATOR", lines(&problems)));
    }

    let preflight = |message: String| BundleError::new("E_BUNDLE_PREFLIGHT", message);
    let deployment = match &manifest.node().venue {
        Some(path) => {
            let venue = fugue_lang_library::venue::extract_venue(graph_of(&compile_entry(path)?)?)
                .map_err(|error| preflight(error.to_string()))?;
            let binding = match &manifest.node().binding {
                Some(path) => Some(
                    fugue_lang_library::venue::extract_deployment(graph_of(&compile_entry(path)?)?)
                        .map_err(|error| preflight(error.to_string()))?,
                ),
                None => None,
            };
            let resolved = fugue_lang_library::venue::VenuePolicy::from_registry(&packages)
                .map_err(|error| preflight(error.to_string()))?
                .preflight_and_resolve(graph, &venue, binding.as_ref(), &asset_root)
                .map_err(|errors| preflight(lines(&errors)))?;
            Some(resolved)
        }
        None => None,
    };
    if deployment.is_none()
        && let Some(fixture) = graph
            .operators
            .iter()
            .find(|operator| operator.kind == fugue_lang_library::lighting::BOUND_FIXTURE_KIND)
    {
        return Err(preflight(format!(
            "bound fixture `{}` needs a venue; build the bundle with `--venue FILE`",
            fixture.id
        )));
    }

    Ok(PreparedShow {
        bundle: manifest.reference(),
        graph: graph.clone(),
        schedules: output.schedules.clone(),
        assets: output.assets.clone(),
        deployment,
        asset_root,
    })
}

fn check_runtime(requirement: &str) -> Result<(), BundleError> {
    let version = semver::Version::parse(RUNTIME_VERSION).expect("the crate version is semver");
    if semver::VersionReq::parse(requirement).is_ok_and(|needs| needs.matches(&version)) {
        return Ok(());
    }
    Err(BundleError::new(
        "E_BUNDLE_RUNTIME",
        format!("bundle needs Fugue {requirement}; this is Fugue {RUNTIME_VERSION}"),
    ))
}

fn check_native(required: &[NativeEntry], registry: &Registry) -> Result<(), BundleError> {
    for module in required {
        let name = &module.name;
        let Some(linked) = registry.module(name) else {
            return Err(BundleError::new(
                "E_BUNDLE_NATIVE_MISSING",
                format!("bundle needs native module `{name}`, which this host does not link"),
            ));
        };
        if linked.version != module.version {
            return Err(BundleError::new(
                "E_BUNDLE_NATIVE_VERSION",
                format!(
                    "bundle needs native module `{name}` {}; this host links {}",
                    module.version, linked.version
                ),
            ));
        }
        if format!("{:016x}", linked.interface_digest) != module.interface_digest {
            return Err(BundleError::new(
                "E_BUNDLE_NATIVE_DIGEST",
                format!(
                    "native module `{name}` {} has a different interface on this host",
                    module.version
                ),
            ));
        }
    }
    Ok(())
}

fn load_packages(bundle: &Bundle, registry: &Registry) -> Result<PackageRegistry, BundleError> {
    let manifest = bundle.manifest();
    let invalid = |error: packages::PackageDiagnostic| {
        BundleError::new("E_BUNDLE_PACKAGE", error.to_string())
    };
    let invalid_message = |message: String| BundleError::new("E_BUNDLE_PACKAGE", message);
    let mut packages = Vec::new();
    for entry in &manifest.packages {
        let prefix = format!("{}/", entry.path);
        let mut text = None;
        let mut files = Vec::new();
        for file in &manifest.entries {
            if let Some(path) = file.path.strip_prefix(&prefix)
                && file.role == Role::Package
            {
                let content = bundle.text(&file.path)?;
                if path == PACKAGE_MANIFEST {
                    text = Some(content);
                } else {
                    files.push((path.to_owned(), content));
                }
            }
        }
        let package = MemoryPackage::directory(&entry.path, text.unwrap_or_default(), files);
        let (name, version) = packages::identity(&package).map_err(invalid)?;
        if name != entry.name || version != entry.version {
            return Err(invalid_message(format!(
                "`{}` contains package `{name}` {version}, not `{}` {}",
                entry.path, entry.name, entry.version
            )));
        }
        packages.push(package);
    }
    let modules = modules(registry);
    if manifest.has(LOCK, Role::Lock) {
        packages::load_memory_locked(&packages, &bundle.text(LOCK)?, &modules).map_err(invalid)
    } else if packages.is_empty() {
        packages::load_memory(&packages, &modules).map_err(invalid)
    } else {
        Err(invalid_message(format!(
            "bundle has packages but no `{LOCK}`"
        )))
    }
}

fn check_assets(
    graph: &Graph,
    assets: &[CompiledAsset],
    asset_root: &Path,
) -> Result<(), BundleError> {
    let invalid = |message: String| BundleError::new("E_BUNDLE_ASSET", message);
    for asset in assets.iter().filter(|asset| asset.kind == "Gdtf") {
        fugue_lang_library::gdtf::load_path(asset_root.join(&asset.path)).map_err(|error| {
            invalid(format!(
                "cannot read fixture profile `{}`: {error}",
                asset.name
            ))
        })?;
    }
    for (player, _, path) in sinks::audio_files(graph, assets, asset_root).map_err(invalid)? {
        fugue_lang_core::media::decode_file(
            &path,
            &fugue_lang_core::media::DecodeLimits::default(),
        )
        .map_err(|error| invalid(format!("cannot decode audio for `{player}`: {error}")))?;
    }
    Ok(())
}

/// The one node a show runs on.
fn target_node(graph: &Graph, requested: Option<&str>) -> Result<String, BundleError> {
    let invalid = |message: String| Err(BundleError::new("E_BUNDLE_MANIFEST", message));
    match graph.nodes.as_slice() {
        [] => Ok(requested
            .unwrap_or(fugue_lang_core::dist::DEFAULT_NODE)
            .to_owned()),
        [node] => match requested {
            Some(requested) if requested != node.as_str() => invalid(format!(
                "the show is placed on node `{node}`, not `{requested}`"
            )),
            _ => Ok(node.to_string()),
        },
        nodes => invalid(format!(
            "the show is placed on {} nodes ({}); this version deploys to one",
            nodes.len(),
            nodes
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn validator_entries(packages: &PackageRegistry) -> Vec<ValidatorEntry> {
    let mut entries = packages
        .validators()
        .iter()
        .map(|validator| ValidatorEntry {
            package: validator.package.clone(),
            name: validator.name.clone(),
            function: validator.function.clone(),
            order: validator.order,
            schema: validator.schema.clone(),
            asset: validator.asset.clone(),
        })
        .collect::<Vec<_>>();
    entries.sort();
    entries
}

/// The payload files of a bundle being built.
struct Tree {
    root: PathBuf,
    roles: BTreeMap<String, Role>,
    /// Where each asset came from, to explain a clash.
    origins: BTreeMap<String, PathBuf>,
}

impl Tree {
    fn add(&mut self, path: &str, role: Role, bytes: &[u8]) -> Result<(), BundleError> {
        check_path(path)?;
        let file = self.root.join(path);
        let parent = file.parent().expect("a bundle path is inside the root");
        fs::create_dir_all(parent)
            .and_then(|()| fs::write(&file, bytes))
            .map_err(|error| BundleError::storage("write", &file, error))?;
        self.roles.insert(path.to_owned(), role);
        Ok(())
    }

    fn add_asset(&mut self, asset: &CompiledAsset, root: &Path) -> Result<(), BundleError> {
        if check_path(&asset.path).is_err() {
            return Err(BundleError::new(
                "E_BUNDLE_PATH",
                format!(
                    "asset `{}` must be a path inside the asset directory, not `{}`",
                    asset.name, asset.path
                ),
            ));
        }
        let invalid = |message: String| BundleError::new("E_BUNDLE_ASSET", message);
        let source = root.join(&asset.path);
        let bytes = fs::read(&source).map_err(|error| {
            invalid(format!(
                "cannot read asset `{}` from `{}`: {error}",
                asset.name,
                source.display()
            ))
        })?;
        let packed = format!("{ASSETS}/{}", asset.path);
        if let Some(origin) = self.origins.get(&packed)
            && fs::read(self.root.join(&packed)).ok().as_deref() != Some(&bytes)
        {
            return Err(invalid(format!(
                "`{}` and `{}` are different files with the asset path `{}`; rename one",
                origin.display(),
                source.display(),
                asset.path
            )));
        }
        self.add(&packed, Role::Asset, &bytes)?;
        self.origins.insert(packed, source);
        Ok(())
    }
}

fn compile(
    path: &str,
    source: &str,
    registry: &Registry,
    packages: &PackageRegistry,
) -> Result<CompileOutput, BundleError> {
    let output = compile_file_with_packages("fugue", path, source, registry, packages);
    if !output.has_errors() {
        return Ok(output);
    }
    let errors = output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| describe(&output.source_map, diagnostic))
        .collect::<Vec<_>>();
    Err(BundleError::new("E_BUNDLE_COMPILE", errors.join("\n")))
}

fn graph_of(output: &CompileOutput) -> Result<&Graph, BundleError> {
    output.graph.as_ref().ok_or_else(|| {
        BundleError::new(
            "E_BUNDLE_COMPILE",
            format!("`{}` has no graph", output.source_map.file),
        )
    })
}

fn describe(source: &SourceMap, diagnostic: &CompileDiagnostic) -> String {
    let severity = match diagnostic.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "info",
    };
    let mut text = format!("{severity}[{}]: {}", diagnostic.code, diagnostic.message);
    if let Some(span) = diagnostic.span {
        let at = source.location(span.start);
        text.push_str(&format!(" at {}:{}:{}", source.file, at.line, at.column));
    }
    text
}

fn lines(items: &[impl ToString]) -> String {
    items
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

/// A temporary directory removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, BundleError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "fugue-bundle-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).map_err(|error| BundleError::storage("create", &path, error))?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
