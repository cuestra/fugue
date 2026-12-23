//! UDP loopback and bounded-listener checks.

use std::time::Duration;

use fugue_lang_core::io::{
    OscArg, OscBundle, OscError, OscEvent, OscListener, OscListenerConfig, OscMessage, OscPacket,
    OscSender, OscTimetag,
};

const WAIT: Duration = Duration::from_secs(2);

#[test]
fn messages_reach_a_loopback_listener() {
    let listener = OscListener::bind("127.0.0.1:0").unwrap();
    let sender = OscSender::new(listener.local_addr()).unwrap();

    sender
        .send_message(&OscMessage::new("/audio/play"))
        .unwrap();
    sender
        .send_message(&OscMessage::new("/audio/gain").with_arg(OscArg::Float(0.75)))
        .unwrap();

    let mut addresses = Vec::new();
    for _ in 0..2 {
        match listener.recv_timeout(WAIT).unwrap() {
            OscEvent::Packet(OscPacket::Message(message)) => {
                addresses.push(message.address.clone());
                if message.matches("/audio/gain") {
                    assert_eq!(message.as_f32(0), Some(0.75));
                }
            }
            other => panic!("expected a message, got {other:?}"),
        }
    }
    assert_eq!(addresses, ["/audio/play", "/audio/gain"]);
    assert!(listener.stats().decoded >= 2);
}

#[test]
fn a_bundle_survives_the_udp_round_trip() {
    let listener = OscListener::bind("127.0.0.1:0").unwrap();
    let sender = OscSender::new(listener.local_addr()).unwrap();
    let bundle = OscPacket::Bundle(OscBundle::new(OscTimetag(123)).with_packet(
        OscPacket::Message(OscMessage::new("/audio/play").with_arg(OscArg::Int(4))),
    ));

    sender.send(&bundle).unwrap();
    let received = listener.recv_timeout(WAIT).unwrap();
    assert_eq!(received, OscEvent::Packet(bundle));
}

#[test]
fn malformed_datagrams_produce_a_diagnostic() {
    let listener = OscListener::bind("127.0.0.1:0").unwrap();
    let sender = OscSender::new(listener.local_addr()).unwrap();

    sender.send_raw(b"not an osc message").unwrap();
    match listener.recv_timeout(WAIT).unwrap() {
        OscEvent::Diagnostic(diagnostic) => {
            assert!(matches!(
                diagnostic.error,
                OscError::Malformed(_) | OscError::InvalidAddress(_)
            ));
        }
        other => panic!("expected a diagnostic, got {other:?}"),
    }
    assert_eq!(listener.stats().malformed, 1);
}

#[test]
fn oversized_datagrams_are_dropped_with_a_diagnostic() {
    let listener = OscListener::bind_with_config(
        "127.0.0.1:0",
        OscListenerConfig {
            channel_capacity: 4,
            max_packet_size: 8,
            read_timeout: Duration::from_millis(10),
        },
    )
    .unwrap();
    let sender = OscSender::new(listener.local_addr()).unwrap();

    sender.send_raw(&[0u8; 32]).unwrap();
    match listener.recv_timeout(WAIT).unwrap() {
        OscEvent::Diagnostic(diagnostic) => {
            assert!(matches!(
                diagnostic.error,
                OscError::PacketTooLarge { max: 8, .. }
            ));
        }
        other => panic!("expected a diagnostic, got {other:?}"),
    }
    assert_eq!(listener.stats().oversized, 1);
}

#[test]
fn shutdown_stops_the_worker_without_waiting_for_a_packet() {
    let listener = OscListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr();
    listener.shutdown();
    assert!(address.port() != 0);
}
