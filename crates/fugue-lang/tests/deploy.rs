//! Deployment with a real sender process and a real node process
//! (`docs/DISTRIBUTED.md` §16).
//!
//! Each show puts its own level on sACN channel 1, so a test can tell from
//! outside the node which show is on the devices.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::UdpSocket;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use fugue_lang_core::bundle::{Bundle, Manifest, NativeEntry};
use fugue_lang_core::dist::delivery::Fingerprint;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use serde_json::{Value, json};

const A: u8 = 51;
const B: u8 = 204;
const SETTLE_MS: u64 = 500;

struct Ca {
    issuer: Issuer<'static, KeyPair>,
    file: String,
}

/// A certificate and key on disk, and the key's fingerprint.
struct Identity {
    cert: String,
    key: String,
    spki: String,
}

struct Rig {
    dir: PathBuf,
    ca: Ca,
    node_identity: Identity,
    controller: Identity,
    observer: Identity,
    lights: UdpSocket,
    node: Option<Child>,
    address: String,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.kill();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn show(level: f64, extra: &str) -> String {
    format!(
        r#"
import time;
use time::{{Sequence, Step}};

asset track: Audio = "assets/tone.wav";

module Counter {{
    input tick: Event<Unit>;
    state count: F64 = 0.0;
    output result: Signal<F64>;
    result <- count;
    on tick {{ count.emit(count + 1.0); }}
}}

module Refresh {{
    input tick: Event<Unit>;
    state flip: F64 = 0.0;
    output result: Signal<F64>;
    result <- flip;
    on tick {{
        if flip > 0.0 {{ flip.emit(0.0); }} else {{ flip.emit(0.0001); }}
    }}
}}

event tick: Event<Unit> = time::every(100ms);
let refresh = Refresh {{ tick: tick; }};
signal level: Signal<F64> = refresh.result + {level};
let fixture = demo.sacn(level);

signal playing: Signal<Bool> = true;
signal gain: Signal<F64> = 0.5;
let music = audio.player(asset: track);
music.gain <- gain;
music.play <- playing;

event go: Event<Unit> = time::after(200ms);
let counter = Counter {{ tick: go; }};
let shown = demo.clamp(counter.result);
{extra}
"#
    )
}

/// Faults 200ms after it starts.
const FAULT: &str = r#"
fn pick(x: F64) -> F64 {
    let empty: Option<F64> = None;
    if x < 0.5 { x } else { option.value(empty) }
}
let boom = pick(shown);
"#;

fn ca(dir: &std::path::Path, name: &str) -> Ca {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let key = KeyPair::generate().unwrap();
    let file = dir.join(format!("{name}.pem"));
    fs::write(&file, params.self_signed(&key).unwrap().pem()).unwrap();
    Ca {
        issuer: Issuer::new(params, key),
        file: file.to_str().unwrap().to_owned(),
    }
}

fn identity(dir: &std::path::Path, ca: &Ca, name: &str) -> Identity {
    let params = CertificateParams::new(vec![name.to_owned()]).unwrap();
    let key = KeyPair::generate().unwrap();
    let certificate = params.signed_by(&key, &ca.issuer).unwrap();
    let cert = dir.join(format!("{name}-cert.pem"));
    let key_file = dir.join(format!("{name}-key.pem"));
    fs::write(&cert, certificate.pem()).unwrap();
    fs::write(&key_file, key.serialize_pem()).unwrap();
    Identity {
        cert: cert.to_str().unwrap().to_owned(),
        key: key_file.to_str().unwrap().to_owned(),
        spki: Fingerprint::of_certificate(certificate.der())
            .unwrap()
            .to_string(),
    }
}

impl Rig {
    /// A configured node that is not running yet.
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "fugue-deploy-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(dir.join("assets")).unwrap();
        let tone = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/assets/tone.wav"
        );
        fs::copy(tone, dir.join("assets/tone.wav")).unwrap();
        let ca = ca(&dir, "ca");
        let rig = Self {
            node_identity: identity(&dir, &ca, "node-a"),
            controller: identity(&dir, &ca, "controller"),
            observer: identity(&dir, &ca, "observer"),
            ca,
            lights: UdpSocket::bind("127.0.0.1:0").unwrap(),
            node: None,
            address: String::new(),
            dir,
        };
        rig.configure("listen = \"127.0.0.1:0\"", SETTLE_MS);
        rig.bundle("a", &show(0.2, ""));
        rig.bundle("b", &show(0.8, ""));
        rig.bundle("bad", &show(0.5, FAULT));
        rig
    }

    /// A running node with show A deployed.
    fn with_a() -> Self {
        let mut rig = Self::new();
        rig.start(&[]);
        rig.ok("deploy", "a");
        rig.expect_level(A);
        rig
    }

    fn configure(&self, transport: &str, settle_ms: u64) {
        let config = format!(
            r#"
node = "node-a"
{transport}
data_root = "data"
ca = "{}"
cert = "{}"
key = "{}"
sacn = "{}"
settle_ms = {settle_ms}

[[peer]]
spki_sha256 = "{}"
identity = "studio"
roles = ["controller"]
nodes = ["node-a"]

[[peer]]
spki_sha256 = "{}"
identity = "wall-display"
roles = ["observer"]
nodes = ["node-a"]
"#,
            self.ca.file,
            self.node_identity.cert,
            self.node_identity.key,
            self.lights.local_addr().unwrap(),
            self.controller.spki,
            self.observer.spki,
        );
        fs::write(self.dir.join("node.toml"), config).unwrap();
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_str().unwrap().to_owned()
    }

    fn bundle(&self, name: &str, source: &str) {
        let file = self.path(&format!("{name}.fugue"));
        fs::write(&file, source).unwrap();
        let out = self.path(&format!("{name}.fgb"));
        let output = fugue(&[
            "bundle", "build", &file, "--node", "node-a", "--out", &out, "--json",
        ]);
        let result = stdout_json(&output);
        assert_eq!(result["ok"], true, "{result}");
    }

    /// Rebuild a bundle with a different, self-consistent manifest.
    fn rebundle(&self, name: &str, from: &str, edit: impl FnOnce(&mut Manifest)) {
        let tree = self.dir.join(format!("{name}-tree"));
        let source = PathBuf::from(self.path(&format!("{from}.fgb")));
        let bundle = Bundle::unpack(&source, &tree).unwrap();
        let mut manifest = bundle.manifest().clone();
        edit(&mut manifest);
        let roles = manifest
            .entries
            .iter()
            .map(|entry| (entry.path.clone(), entry.role))
            .collect::<BTreeMap<_, _>>();
        Bundle::create(&tree, manifest, &roles)
            .unwrap()
            .pack(&self.dir.join(format!("{name}.fgb")))
            .unwrap();
    }

    fn start(&mut self, env: &[(&str, &str)]) {
        let config = self.path("node.toml");
        let mut command = program();
        command
            .args(["node", "serve", "--config", &config])
            .envs(env.iter().copied())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        self.node = Some(child);
        self.address = line.trim().rsplit(' ').next().unwrap().to_owned();
    }

    fn kill(&mut self) {
        if let Some(mut node) = self.node.take() {
            let _ = node.kill();
            let _ = node.wait();
        }
    }

    /// Wait for the node to exit on its own.
    fn wait_for_crash(&mut self) {
        let mut node = self.node.take().unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while node.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the node did not crash");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn arguments(&self, who: &Identity, command: &str, bundle: Option<&str>) -> Vec<String> {
        let mut args = vec![
            command.to_owned(),
            self.address.clone(),
            "--node".to_owned(),
            "node-a".to_owned(),
            "--ca".to_owned(),
            self.ca.file.clone(),
            "--cert".to_owned(),
            who.cert.clone(),
            "--key".to_owned(),
            who.key.clone(),
            "--expect-spki".to_owned(),
            self.node_identity.spki.clone(),
            "--json".to_owned(),
        ];
        if let Some(bundle) = bundle {
            args.push("--bundle".to_owned());
            args.push(self.path(&format!("{bundle}.fgb")));
        }
        args
    }

    fn command(&self, who: &Identity, command: &str, bundle: Option<&str>) -> Command {
        let mut process = program();
        process
            .args(self.arguments(who, command, bundle))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        process
    }

    /// Run a command that takes a bundle name, or `""` for none.
    fn send(&self, command: &str, bundle: &str) -> Output {
        let bundle = (!bundle.is_empty()).then_some(bundle);
        self.command(&self.controller, command, bundle)
            .output()
            .unwrap()
    }

    fn ok(&self, command: &str, bundle: &str) -> Value {
        let output = self.send(command, bundle);
        let result = stdout_json(&output);
        assert_eq!(result["ok"], true, "{command} {bundle}: {result}");
        assert_eq!(output.status.code(), Some(0));
        result
    }

    fn fails(&self, command: &str, bundle: &str, code: &str) -> Value {
        failed(&self.send(command, bundle), code)
    }

    fn status(&self) -> Value {
        self.ok("status", "")
    }

    /// Poll the status until it satisfies `check`.
    fn status_when(&self, what: &str, check: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            let status = self.status();
            if check(&status) {
                return status;
            }
            assert!(Instant::now() < deadline, "never {what}: {status}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Wait until the lights show `level`, then check that they stay there.
    fn expect_level(&self, level: u8) {
        let deadline = Instant::now() + Duration::from_secs(5);
        self.drain();
        while self.level() != Some(level) {
            assert!(Instant::now() < deadline, "the lights never showed {level}");
        }
        for _ in 0..3 {
            assert_eq!(self.level(), Some(level), "the lights changed");
        }
    }

    fn drain(&self) {
        self.lights.set_nonblocking(true).unwrap();
        while self.lights.recv(&mut [0u8; 1024]).is_ok() {}
        self.lights.set_nonblocking(false).unwrap();
    }

    /// The next level sent, or `None` if nothing is being sent.
    fn level(&self) -> Option<u8> {
        self.lights
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut buffer = [0u8; 1024];
        let len = self.lights.recv(&mut buffer).ok()?;
        Some(
            fugue_lang_core::io::decode_sacn_packet(&buffer[..len])
                .unwrap()
                .level(),
        )
    }

    /// Assert that show A is running and undisturbed.
    fn expect_a_untouched(&self) {
        self.expect_level(A);
        let status = self.status();
        assert_eq!(status["runtime"], "running", "{status}");
        assert_eq!(status["current"]["name"], "a", "{status}");
        assert_eq!(status["transaction"], Value::Null, "{status}");
        let staging = fs::read_dir(self.dir.join("data/staging")).unwrap();
        assert_eq!(staging.count(), 0, "a partial upload was left behind");
        let bundles = fs::read_dir(self.dir.join("data/bundles")).unwrap();
        assert_eq!(bundles.count(), 1, "an unused bundle was left behind");
    }
}

/// The `fugue` program, without core dumps: tests abort it on purpose, and a
/// debug binary's core dump takes seconds to write.
fn program() -> Command {
    if cfg!(unix) {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "ulimit -c 0; exec \"$0\" \"$@\"",
            env!("CARGO_BIN_EXE_fugue"),
        ]);
        command
    } else {
        Command::new(env!("CARGO_BIN_EXE_fugue"))
    }
}

