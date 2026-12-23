//! sACN UDP loopback and receiver validation checks.

use std::net::UdpSocket;
use std::time::Duration;

use fugue_lang_core::io::{
    SACN_PACKET_SIZE, SacnError, SacnLevel, SacnPacket, SacnReceiver, SacnSender,
};

const WAIT: Duration = Duration::from_secs(2);
const CID: [u8; 16] = [0x42; 16];

#[test]
fn a_packet_crosses_a_unicast_loopback_socket() {
    let mut receiver = SacnReceiver::bind("127.0.0.1:0").unwrap();
    let sender = SacnSender::new(receiver.local_addr().unwrap(), CID, "fugue-test").unwrap();
    let mut packet = SacnPacket::new(CID, "fugue-test", 7)
        .with_priority(120)
        .with_sequence(9);
    packet.set_level(200);

    sender.send(&packet).unwrap();
    let received = receiver.recv_timeout(WAIT).unwrap();
    assert_eq!(received, packet);
    assert_eq!(received.level(), 200);
    assert_eq!(received.channel(1).unwrap(), 200);
}

#[test]
fn level_effects_assign_sequence_numbers_and_one_channel() {
    let mut receiver = SacnReceiver::bind("127.0.0.1:0").unwrap();
    let sender = SacnSender::new(receiver.local_addr().unwrap(), CID, "fugue-test").unwrap();

    sender.send_level(&SacnLevel::new(2, 2, 200, 120)).unwrap();
    let first = receiver.recv_timeout(WAIT).unwrap();
    assert_eq!(first.universe, 2);
    assert_eq!(first.priority, 120);
    assert_eq!(first.sequence, 0);
    assert_eq!(first.channel(2).unwrap(), 200);
    assert_eq!(first.channel(1).unwrap(), 0);

    sender.send_intensity(2, 50).unwrap();
    let second = receiver.recv_timeout(WAIT).unwrap();
    assert_eq!(second.sequence, 1);
    assert_eq!(second.level(), 50);
    assert_eq!(second.priority, 100);
}

#[test]
fn invalid_level_effects_are_refused_before_sending() {
    let receiver = SacnReceiver::bind("127.0.0.1:0").unwrap();
    let sender = SacnSender::new(receiver.local_addr().unwrap(), CID, "fugue-test").unwrap();

    assert!(matches!(
        sender.send_level(&SacnLevel::new(1, 0, 1, 100)),
        Err(SacnError::InvalidChannel(0))
    ));
    assert!(matches!(
        sender.send_level(&SacnLevel::new(1, 1, 1, 201)),
        Err(SacnError::InvalidPriority(201))
    ));
    assert!(matches!(
        sender.send_level(&SacnLevel::new(0, 1, 1, 100)),
        Err(SacnError::InvalidUniverse(0))
    ));
}

#[test]
fn malformed_and_oversized_datagrams_are_rejected_by_the_receiver() {
    let mut receiver = SacnReceiver::bind("127.0.0.1:0").unwrap();
    let raw = UdpSocket::bind("127.0.0.1:0").unwrap();
    let destination = receiver.local_addr().unwrap();

    raw.send_to(b"junk", destination).unwrap();
    assert!(matches!(
        receiver.recv_timeout(WAIT),
        Err(SacnError::Malformed(_))
    ));

    raw.send_to(&vec![0u8; SACN_PACKET_SIZE + 10], destination)
        .unwrap();
    assert!(matches!(
        receiver.recv_timeout(WAIT),
        Err(SacnError::PacketTooLarge { .. })
    ));
}

#[test]
fn a_receiver_timeout_is_explicit() {
    let mut receiver = SacnReceiver::bind("127.0.0.1:0").unwrap();
    assert!(matches!(
        receiver.recv_timeout(Duration::from_millis(20)),
        Err(SacnError::Timeout)
    ));
}
