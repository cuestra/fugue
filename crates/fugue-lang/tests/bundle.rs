//! A bundle must be independent of the project it came from, and a host must
//! refuse one it cannot run exactly as built.

use std::collections::BTreeMap;
use std::fs;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use fugue_lang::builtin_registry;
use fugue_lang::bundle::{PreparedShow, Project, build, prepare};
use fugue_lang::show::{Outputs, Show};
use fugue_lang_core::bundle::{Bundle, Entry, Manifest, NativeEntry, Role};
use fugue_lang_core::sdk::Registry;

const SHOW: &str = r#"
import time;
use time::{Sequence, Step};

asset track: Audio = "assets/tone.wav";

module Counter {
    input tick: Event<Unit>;
    state count: F64 = 0.0;
    output result: Signal<F64>;
    result <- count;
    on tick { count.emit(count + 1.0); }
}

signal level: Signal<F64> = 0.5;
let fixture = demo.sacn(level);
signal playing: Signal<Bool> = true;
signal gain: Signal<F64> = 0.5;
let music = audio.player(asset: track);
music.gain <- gain;
music.play <- playing;

event go: Event<Unit> = time::after(1s);
let counter = Counter { tick: go; };
let shown = demo.clamp(counter.result);
"#;

/// A temporary directory removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "fugue-host-bundle-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A project folder called `name` holding [`SHOW`] and its audio.
fn project(dir: &Dir, name: &str) -> Project {
    let folder = dir.0.join(name);
    fs::create_dir_all(folder.join("assets")).unwrap();
    fs::write(folder.join("show.fugue"), SHOW).unwrap();
    fs::copy(
        repository().join("examples/assets/tone.wav"),
        folder.join("assets/tone.wav"),
    )
    .unwrap();
    Project {
        file: folder.join("show.fugue").to_str().unwrap().to_owned(),
        ..Project::default()
    }
}

