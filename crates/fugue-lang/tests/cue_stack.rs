//! Package-defined cue table integration coverage for module parameters.

use fugue_lang_core::compiler::{PackageRegistry, compile_with_packages};
use fugue_lang_core::ir::{Endpoint, Value};
use fugue_lang_core::runtime::Executor;

const THEATRE_CUES_SOURCE: &str = r#"
record Look {
    wash: F64;
    footlights: F64;
    red: F64;
    green: F64;
    blue: F64;
}

record Cue {
    id: I64;
    label: String;
    look: Look;
    finale: Bool = false;
}

const BLACKOUT: Look = Look {
    wash: 0.0;
    footlights: 0.0;
    red: 0.0;
    green: 0.0;
    blue: 0.0;
};

fn fallback_cue() -> Cue {
    Cue { id: 0; label: ""; look: BLACKOUT; finale: false; }
}

fn cue_at(cues: List<Cue>, index: I64) -> Cue {
    let found = list.get(cues, index);
    if option.is_some(found) { option.value(found) } else { fallback_cue() }
}

fn look_at(cues: List<Cue>, index: I64) -> Look {
    let selected = cue_at(cues, index);
    selected.look
}

fn wash_of(cues: List<Cue>, index: I64) -> F64 { let look = look_at(cues, index); look.wash }
fn footlights_of(cues: List<Cue>, index: I64) -> F64 { let look = look_at(cues, index); look.footlights }
fn red_of(cues: List<Cue>, index: I64) -> F64 { let look = look_at(cues, index); look.red }
fn green_of(cues: List<Cue>, index: I64) -> F64 { let look = look_at(cues, index); look.green }
fn blue_of(cues: List<Cue>, index: I64) -> F64 { let look = look_at(cues, index); look.blue }
fn is_finale(cues: List<Cue>, index: I64) -> Bool {
    let selected = cue_at(cues, index);
    selected.finale
}

fn next_index(cues: List<Cue>, current: I64) -> I64 {
    let last = list.length(cues) - 1;
    if last <= 0 { 0 } else if current >= last { 1 } else { current + 1 }
}

fn previous_index(current: I64) -> I64 {
    if current <= 1 { 0 } else { current - 1 }
}

module TheatreCues(cues: List<Cue>) {
    input next_cue: Event<Unit>;
    input previous_cue: Event<Unit>;
    input blackout: Event<Unit>;

    state cue_index: I64 = 0;
    state wash_level: F64 = wash_of(cues, 0);
    state footlight_level: F64 = footlights_of(cues, 0);
    state backdrop_red: F64 = red_of(cues, 0);
    state backdrop_green: F64 = green_of(cues, 0);
    state backdrop_blue: F64 = blue_of(cues, 0);

    output cue_out: Signal<I64>;
    output wash_out: Signal<F64>;
    output footlight_out: Signal<F64>;
    output red_out: Signal<F64>;
    output green_out: Signal<F64>;
    output blue_out: Signal<F64>;
    output finale_cue: Event<F64>;

    cue_out <- cue_index;
    wash_out <- wash_level;
    footlight_out <- footlight_level;
    red_out <- backdrop_red;
    green_out <- backdrop_green;
    blue_out <- backdrop_blue;

    event finale: Event<F64> = host::event();
    finale_cue <- finale;

    on next_cue {
        let next = next_index(cues, cue_index);
        let look = look_at(cues, next);
        cue_index.emit(next);
        wash_level.emit(look.wash);
        footlight_level.emit(look.footlights);
        backdrop_red.emit(look.red);
        backdrop_green.emit(look.green);
        backdrop_blue.emit(look.blue);
        if is_finale(cues, next) {
            finale.emit(1.0);
        }
    }

    on previous_cue {
        let previous = previous_index(cue_index);
        let look = look_at(cues, previous);
        cue_index.emit(previous);
        wash_level.emit(look.wash);
        footlight_level.emit(look.footlights);
        backdrop_red.emit(look.red);
        backdrop_green.emit(look.green);
        backdrop_blue.emit(look.blue);
    }

    on blackout {
        let look = look_at(cues, 0);
        cue_index.emit(0);
        wash_level.emit(look.wash);
        footlight_level.emit(look.footlights);
        backdrop_red.emit(look.red);
        backdrop_green.emit(look.green);
        backdrop_blue.emit(look.blue);
    }
}
"#;

fn registry() -> PackageRegistry {
    let mut packages = PackageRegistry::stdlib();
    packages
        .register_source_package("theatre_cues", THEATRE_CUES_SOURCE)
        .expect("register theatre cues package");
    packages
}

