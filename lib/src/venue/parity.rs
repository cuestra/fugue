use super::*;

fn fixture(n: usize) -> (Production, Venue, Deployment, Observed) {
    let mut p = Production {
        id: "show".into(),
        version: "1".into(),
        roles: vec![],
    };
    let mut v = Venue {
        id: "house".into(),
        version: "2".into(),
        nodes: vec![Node {
            id: "desk".into(),
            capabilities: vec![],
        }],
        devices: vec![],
        routes: vec![],
    };
    let mut d = Deployment {
        production: p.id.clone(),
        production_version: p.version.clone(),
        venue: v.id.clone(),
        venue_version: v.version.clone(),
        bindings: vec![],
        release: "hold".into(),
    };
    let mut o = Observed {
        venue: v.id.clone(),
        devices: vec![],
    };
    for i in 0..n {
        let id = format!("spot{i}");
        let kind = "fixture".to_string();
        let capabilities = vec!["pan".to_string()];
        p.roles.push(Role {
            id: id.clone(),
            kind: kind.clone(),
            requirements: capabilities.clone(),
        });
        d.bindings.push(Binding {
            role: id.clone(),
            resource: id.clone(),
            capabilities: vec![],
        });
        v.devices.push(Device {
            id: id.clone(),
            kind: kind.clone(),
            endpoint: id.clone(),
            profile: Some(AssetRef::new("Gdtf", "spot.gdtf")),
            mode: "Standard".into(),
            universe: (i / 32 + 1) as u16,
            address: (i % 32 * 16 + 1) as u16,
            limits: Some(Limits {
                min_pan: 0.,
                max_pan: 1.,
                min_tilt: 0.,
                max_tilt: 1.,
            }),
            pin: String::new(),
            hardware_address: String::new(),
            capabilities: capabilities.clone(),
        });
        o.devices.push(ObservedDevice {
            id: id.clone(),
            kind,
            endpoint: id,
            capabilities,
        });
    }
    (p, v, d, o)
}

#[test]
fn reference_diagnostics() {
    let (p, v, mut d, mut o) = fixture(2);
    let g = Graph::new("show");
    assert_eq!(oracle::resolve(&p, &g, &v, None).unwrap().bindings.len(), 2);
    d.bindings[1].resource = "spot0".into();
    d.bindings[1].capabilities.push("zoom".into());
    assert_eq!(
        oracle::resolve(&p, &g, &v, Some(&d)).unwrap_err(),
        vec![
            error(
                "E_VENUE_DUPLICATE_RESOURCE",
                "venue resource `spot0` is bound to more than one role"
            ),
            error(
                "E_VENUE_CAPABILITY",
                "resource `spot0` lacks binding capability `zoom` for role `spot1`"
            )
        ]
    );
    o.devices.remove(0);
    assert_eq!(
        oracle::compare_observed(&v, &o),
        vec![error(
            "E_VENUE_OBSERVED_MISSING",
            "configured device `spot0` was not observed"
        )]
    );
}

#[test]
#[ignore = "manual release benchmark"]
fn venue_timings() {
    use std::{hint::black_box, time::Instant};
    fn measure<T>(mut f: impl FnMut() -> T) -> std::time::Duration {
        let t = Instant::now();
        for _ in 0..20 {
            black_box(f());
        }
        t.elapsed() / 20
    }
    println!("cold {:?}", measure(|| VenuePolicy::load().unwrap()));
    let mut policy = VenuePolicy::load().unwrap();
    for n in [0, 8, 100, 500, 1000] {
        let (p, v, d, o) = fixture(n);
        let g = Graph::new("show");
        let baseline = measure(|| {
            (
                oracle::resolve(&p, &g, &v, Some(&d)).unwrap(),
                oracle::compare_observed(&v, &o),
            )
        });
        let validation = measure(|| policy.validate_inventory(&v, &p).unwrap());
        let resolve = measure(|| policy.resolve(&p, &g, &v, Some(&d)).unwrap());
        let compare = measure(|| policy.compare_observed(&v, &o).unwrap());
        println!(
            "{n} reference combined {baseline:?}, validation {validation:?}, resolve {resolve:?}, compare {compare:?}"
        );
    }
}
#[test]
fn inventory_parity() {
    let mut policy = VenuePolicy::load().unwrap();
    let (mut p, mut v, _, _) = fixture(2);
    assert_eq!(
        policy.validate_inventory(&v, &p).unwrap(),
        oracle::validate_common(&v, &p)
    );
    v.nodes.push(v.nodes[0].clone());
    v.devices[1].id = "spot0".into();
    v.devices[0].endpoint = " ".into();
    v.devices[0].limits.as_mut().unwrap().min_pan = 2.;
    v.routes.push(Route {
        from: "desk".into(),
        to: "?".into(),
        protocol: " ".into(),
    });
    p.roles[0].kind = "".into();
    p.roles[1].id = "spot0".into();
    assert_eq!(
        policy.validate_inventory(&v, &p).unwrap(),
        oracle::validate_common(&v, &p)
    );
}