/// The `lighting-bound` example with a deployment that has this release policy.
fn bound_project(dir: &Dir, release: &str) -> Project {
    let examples = repository().join("examples");
    let deployment = fs::read_to_string(examples.join("deployment-a.fugue"))
        .unwrap()
        .replace(r#"release: "stop""#, &format!(r#"release: "{release}""#));
    fs::write(dir.path("deployment.fugue"), deployment).unwrap();
    let example = |name: &str| examples.join(name).to_str().unwrap().to_owned();
    Project {
        file: example("lighting-bound.fugue"),
        venue: Some(example("venue-a.fugue")),
        deployment: Some(dir.path("deployment.fugue")),
        asset_root: Some(example("assets")),
        ..Project::default()
    }
}

fn unpacked(dir: &Dir, project: &Project) -> Bundle {
    let packed = PathBuf::from(dir.path("show.fgb"));
    build(project, &builtin_registry(), &packed).unwrap();
    Bundle::unpack(&packed, &dir.0.join("tree")).unwrap()
}

fn revision(graph: &fugue_lang_core::ir::Graph) -> u64 {
    fugue_lang_core::dist::plan(graph).unwrap().revision()
}

#[test]
fn the_same_project_gives_the_same_bundle_in_any_folder() {
    let dir = Dir::new();
    let registry = builtin_registry();
    let mut packed = Vec::new();
    for name in ["here", "some/where/else"] {
        let out = PathBuf::from(dir.path("out.fgb"));
        build(&project(&dir, name), &registry, &out).unwrap();
        packed.push(fs::read(out).unwrap());
    }
    assert!(packed[0] == packed[1], "bundles differ");
    let text = String::from_utf8_lossy(&packed[0]);
    let folder = dir.0.to_str().unwrap();
    assert!(!text.contains(folder), "bundle names the build folder");
    let checkout = repository().canonicalize().unwrap();
    assert!(!text.contains(checkout.to_str().unwrap()));
}

#[test]
fn a_bundle_compiles_to_the_original_revision_without_the_project() {
    let dir = Dir::new();
    let registry = builtin_registry();
    let project = project(&dir, "project");
    let source = fs::read_to_string(&project.file).unwrap();
    let packages = fugue_lang::packages::load(&project.file, &project.packages).unwrap();
    let original = fugue_lang_core::compiler::compile_file_with_packages(
        "fugue",
        project.file.clone(),
        &source,
        &registry,
        &packages,
    )
    .graph
    .unwrap();

    let bundle = unpacked(&dir, &project);
    fs::remove_dir_all(dir.0.join("project")).unwrap();
    let show = prepare(&bundle, &registry).unwrap();
    assert_eq!(revision(&show.graph), revision(&original));
    assert_eq!(bundle.manifest().node().name, "default");
    assert!(bundle.manifest().has("fugue.lock", Role::Lock));
}

/// Edit an unpacked bundle, make it self-consistent again, and prepare it.
fn edited(
    bundle: &Bundle,
    registry: &Registry,
    edit: impl FnOnce(&Path, &mut Manifest),
) -> Result<PreparedShow, String> {
    let mut manifest = bundle.manifest().clone();
    edit(bundle.root(), &mut manifest);
    let roles = manifest
        .entries
        .iter()
        .map(|Entry { path, role, .. }| (path.clone(), *role))
        .collect::<BTreeMap<_, _>>();
    let bundle = Bundle::create(bundle.root(), manifest, &roles).unwrap();
    prepare(&bundle, registry).map_err(|error| error.code.to_owned())
}

#[test]
fn an_incompatible_bundle_is_refused_with_a_specific_code() {
    type Edit = fn(&Path, &mut Manifest);
    let cases: [(&str, Edit); 10] = [
        ("E_BUNDLE_RUNTIME", |_, m| m.runtime = "^99".to_owned()),
        ("E_BUNDLE_NATIVE_MISSING", |_, m| {
            m.native.push(NativeEntry {
                name: "zz-laser".to_owned(),
                version: "1.0.0".to_owned(),
                interface_digest: "0123456789abcdef".to_owned(),
                krate: None,
            });
        }),
        ("E_BUNDLE_NATIVE_VERSION", |_, m| {
            m.native[0].version = "99.0.0".to_owned();
        }),
        ("E_BUNDLE_NATIVE_DIGEST", |_, m| {
            m.native[0].interface_digest = "0123456789abcdef".to_owned();
        }),
        ("E_BUNDLE_PACKAGE", |_, m| {
            m.packages[0].version = "99.0.0".to_owned();
        }),
        ("E_BUNDLE_PACKAGE", |root, _| {
            fs::write(root.join("fugue.lock"), "lock_version = 1\n").unwrap();
        }),
        ("E_BUNDLE_VALIDATOR", |_, m| {
            m.validators.pop().unwrap();
        }),
        ("E_BUNDLE_COMPILE", |root, m| {
            fs::write(root.join(&m.entry), "signal broken").unwrap();
        }),
        ("E_BUNDLE_ASSET", |root, _| {
            fs::write(root.join("assets/assets/tone.wav"), "not audio").unwrap();
        }),
        ("E_BUNDLE_ASSET", |root, m| {
            fs::remove_file(root.join("assets/assets/tone.wav")).unwrap();
            m.entries.retain(|entry| entry.role != Role::Asset);
        }),
    ];
    let registry = builtin_registry();
    for (index, (code, edit)) in cases.into_iter().enumerate() {
        let dir = Dir::new();
        let bundle = unpacked(&dir, &project(&dir, "project"));
        let result = edited(&bundle, &registry, edit).map(|_| ());
        assert_eq!(result, Err(code.to_owned()), "case {index}");
    }

    let dir = Dir::new();
    let bundle = unpacked(&dir, &project(&dir, "project"));
    let bare = fugue_lang_core::demo::fixture::registry();
    let error = prepare(&bundle, &bare).unwrap_err();
    assert_eq!(error.code, "E_BUNDLE_NATIVE_MISSING");
}

#[test]
fn a_project_that_fails_a_check_is_not_bundled() {
    let dir = Dir::new();
    let registry = builtin_registry();
    let out = PathBuf::from(dir.path("out.fgb"));
    let code = |project: &Project| build(project, &registry, &out).unwrap_err().code;

    let mut unbound = bound_project(&dir, "stop");
    unbound.venue = None;
    unbound.deployment = None;
    assert_eq!(code(&unbound), "E_BUNDLE_PREFLIGHT");

    let mut elsewhere = bound_project(&dir, "stop");
    elsewhere.node = Some("monitor-desk".to_owned());
    assert_eq!(code(&elsewhere), "E_BUNDLE_MANIFEST");

    let missing = project(&dir, "missing");
    fs::remove_file(dir.0.join("missing/assets/tone.wav")).unwrap();
    assert_eq!(code(&missing), "E_BUNDLE_ASSET");

    let outside = project(&dir, "outside");
    let source = SHOW.replace("assets/tone.wav", "../secret.wav");
    fs::write(&outside.file, source).unwrap();
    assert_eq!(code(&outside), "E_BUNDLE_PATH");

    let two = project(&dir, "two");
    fs::write(
        &two.file,
        "node a;\nnode b;\n@a signal x: Signal<F64> = 0.0;\n",
    )
    .unwrap();
    assert_eq!(code(&two), "E_BUNDLE_MANIFEST");
    assert!(!out.exists(), "a failed build wrote a bundle");
}

/// Levels of the packets received until the socket is quiet, by universe.
fn received(socket: &UdpSocket) -> Vec<(u16, Vec<u8>)> {
    socket
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let mut packets = Vec::new();
    let mut buffer = [0u8; 1024];
    while let Ok(len) = socket.recv(&mut buffer) {
        let packet = fugue_lang_core::io::decode_sacn_packet(&buffer[..len]).unwrap();
        packets.push((
            packet.universe,
            (1..=512)
                .map(|channel| packet.channel(channel).unwrap())
                .collect(),
        ));
    }
    packets
}

#[test]
fn stop_blacks_out_and_hold_leaves_the_last_look() {
    for (release, blackout) in [("stop", true), ("hold", false)] {
        let dir = Dir::new();
        let registry = builtin_registry();
        let bundle = unpacked(&dir, &bound_project(&dir, release));
        assert_eq!(bundle.manifest().node().name, "foh");
        let show = prepare(&bundle, &registry).unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let target = socket.local_addr().unwrap().to_string();
        let outputs = Outputs::open(Some(&target), None).unwrap();
        let show = Show::start(&show, &registry, &outputs, &dir.0.join("audio")).unwrap();
        let look = received(&socket);
        assert!(look.last().unwrap().1.iter().any(|level| *level > 0));

        show.release().unwrap();
        let after = received(&socket);
        if blackout {
            assert!(after.last().unwrap().1.iter().all(|level| *level == 0));
        } else {
            assert!(after.is_empty(), "hold sent something");
        }
    }
}

#[test]
fn dimmable_and_rgb_lights_run_from_a_bundle() {
    let dir = Dir::new();
    let registry = builtin_registry();
    let example = |name: &str| {
        let path = repository().join("examples").join(name);
        path.to_str().unwrap().to_owned()
    };
    let project = Project {
        file: example("simple-lights.fugue"),
        venue: Some(example("venue-room.fugue")),
        asset_root: Some(example("assets")),
        ..Project::default()
    };
    let show = prepare(&unpacked(&dir, &project), &registry).unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let target = socket.local_addr().unwrap().to_string();
    let outputs = Outputs::open(Some(&target), None).unwrap();
    let show = Show::start(&show, &registry, &outputs, &dir.0.join("audio")).unwrap();
    // Each operator sends its own universe, so take the latest of each.
    let mut universes = BTreeMap::new();
    for (universe, levels) in received(&socket) {
        universes.insert(universe, levels);
    }
    let lit = |levels: &[u8]| levels.iter().filter(|level| **level > 0).count();
    assert_eq!(lit(&universes[&1]), 1, "one dimmer: {universes:?}");
    assert_eq!(lit(&universes[&2]), 3, "three colours: {universes:?}");
    show.release().unwrap();
    let mut dark = BTreeMap::new();
    for (universe, levels) in received(&socket) {
        dark.insert(universe, levels);
    }
    assert_eq!(dark.len(), 2, "both universes are blacked out");
    assert!(
        dark.values()
            .all(|levels| levels.iter().all(|level| *level == 0))
    );
}
