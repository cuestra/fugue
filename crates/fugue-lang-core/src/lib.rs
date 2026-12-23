//! Fugue language and execution engine.
//!
//! The modules in this crate were previously published as separate crates.
//! They form the core graph IR, pure evaluator, compiler, runtime,
//! distribution, I/O, media, bundle and demo layers.

extern crate self as fugue_lang_core;

pub mod bundle;
pub mod clock;
pub mod compiler;
pub mod demo;
pub mod dist;
pub mod io;
pub mod ir;
pub mod media;
pub mod pure;
pub mod runtime;
pub mod sdk;
pub mod spatial;
