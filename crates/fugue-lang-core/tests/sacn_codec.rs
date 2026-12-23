//! sACN/E1.31 data-packet codec checks.

use fugue_lang_core::io::sacn::{
    SACN_PACKET_SIZE, SacnError, SacnPacket, decode_packet, encode_packet,
};

fn packet() -> SacnPacket {
    let mut packet = SacnPacket::new([0x11; 16], "fugue-test", 1)
        .with_priority(150)
        .with_sequence(7)
        .with_sync_address(0)
        .with_options(0);
    packet.set_level(42);
    packet.set_channel(2, 100).unwrap();
    packet
}

#[test]
fn a_data_packet_round_trips_with_all_layers() {
    let packet = packet();
    let bytes = encode_packet(&packet).unwrap();
    assert_eq!(bytes.len(), SACN_PACKET_SIZE);
    assert_eq!(&bytes[..2], &[0x00, 0x10]);
    assert_eq!(&bytes[2..4], &[0x00, 0x00]);
    assert_eq!(&bytes[4..16], b"ASC-E1.17\0\0\0");
    assert_eq!(&bytes[16..18], &[0x72, 0x6e]);
    assert_eq!(&bytes[18..22], &[0x00, 0x00, 0x00, 0x04]);
    assert_eq!(&bytes[22..38], &[0x11; 16]);
    assert_eq!(&bytes[38..40], &[0x72, 0x58]);
    assert_eq!(&bytes[40..44], &[0x00, 0x00, 0x00, 0x02]);
    assert_eq!(bytes[108], 150);
    assert_eq!(bytes[111], 7);
    assert_eq!(&bytes[113..115], &[0x00, 0x01]);
    assert_eq!(&bytes[123..125], &[0x02, 0x01]);
    assert_eq!(bytes[125], 0);
    assert_eq!(bytes[126], 42);
    assert_eq!(bytes[127], 100);

    assert_eq!(decode_packet(&bytes).unwrap(), packet);
}

#[test]
fn universes_priorities_sync_and_source_names_are_validated() {
    for universe in [0, 64_000] {
        let mut bad = packet();
        bad.universe = universe;
        assert!(matches!(
            encode_packet(&bad),
            Err(SacnError::InvalidUniverse(_))
        ));
    }

    let mut bad = packet();
    bad.priority = 201;
    assert!(matches!(
        encode_packet(&bad),
        Err(SacnError::InvalidPriority(201))
    ));

    let mut bad = packet();
    bad.sync_address = 64_000;
    assert!(matches!(
        encode_packet(&bad),
        Err(SacnError::InvalidUniverse(64_000))
    ));

    let mut bad = packet();
    bad.source_name = "x".repeat(64);
    assert!(matches!(
        encode_packet(&bad),
        Err(SacnError::InvalidSourceName(_))
    ));

    let mut bad = packet();
    bad.options = 1;
    assert!(matches!(encode_packet(&bad), Err(SacnError::Malformed(_))));

    assert!(matches!(
        packet().set_channel(0, 1),
        Err(SacnError::InvalidChannel(0))
    ));
    assert!(matches!(
        packet().set_channel(513, 1),
        Err(SacnError::InvalidChannel(513))
    ));
}

#[test]
fn malformed_packets_are_rejected() {
    assert!(decode_packet(&[]).is_err());
    assert!(decode_packet(&[0u8; SACN_PACKET_SIZE - 1]).is_err());
    assert!(matches!(
        decode_packet(&[0u8; SACN_PACKET_SIZE + 1]),
        Err(SacnError::PacketTooLarge { .. })
    ));

    let good = encode_packet(&packet()).unwrap();

    let mut bad = good.clone();
    bad[4] = 0;
    assert!(matches!(decode_packet(&bad), Err(SacnError::Malformed(_))));

    let mut bad = good.clone();
    bad[16] = 0;
    assert!(decode_packet(&bad).is_err());

    let mut bad = good.clone();
    bad[108] = 201;
    assert!(decode_packet(&bad).is_err());

    let mut bad = good.clone();
    bad[112] = 1;
    assert!(decode_packet(&bad).is_err());

    let mut bad = good.clone();
    bad[113..115].copy_from_slice(&0u16.to_be_bytes());
    assert!(decode_packet(&bad).is_err());

    let mut bad = good.clone();
    bad[123..125].copy_from_slice(&0x0202u16.to_be_bytes());
    assert!(decode_packet(&bad).is_err());

    let mut bad = good.clone();
    bad[125] = 1;
    assert!(decode_packet(&bad).is_err());

    let mut bad = good;
    bad[44..108].fill(b'A');
    assert!(decode_packet(&bad).is_err());
}