fn fugue(args: &[&str]) -> Output {
    program().args(args).output().unwrap()
}

fn stdout_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{error}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn failed(output: &Output, code: &str) -> Value {
    let result = stdout_json(output);
    assert_eq!(result["code"], code, "{result}");
    assert_eq!(result["ok"], false);
    assert_eq!(output.status.code(), Some(1));
    result
}

#[test]
fn a_deployed_show_outlives_its_sender_and_a_node_restart() {
    let mut rig = Rig::new();
    rig.start(&[]);
    assert_eq!(rig.status()["runtime"], "idle");

    let output = rig.send("deploy", "a");
    let result = stdout_json(&output);
    assert_eq!(result["bundle"]["name"], "a");
    assert_eq!(result["previous"], Value::Null);
    let stages = String::from_utf8(output.stderr).unwrap();
    let stages = stages
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["stage"].clone())
        .collect::<Vec<_>>();
    assert_eq!(stages, ["receiving", "verifying", "preparing", "switching"]);
    // The sender has exited.
    rig.expect_level(A);

    assert_eq!(rig.ok("deploy", "b")["previous"]["name"], "a");
    rig.expect_level(B);

    rig.kill();
    rig.start(&[]);
    rig.expect_level(B);
    let status = rig.status();
    assert_eq!(status["restart_count"], 1);
    assert_eq!(status["last_error"]["code"], "E_NODE_CRASH");
    assert_eq!(status["health"], "degraded");

    let result = rig.ok("rollback", "");
    assert_eq!(result["bundle"]["name"], "a");
    assert_eq!(result["previous"]["name"], "b");
    rig.expect_level(A);
    assert_eq!(rig.status()["health"], "ok");
}

