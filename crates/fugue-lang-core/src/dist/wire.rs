//! Bounded binary codec for control frames.
//!
//! The format is intentionally boring: a length, a four-byte magic, a protocol
//! version, a frame kind and little-endian fields. Strings are length-prefixed
//! UTF-8. Every length is checked against the remaining input and
//! [`MAX_FRAME`], so a malformed peer cannot make the decoder allocate or
//! panic. The QUIC carrier will put these bytes on a reliable stream; the
//! in-memory link carries decoded frames and the tests exercise the codec
//! directly.

use crate::clock::ClockHealth;
use crate::ir::{Duration, EdgeId, Endpoint, Epoch, NodeName, Tag, Value};
use crate::runtime::RemoteUpdate;

use crate::dist::protocol::{ClockReport, Envelope, Frame, LifecycleStage, PeerId};

pub const MAGIC: [u8; 4] = *b"FUGU";
pub const PROTOCOL_VERSION: u8 = 2;
pub const MAX_FRAME: usize = 64 * 1024;
const MAX_ENVELOPE: usize = MAX_FRAME + 512;

const HEADER_LEN: usize = 4 + MAGIC.len() + 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WireError {
    Empty,
    Oversized { len: usize, max: usize },
    LengthMismatch { declared: usize, actual: usize },
    BadMagic([u8; 4]),
    BadVersion(u8),
    Truncated,
    TrailingBytes { remaining: usize },
    BadBool(u8),
    BadValueTag(u8),
    BadUpdateTag(u8),
    BadFrameKind(u8),
    BadUtf8,
    BadOptionTag(u8),
    BadPeerTag(u8),
    BadClockHealth(u8),
    BadLifecycleStage(u8),
    TooManyItems(u32),
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WireError::Empty => f.write_str("frame is empty"),
            WireError::Oversized { len, max } => {
                write!(f, "frame is {len} bytes, over the {max}-byte bound")
            }
            WireError::LengthMismatch { declared, actual } => {
                write!(f, "frame declares {declared} bytes but has {actual}")
            }
            WireError::BadMagic(magic) => write!(f, "bad frame magic {magic:?}"),
            WireError::BadVersion(version) => {
                write!(f, "unsupported protocol version {version}")
            }
            WireError::Truncated => f.write_str("frame is truncated"),
            WireError::TrailingBytes { remaining } => {
                write!(f, "frame has {remaining} trailing bytes")
            }
            WireError::BadBool(value) => write!(f, "invalid boolean byte {value}"),
            WireError::BadValueTag(tag) => write!(f, "unknown value tag {tag}"),
            WireError::BadUpdateTag(tag) => write!(f, "unknown update tag {tag}"),
            WireError::BadFrameKind(kind) => write!(f, "unknown frame kind {kind}"),
            WireError::BadUtf8 => f.write_str("string is not valid UTF-8"),
            WireError::BadOptionTag(tag) => write!(f, "invalid option tag {tag}"),
            WireError::BadPeerTag(tag) => write!(f, "unknown peer tag {tag}"),
            WireError::BadClockHealth(value) => write!(f, "unknown clock health {value}"),
            WireError::BadLifecycleStage(value) => write!(f, "unknown lifecycle stage {value}"),
            WireError::TooManyItems(count) => write!(f, "implausible item count {count}"),
        }
    }
}

impl std::error::Error for WireError {}

