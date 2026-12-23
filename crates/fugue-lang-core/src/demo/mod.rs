//! Milestone-4 demo fixture and child process.
//!
//! The library builds the audio/lighting graph shared by the parent test and
//! the child node. The child binary drains committed sACN effects and sends
//! them over UDP; the integration test renders audio locally and verifies the
//! received lighting levels.

pub mod fixture;
pub mod scheduled;
