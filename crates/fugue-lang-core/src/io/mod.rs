//! I/O adapters for Fugue.
//!
//! `osc` is a dependency-free OSC 1.0 codec with bounded UDP listener/sender
//! adapters. The listener runs on a worker thread and forwards decoded packets
//! and diagnostics over a bounded channel; the sender encodes and sends one
//! datagram at a time.
//!
//! `sacn` is the ANSI E1.31 data-packet subset: one 512-slot universe, root,
//! framing and DMP layers, sender/receiver and a single-channel level effect.

pub mod osc;
pub mod sacn;

pub use osc::*;
pub use sacn::{
    SACN_MAX_PACKET_SIZE, SACN_MAX_PRIORITY, SACN_MAX_UNIVERSE, SACN_PACKET_SIZE, SACN_SLOTS,
    SacnError, SacnLevel, SacnPacket, SacnReceiver, SacnSender,
};
pub use sacn::{decode_packet as decode_sacn_packet, encode_packet as encode_sacn_packet};
