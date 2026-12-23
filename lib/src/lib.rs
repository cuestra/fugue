//! Fugue standard and domain libraries.
//!
//! This crate bundles the `lib/fugue` source packages and exposes the native
//! domain adapters and policy modules (GDTF, lighting, scenes, simulation,
//! presence, UI, venues, validators, scripts and rehearsal).

pub mod gdtf;
pub mod lighting;
pub mod presence;
pub mod rehearsal;
pub mod scene;
pub mod script;
pub mod sim;
pub mod stdlib;
pub mod ui;
pub mod ui_web;
pub mod validators;
pub mod venue;
