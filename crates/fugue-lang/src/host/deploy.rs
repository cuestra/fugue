//! The `bundle`, `node`, `deploy`, `stop`, `rollback` and `status` commands
//! (`docs/CLI.md` §9).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use fugue_lang_core::bundle::{
    Bundle, BundleError, HEADER_BYTES, Manifest, STORAGE_CODE, verify_packed,
};
use fugue_lang_core::dist::TlsFiles;
use fugue_lang_core::dist::delivery::{
    self, Action, Announcement, Failure, Fingerprint, Identity, Permission,
};
use fugue_lang_core::sdk::Registry;
use serde::Deserialize;
use serde_json::{Value as JsonValue, json};

use crate::host::bundle::{Project, build};
use crate::host::node::{Node, NodeConfig, NodeTarget};
use crate::host::show::Outputs;

/// How long `--listen` waits for the node.
const NODE_WAIT: Duration = Duration::from_secs(60);
const FIRST_RETRY: Duration = Duration::from_millis(500);
const LAST_RETRY: Duration = Duration::from_secs(10);

/// Run a deployment command, or return `None` if `args` is not one.
pub(crate) fn run(args: &[String], registry: &Registry) -> Option<Result<ExitCode, String>> {
    let rest = &args[1..];
    Some(match args[0].as_str() {
        "bundle" => match rest.first().map(String::as_str) {
            Some("build") => bundle_build(&rest[1..], registry),
            Some("verify") => bundle_verify(&rest[1..]),
            _ => Err(
                "expected `fugue bundle build FILE --out PATH` or `fugue bundle verify BUNDLE`"
                    .to_owned(),
            ),
        },
        "node" => match rest.first().map(String::as_str) {
            Some("serve") => node_serve(&rest[1..], registry),
            _ => Err("expected `fugue node serve --config FILE`".to_owned()),
        },
        command @ ("deploy" | "stop" | "rollback" | "status") => control(command, rest),
        _ => return None,
    })
}

/// Parsed command line: flags with values, bare flags and positionals.
struct Args {
    values: BTreeMap<String, Vec<String>>,
    flags: Vec<String>,
    positional: Vec<String>,
}

impl Args {
    fn parse(args: &[String], valued: &[&str], bare: &[&str]) -> Result<Self, String> {
        let mut parsed = Self {
            values: BTreeMap::new(),
            flags: Vec::new(),
            positional: Vec::new(),
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if valued.contains(&arg.as_str()) {
                let value = args
                    .next()
                    .ok_or_else(|| format!("`{arg}` needs a value"))?;
                parsed
                    .values
                    .entry(arg.clone())
                    .or_default()
                    .push(value.clone());
            } else if bare.contains(&arg.as_str()) {
                parsed.flags.push(arg.clone());
            } else if arg.starts_with('-') {
                return Err(format!("unknown option `{arg}`"));
            } else {
                parsed.positional.push(arg.clone());
            }
        }
        for (name, values) in &parsed.values {
            if values.len() > 1 && !name.starts_with("--package") {
                return Err(format!("`{name}` is given more than once"));
            }
        }
        Ok(parsed)
    }

    fn all(&mut self, name: &str) -> Vec<String> {
        self.values.remove(name).unwrap_or_default()
    }

    fn value(&mut self, name: &str) -> Option<String> {
        self.all(name).pop()
    }

    fn required(&mut self, name: &str) -> Result<String, String> {
        self.value(name)
            .ok_or_else(|| format!("`{name}` is required"))
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|flag| flag == name)
    }

    fn only(&mut self, what: &str) -> Result<String, String> {
        if self.positional.len() > 1 {
            return Err(format!("unexpected argument `{}`", self.positional[1]));
        }
        self.positional
            .pop()
            .ok_or_else(|| format!("expected {what}"))
    }
}

/// Print a failure and choose its exit code: 2 for local file trouble.
fn report(failure: &Failure, local: bool, json_output: bool) -> ExitCode {
    if json_output {
        let mut value = json!(failure);
        value["ok"] = json!(false);
        println!("{value}");
    } else {
        eprintln!("{failure}");
        if let Some(details) = &failure.details {
            let restored = match details["restored"].as_bool() {
                Some(true) => "the previous show was restored; ",
                Some(false) => "the previous show was not restored; ",
                None => "",
            };
            if let Some(runtime) = details["runtime"].as_str() {
                eprintln!("{restored}the node is {runtime}");
            }
        }
    }
    ExitCode::from(if local { 2 } else { 1 })
}

fn report_bundle(error: BundleError, json_output: bool) -> ExitCode {
    let local = error.code == STORAGE_CODE;
    let failure = Failure::new(error.code, "bundle", error.message);
    report(&failure, local, json_output)
}