/// Encode a frame with its length prefix, magic and version.
pub fn encode(frame: &Frame) -> Result<Vec<u8>, WireError> {
    let mut payload = Encoder::default();
    match frame {
        Frame::Begin {
            epoch,
            tag,
            initial,
            writes,
        } => {
            payload.u8(0);
            payload.epoch(*epoch);
            payload.tag(*tag);
            payload.bool(*initial);
            payload.u32(writes.len() as u32);
            for (endpoint, value) in writes {
                payload.endpoint(endpoint);
                payload.value(value);
            }
        }
        Frame::Provisional {
            epoch,
            tag,
            edge,
            sequence,
            update,
        } => {
            payload.u8(1);
            payload.epoch(*epoch);
            payload.tag(*tag);
            payload.edge(edge);
            payload.u64(*sequence);
            payload.update(update);
        }
        Frame::Ready { epoch, tag }
        | Frame::Commit { epoch, tag }
        | Frame::Committed { epoch, tag } => {
            payload.u8(match frame {
                Frame::Ready { .. } => 2,
                Frame::Commit { .. } => 3,
                Frame::Committed { .. } => 4,
                _ => unreachable!(),
            });
            payload.epoch(*epoch);
            payload.tag(*tag);
        }
        Frame::Abort { epoch, tag, reason } => {
            payload.u8(5);
            payload.epoch(*epoch);
            payload.tag(*tag);
            payload.string(reason);
        }
        Frame::Fault { epoch, tag, reason } => {
            payload.u8(6);
            payload.epoch(*epoch);
            match tag {
                Some(tag) => {
                    payload.u8(1);
                    payload.tag(*tag);
                }
                None => payload.u8(0),
            }
            payload.string(reason);
        }
        Frame::Latest {
            epoch,
            tag,
            edge,
            sequence,
            value,
        } => {
            payload.u8(7);
            payload.epoch(*epoch);
            payload.tag(*tag);
            payload.edge(edge);
            payload.u64(*sequence);
            payload.value(value);
        }
        Frame::Prepare { epoch, revision } => {
            payload.u8(9);
            payload.epoch(*epoch);
            payload.u64(*revision);
        }
        Frame::Prepared {
            epoch,
            revision,
            clock,
        } => {
            payload.u8(10);
            payload.epoch(*epoch);
            payload.u64(*revision);
            payload.clock(*clock);
        }
        Frame::Arm { epoch } => {
            payload.u8(11);
            payload.epoch(*epoch);
        }
        Frame::Armed { epoch, clock } => {
            payload.u8(12);
            payload.epoch(*epoch);
            payload.clock(*clock);
        }
        Frame::Start { epoch, at_show_ns } => {
            payload.u8(13);
            payload.epoch(*epoch);
            payload.i64(*at_show_ns);
        }
        Frame::Started {
            epoch,
            requested_show_ns,
            actual_show_ns,
            local_ns,
            uncertainty_ns,
            clock,
        } => {
            payload.u8(14);
            payload.epoch(*epoch);
            payload.i64(*requested_show_ns);
            payload.i64(*actual_show_ns);
            payload.i64(*local_ns);
            payload.i64(*uncertainty_ns);
            payload.clock(*clock);
        }
        Frame::Stop { epoch, reason } => {
            payload.u8(15);
            payload.epoch(*epoch);
            payload.string(reason);
        }
        Frame::Stopped { epoch } => {
            payload.u8(16);
            payload.epoch(*epoch);
        }
        Frame::LifecycleError {
            epoch,
            stage,
            reason,
        } => {
            payload.u8(17);
            payload.epoch(*epoch);
            payload.lifecycle_stage(*stage);
            payload.string(reason);
        }
        Frame::Hello {
            protocol,
            epoch,
            node,
            revision,
        } => {
            payload.u8(8);
            payload.u8(*protocol);
            payload.epoch(*epoch);
            payload.string(node.as_str());
            payload.u64(*revision);
        }
    }

    let total = HEADER_LEN
        .checked_add(payload.bytes.len())
        .ok_or(WireError::Oversized {
            len: usize::MAX,
            max: MAX_FRAME,
        })?;
    if total > MAX_FRAME {
        return Err(WireError::Oversized {
            len: total,
            max: MAX_FRAME,
        });
    }

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&MAGIC);
    out.push(PROTOCOL_VERSION);
    out.extend_from_slice(&payload.bytes);
    Ok(out)
}

