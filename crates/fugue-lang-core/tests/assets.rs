//! The asset store's guarantees: identity is content, reads are verified,
//! corrupt objects are dropped, and pinned objects survive quota pressure.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fugue_lang_core::media::{AssetError, AssetId, AssetManifest, AssetStore};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let counter = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "fugue-media-{}-{name}-{counter}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn identical_bytes_are_one_object() {
    let scratch = Scratch::new("dedup");
    let mut store = AssetStore::open(scratch.path()).unwrap();
    let bytes = vec![7u8; 4_096];

    let first = store.put(&bytes).unwrap();
    let second = store.put(&bytes).unwrap();

    assert_eq!(first, second);
    assert_eq!(store.object_count().unwrap(), 1);
    assert_eq!(store.total_bytes().unwrap(), bytes.len() as u64);

    let asset = store.get(&first).unwrap();
    assert_eq!(asset.byte_size, bytes.len() as u64);
    assert_eq!(store.read(&asset).unwrap(), bytes);
}

#[test]
fn a_corrupt_object_is_detected_and_removed() {
    let scratch = Scratch::new("corrupt");
    let mut store = AssetStore::open(scratch.path()).unwrap();
    let bytes = vec![1u8; 1_024];
    let id = store.put(&bytes).unwrap();
    let path = store.object_path(&id);

    std::fs::write(&path, vec![9u8; 1_024]).unwrap();

    match store.get(&id) {
        Err(AssetError::Corrupt { expected, found }) => {
            assert_eq!(expected, id);
            assert_ne!(found, id, "the error reports what was actually found");
        }
        other => panic!("expected a corrupt error, got {other:?}"),
    }
    assert!(!store.contains(&id), "the corrupt object is removed");
    assert!(matches!(store.get(&id), Err(AssetError::NotFound(_))));
}

#[test]
fn pinning_survives_quota_eviction() {
    let scratch = Scratch::new("quota");
    let mut store = AssetStore::open_with_quota(scratch.path(), Some(200)).unwrap();
    let a = store.put(&[1u8; 100]).unwrap();
    store.pin(&a).unwrap();
    let b = store.put(&[2u8; 100]).unwrap();
    assert_eq!(store.object_count().unwrap(), 2);

    store.set_quota(Some(100)).unwrap();
    let evicted = store.enforce_quota().unwrap();
    assert_eq!(evicted, vec![b]);
    assert!(store.contains(&a));
    assert!(!store.contains(&b));
    assert!(store.get(&a).is_ok());
    assert!(matches!(store.get(&b), Err(AssetError::NotFound(_))));

    match store.put(&[3u8; 150]) {
        Err(AssetError::QuotaExceeded {
            needed,
            quota,
            current,
        }) => {
            assert_eq!((needed, quota, current), (150, 100, 100));
        }
        other => panic!("expected a quota error, got {other:?}"),
    }
    assert_eq!(store.object_count().unwrap(), 1);
}

#[test]
fn a_pin_is_persisted_across_reopen() {
    let scratch = Scratch::new("pin-persist");
    let id = {
        let mut store = AssetStore::open(scratch.path()).unwrap();
        let id = store.put(b"pinned bytes").unwrap();
        store.pin(&id).unwrap();
        id
    };

    let store = AssetStore::open(scratch.path()).unwrap();
    assert!(store.is_pinned(&id));
    assert_eq!(store.pinned_ids().copied().collect::<Vec<_>>(), vec![id]);
}

#[test]
fn the_quota_is_persisted_across_reopen() {
    let scratch = Scratch::new("quota-persist");
    {
        let mut store = AssetStore::open(scratch.path()).unwrap();
        store.set_quota(Some(4_096)).unwrap();
        assert_eq!(store.quota(), Some(4_096));
    }

    let mut store = AssetStore::open(scratch.path()).unwrap();
    assert_eq!(store.quota(), Some(4_096));
    store.set_quota(None).unwrap();
    drop(store);

    let store = AssetStore::open(scratch.path()).unwrap();
    assert_eq!(store.quota(), None);
}

#[test]
fn hex_ids_round_trip_and_reject_junk() {
    let id = AssetId::digest(b"hello");
    assert_eq!(AssetId::from_hex(&id.to_hex()).unwrap(), id);
    assert!(id.to_hex().chars().all(|c| c.is_ascii_hexdigit()));
    assert!(AssetId::from_hex("not-hex").is_err());
    assert!(AssetId::from_hex(&"g".repeat(64)).is_err());
}

#[test]
fn the_digest_is_blake3_of_the_encoded_bytes() {
    // The published BLAKE3 vector for the empty input.
    assert_eq!(
        AssetId::digest(b"").to_hex(),
        "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
    );
}

#[test]
fn manifests_round_trip_and_are_checked_against_the_object() {
    let scratch = Scratch::new("manifest");
    let mut store = AssetStore::open(scratch.path()).unwrap();
    let bytes = b"RIFF-not-really".to_vec();
    let id = store.put(&bytes).unwrap();
    let manifest = AssetManifest::audio(id, "wav", bytes.len() as u64, 48_000, 2, 1_000_000_000);

    store.put_manifest(&manifest).unwrap();
    assert_eq!(store.manifest(&id).unwrap(), Some(manifest.clone()));

    let json = serde_json::to_string(&manifest).unwrap();
    assert!(json.contains(&id.to_hex()));
    let decoded: AssetManifest = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, manifest);

    let wrong = AssetManifest {
        byte_size: 1,
        ..manifest
    };
    assert!(matches!(
        store.put_manifest(&wrong),
        Err(AssetError::Manifest(_))
    ));
}
