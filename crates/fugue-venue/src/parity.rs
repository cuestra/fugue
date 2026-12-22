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
            profile: AssetRef::new("Gdtf", "spot.gdtf"),
            mode: "Standard".into(),
            universe: (i / 32 + 1) as u16,
            address: (i % 32 * 16 + 1) as u16,
            limits: Limits {
                min_pan: 0.,
                max_pan: 1.,
                min_tilt: 0.,
                max_tilt: 1.,
            },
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
    for n in [0, 8, 100, 500, 1000] {
        let (p, v, d, o) = fixture(n);
        let g = Graph::new("show");
        let start = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(oracle::resolve(&p, &g, &v, Some(&d)).unwrap());
            std::hint::black_box(oracle::compare_observed(&v, &o));
        }
        println!("{n} reference resolve + compare {:?}", start.elapsed() / 20);
    }
}