fn bundle_build(args: &[String], registry: &Registry) -> Result<ExitCode, String> {
    let mut args = Args::parse(
        args,
        &[
            "--out",
            "--version",
            "--node",
            "--venue",
            "--deployment",
            "--asset-root",
            "--package",
            "--package-root",
            "--lockfile",
        ],
        &["--locked", "--json"],
    )?;
    let mut project = Project {
        file: args.only("a source file")?,
        version: args.value("--version"),
        node: args.value("--node"),
        venue: args.value("--venue"),
        deployment: args.value("--deployment"),
        asset_root: args.value("--asset-root"),
        ..Project::default()
    };
    project.packages.specs = args.all("--package");
    project.packages.roots = args.all("--package-root");
    project.packages.lockfile = args.value("--lockfile");
    project.packages.locked = args.flag("--locked");
    if project.file == "-" {
        return Err("a bundle needs a source file, not stdin".to_owned());
    }
    if let Some(spec) = project
        .packages
        .specs
        .iter()
        .find(|spec| !spec.contains('='))
    {
        return Err(format!("package `{spec}` must be NAME=FILE|DIR"));
    }
    if project.deployment.is_some() && project.venue.is_none() {
        return Err("`--deployment` requires `--venue`".to_owned());
    }
    let out = args.required("--out")?;
    let json_output = args.flag("--json");
    match build(&project, registry, Path::new(&out)) {
        Ok((manifest, notes)) => {
            for note in notes {
                eprintln!("{note}");
            }
            print_bundle(&manifest, Some(&out), json_output);
            Ok(ExitCode::SUCCESS)
        }
        Err(error) => Ok(report_bundle(error, json_output)),
    }
}

fn bundle_verify(args: &[String]) -> Result<ExitCode, String> {
    let mut args = Args::parse(args, &[], &["--json"])?;
    let path = args.only("a bundle")?;
    let json_output = args.flag("--json");
    let verified = if Path::new(&path).is_dir() {
        Bundle::open(Path::new(&path)).map(|bundle| bundle.manifest().clone())
    } else {
        verify_packed(Path::new(&path))
    };
    match verified {
        Ok(manifest) => {
            print_bundle(&manifest, None, json_output);
            Ok(ExitCode::SUCCESS)
        }
        Err(error) => Ok(report_bundle(error, json_output)),
    }
}

fn print_bundle(manifest: &Manifest, path: Option<&str>, json_output: bool) {
    let bundle = manifest.reference();
    if json_output {
        let mut value = json!({ "ok": true, "bundle": bundle, "node": manifest.node().name });
        if let Some(path) = path {
            value["path"] = json!(path);
        }
        println!("{value}");
        return;
    }
    if let Some(path) = path {
        println!("path: {path}");
    }
    println!("bundle: {} {}", bundle.name, bundle.version);
    println!("digest: {}", bundle.digest);
    println!("node: {}", manifest.node().name);
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    node: String,
    listen: Option<SocketAddr>,
    /// `HOST:PORT` of a controller to connect to.
    connect: Option<String>,
    data_root: PathBuf,
    ca: PathBuf,
    cert: PathBuf,
    key: PathBuf,
    sacn: Option<String>,
    osc: Option<String>,
    settle_ms: Option<u64>,
    #[serde(default)]
    peer: Vec<PeerConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PeerConfig {
    spki_sha256: String,
    identity: String,
    roles: Vec<String>,
    nodes: Vec<String>,
}

fn role_permissions(role: &str) -> Option<&'static [Permission]> {
    use Permission::{Deploy, Rollback, Status, Stop};
    match role {
        "controller" => Some(&[Deploy, Stop, Rollback, Status]),
        "operator" => Some(&[Stop, Rollback, Status]),
        "observer" => Some(&[Status]),
        _ => None,
    }
}

fn identities(peers: Vec<PeerConfig>) -> Result<BTreeMap<String, Identity>, String> {
    let mut identities = BTreeMap::new();
    for peer in peers {
        let name = peer.identity;
        let key = Fingerprint::parse(&peer.spki_sha256)
            .ok_or_else(|| format!("peer `{name}`: spki_sha256 must be 64 lowercase hex digits"))?;
        let mut permissions = Vec::new();
        for role in &peer.roles {
            let role = role_permissions(role)
                .ok_or_else(|| format!("peer `{name}`: unknown role `{role}`"))?;
            permissions.extend_from_slice(role);
        }
        let identity = Identity {
            name: name.clone(),
            permissions,
            nodes: peer.nodes,
        };
        if identities.insert(key.to_string(), identity).is_some() {
            return Err(format!("peer `{name}`: its key is listed twice"));
        }
    }
    Ok(identities)
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start the async runtime: {error}"))
}