#[test]
fn stop_blacks_out_and_survives_a_restart() {
    let mut rig = Rig::with_a();
    assert_eq!(rig.ok("stop", "")["runtime"], "stopped");
    let mut last = None;
    while let Some(level) = rig.level() {
        last = Some(level);
    }
    assert_eq!(last, Some(0), "the last packet must be a blackout");
    assert_eq!(rig.ok("stop", "")["runtime"], "stopped");
    rig.fails("rollback", "", "E_DEPLOY_NO_ROLLBACK");

    rig.kill();
    rig.start(&[]);
    assert_eq!(rig.status()["runtime"], "stopped");
    assert_eq!(rig.level(), None);

    // With nothing running there is nothing to restore.
    let failure = rig.fails("deploy", "bad", "E_DEPLOY_START");
    assert_eq!(failure["details"]["restored"], Value::Null);
    assert_eq!(rig.status()["runtime"], "stopped");
    rig.ok("deploy", "a");
    rig.expect_level(A);
}

#[test]
fn a_crashed_node_blacks_out_what_the_dead_process_left_on() {
    let mut rig = Rig::with_a();
    // Stopping commits before the crash, so the restart does not run a show.
    rig.kill();
    let state = rig.dir.join("data/state/node.json");
    let stopped = fs::read_to_string(&state)
        .unwrap()
        .replace("\"run\": true", "\"run\": false");
    fs::write(&state, stopped).unwrap();
    rig.drain();
    rig.start(&[]);
    assert_eq!(rig.level(), Some(0));
    assert_eq!(rig.status()["runtime"], "stopped");
}