/// Decode one complete frame. Trailing bytes are rejected.
pub fn decode(bytes: &[u8]) -> Result<Frame, WireError> {
    if bytes.is_empty() {
        return Err(WireError::Empty);
    }
    if bytes.len() > MAX_FRAME {
        return Err(WireError::Oversized {
            len: bytes.len(),
            max: MAX_FRAME,
        });
    }
    if bytes.len() < HEADER_LEN {
        return Err(WireError::Truncated);
    }
    let declared = u32::from_le_bytes(bytes[0..4].try_into().expect("four bytes")) as usize;
    if declared != bytes.len() {
        return Err(WireError::LengthMismatch {
            declared,
            actual: bytes.len(),
        });
    }
    let magic: [u8; 4] = bytes[4..8].try_into().expect("four bytes");
    if magic != MAGIC {
        return Err(WireError::BadMagic(magic));
    }
    let version = bytes[8];
    if version != PROTOCOL_VERSION {
        return Err(WireError::BadVersion(version));
    }

    let mut decoder = Decoder::new(&bytes[HEADER_LEN..]);
    let kind = decoder.u8()?;
    let frame = match kind {
        0 => {
            let epoch = decoder.epoch()?;
            let tag = decoder.tag()?;
            let initial = decoder.bool()?;
            let count = decoder.u32()?;
            if count as usize > decoder.remaining() / 9 {
                return Err(WireError::TooManyItems(count));
            }
            let mut writes = Vec::with_capacity(count as usize);
            for _ in 0..count {
                writes.push((decoder.endpoint()?, decoder.value()?));
            }
            Frame::Begin {
                epoch,
                tag,
                initial,
                writes,
            }
        }
        1 => Frame::Provisional {
            epoch: decoder.epoch()?,
            tag: decoder.tag()?,
            edge: decoder.edge()?,
            sequence: decoder.u64()?,
            update: decoder.update()?,
        },
        2 => Frame::Ready {
            epoch: decoder.epoch()?,
            tag: decoder.tag()?,
        },
        3 => Frame::Commit {
            epoch: decoder.epoch()?,
            tag: decoder.tag()?,
        },
        4 => Frame::Committed {
            epoch: decoder.epoch()?,
            tag: decoder.tag()?,
        },
        5 => Frame::Abort {
            epoch: decoder.epoch()?,
            tag: decoder.tag()?,
            reason: decoder.string()?,
        },
        6 => {
            let epoch = decoder.epoch()?;
            let tag = match decoder.u8()? {
                0 => None,
                1 => Some(decoder.tag()?),
                other => return Err(WireError::BadOptionTag(other)),
            };
            Frame::Fault {
                epoch,
                tag,
                reason: decoder.string()?,
            }
        }
        7 => Frame::Latest {
            epoch: decoder.epoch()?,
            tag: decoder.tag()?,
            edge: decoder.edge()?,
            sequence: decoder.u64()?,
            value: decoder.value()?,
        },
        8 => Frame::Hello {
            protocol: decoder.u8()?,
            epoch: decoder.epoch()?,
            node: NodeName::new(decoder.string()?),
            revision: decoder.u64()?,
        },
        9 => Frame::Prepare {
            epoch: decoder.epoch()?,
            revision: decoder.u64()?,
        },
        10 => Frame::Prepared {
            epoch: decoder.epoch()?,
            revision: decoder.u64()?,
            clock: decoder.clock()?,
        },
        11 => Frame::Arm {
            epoch: decoder.epoch()?,
        },
        12 => Frame::Armed {
            epoch: decoder.epoch()?,
            clock: decoder.clock()?,
        },
        13 => Frame::Start {
            epoch: decoder.epoch()?,
            at_show_ns: decoder.i64()?,
        },
        14 => Frame::Started {
            epoch: decoder.epoch()?,
            requested_show_ns: decoder.i64()?,
            actual_show_ns: decoder.i64()?,
            local_ns: decoder.i64()?,
            uncertainty_ns: decoder.i64()?,
            clock: decoder.clock()?,
        },
        15 => Frame::Stop {
            epoch: decoder.epoch()?,
            reason: decoder.string()?,
        },
        16 => Frame::Stopped {
            epoch: decoder.epoch()?,
        },
        17 => Frame::LifecycleError {
            epoch: decoder.epoch()?,
            stage: decoder.lifecycle_stage()?,
            reason: decoder.string()?,
        },
        other => return Err(WireError::BadFrameKind(other)),
    };

    if decoder.remaining() != 0 {
        return Err(WireError::TrailingBytes {
            remaining: decoder.remaining(),
        });
    }
    Ok(frame)
}

