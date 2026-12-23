//! OSC 1.0 codec and bounded UDP adapters.
//!
//! The codec covers the M4 subset: messages with `i32`, `f32`, `f64`, string,
//! blob and `T`/`F`/`N`/`I` arguments, and nested bundles with timetags. Address
//! matching is exact; there is no pattern-expansion engine. UDP is transport
//! only: listeners decode on a worker thread and forward bounded events.

mod codec;
mod udp;

pub use codec::{
    MAX_PACKET_SIZE, decode_packet, decode_packet_with_limit, encode_packet,
    encode_packet_with_limit,
};
pub use udp::{OscDiagnostic, OscEvent, OscListener, OscListenerConfig, OscSender, OscStats};

use std::fmt;

/// One OSC message. Addresses are literal strings; [`OscMessage::matches`] is
/// exact equality.
#[derive(Clone, Debug, PartialEq)]
pub struct OscMessage {
    pub address: String,
    pub args: Vec<OscArg>,
}

impl OscMessage {
    pub fn new(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            args: Vec::new(),
        }
    }

    pub fn with_arg(mut self, arg: OscArg) -> Self {
        self.args.push(arg);
        self
    }

    pub fn push_arg(&mut self, arg: OscArg) {
        self.args.push(arg);
    }

    pub fn matches(&self, address: &str) -> bool {
        self.address == address
    }

    pub fn arg(&self, index: usize) -> Option<&OscArg> {
        self.args.get(index)
    }

    pub fn as_i32(&self, index: usize) -> Option<i32> {
        self.arg(index).and_then(OscArg::as_i32)
    }

    pub fn as_f32(&self, index: usize) -> Option<f32> {
        self.arg(index).and_then(OscArg::as_f32)
    }

    pub fn as_f64(&self, index: usize) -> Option<f64> {
        self.arg(index).and_then(OscArg::as_f64)
    }

    pub fn as_str(&self, index: usize) -> Option<&str> {
        self.arg(index).and_then(OscArg::as_str)
    }

    pub fn as_blob(&self, index: usize) -> Option<&[u8]> {
        self.arg(index).and_then(OscArg::as_blob)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OscArg {
    Int(i32),
    Float(f32),
    Double(f64),
    String(String),
    Blob(Vec<u8>),
    Bool(bool),
    Nil,
    Impulse,
}

impl OscArg {
    pub fn type_tag(&self) -> char {
        match self {
            OscArg::Int(_) => 'i',
            OscArg::Float(_) => 'f',
            OscArg::Double(_) => 'd',
            OscArg::String(_) => 's',
            OscArg::Blob(_) => 'b',
            OscArg::Bool(true) => 'T',
            OscArg::Bool(false) => 'F',
            OscArg::Nil => 'N',
            OscArg::Impulse => 'I',
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            OscArg::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        match self {
            OscArg::Float(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            OscArg::Double(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            OscArg::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_blob(&self) -> Option<&[u8]> {
        match self {
            OscArg::Blob(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            OscArg::Bool(value) => Some(*value),
            _ => None,
        }
    }
}

/// OSC 1.0 NTP-style 64-bit timetag. M4 records it; it does not schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OscTimetag(pub u64);

impl OscTimetag {
    pub const IMMEDIATE: Self = Self(0);

    pub fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn is_immediate(self) -> bool {
        self.0 == 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OscBundle {
    pub timetag: OscTimetag,
    pub packets: Vec<OscPacket>,
}

impl OscBundle {
    pub fn new(timetag: OscTimetag) -> Self {
        Self {
            timetag,
            packets: Vec::new(),
        }
    }

    pub fn with_packet(mut self, packet: OscPacket) -> Self {
        self.packets.push(packet);
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OscPacket {
    Message(OscMessage),
    Bundle(OscBundle),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OscError {
    Io(String),
    InvalidAddress(String),
    UnsupportedType(char),
    PacketTooLarge { len: usize, max: usize },
    InvalidConfig(String),
    Malformed(String),
    Encode(String),
}

impl fmt::Display for OscError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OscError::Io(message) => write!(f, "osc io: {message}"),
            OscError::InvalidAddress(message) => write!(f, "invalid osc address: {message}"),
            OscError::UnsupportedType(tag) => write!(f, "unsupported osc type tag `{tag}`"),
            OscError::PacketTooLarge { len, max } => {
                write!(f, "osc packet is {len} bytes; limit is {max}")
            }
            OscError::InvalidConfig(message) => write!(f, "invalid osc config: {message}"),
            OscError::Malformed(message) => write!(f, "malformed osc packet: {message}"),
            OscError::Encode(message) => write!(f, "osc encode: {message}"),
        }
    }
}

impl std::error::Error for OscError {}

impl From<std::io::Error> for OscError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}
