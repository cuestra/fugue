//! Fugue language and execution engine.
//!
//! The modules in this crate were previously published as separate crates.
//! They form the core graph IR, pure evaluator, compiler, runtime,
//! distribution, I/O, media, bundle and demo layers.
//!
//! On `wasm32-unknown-unknown` the native QUIC distribution, UDP I/O and demo
//! modules are omitted; the compiler, IR, pure evaluator, runtime, SDK, media,
//! clock, spatial and bundle modules remain available.

extern crate self as fugue_lang_core;

pub mod bundle;
pub mod clock;
pub mod compiler;
#[cfg(not(target_arch = "wasm32"))]
pub mod demo;
#[cfg(not(target_arch = "wasm32"))]
pub mod dist;
#[cfg(not(target_arch = "wasm32"))]
pub mod io;
pub mod ir;
pub mod media;
pub mod pure;
pub mod runtime;
pub mod sdk;
pub mod spatial;