fn compile_show() -> fugue_lang_core::ir::Graph {
    let source = r#"
import theatre_cues;

const LOOKS: List<theatre_cues::Cue> = [
    theatre_cues::Cue {
        id: 0;
        label: "preshow";
        look: theatre_cues::Look { wash: 0.05; footlights: 0.0; red: 0.0; green: 0.0; blue: 0.0; };
    },
    theatre_cues::Cue {
        id: 1;
        label: "curtain";
        look: theatre_cues::Look { wash: 0.45; footlights: 0.25; red: 0.18; green: 0.22; blue: 0.35; };
    },
    theatre_cues::Cue {
        id: 2;
        label: "warm";
        look: theatre_cues::Look { wash: 0.35; footlights: 0.55; red: 0.85; green: 0.45; blue: 0.12; };
    },
    theatre_cues::Cue {
        id: 3;
        label: "storm";
        look: theatre_cues::Look { wash: 0.15; footlights: 0.35; red: 0.12; green: 0.22; blue: 0.85; };
    },
    theatre_cues::Cue {
        id: 4;
        label: "finale";
        finale: true;
        look: theatre_cues::Look { wash: 1.0; footlights: 0.85; red: 1.0; green: 0.82; blue: 0.35; };
    },
];

event next_cue: Event<Unit> = host::event();
event previous_cue: Event<Unit> = host::event();
event blackout: Event<Unit> = host::event();

let show = theatre_cues::TheatreCues {
    cues: LOOKS;
    next_cue: next_cue;
    previous_cue: previous_cue;
    blackout: blackout;
};

signal finale_seen: Signal<F64> = 0.0;
on show.finale_cue {
    finale_seen.emit(1.0);
}
"#;
    let output = compile_with_packages(
        "cue-stack",
        source,
        &fugue_lang_core::demo::fixture::registry(),
        &registry(),
    );
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    output.graph.expect("compiled cue stack")
}

#[test]
fn cue_stack_walks_the_whole_table_and_wraps() {
    let graph = compile_show();
    let runtime = fugue_lang_core::demo::fixture::registry();
    let next = Endpoint::new("next_cue", "out");
    let previous = Endpoint::new("previous_cue", "out");
    let blackout = Endpoint::new("blackout", "out");
    let expected = [
        (0, 0.05, 0.0, 0.0, 0.0, 0.0),
        (1, 0.45, 0.25, 0.18, 0.22, 0.35),
        (2, 0.35, 0.55, 0.85, 0.45, 0.12),
        (3, 0.15, 0.35, 0.12, 0.22, 0.85),
        (4, 1.0, 0.85, 1.0, 0.82, 0.35),
    ];
    let endpoints = [
        Endpoint::new("show__cue_index", "out"),
        Endpoint::new("show__wash_level", "out"),
        Endpoint::new("show__footlight_level", "out"),
        Endpoint::new("show__backdrop_red", "out"),
        Endpoint::new("show__backdrop_green", "out"),
        Endpoint::new("show__backdrop_blue", "out"),
        Endpoint::new("finale_seen", "out"),
    ];
    let mut exec = Executor::new(graph, &runtime).expect("executor");
    for endpoint in &endpoints {
        exec.observe(endpoint).unwrap();
    }
    exec.start().unwrap();

    let assert_look =
        |exec: &Executor, cue: i64, wash: f64, footlights: f64, red: f64, green: f64, blue: f64| {
            assert_eq!(exec.latest(&endpoints[0]), Some(&Value::I64(cue)));
            assert_eq!(exec.latest(&endpoints[1]), Some(&Value::F64(wash)));
            assert_eq!(exec.latest(&endpoints[2]), Some(&Value::F64(footlights)));
            assert_eq!(exec.latest(&endpoints[3]), Some(&Value::F64(red)));
            assert_eq!(exec.latest(&endpoints[4]), Some(&Value::F64(green)));
            assert_eq!(exec.latest(&endpoints[5]), Some(&Value::F64(blue)));
        };

    let (cue, wash, footlights, red, green, blue) = expected[0];
    assert_look(&exec, cue, wash, footlights, red, green, blue);

    for (step, &(cue, wash, footlights, red, green, blue)) in expected.iter().enumerate().skip(1) {
        exec.emit(&next, ()).unwrap();
        assert_look(&exec, cue, wash, footlights, red, green, blue);
        if step < 4 {
            assert_eq!(exec.latest(&endpoints[6]), Some(&Value::F64(0.0)));
        }
    }
    assert_eq!(exec.latest(&endpoints[6]), Some(&Value::F64(1.0)));

    // Next wraps from the finale back to cue 1.
    exec.emit(&next, ()).unwrap();
    let (cue, wash, footlights, red, green, blue) = expected[1];
    assert_look(&exec, cue, wash, footlights, red, green, blue);

    // Previous steps back to preshow and stays there.
    exec.emit(&previous, ()).unwrap();
    let (cue, wash, footlights, red, green, blue) = expected[0];
    assert_look(&exec, cue, wash, footlights, red, green, blue);

    // Move forward and blackout returns to cue 0.
    exec.emit(&next, ()).unwrap();
    exec.emit(&blackout, ()).unwrap();
    assert_look(&exec, cue, wash, footlights, red, green, blue);
}