#[test]
fn an_orderly_shutdown_is_not_a_crash() {
    let mut rig = Rig::with_a();
    let mut node = rig.node.take().unwrap();
    let signalled = Command::new("kill").arg(node.id().to_string()).status();
    assert!(signalled.unwrap().success());
    assert!(node.wait().unwrap().success());
    let mut last = None;
    while let Some(level) = rig.level() {
        last = Some(level);
    }
    assert_eq!(last, Some(0));
    rig.start(&[]);
    rig.expect_level(A);
    assert_eq!(rig.status()["last_error"], Value::Null);
}

#[test]
fn a_bundle_that_fails_a_check_never_interrupts_the_show() {
    let rig = Rig::with_a();
    rig.rebundle("newer", "b", |m| m.runtime = "^99".to_owned());
    rig.rebundle("laser", "b", |m| {
        m.native.push(NativeEntry {
            name: "zz-laser".to_owned(),
            version: "1.0.0".to_owned(),
            interface_digest: "0123456789abcdef".to_owned(),
            krate: None,
        });
    });
    rig.rebundle("old-module", "b", |m| {
        m.native[0].version = "0.0.1".to_owned();
    });
    rig.rebundle("other-interface", "b", |m| {
        m.native[0].interface_digest = "0123456789abcdef".to_owned();
    });
    for (bundle, code) in [
        ("newer", "E_BUNDLE_RUNTIME"),
        ("laser", "E_BUNDLE_NATIVE_MISSING"),
        ("old-module", "E_BUNDLE_NATIVE_VERSION"),
        ("other-interface", "E_BUNDLE_NATIVE_DIGEST"),
    ] {
        let failure = rig.fails("deploy", bundle, code);
        assert_eq!(failure["stage"], "preparing");
        assert_eq!(rig.status()["last_error"]["code"], code);
        rig.expect_a_untouched();
    }
}

