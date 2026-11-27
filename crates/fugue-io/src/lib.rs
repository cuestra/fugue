//! I/O adapters for Fugue.
//!
//! `osc` is a dependency-free OSC 1.0 codec with bounded UDP listener/sender
//! adapters. The listener runs on a worker thread and forwards decoded packets
//! and diagnostics over a bounded channel; the sender encodes and sends one
//! datagram at a time. sACN will live beside OSC.

pub mod osc;

pub use osc::*;
