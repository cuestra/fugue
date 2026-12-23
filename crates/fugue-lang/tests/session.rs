//! Embeddable session test with in-memory sources only.

use fugue_lang::builtin_registry;
use fugue_lang::session::{MemoryPackage, MemoryProject, SessionError};
use fugue_lang_core::ir::{Duration, Endpoint, Value};
use fugue_lang_core::runtime::TraceCause;

const PACKAGE_MANIFEST: &str = r#"
[package]
name = "guest"
version = "0.1.0"

[exports]
modules = ["presence"]
"#;

const PACKAGE_SOURCE: &str = r#"
module Presence {
    input enter: Event<Unit>;
    input wait: Event<Unit>;
    input leave: Event<Unit>;
    state present: F64 = 0.0;
    state waits: F64 = 0.0;
    output inside: Signal<F64>;
    output waited: Signal<F64>;
    inside <- present;
    waited <- waits;
    on enter { present.emit(1.0); }
    on wait { waits.emit(waits + 1.0); }
    on leave { present.emit(0.0); }
}
"#;

fn project() -> MemoryProject {
    let package = MemoryPackage::directory(
        "packages/guest",
        PACKAGE_MANIFEST,
        [("presence.fugue", PACKAGE_SOURCE)],
    );
    MemoryProject::new(
        "main.fugue",
        r#"
import guest;

event enter: Event<Unit> = host::event();
event wait: Event<Unit> = host::event() capability "guest.wait";
event leave: Event<Unit> = host::event();

let presence = guest::Presence { enter: enter; wait: wait; leave: leave; };
"#,
    )
    .with_package(package)
}

#[test]
fn session_drives_enter_wait_and_leave_without_files_sockets_or_devices() {
    let registry = builtin_registry();
    let modules = fugue_lang::modules(&registry);
    let compiled = project()
        .compile(&registry, &modules)
        .expect("in-memory project compiles");
    assert!(!compiled.has_errors(), "{:?}", compiled.output.diagnostics);

    let inside = Endpoint::new("presence__present", "out");
    let waited = Endpoint::new("presence__waits", "out");

    let mut denied = compiled
        .session(&registry, &[])
        .expect("session without grants");
    denied.start().expect("start denied session");
    let error = denied
        .inject_input("wait", Value::Unit)
        .expect_err("wait requires a capability");
    assert!(
        matches!(error, SessionError::UnauthorizedInput { .. }),
        "{error}"
    );

    let mut session = compiled
        .session(&registry, &["guest.wait".to_owned()])
        .expect("authorized session");
    session.start().expect("start");
    assert_eq!(session.committed(&inside), Some(&Value::F64(0.0)));
    assert_eq!(session.committed(&waited), Some(&Value::F64(0.0)));

    session
        .inject_input("enter", Value::Unit)
        .expect("inject enter");
    assert_eq!(session.committed(&inside), Some(&Value::F64(1.0)));
    let enter_trace = session.drain_trace();
    assert_eq!(enter_trace.len(), 1);
    assert!(
        matches!(
            &enter_trace[0].cause,
            TraceCause::External { endpoint, value }
                if endpoint == &Endpoint::new("enter", "out") && value == &Value::Unit
        ),
        "{enter_trace:?}"
    );

    session
        .inject_input("wait", Value::Unit)
        .expect("inject wait");
    assert_eq!(
        session.advance_by(Duration::from_secs(1)).expect("wait"),
        Duration::from_secs(1)
    );
    assert_eq!(session.committed(&waited), Some(&Value::F64(1.0)));
    let wait_trace = session.drain_trace();
    assert_eq!(wait_trace.len(), 1, "{wait_trace:?}");
    assert!(session.drain_diagnostics().is_empty());
    assert!(session.drain_effects().is_empty());

    session
        .inject_input("leave", Value::Unit)
        .expect("inject leave");
    assert_eq!(session.committed(&inside), Some(&Value::F64(0.0)));
    assert_eq!(session.drain_trace().len(), 1);
    assert!(session.drain_trace().is_empty());

    let values = session.committed_values();
    assert_eq!(values.get(&inside), Some(&Value::F64(0.0)));
    assert_eq!(values.get(&waited), Some(&Value::F64(1.0)));

    session.reset().expect("reset");
    assert_eq!(session.current_instant(), 0);
    assert!(session.committed_values().is_empty());
    session.start().expect("restart");
    assert_eq!(session.committed(&inside), Some(&Value::F64(0.0)));
    assert_eq!(session.committed(&waited), Some(&Value::F64(0.0)));
    assert!(session.drain_trace().is_empty());
}