#[test]
fn altered_and_incomplete_bundles_are_refused_by_the_sender_and_the_node() {
    let rig = Rig::with_a();
    let good = fs::read(rig.path("b.fgb")).unwrap();
    let mut altered = good.clone();
    *altered.last_mut().unwrap() ^= 1;
    let short = &good[..good.len() - 100];
    for (bytes, code) in [
        (altered.as_slice(), "E_BUNDLE_HASH"),
        (short, "E_BUNDLE_INCOMPLETE"),
    ] {
        fs::write(rig.path("damaged.fgb"), bytes).unwrap();
        rig.fails("deploy", "damaged", code);
        let verify = fugue(&["bundle", "verify", &rig.path("damaged.fgb"), "--json"]);
        failed(&verify, code);

        // A sender that skips its own check, or damage on the way.
        let output = rig
            .command(&rig.controller, "deploy", Some("b"))
            .env("FUGUE_DEPLOY_SEND_INSTEAD", rig.path("damaged.fgb"))
            .output()
            .unwrap();
        let failure = failed(&output, code);
        assert_eq!(failure["stage"], "verifying");
        rig.expect_a_untouched();
    }
}

#[test]
fn a_failed_start_restores_the_previous_show() {
    let rig = Rig::with_a();
    let failure = rig.fails("deploy", "bad", "E_DEPLOY_START");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("E_PURE_OPTION"),
        "{failure}"
    );
    assert_eq!(
        failure["details"],
        json!({"restored": true, "runtime": "running"})
    );
    rig.expect_a_untouched();
    let status = rig.status();
    assert_eq!(status["health"], "degraded");
    assert_eq!(status["last_error"]["code"], "E_DEPLOY_START");
    assert_eq!(status["last_good"]["name"], "a");
}

#[test]
fn a_failed_restore_is_reported_and_can_be_repaired() {
    let mut rig = Rig::with_a();
    let digest = rig.status()["current"]["digest"]
        .as_str()
        .unwrap()
        .replace("blake3:", "");
    let audio = format!("data/bundles/{digest}/assets/assets/tone.wav");
    fs::remove_file(rig.dir.join(audio)).unwrap();

    let failure = rig.fails("deploy", "bad", "E_DEPLOY_ROLLBACK");
    assert_eq!(
        failure["details"],
        json!({"restored": false, "runtime": "faulted"})
    );
    let status = rig.status();
    assert_eq!(status["runtime"], "faulted");
    assert_eq!(status["health"], "faulted");
    assert_eq!(status["current"]["name"], "a", "pointers are kept");

    // The damaged bundle is noticed again after a restart.
    rig.kill();
    rig.start(&[]);
    let status = rig.status();
    assert_eq!(status["runtime"], "faulted");
    assert_eq!(status["last_error"]["code"], "E_DEPLOY_STORAGE");

    // Deploying the same bundle replaces the damaged copy.
    rig.ok("deploy", "a");
    rig.expect_level(A);
    assert_eq!(rig.status()["health"], "ok");
}

#[test]
fn a_show_that_fails_later_falls_back_to_the_previous_one() {
    let mut rig = Rig::new();
    rig.configure("listen = \"127.0.0.1:0\"", 0);
    rig.start(&[]);
    rig.ok("deploy", "a");
    // Without a settle time the fault comes after the deployment succeeded.
    rig.ok("deploy", "bad");
    let status = rig.status_when("fell back", |status| status["current"]["name"] == "a");
    assert_eq!(status["runtime"], "running");
    assert_eq!(status["last_error"]["code"], "E_DEPLOY_RUNTIME");
    assert_eq!(status["previous"], Value::Null);
    rig.expect_level(A);
}

#[test]
fn unreadable_state_is_reported_and_never_overwritten() {
    let mut rig = Rig::with_a();
    rig.kill();
    let state = rig.dir.join("data/state/node.json");
    fs::write(&state, "{ torn").unwrap();
    rig.start(&[]);
    let status = rig.status();
    assert_eq!(status["runtime"], "faulted");
    assert_eq!(status["last_error"]["code"], "E_DEPLOY_STORAGE");
    rig.fails("deploy", "b", "E_DEPLOY_STORAGE");
    rig.fails("rollback", "", "E_DEPLOY_STORAGE");
    assert_eq!(fs::read_to_string(&state).unwrap(), "{ torn");
}