#[test]
fn resolution_parity() {
    let mut policy = VenuePolicy::load().unwrap();
    let (mut p, v, mut d, _) = fixture(3);
    let g = Graph::new("show");
    let mut check = |p: &Production, d: Option<&Deployment>| {
        assert_eq!(policy.resolve(p, &g, &v, d), oracle::resolve(p, &g, &v, d))
    };
    check(&p, None);
    check(&p, Some(&d));
    d.bindings[1].resource = "spot0".into();
    d.bindings[1].capabilities.push("zoom".into());
    d.bindings[2].resource = "missing".into();
    d.release = "bad".into();
    d.production_version = "2".into();
    d.venue = "other".into();
    p.roles[0].kind = "audio".into();
    p.roles[0].requirements.push("tilt".into());
    check(&p, Some(&d));
    d.bindings.remove(2);
    d.bindings.push(d.bindings[0].clone());
    d.bindings
        .last_mut()
        .unwrap()
        .capabilities
        .push("ignored".into());
    check(&p, Some(&d));
}

#[test]
fn deterministic_scaling() {
    use fugue_lang_core::compiler::pure::EvalLimits;
    let g = Graph::new("show");
    for n in [0, 8, 100, 500, 1000] {
        let (p, v, d, o) = fixture(n);
        let mut policy = VenuePolicy::load().unwrap().with_limits(EvalLimits {
            max_steps: 2000 + 400 * n,
            max_bytes: 65536 + 20000 * n,
            ..Default::default()
        });
        let expected = oracle::resolve(&p, &g, &v, Some(&d)).unwrap();
        for _ in 0..2 {
            assert_eq!(policy.resolve(&p, &g, &v, Some(&d)).unwrap(), expected);
            assert_eq!(
                policy.compare_observed(&v, &o).unwrap(),
                oracle::compare_observed(&v, &o)
            );
        }
        assert_eq!(
            policy.resolve(&p, &g, &v, None),
            oracle::resolve(&p, &g, &v, None)
        );
    }
}

#[test]
fn observed_parity() {
    let mut policy = VenuePolicy::load().unwrap();
    let (_, mut v, _, mut o) = fixture(3);
    v.devices[0].capabilities.push("tilt".into());
    o.devices[0].capabilities = vec!["tilt".into(), "pan".into(), "pan".into()];
    assert!(policy.compare_observed(&v, &o).unwrap().is_empty());
    o.venue = "other".into();
    o.devices[0].kind = "audio".into();
    o.devices[0].endpoint = "wrong".into();
    o.devices[0].capabilities.clear();
    o.devices[1].id = "unknown".into();
    o.devices.push(o.devices[0].clone());
    let before = v.clone();
    assert_eq!(
        policy.compare_observed(&v, &o).unwrap(),
        oracle::compare_observed(&v, &o)
    );
    assert_eq!(v, before);
}

#[test]
fn registry_changes_and_failures() {
    use fugue_lang_core::compiler::{PackageRegistry, pure::EvalLimits};
    let mut r = PackageRegistry::stdlib();
    assert!(VenuePolicy::from_registry(&r).is_err());
    let (p, v, d, _) = fixture(2);
    let g = Graph::new("show");
    let changed = policy::venue_source()
        .replace("string.trim(role.kind) == \"\"", "role.kind == \"fixture\"");
    r.register_source_package("venue", &changed).unwrap();
    let mut policy = VenuePolicy::from_registry(&r).unwrap();
    assert_eq!(
        policy.resolve(&p, &g, &v, Some(&d)).unwrap_err()[0].code,
        "E_VENUE_ROLE"
    );
    for source in [
        policy::venue_source().replace("fn compare_observed(", "fn renamed("),
        policy::venue_source().replace("record Node {", "record Node { extra: String;"),
    ] {
        r.register_source_package("venue", &source).unwrap();
        assert!(VenuePolicy::from_registry(&r).is_err());
    }
    let mut limited = VenuePolicy::load().unwrap().with_limits(EvalLimits {
        max_steps: 1,
        ..Default::default()
    });
    let errors = limited.resolve(&p, &g, &v, Some(&d)).unwrap_err();
    assert_eq!(errors[0].code, "E_VENUE_POLICY");
    assert!(errors[0].message.contains("E_PURE_BUDGET"));
    let malformed = policy::venue_source().replace("bindings: bindings;", "bindings: [];");
    r.register_source_package("venue", &malformed).unwrap();
    let mut policy = VenuePolicy::from_registry(&r).unwrap();
    assert_eq!(
        policy.resolve(&p, &g, &v, Some(&d)).unwrap_err()[0].code,
        "E_VENUE_POLICY"
    );
}