fn node_serve(args: &[String], registry: &Registry) -> Result<ExitCode, String> {
    let mut args = Args::parse(args, &["--config"], &[])?;
    let path = PathBuf::from(args.required("--config")?);
    if let Some(extra) = args.positional.first() {
        return Err(format!("unexpected argument `{extra}`"));
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    let invalid = |error: String| format!("invalid `{}`: {error}", path.display());
    let config: ConfigFile = toml::from_str(&text).map_err(|error| invalid(error.to_string()))?;
    if config.listen.is_none() && config.connect.is_none() {
        return Err(invalid("set `listen`, `connect` or both".to_owned()));
    }
    if config.node.trim().is_empty() {
        return Err(invalid("`node` is empty".to_owned()));
    }
    let peers = identities(config.peer).map_err(invalid)?;
    // Relative paths are relative to the file, so a service manager's working
    // directory does not matter.
    let base = path.parent().unwrap_or(Path::new("."));
    let tls = TlsFiles::from_paths(
        base.join(&config.ca),
        base.join(&config.cert),
        base.join(&config.key),
    )
    .map_err(|error| error.to_string())?;

    let runtime = runtime()?;
    // Before the show starts, so a bad address or certificate has no effect
    // on the devices.
    let endpoint = {
        let _runtime = runtime.enter();
        config
            .listen
            .map(|addr| delivery::listen(&tls, addr).map_err(|error| error.to_string()))
            .transpose()?
    };
    let node = Node::open(
        NodeConfig {
            name: config.node.clone(),
            data_root: base.join(&config.data_root),
            peers,
            outputs: Outputs::open(config.sacn.as_deref(), config.osc.as_deref())?,
            settle: Duration::from_millis(config.settle_ms.unwrap_or(2000)),
        },
        registry.clone(),
    )
    .map_err(|error| error.to_string())?;

    let target: Arc<NodeTarget> = Arc::new(NodeTarget(node.clone()));
    runtime.block_on(async {
        if let Some(endpoint) = endpoint {
            if let Ok(addr) = endpoint.local_addr() {
                println!("node `{}` listening on {addr}", config.node);
            }
            tokio::spawn(delivery::serve(endpoint, target.clone()));
        }
        if let Some(address) = config.connect {
            println!("node `{}` connecting to {address}", config.node);
            tokio::spawn(stay_connected(tls, address, target));
        }
        shutdown_signal().await;
    });
    // On this thread: it waits for the show to release its devices.
    node.shut_down();
    runtime.shutdown_timeout(Duration::from_secs(1));
    Ok(ExitCode::SUCCESS)
}

/// Keep a connection to a controller open, for nodes that cannot be reached
/// from outside.
async fn stay_connected(tls: TlsFiles, address: String, target: Arc<NodeTarget>) {
    let mut retry = FIRST_RETRY;
    let mut last_error = String::new();
    loop {
        match delivery::dial(&tls, &address).await {
            Ok((connection, _endpoint)) => {
                retry = FIRST_RETRY;
                last_error.clear();
                delivery::serve_connection(connection, target.clone()).await;
            }
            Err(failure) => {
                // A controller is often away for hours; say so once.
                if failure.message != last_error {
                    eprintln!("fugue node: {failure}");
                    last_error = failure.message;
                }
            }
        }
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(LAST_RETRY);
    }
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn control(command: &str, args: &[String]) -> Result<ExitCode, String> {
    let mut args = Args::parse(
        args,
        &[
            "--node",
            "--bundle",
            "--ca",
            "--cert",
            "--key",
            "--expect-spki",
        ],
        &["--json", "--listen"],
    )?;
    let address = args.only("the node's address, HOST:PORT")?;
    let node = args.required("--node")?;
    let tls = TlsFiles::from_paths(
        args.required("--ca")?,
        args.required("--cert")?,
        args.required("--key")?,
    )
    .map_err(|error| error.to_string())?;
    let expected = Fingerprint::parse(&args.required("--expect-spki")?)
        .ok_or("`--expect-spki` must be 64 lowercase hex digits")?;
    let json_output = args.flag("--json");
    let bundle = args.value("--bundle");
    let packed = match (command, bundle) {
        ("deploy", Some(path)) => Some(PathBuf::from(path)),
        ("deploy", None) => return Err("`--bundle` is required".to_owned()),
        (_, Some(_)) => return Err(format!("`fugue {command}` takes no `--bundle`")),
        (_, None) => None,
    };
    let listen = args
        .flag("--listen")
        .then(|| {
            address
                .parse::<SocketAddr>()
                .map_err(|_| format!("`--listen` needs IP:PORT, not `{address}`"))
        })
        .transpose()?;

    let mut upload = None;
    if let Some(packed) = &packed {
        // Checked here first, so a damaged file is reported without a network.
        let manifest = match verify_packed(packed) {
            Ok(manifest) => manifest,
            Err(error) => return Ok(report_bundle(error, json_output)),
        };
        if manifest.node().name != node {
            let failure = Failure::new(
                "E_DEPLOY_IDENTITY",
                "bundle",
                format!(
                    "the bundle is for node `{}`, not `{node}`",
                    manifest.node().name
                ),
            );
            return Ok(report(&failure, false, json_output));
        }
        let size = std::fs::metadata(packed)
            .map_err(|error| format!("cannot read `{}`: {error}", packed.display()))?
            .len();
        let announcement = Announcement {
            txn_id: delivery::new_txn_id(),
            digest: manifest.content_hash.id(),
            manifest_bytes: size - HEADER_BYTES - manifest.payload_bytes(),
            entry_count: manifest.entries.len() as u64,
            total_bytes: manifest.payload_bytes(),
        };
        // Lets a test send damaged bytes that this command would refuse.
        let sent = std::env::var_os("FUGUE_DEPLOY_SEND_INSTEAD")
            .filter(|_| cfg!(debug_assertions))
            .map_or_else(|| packed.clone(), PathBuf::from);
        upload = Some((sent, announcement));
    }
    let action = match (command, &upload) {
        ("deploy", Some((packed, announcement))) => Action::Deploy {
            packed,
            announcement,
        },
        ("stop", _) => Action::Stop,
        ("rollback", _) => Action::Rollback,
        _ => Action::Status,
    };

    let runtime = runtime()?;
    let outcome = runtime.block_on(async {
        let (connection, endpoint) = match listen {
            Some(addr) => {
                let endpoint = delivery::listen(&tls, addr).map_err(|error| {
                    Failure::new("E_DEPLOY_DISCONNECT", "connecting", error.to_string())
                })?;
                if let Ok(addr) = endpoint.local_addr() {
                    eprintln!("waiting for node `{node}` on {addr}");
                }
                let connection = delivery::accept_node(&endpoint, &expected, NODE_WAIT).await?;
                (connection, endpoint)
            }
            None => delivery::dial(&tls, &address).await?,
        };
        let progress = |stage: &str| {
            if json_output {
                eprintln!("{}", json!({ "stage": stage }));
            } else {
                eprintln!("{stage}");
            }
        };
        let result = delivery::request(&connection, &node, &expected, action, &progress).await;
        connection.close(0u32.into(), b"done");
        drop(endpoint);
        result
    });
    // Let the connection acknowledge and close cleanly, so the node can free
    // it at once.
    runtime.shutdown_timeout(Duration::from_millis(200));
    match outcome {
        Ok(status) => {
            print_outcome(command, &status, json_output);
            Ok(ExitCode::SUCCESS)
        }
        Err(failure) => Ok(report(&failure, false, json_output)),
    }
}

fn print_outcome(command: &str, status: &JsonValue, json_output: bool) {
    let value = match command {
        "status" => {
            let mut value = status.clone();
            value["ok"] = json!(true);
            value
        }
        "stop" => json!({
            "ok": true,
            "node": status["node"],
            "runtime": status["runtime"],
        }),
        _ => json!({
            "ok": true,
            "node": status["node"],
            "bundle": status["current"],
            "previous": status["previous"],
            "runtime": status["runtime"],
        }),
    };
    if json_output {
        println!("{value}");
        return;
    }
    let bundle = |value: &JsonValue| match value["name"].as_str() {
        Some(name) => format!(
            "{name} {} {}",
            value["version"].as_str().unwrap_or_default(),
            value["digest"].as_str().unwrap_or_default()
        ),
        None => "none".to_owned(),
    };
    let text = |value: &JsonValue| value.as_str().unwrap_or("none").to_owned();
    println!("node: {}", text(&status["node"]));
    println!("runtime: {}", text(&status["runtime"]));
    if command == "stop" {
        return;
    }
    println!("current: {}", bundle(&status["current"]));
    println!("previous: {}", bundle(&status["previous"]));
    if command == "status" {
        println!("last good: {}", bundle(&status["last_good"]));
        println!("release: {}", text(&status["release"]));
        println!("health: {}", text(&status["health"]));
        println!("restarts: {}", status["restart_count"]);
        if let Some(stage) = status["transaction"]["stage"].as_str() {
            println!(
                "in progress: {} ({stage})",
                text(&status["transaction"]["kind"])
            );
        }
        if let Some(code) = status["last_error"]["code"].as_str() {
            println!(
                "last error: error[{code}] while {}: {}",
                text(&status["last_error"]["stage"]),
                text(&status["last_error"]["message"])
            );
        }
    }
}