#[test]
fn only_configured_identities_get_what_their_role_allows() {
    let rig = Rig::with_a();
    let run = |who: &Identity, command: &str| {
        let bundle = (command == "deploy").then_some("b");
        rig.command(who, command, bundle).output().unwrap()
    };
    for command in ["deploy", "stop", "rollback"] {
        failed(&run(&rig.observer, command), "E_DEPLOY_FORBIDDEN");
    }
    assert_eq!(stdout_json(&run(&rig.observer, "status"))["ok"], true);

    let stranger = identity(&rig.dir, &rig.ca, "stranger");
    failed(&run(&stranger, "status"), "E_DEPLOY_IDENTITY");
    // A name in a certificate gives nobody that name's rights.
    fs::create_dir_all(rig.dir.join("copy")).unwrap();
    let copy = identity(&rig.dir.join("copy"), &rig.ca, "controller");
    failed(&run(&copy, "stop"), "E_DEPLOY_IDENTITY");

    let other_ca = ca(&rig.dir, "other-ca");
    let outsider = identity(&rig.dir, &other_ca, "outsider");
    failed(&run(&outsider, "status"), "E_DEPLOY_TLS");
    rig.expect_a_untouched();
}

#[test]
fn a_node_cannot_pose_as_another() {
    let rig = Rig::with_a();
    let with = |flag: &str, value: &str| {
        let mut args = rig.arguments(&rig.controller, "status", None);
        let at = args.iter().position(|arg| arg == flag).unwrap();
        args[at + 1] = value.to_owned();
        program().args(&args).output().unwrap()
    };
    // Right name, wrong key.
    failed(
        &with("--expect-spki", &rig.observer.spki),
        "E_DEPLOY_IDENTITY",
    );
    // Right key, wrong name.
    failed(&with("--node", "node-b"), "E_DEPLOY_IDENTITY");
}

#[test]
fn a_second_deployment_is_refused_while_one_is_running() {
    let mut rig = Rig::new();
    rig.configure("listen = \"127.0.0.1:0\"", 3000);
    rig.start(&[]);
    let first = rig
        .command(&rig.controller, "deploy", Some("a"))
        .spawn()
        .unwrap();
    rig.status_when("switching", |status| {
        status["transaction"]["stage"] == "switching"
    });
    rig.fails("deploy", "b", "E_DEPLOY_BUSY");
    rig.fails("rollback", "", "E_DEPLOY_BUSY");
    let first = first.wait_with_output().unwrap();
    assert_eq!(stdout_json(&first)["ok"], true);
    assert_eq!(rig.status()["current"]["name"], "a");
}

/// Lose the sender at `stage` and return the status once the node noticed.
fn lose_sender(rig: &Rig, stage: &str) -> Value {
    let output = rig
        .command(&rig.controller, "deploy", Some("b"))
        .env("FUGUE_DEPLOY_CRASH_AT", stage)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "the sender reported a result");
    rig.status_when("settled", |status| status["transaction"] == Value::Null)
}

#[test]
fn a_sender_lost_during_upload_changes_nothing() {
    let rig = Rig::with_a();
    let status = lose_sender(&rig, "receiving");
    assert_eq!(status["last_error"]["code"], "E_DEPLOY_DISCONNECT_RECEIVE");
    rig.expect_a_untouched();
}

#[test]
fn a_sender_lost_during_checking_changes_nothing() {
    let rig = Rig::with_a();
    let status = lose_sender(&rig, "verifying");
    assert_eq!(status["last_error"]["code"], "E_DEPLOY_DISCONNECT_VERIFY");
    rig.expect_a_untouched();
}

#[test]
fn a_sender_lost_while_the_node_prepares_changes_nothing() {
    let rig = Rig::with_a();
    let status = lose_sender(&rig, "preparing");
    assert_eq!(status["last_error"]["code"], "E_DEPLOY_DISCONNECT_PREPARE");
    rig.expect_a_untouched();
}

#[test]
fn a_switch_finishes_without_its_sender() {
    let rig = Rig::with_a();
    let status = lose_sender(&rig, "switching");
    assert_eq!(status["current"]["name"], "b", "{status}");
    assert_eq!(status["runtime"], "running");
    rig.expect_level(B);
}

