//! Frame codec round-trips and rejects malformed bytes.

use fugue_lang_core::dist::protocol::{ClockReport, LifecycleStage};
use fugue_lang_core::dist::wire::{MAX_FRAME, decode, encode};
use fugue_lang_core::dist::{Envelope, Frame, PeerId, WireError, decode_envelope, encode_envelope};
use fugue_lang_core::ir::{Duration, EdgeId, Endpoint, Epoch, NodeName, Tag, Value};
use fugue_lang_core::runtime::RemoteUpdate;

fn epoch() -> Epoch {
    Epoch(0)
}

fn tag() -> Tag {
    Tag::new(epoch(), 1_000_000_000, 3)
}

fn endpoint() -> Endpoint {
    Endpoint::new("rms", "energy")
}

#[test]
fn every_frame_variant_round_trips() {
    let frames = vec![
        Frame::Begin {
            epoch: epoch(),
            tag: tag(),
            initial: false,
            writes: vec![
                (endpoint(), Value::F64(0.5)),
                (
                    Endpoint::new("cue", "go"),
                    Value::String("finale ⏱".to_owned()),
                ),
            ],
        },
        Frame::Begin {
            epoch: epoch(),
            tag: Tag::start(epoch()),
            initial: true,
            writes: Vec::new(),
        },
        Frame::Provisional {
            epoch: epoch(),
            tag: tag(),
            edge: EdgeId::new("e1"),
            sequence: 42,
            update: RemoteUpdate::Value(Value::Duration(Duration::from_micros(250))),
        },
        Frame::Provisional {
            epoch: epoch(),
            tag: tag(),
            edge: EdgeId::new("e2"),
            sequence: 7,
            update: RemoteUpdate::NoChange,
        },
        Frame::Provisional {
            epoch: epoch(),
            tag: tag(),
            edge: EdgeId::new("e3"),
            sequence: 8,
            update: RemoteUpdate::Absent,
        },
        Frame::Ready {
            epoch: epoch(),
            tag: tag(),
        },
        Frame::Commit {
            epoch: epoch(),
            tag: tag(),
        },
        Frame::Committed {
            epoch: epoch(),
            tag: tag(),
        },
        Frame::Abort {
            epoch: epoch(),
            tag: tag(),
            reason: "clock lost".to_owned(),
        },
        Frame::Fault {
            epoch: epoch(),
            tag: Some(tag()),
            reason: "operator fault".to_owned(),
        },
        Frame::Fault {
            epoch: epoch(),
            tag: None,
            reason: "before begin".to_owned(),
        },
        Frame::Latest {
            epoch: epoch(),
            tag: tag(),
            edge: EdgeId::new("telemetry"),
            sequence: 99,
            value: Value::I64(-12),
        },
        Frame::Prepare {
            epoch: epoch(),
            revision: 0xfeed_face,
        },
        Frame::Prepared {
            epoch: epoch(),
            revision: 0xfeed_face,
            clock: ClockReport {
                health: fugue_lang_core::clock::ClockHealth::Degraded,
                offset_ns: -12,
                uncertainty_ns: 250,
            },
        },
        Frame::Arm { epoch: epoch() },
        Frame::Armed {
            epoch: epoch(),
            clock: ClockReport::healthy(),
        },
        Frame::Start {
            epoch: epoch(),
            at_show_ns: 5_000_000,
        },
        Frame::Started {
            epoch: epoch(),
            requested_show_ns: 5_000_000,
            actual_show_ns: 5_100_000,
            local_ns: 99,
            uncertainty_ns: 300,
            clock: ClockReport::healthy(),
        },
        Frame::Stop {
            epoch: epoch(),
            reason: "show end".to_owned(),
        },
        Frame::Stopped { epoch: epoch() },
        Frame::LifecycleError {
            epoch: epoch(),
            stage: LifecycleStage::Start,
            reason: "late".to_owned(),
        },
        Frame::Hello {
            protocol: 2,
            epoch: epoch(),
            node: NodeName::new("A"),
            revision: 0x1234_5678_9abc_def0,
        },
    ];

    for frame in frames {
        let bytes = encode(&frame).expect("frame is within the bound");
        assert_eq!(decode(&bytes).unwrap(), frame);
    }
}

#[test]
fn malformed_frames_are_rejected() {
    let frame = Frame::Latest {
        epoch: epoch(),
        tag: tag(),
        edge: EdgeId::new("e1"),
        sequence: 1,
        value: Value::Unit,
    };
    let bytes = encode(&frame).unwrap();

    assert_eq!(decode(&[]), Err(WireError::Empty));

    let mut bad = bytes.clone();
    bad[4] = b'X';
    assert!(matches!(decode(&bad), Err(WireError::BadMagic(_))));

    let mut bad = bytes.clone();
    bad[8] = 99;
    assert_eq!(decode(&bad), Err(WireError::BadVersion(99)));

    let mut bad = bytes.clone();
    bad[0] ^= 0xff;
    assert!(matches!(
        decode(&bad),
        Err(WireError::LengthMismatch { .. })
    ));

    let mut bad = bytes.clone();
    bad.pop();
    let len = bad.len() as u32;
    bad[0..4].copy_from_slice(&len.to_le_bytes());
    assert!(matches!(decode(&bad), Err(WireError::Truncated)));

    let mut bad = bytes.clone();
    bad.push(0);
    let len = bad.len() as u32;
    bad[0..4].copy_from_slice(&len.to_le_bytes());
    assert!(matches!(decode(&bad), Err(WireError::TrailingBytes { .. })));

    let mut bad = bytes;
    let kind_offset = 4 + 4 + 1;
    bad[kind_offset] = 250;
    assert_eq!(decode(&bad), Err(WireError::BadFrameKind(250)));

    let mut oversized = vec![0u8; MAX_FRAME + 1];
    let len = oversized.len() as u32;
    oversized[0..4].copy_from_slice(&len.to_le_bytes());
    assert!(matches!(
        decode(&oversized),
        Err(WireError::Oversized { .. })
    ));
}

#[test]
fn envelopes_round_trip() {
    let frames = [
        Frame::Begin {
            epoch: epoch(),
            tag: Tag::start(epoch()),
            initial: true,
            writes: Vec::new(),
        },
        Frame::Ready {
            epoch: epoch(),
            tag: tag(),
        },
        Frame::Fault {
            epoch: epoch(),
            tag: None,
            reason: "gone".to_owned(),
        },
    ];
    let envelopes = [
        Envelope::new(
            PeerId::Coordinator,
            PeerId::Node(NodeName::new("B")),
            frames[0].clone(),
        ),
        Envelope::new(
            PeerId::Node(NodeName::new("B")),
            PeerId::Coordinator,
            frames[1].clone(),
        ),
        Envelope::new(
            PeerId::Node(NodeName::new("A")),
            PeerId::Node(NodeName::new("B")),
            frames[2].clone(),
        ),
    ];
    for envelope in envelopes {
        let bytes = encode_envelope(&envelope).unwrap();
        assert_eq!(decode_envelope(&bytes).unwrap(), envelope);
    }
}

#[test]
fn a_bad_value_tag_is_rejected() {
    let frame = Frame::Latest {
        epoch: epoch(),
        tag: tag(),
        edge: EdgeId::new("e1"),
        sequence: 1,
        value: Value::Unit,
    };
    let mut bytes = encode(&frame).unwrap();
    // The value tag is the final byte for Unit.
    *bytes.last_mut().unwrap() = 200;
    assert_eq!(decode(&bytes), Err(WireError::BadValueTag(200)));
}
