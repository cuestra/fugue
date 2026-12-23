//! A bundle must be deterministic, and a reader must refuse anything that is
//! not exactly what was packed.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use fugue_lang_core::bundle::{
    Bundle, Digest, MANIFEST_PATH, Manifest, NodeEntry, Role, check_path, verify_packed,
};
use serde_json::{Value, json};

/// A temporary directory removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "fugue-bundle-format-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn manifest() -> Manifest {
    Manifest {
        manifest_version: 1,
        name: "show".to_owned(),
        version: "1.2.0".to_owned(),
        runtime: "^0.1.0".to_owned(),
        entry: "source/show.fugue".to_owned(),
        asset_root: "assets".to_owned(),
        nodes: vec![NodeEntry {
            name: "foh".to_owned(),
            venue: None,
            binding: None,
        }],
        packages: Vec::new(),
        native: Vec::new(),
        validators: Vec::new(),
        entries: Vec::new(),
        content_hash: Digest::of(b""),
        signature: None,
    }
}

fn bundle(dir: &Dir) -> Bundle {
    let root = dir.0.join("tree");
    fs::create_dir_all(root.join("source")).unwrap();
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(root.join("source/show.fugue"), "node foh;").unwrap();
    fs::write(root.join("assets/tone.wav"), [0, 1, 2, 3]).unwrap();
    let roles = BTreeMap::from([
        ("source/show.fugue".to_owned(), Role::Source),
        ("assets/tone.wav".to_owned(), Role::Asset),
    ]);
    Bundle::create(&root, manifest(), &roles).unwrap()
}

fn packed(dir: &Dir) -> Vec<u8> {
    let path = dir.0.join("show.fgb");
    bundle(dir).pack(&path).unwrap();
    fs::read(path).unwrap()
}

fn verify(dir: &Dir, bytes: &[u8]) -> Result<Manifest, &'static str> {
    let path = dir.0.join("candidate.fgb");
    fs::write(&path, bytes).unwrap();
    verify_packed(&path).map_err(|error| error.code)
}

/// The packed bundle with its manifest edited. `rehash` makes the edit
/// self-consistent, as an attacker or a different builder could.
fn edited(dir: &Dir, rehash: bool, edit: impl FnOnce(&mut Value)) -> Result<(), &'static str> {
    let root = dir.0.join("tree");
    let mut value: Value =
        serde_json::from_slice(&fs::read(root.join(MANIFEST_PATH)).unwrap()).unwrap();
    edit(&mut value);
    if rehash && let Ok(mut manifest) = serde_json::from_value::<Manifest>(value.clone()) {
        manifest.content_hash = manifest.compute_hash();
        value["content_hash"] = json!(manifest.content_hash);
    }
    Manifest::parse(value.to_string().as_bytes())
        .map(|_| ())
        .map_err(|error| error.code)
}

#[test]
fn a_bundle_round_trips_with_a_stable_id() {
    let dir = Dir::new();
    let original = bundle(&dir);
    let path = dir.0.join("show.fgb");
    original.pack(&path).unwrap();
    let copy = Bundle::unpack(&path, &dir.0.join("copy")).unwrap();
    assert_eq!(copy.manifest(), original.manifest());
    assert_eq!(copy.text("source/show.fugue").unwrap(), "node foh;");
    Bundle::open(copy.root()).unwrap();
    // Fixed, because the id must not depend on the machine, the folder or the
    // release that built it.
    assert_eq!(
        copy.manifest().reference().digest,
        "blake3:d557d52a30e8ebd60dcefe41d32ce821a5dec75c1f3fa508519299f8bfa8ea91"
    );
}

#[test]
fn truncation_alteration_and_extra_bytes_are_rejected() {
    let dir = Dir::new();
    let bytes = packed(&dir);
    for len in 0..bytes.len() {
        assert_eq!(
            verify(&dir, &bytes[..len]).unwrap_err(),
            "E_BUNDLE_INCOMPLETE",
            "length {len}"
        );
    }
    for index in 0..bytes.len() {
        let mut altered = bytes.clone();
        altered[index] ^= 1;
        assert!(verify(&dir, &altered).is_err(), "byte {index}");
    }
    let mut altered = bytes.clone();
    *altered.last_mut().unwrap() ^= 1;
    assert_eq!(verify(&dir, &altered).unwrap_err(), "E_BUNDLE_HASH");
    let mut longer = bytes.clone();
    longer.push(0);
    assert_eq!(verify(&dir, &longer).unwrap_err(), "E_BUNDLE_PATH");
    let mut newer = bytes;
    newer[4] = 9;
    assert_eq!(verify(&dir, &newer).unwrap_err(), "E_BUNDLE_VERSION");
}

