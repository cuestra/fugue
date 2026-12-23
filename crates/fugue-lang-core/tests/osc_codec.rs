//! OSC 1.0 codec round-trips and malformed-input checks.

use fugue_lang_core::io::{
    OscArg, OscBundle, OscError, OscMessage, OscPacket, OscTimetag, decode_packet,
    decode_packet_with_limit, encode_packet, encode_packet_with_limit,
};

fn message() -> OscMessage {
    OscMessage::new("/audio/play")
        .with_arg(OscArg::Int(-7))
        .with_arg(OscArg::Float(0.25))
        .with_arg(OscArg::Double(1.5))
        .with_arg(OscArg::String("hello".to_owned()))
        .with_arg(OscArg::Blob(vec![1, 2, 3, 4, 5]))
        .with_arg(OscArg::Bool(true))
        .with_arg(OscArg::Bool(false))
        .with_arg(OscArg::Nil)
        .with_arg(OscArg::Impulse)
}

#[test]
fn messages_round_trip_all_supported_arguments() {
    let packet = OscPacket::Message(message());
    let bytes = encode_packet(&packet).unwrap();
    let decoded = decode_packet(&bytes).unwrap();
    assert_eq!(decoded, packet);
}

#[test]
fn nested_bundles_keep_their_timetags_and_packets() {
    let inner = OscPacket::Bundle(
        OscBundle::new(OscTimetag(42)).with_packet(OscPacket::Message(OscMessage::new("/inner"))),
    );
    let outer = OscPacket::Bundle(
        OscBundle::new(OscTimetag::IMMEDIATE)
            .with_packet(OscPacket::Message(message()))
            .with_packet(inner),
    );

    let bytes = encode_packet(&outer).unwrap();
    let decoded = decode_packet(&bytes).unwrap();
    assert_eq!(decoded, outer);
    let OscPacket::Bundle(bundle) = decoded else {
        panic!("expected a bundle");
    };
    assert!(bundle.timetag.is_immediate());
    assert_eq!(bundle.packets.len(), 2);
}

#[test]
fn matching_is_exact_and_does_not_expand_patterns() {
    let message = OscMessage::new("/audio/play");
    assert!(message.matches("/audio/play"));
    assert!(!message.matches("/audio/pl"));
    assert!(!message.matches("/audio/*"));
    assert!(!message.matches("/audio/play/extra"));

    let pattern = OscMessage::new("/audio/*");
    assert!(!pattern.matches("/audio/gain"));
    assert!(pattern.matches("/audio/*"));
}

#[test]
fn invalid_addresses_and_nul_strings_are_refused() {
    assert!(matches!(
        encode_packet(&OscPacket::Message(OscMessage::new("audio/play"))),
        Err(OscError::InvalidAddress(_))
    ));
    assert!(
        encode_packet(&OscPacket::Message(
            OscMessage::new("/x").with_arg(OscArg::String("a\0b".to_owned()))
        ))
        .is_err()
    );
}

#[test]
fn malformed_packets_are_rejected() {
    assert!(decode_packet(&[]).is_err());
    assert!(decode_packet(b"not-an-osc-message").is_err());
    assert!(decode_packet(b"#bundle\0").is_err());
    assert!(decode_packet(&[b'/', 0, b',', b'z', 0, 0, 0, 0]).is_err());
}

#[test]
fn the_packet_limit_is_enforced_before_and_after_encoding() {
    let packet = OscPacket::Message(message());
    let bytes = encode_packet(&packet).unwrap();
    assert!(matches!(
        decode_packet_with_limit(&bytes, bytes.len() - 1),
        Err(OscError::PacketTooLarge { .. })
    ));
    assert!(matches!(
        encode_packet_with_limit(&packet, 8),
        Err(OscError::PacketTooLarge { .. })
    ));
}
