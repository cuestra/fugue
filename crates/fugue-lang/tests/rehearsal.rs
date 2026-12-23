//! Host integration through the source package loader.

use std::collections::BTreeMap;
use std::path::PathBuf;

use fugue_lang::packages::{PackageOptions, load};
use fugue_lang_library::rehearsal::{
    EntryPreset, FreshVirtualAdapter, FuguePolicy, SignalValue, compatibility, oracle,
    reconcile_live, restore_virtual,
};

fn registry() -> fugue_lang_core::compiler::PackageRegistry {
    let source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib/fugue/rehearsal/preset.fugue");
    load(
        source.to_str().expect("package path is UTF-8"),
        &PackageOptions::default(),
    )
    .expect("load source packages")
}

fn preset() -> EntryPreset {
    EntryPreset {
        id: "opening".to_owned(),
        production: "show".to_owned(),
        production_version: "1".to_owned(),
        venue: "house".to_owned(),
        venue_version: "2".to_owned(),
        cue: "cue-1".to_owned(),
        timeline_ns: 5.0,
        signals: vec![SignalValue {
            port: "level.out".to_owned(),
            value: 0.5,
        }],
        virtual_only: true,
    }
}

#[test]
fn package_loader_host_invokes_all_three_rehearsal_exports() {
    let registry = registry();
    assert!(registry.has_package("rehearsal"));
    let policy = FuguePolicy::from_registry(&registry, "rehearsal").unwrap();
    let preset = preset();

    let expected_compatibility = oracle::compatibility(&preset, "show", "1", "house", "2");
    assert_eq!(
        policy.compatibility(&preset, "show", "1", "house", "2"),
        expected_compatibility
    );
    assert_eq!(
        compatibility(&preset, "show", "1", "house", "2"),
        expected_compatibility
    );
    let expected_restore = oracle::restore_virtual(&preset, "show", "1", "house", "2");
    assert_eq!(
        policy.restore_virtual(&preset, "show", "1", "house", "2"),
        expected_restore
    );
    assert_eq!(
        restore_virtual(&preset, "show", "1", "house", "2"),
        expected_restore
    );
    let current = BTreeMap::from([("level.out".to_owned(), 0.25)]);
    let expected_live = oracle::reconcile_live(&preset, "show", "1", "house", "2", &current);
    assert_eq!(
        policy
            .reconcile_live(&preset, "show", "1", "house", "2", &current)
            .unwrap(),
        expected_live
    );
    assert_eq!(
        reconcile_live(&preset, "show", "1", "house", "2", &current),
        expected_live
    );

    let mut adapter = FreshVirtualAdapter::new();
    let state = policy
        .restore_virtual_into(&preset, "show", "1", "house", "2", &mut adapter)
        .unwrap();
    assert_eq!(adapter.state(), Some(&state));
    assert_eq!(state.signals.get("level.out"), Some(&0.5));
    assert_eq!(current.get("level.out"), Some(&0.25));
}