/// Crash the node at `point` while it does `command`, then restart it.
fn crash_node(point: &str, command: &str, bundle: &str, code: &str) -> (Rig, Value) {
    let mut rig = Rig::with_a();
    if command == "rollback" {
        rig.ok("deploy", "b");
    }
    rig.kill();
    rig.start(&[("FUGUE_NODE_CRASH_AT", point)]);
    rig.expect_level(if command == "rollback" { B } else { A });
    rig.fails(command, bundle, code);
    rig.wait_for_crash();
    rig.start(&[]);
    let status = rig.status();
    assert_eq!(status["runtime"], "running", "{point}: {status}");
    assert_eq!(status["transaction"], Value::Null);
    assert_eq!(status["last_error"]["code"], "E_NODE_CRASH");
    (rig, status)
}

#[test]
fn a_node_crash_before_the_switch_commits_resumes_the_old_show() {
    let cases = [
        ("receiving", "receiving", "E_DEPLOY_DISCONNECT_RECEIVE"),
        ("verifying", "verifying", "E_DEPLOY_DISCONNECT_VERIFY"),
        ("preparing", "preparing", "E_DEPLOY_DISCONNECT_PREPARE"),
        ("switching", "switching", "E_DEPLOY_DISCONNECT_SWITCH"),
        ("stopped", "switching", "E_DEPLOY_DISCONNECT_SWITCH"),
        ("started", "switching", "E_DEPLOY_DISCONNECT_SWITCH"),
    ];
    std::thread::scope(|scope| {
        for (point, stage, code) in cases {
            scope.spawn(move || {
                let (rig, status) = crash_node(point, "deploy", "b", code);
                assert_eq!(status["last_error"]["stage"], stage);
                rig.expect_a_untouched();
                // Nothing left behind gets in the way of trying again.
                rig.ok("deploy", "b");
                rig.expect_level(B);
            });
        }
    });
}

#[test]
fn a_node_crash_after_the_switch_commits_resumes_the_new_show() {
    let code = "E_DEPLOY_DISCONNECT_SWITCH";
    let (rig, status) = crash_node("committed", "deploy", "b", code);
    assert_eq!(status["current"]["name"], "b");
    assert_eq!(status["previous"]["name"], "a");
    rig.expect_level(B);
}

#[test]
fn a_node_crash_during_rollback_or_stop_keeps_the_current_show() {
    let code = "E_DEPLOY_DISCONNECT_ROLLBACK";
    let (rig, status) = crash_node("started", "rollback", "", code);
    assert_eq!(status["current"]["name"], "b");
    assert_eq!(status["previous"]["name"], "a");
    rig.expect_level(B);

    let code = "E_DEPLOY_DISCONNECT_STOP";
    let (rig, _) = crash_node("stopping", "stop", "", code);
    rig.expect_level(A);
}

#[test]
fn a_node_can_open_the_connection_itself() {
    let mut rig = Rig::new();
    // Reserve a port for the sender, by name to cover host name resolution.
    let port = UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    rig.configure(&format!("connect = \"localhost:{port}\""), SETTLE_MS);
    rig.start(&[]);
    rig.address = format!("127.0.0.1:{port}");
    let listen = |who: &Identity, command: &str, bundle: Option<&str>| {
        rig.command(who, command, bundle)
            .arg("--listen")
            .output()
            .unwrap()
    };
    let result = stdout_json(&listen(&rig.controller, "deploy", Some("a")));
    assert_eq!(result["ok"], true, "{result}");
    rig.expect_level(A);
    failed(&listen(&rig.observer, "stop", None), "E_DEPLOY_FORBIDDEN");
}

#[test]
fn usage_and_configuration_mistakes_exit_with_two() {
    let rig = Rig::new();
    let code = |args: &[&str]| fugue(args).status.code();
    assert_eq!(code(&["bundle", "build", "x.fugue"]), Some(2));
    assert_eq!(code(&["bundle", "verify", &rig.path("none.fgb")]), Some(2));
    assert_eq!(code(&["deploy", "localhost:1"]), Some(2));
    assert_eq!(code(&["node", "serve"]), Some(2));
    let config = rig.path("node.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, text.replace("observer\"]", "emperor\"]")).unwrap();
    let output = fugue(&["node", "serve", "--config", &config]);
    assert_eq!(output.status.code(), Some(2));
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(message.contains("unknown role `emperor`"), "{message}");
}
