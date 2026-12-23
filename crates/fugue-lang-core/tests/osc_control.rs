//! OSC host commands drive the audio engine state over a real loopback socket.

use std::time::Duration;

use fugue_lang_core::io::{OscArg, OscEvent, OscListener, OscMessage, OscPacket, OscSender};
use fugue_lang_core::media::{AudioBuffer, AudioFormat, DecodedAudio, DecodedSource, Gain};

#[test]
fn play_gain_and_stop_commands_update_the_audio_engine() {
    let listener = OscListener::bind("127.0.0.1:0").unwrap();
    let sender = OscSender::new(listener.local_addr()).unwrap();

    let decoded = DecodedAudio::new(AudioBuffer::silent(AudioFormat::new(8_000, 1), 8), "test");
    let mut source = DecodedSource::new(&decoded);
    let mut gain = Gain::new(1.0);

    sender
        .send_message(&OscMessage::new("/audio/play"))
        .unwrap();
    sender
        .send_message(&OscMessage::new("/audio/gain").with_arg(OscArg::Float(0.75)))
        .unwrap();
    sender
        .send_message(&OscMessage::new("/audio/stop"))
        .unwrap();

    let mut commands = 0;
    while commands < 3 {
        let OscEvent::Packet(OscPacket::Message(message)) =
            listener.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            continue;
        };
        match message.address.as_str() {
            "/audio/play" => {
                source.play();
                assert!(source.is_playing());
                commands += 1;
            }
            "/audio/gain" => {
                let value = message.as_f32(0).expect("gain takes an f32");
                gain.set_gain(value);
                assert_eq!(gain.gain(), 0.75);
                commands += 1;
            }
            "/audio/stop" => {
                source.stop();
                assert!(!source.is_playing());
                commands += 1;
            }
            _ => {}
        }
    }

    assert!(!source.is_playing());
    assert_eq!(gain.gain(), 0.75);
}