/// Encode an envelope (routing plus frame) for a stream carrier.
pub fn encode_envelope(envelope: &Envelope) -> Result<Vec<u8>, WireError> {
    let frame = encode(&envelope.frame)?;
    let mut body = Encoder::default();
    body.peer(&envelope.from);
    body.peer(&envelope.to);
    body.bytes.extend_from_slice(&frame);

    let total = HEADER_LEN
        .checked_add(body.bytes.len())
        .ok_or(WireError::Oversized {
            len: usize::MAX,
            max: MAX_ENVELOPE,
        })?;
    if total > MAX_ENVELOPE {
        return Err(WireError::Oversized {
            len: total,
            max: MAX_ENVELOPE,
        });
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&MAGIC);
    out.push(PROTOCOL_VERSION);
    out.extend_from_slice(&body.bytes);
    Ok(out)
}

/// Decode one complete envelope. Trailing bytes are rejected.
pub fn decode_envelope(bytes: &[u8]) -> Result<Envelope, WireError> {
    if bytes.is_empty() {
        return Err(WireError::Empty);
    }
    if bytes.len() > MAX_ENVELOPE {
        return Err(WireError::Oversized {
            len: bytes.len(),
            max: MAX_ENVELOPE,
        });
    }
    if bytes.len() < HEADER_LEN {
        return Err(WireError::Truncated);
    }
    let declared = u32::from_le_bytes(bytes[0..4].try_into().expect("four bytes")) as usize;
    if declared != bytes.len() {
        return Err(WireError::LengthMismatch {
            declared,
            actual: bytes.len(),
        });
    }
    let magic: [u8; 4] = bytes[4..8].try_into().expect("four bytes");
    if magic != MAGIC {
        return Err(WireError::BadMagic(magic));
    }
    let version = bytes[8];
    if version != PROTOCOL_VERSION {
        return Err(WireError::BadVersion(version));
    }

    let mut decoder = Decoder::new(&bytes[HEADER_LEN..]);
    let from = decoder.peer()?;
    let to = decoder.peer()?;
    let frame_start = HEADER_LEN + decoder.pos;
    if frame_start >= bytes.len() {
        return Err(WireError::Truncated);
    }
    let frame = decode(&bytes[frame_start..])?;
    Ok(Envelope::new(from, to, frame))
}

#[derive(Default)]
struct Encoder {
    bytes: Vec<u8>,
}

impl Encoder {
    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn bool(&mut self, value: bool) {
        self.u8(u8::from(value));
    }

    fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn i64(&mut self, value: i64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn string(&mut self, value: &str) {
        self.u32(value.len() as u32);
        self.bytes.extend_from_slice(value.as_bytes());
    }

    fn epoch(&mut self, epoch: Epoch) {
        self.u64(epoch.0);
    }

    fn tag(&mut self, tag: Tag) {
        self.epoch(tag.epoch);
        self.i64(tag.logical_ns);
        self.u32(tag.microstep);
    }

    fn clock(&mut self, clock: ClockReport) {
        self.u8(match clock.health {
            ClockHealth::Healthy => 0,
            ClockHealth::Degraded => 1,
            ClockHealth::Invalid => 2,
        });
        self.i64(clock.offset_ns);
        self.i64(clock.uncertainty_ns);
    }

    fn lifecycle_stage(&mut self, stage: LifecycleStage) {
        self.u8(match stage {
            LifecycleStage::Prepare => 0,
            LifecycleStage::Arm => 1,
            LifecycleStage::Start => 2,
            LifecycleStage::Stop => 3,
        });
    }

    fn endpoint(&mut self, endpoint: &Endpoint) {
        self.string(endpoint.operator.as_str());
        self.string(&endpoint.port);
    }

    fn edge(&mut self, edge: &EdgeId) {
        self.string(edge.as_str());
    }

    fn peer(&mut self, peer: &PeerId) {
        match peer {
            PeerId::Coordinator => self.u8(0),
            PeerId::Node(node) => {
                self.u8(1);
                self.string(node.as_str());
            }
        }
    }

    fn value(&mut self, value: &Value) {
        match value {
            Value::Unit => self.u8(0),
            Value::Bool(value) => {
                self.u8(1);
                self.bool(*value);
            }
            Value::I64(value) => {
                self.u8(2);
                self.i64(*value);
            }
            Value::F64(value) => {
                self.u8(3);
                self.u64(value.to_bits());
            }
            Value::String(value) => {
                self.u8(4);
                self.string(value);
            }
            Value::Duration(value) => {
                self.u8(5);
                self.i64(value.as_nanos());
            }
        }
    }

    fn update(&mut self, update: &RemoteUpdate) {
        match update {
            RemoteUpdate::Absent => self.u8(0),
            RemoteUpdate::NoChange => self.u8(1),
            RemoteUpdate::Value(value) => {
                self.u8(2);
                self.value(value);
            }
        }
    }
}

struct Decoder<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], WireError> {
        if len > self.remaining() {
            return Err(WireError::Truncated);
        }
        let start = self.pos;
        self.pos += len;
        Ok(&self.bytes[start..start + len])
    }

    fn u8(&mut self) -> Result<u8, WireError> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> Result<bool, WireError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(WireError::BadBool(other)),
        }
    }

    fn u32(&mut self) -> Result<u32, WireError> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn u64(&mut self) -> Result<u64, WireError> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    fn i64(&mut self) -> Result<i64, WireError> {
        Ok(i64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    fn string(&mut self) -> Result<String, WireError> {
        let len = self.u32()? as usize;
        if len > MAX_FRAME || len > self.remaining() {
            return Err(WireError::Truncated);
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| WireError::BadUtf8)
    }

    fn clock(&mut self) -> Result<ClockReport, WireError> {
        let health = match self.u8()? {
            0 => ClockHealth::Healthy,
            1 => ClockHealth::Degraded,
            2 => ClockHealth::Invalid,
            other => return Err(WireError::BadClockHealth(other)),
        };
        Ok(ClockReport {
            health,
            offset_ns: self.i64()?,
            uncertainty_ns: self.i64()?,
        })
    }

    fn lifecycle_stage(&mut self) -> Result<LifecycleStage, WireError> {
        match self.u8()? {
            0 => Ok(LifecycleStage::Prepare),
            1 => Ok(LifecycleStage::Arm),
            2 => Ok(LifecycleStage::Start),
            3 => Ok(LifecycleStage::Stop),
            other => Err(WireError::BadLifecycleStage(other)),
        }
    }

    fn epoch(&mut self) -> Result<Epoch, WireError> {
        Ok(Epoch(self.u64()?))
    }

    fn tag(&mut self) -> Result<Tag, WireError> {
        Ok(Tag::new(self.epoch()?, self.i64()?, self.u32()?))
    }

    fn endpoint(&mut self) -> Result<Endpoint, WireError> {
        Ok(Endpoint::new(self.string()?, self.string()?))
    }

    fn edge(&mut self) -> Result<EdgeId, WireError> {
        Ok(EdgeId::new(self.string()?))
    }

    fn peer(&mut self) -> Result<PeerId, WireError> {
        Ok(match self.u8()? {
            0 => PeerId::Coordinator,
            1 => PeerId::Node(NodeName::new(self.string()?)),
            other => return Err(WireError::BadPeerTag(other)),
        })
    }

    fn value(&mut self) -> Result<Value, WireError> {
        Ok(match self.u8()? {
            0 => Value::Unit,
            1 => Value::Bool(self.bool()?),
            2 => Value::I64(self.i64()?),
            3 => Value::F64(f64::from_bits(self.u64()?)),
            4 => Value::String(self.string()?),
            5 => Value::Duration(Duration::from_nanos(self.i64()?)),
            other => return Err(WireError::BadValueTag(other)),
        })
    }

    fn update(&mut self) -> Result<RemoteUpdate, WireError> {
        Ok(match self.u8()? {
            0 => RemoteUpdate::Absent,
            1 => RemoteUpdate::NoChange,
            2 => RemoteUpdate::Value(self.value()?),
            other => return Err(WireError::BadUpdateTag(other)),
        })
    }
}
