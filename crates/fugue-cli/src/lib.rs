//! Compatibility re-exports; the reusable host lives in `fugue-host`.

pub use fugue_host::{
    Host, builtin_registry, lsp, packages, run_builtin, semver_native, session, ui_server,
};