#[test]
fn a_changed_tree_is_rejected() {
    let dir = Dir::new();
    let bundle = bundle(&dir);
    let open = || Bundle::open(bundle.root()).map(|_| ()).map_err(|e| e.code);
    open().unwrap();

    let extra = bundle.root().join("assets/extra");
    fs::write(&extra, "x").unwrap();
    assert_eq!(open().unwrap_err(), "E_BUNDLE_PATH");
    fs::remove_file(&extra).unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/hostname", &extra).unwrap();
        assert_eq!(open().unwrap_err(), "E_BUNDLE_PATH");
        fs::remove_file(&extra).unwrap();
    }

    let tone = bundle.root().join("assets/tone.wav");
    fs::write(&tone, [9, 1, 2, 3]).unwrap();
    assert_eq!(open().unwrap_err(), "E_BUNDLE_HASH");
    fs::remove_file(&tone).unwrap();
    assert_eq!(open().unwrap_err(), "E_BUNDLE_INCOMPLETE");
}

#[test]
fn manifest_rules_have_specific_codes() {
    let dir = Dir::new();
    bundle(&dir);
    edited(&dir, true, |_| {}).unwrap();
    edited(&dir, true, |m| m["name"] = json!("other")).unwrap();
    type Edit = fn(&mut Value);
    let cases: [(&str, Edit); 12] = [
        ("E_BUNDLE_VERSION", |m| m["manifest_version"] = json!(2)),
        ("E_BUNDLE_MANIFEST", |m| m["name"] = json!("")),
        ("E_BUNDLE_MANIFEST", |m| m["version"] = json!("one")),
        ("E_BUNDLE_MANIFEST", |m| m["nodes"] = json!([])),
        ("E_BUNDLE_MANIFEST", |m| {
            m["nodes"] = json!([{"name": "a"}, {"name": "b"}]);
        }),
        ("E_BUNDLE_MANIFEST", |m| m["entry"] = json!("source/none")),
        ("E_BUNDLE_MANIFEST", |m| m["surprise"] = json!(1)),
        ("E_BUNDLE_HASH", |m| m["content_hash"] = json!("abc")),
        ("E_BUNDLE_SIGNATURE", |m| m["signature"] = json!({})),
        ("E_BUNDLE_PATH", |m| {
            m["entries"][0]["path"] = json!("../escape");
        }),
        ("E_BUNDLE_LIMIT", |m| {
            m["entries"][0]["size"] = json!(256u64 * 1024 * 1024 + 1);
        }),
        ("E_BUNDLE_LIMIT", |m| {
            let entry = m["entries"][0].clone();
            m["entries"] = Value::Array(vec![entry; 4097]);
        }),
    ];
    for (code, edit) in cases {
        assert_eq!(edited(&dir, code != "E_BUNDLE_HASH", edit), Err(code));
    }
    // Without a matching hash, any edit is an alteration.
    assert_eq!(
        edited(&dir, false, |m| m["name"] = json!("other")),
        Err("E_BUNDLE_HASH")
    );
}

#[test]
fn unsafe_and_colliding_paths_are_rejected() {
    for path in [
        "",
        "/etc/passwd",
        "../secret",
        "assets/../../secret",
        "assets//tone.wav",
        "assets/",
        "./show.fugue",
        "assets\\tone.wav",
        "assets/tone.wav\0",
        MANIFEST_PATH,
        &"a/".repeat(300),
        &"a".repeat(256),
    ] {
        assert_eq!(
            check_path(path).unwrap_err().code,
            "E_BUNDLE_PATH",
            "{path}"
        );
    }
    check_path("assets/fixtures/spot 1.gdtf").unwrap();

    let dir = Dir::new();
    bundle(&dir);
    for clash in ["assets/TONE.wav", "assets/tone.wav/inner"] {
        let result = edited(&dir, true, |m| {
            let mut entry = m["entries"][0].clone();
            entry["path"] = json!(clash);
            m["entries"].as_array_mut().unwrap().insert(0, entry);
            m["entries"]
                .as_array_mut()
                .unwrap()
                .sort_by_key(|entry| entry["path"].as_str().unwrap().to_owned());
        });
        assert_eq!(result, Err("E_BUNDLE_PATH"), "{clash}");
    }
}
