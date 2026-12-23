//! sACN / ANSI E1.31 data-packet subset.
//!
//! M4 carries one DMX universe per packet (512 slots, start code zero), with a
//! CID, source name, priority and sequence number. Root, framing and DMP layer
//! lengths are validated exactly. Multicast group management and sync packets
//! are deferred.

mod codec;
mod udp;

pub use codec::{SACN_MAX_PACKET_SIZE, SACN_PACKET_SIZE, decode_packet, encode_packet};
pub use udp::{SacnLevel, SacnReceiver, SacnSender};

use std::fmt;

pub const SACN_MAX_UNIVERSE: u16 = 63_999;
pub const SACN_MAX_PRIORITY: u8 = 200;
pub const SACN_SLOTS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SacnPacket {
    pub cid: [u8; 16],
    pub source_name: String,
    pub priority: u8,
    pub sync_address: u16,
    pub sequence: u8,
    pub options: u8,
    pub universe: u16,
    pub slots: [u8; SACN_SLOTS],
}

impl SacnPacket {
    pub fn new(cid: [u8; 16], source_name: impl Into<String>, universe: u16) -> Self {
        Self {
            cid,
            source_name: source_name.into(),
            priority: 100,
            sync_address: 0,
            sequence: 0,
            options: 0,
            universe,
            slots: [0; SACN_SLOTS],
        }
    }

    pub fn with_priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }

    pub fn with_sequence(mut self, sequence: u8) -> Self {
        self.sequence = sequence;
        self
    }

    pub fn with_options(mut self, options: u8) -> Self {
        self.options = options;
        self
    }

    pub fn with_sync_address(mut self, sync_address: u16) -> Self {
        self.sync_address = sync_address;
        self
    }

    /// Set DMX slot 1 (the usual intensity slot).
    pub fn set_level(&mut self, level: u8) {
        self.slots[0] = level;
    }

    pub fn level(&self) -> u8 {
        self.slots[0]
    }

    /// Set a one-based DMX channel.
    pub fn set_channel(&mut self, channel: u16, level: u8) -> Result<(), SacnError> {
        let index = channel_index(channel)?;
        self.slots[index] = level;
        Ok(())
    }

    pub fn channel(&self, channel: u16) -> Result<u8, SacnError> {
        Ok(self.slots[channel_index(channel)?])
    }

    pub fn validate(&self) -> Result<(), SacnError> {
        validate_source_name(&self.source_name)?;
        if self.priority > SACN_MAX_PRIORITY {
            return Err(SacnError::InvalidPriority(self.priority));
        }
        if self.sync_address != 0 && !(1..=SACN_MAX_UNIVERSE).contains(&self.sync_address) {
            return Err(SacnError::InvalidUniverse(self.sync_address));
        }
        if !(1..=SACN_MAX_UNIVERSE).contains(&self.universe) {
            return Err(SacnError::InvalidUniverse(self.universe));
        }
        if self.options & 0x3f != 0 {
            return Err(SacnError::Malformed(format!(
                "reserved sACN option bits are set: {:#04x}",
                self.options
            )));
        }
        Ok(())
    }
}

fn channel_index(channel: u16) -> Result<usize, SacnError> {
    if !(1..=SACN_SLOTS as u16).contains(&channel) {
        return Err(SacnError::InvalidChannel(channel));
    }
    Ok(channel as usize - 1)
}

pub(crate) fn validate_source_name(source_name: &str) -> Result<(), SacnError> {
    let bytes = source_name.as_bytes();
    if bytes.len() > 63 {
        return Err(SacnError::InvalidSourceName(
            "source name must fit in 63 UTF-8 bytes plus a terminator".to_owned(),
        ));
    }
    if bytes.contains(&0) {
        return Err(SacnError::InvalidSourceName(
            "source name cannot contain a NUL byte".to_owned(),
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SacnError {
    Io(String),
    Timeout,
    PacketTooLarge { len: usize, max: usize },
    InvalidUniverse(u16),
    InvalidChannel(u16),
    InvalidPriority(u8),
    InvalidSourceName(String),
    Malformed(String),
    Encode(String),
}

impl fmt::Display for SacnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SacnError::Io(message) => write!(f, "sacn io: {message}"),
            SacnError::Timeout => f.write_str("sacn receive timed out"),
            SacnError::PacketTooLarge { len, max } => {
                write!(f, "sacn packet is {len} bytes; limit is {max}")
            }
            SacnError::InvalidUniverse(universe) => {
                write!(f, "invalid sACN universe {universe}")
            }
            SacnError::InvalidChannel(channel) => {
                write!(f, "invalid sACN channel {channel}")
            }
            SacnError::InvalidPriority(priority) => {
                write!(
                    f,
                    "invalid sACN priority {priority}; maximum is {SACN_MAX_PRIORITY}"
                )
            }
            SacnError::InvalidSourceName(message) => {
                write!(f, "invalid sACN source name: {message}")
            }
            SacnError::Malformed(message) => write!(f, "malformed sACN packet: {message}"),
            SacnError::Encode(message) => write!(f, "sACN encode: {message}"),
        }
    }
}

impl std::error::Error for SacnError {}

impl From<std::io::Error> for SacnError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}
