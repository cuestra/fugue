//! Milestone-4 demo: local offline audio, OSC commands, a consistent RMS edge
//! over QUIC, and sACN lighting on the child process.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration as StdDuration;

use fugue_lang_core::demo::fixture;
use fugue_lang_core::dist::{CoordinatorHost, QuicPeer, TlsFiles, server_endpoint};
use fugue_lang_core::io::{
    OscArg, OscEvent, OscListener, OscMessage, OscPacket, OscSender, SacnError, SacnReceiver,
};
use fugue_lang_core::ir::{Duration, Epoch, NodeName, Value};
use fugue_lang_core::media::{
    AssetStore, AudioBuffer, AudioFormat, DecodeLimits, OfflineRenderConfig, decode_asset,
    encode_wav, render_offline,
};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use tokio::process::{Child, Command};

const WAIT: StdDuration = StdDuration::from_secs(5);

struct TestPki {
    dir: PathBuf,
    parent: TlsFiles,
}

fn leaf(
    issuer: &Issuer<'_, KeyPair>,
    name: &str,
    server: bool,
) -> Result<(Vec<u8>, Vec<u8>), Box<dyn std::error::Error>> {
    let mut params = CertificateParams::new(vec![if server {
        "localhost".to_owned()
    } else {
        name.to_owned()
    }])?;
    params.distinguished_name.push(DnType::CommonName, name);
    params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = rcgen::date_time_ymd(4096, 1, 1);
    params.key_usages.push(KeyUsagePurpose::DigitalSignature);
    params.extended_key_usages.push(if server {
        ExtendedKeyUsagePurpose::ServerAuth
    } else {
        ExtendedKeyUsagePurpose::ClientAuth
    });
    let key = KeyPair::generate()?;
    let cert = params.signed_by(&key, issuer)?;
    Ok((cert.der().to_vec(), key.serialize_der()))
}

fn pki() -> Result<TestPki, Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!(
        "fugue-demo-pki-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir)?;

    let mut ca_params = CertificateParams::new(Vec::<String>::new())?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    ca_params.not_after = rcgen::date_time_ymd(4096, 1, 1);
    ca_params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let ca_key = KeyPair::generate()?;
    let ca_cert = ca_params.self_signed(&ca_key)?;
    let issuer = Issuer::new(ca_params, ca_key);
    let ca_path = dir.join("ca.der");
    std::fs::write(&ca_path, ca_cert.der())?;

    let (a_cert, a_key) = leaf(&issuer, "A", true)?;
    let (b_cert, b_key) = leaf(&issuer, "B", false)?;
    let a_cert_path = dir.join("a.der");
    let a_key_path = dir.join("a.key");
    let b_cert_path = dir.join("b.der");
    let b_key_path = dir.join("b.key");
    std::fs::write(&a_cert_path, &a_cert)?;
    std::fs::write(&a_key_path, &a_key)?;
    std::fs::write(&b_cert_path, &b_cert)?;
    std::fs::write(&b_key_path, &b_key)?;

    Ok(TestPki {
        dir,
        parent: TlsFiles::from_paths(&ca_path, &a_cert_path, &a_key_path)?,
    })
}

fn spawn_child(
    pki: &TestPki,
    addr: SocketAddr,
    revision: u64,
    sacn: SocketAddr,
) -> std::io::Result<Child> {
    Command::new(env!("CARGO_BIN_EXE_fugue-light-node"))
        .arg("--connect")
        .arg(addr.to_string())
        .arg("--node")
        .arg("B")
        .arg("--expected")
        .arg("A")
        .arg("--ca")
        .arg(pki.dir.join("ca.der"))
        .arg("--cert")
        .arg(pki.dir.join("b.der"))
        .arg("--key")
        .arg(pki.dir.join("b.key"))
        .arg("--sacn")
        .arg(sacn.to_string())
        .arg("--revision")
        .arg(revision.to_string())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
}

fn sine_wav() -> Vec<u8> {
    let format = AudioFormat::new(48_000, 2);
    let frames = 4_800;
    let mut audio = AudioBuffer::silent(format, frames);
    for channel in 0..audio.channels() {
        let samples = audio.channel_mut(channel).unwrap();
        for (frame, sample) in samples.iter_mut().enumerate() {
            let phase = std::f64::consts::TAU * 1_000.0 * frame as f64 / format.sample_rate as f64;
            *sample = 0.5 * phase.sin() as f32;
        }
    }
    encode_wav(&audio).unwrap()
}

fn render_config(gain: f32) -> OfflineRenderConfig {
    OfflineRenderConfig {
        block_frames: 128,
        gain,
        duration_frames: None,
        rms_window_frames: 960,
    }
}

fn read_osc_command(listener: &OscListener) -> OscMessage {
    match listener.recv_timeout(WAIT).unwrap() {
        OscEvent::Packet(OscPacket::Message(message)) => message,
        other => panic!("expected an OSC message, got {other:?}"),
    }
}

fn read_level(receiver: &mut SacnReceiver) -> Result<u8, SacnError> {
    loop {
        let packet = receiver.recv_timeout(WAIT)?;
        if packet.level() > 0 {
            return Ok(packet.level());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audio_and_lighting_run_in_two_processes() -> Result<(), Box<dyn std::error::Error>> {
    let work = std::env::temp_dir().join(format!(
        "fugue-demo-assets-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir_all(&work)?;
    let mut store = AssetStore::open(work.join("assets"))?;
    let wav = sine_wav();
    let id = store.put(&wav)?;
    let decoded = decode_asset(&mut store, &id, &DecodeLimits::default())?;

    let osc_listener = OscListener::bind("127.0.0.1:0")?;
    let osc_sender = OscSender::new(osc_listener.local_addr())?;
    osc_sender.send_message(&OscMessage::new("/audio/play"))?;
    osc_sender.send_message(&OscMessage::new("/audio/gain").with_arg(OscArg::Float(0.5)))?;

    let mut playing = false;
    let mut gain = 1.0f32;
    while !playing || gain != 0.5 {
        let message = read_osc_command(&osc_listener);
        match message.address.as_str() {
            "/audio/play" => playing = true,
            "/audio/gain" => {
                gain = message.as_f32(0).expect("gain is an f32");
            }
            other => panic!("unexpected OSC address {other}"),
        }
    }
    assert!(playing);

    let quiet = render_offline(&decoded, &render_config(gain))?;
    let analytic = 0.5 / 2f64.sqrt();
    assert!(!quiet.audio.is_empty());
    assert!((quiet.overall_rms - analytic * 0.5).abs() < 0.01);
    assert!((quiet.peak - 0.25).abs() < 0.01);

    osc_sender.send_message(&OscMessage::new("/audio/gain").with_arg(OscArg::Float(1.0)))?;
    loop {
        let message = read_osc_command(&osc_listener);
        if message.matches("/audio/gain") {
            gain = message.as_f32(0).expect("gain is an f32");
            break;
        }
    }
    assert_eq!(gain, 1.0);
    let loud = render_offline(&decoded, &render_config(gain))?;
    assert!((loud.overall_rms - analytic).abs() < 0.01);
    assert!((loud.peak - 0.5).abs() < 0.01);
    assert!(loud.overall_rms > quiet.overall_rms);
    assert!(loud.peak > quiet.peak);

    let registry = fixture::registry();
    let fixture = fixture::fixture(&registry);
    let revision = fixture.plan.revision();

    let mut sacn = SacnReceiver::bind("127.0.0.1:0")?;
    let sacn_addr = sacn.local_addr()?;
    let pki = pki()?;
    let endpoint = server_endpoint(&pki.parent, "127.0.0.1:0".parse()?)?;
    let addr = endpoint.local_addr()?;
    let mut child = spawn_child(&pki, addr, revision, sacn_addr)?;

    let accept = QuicPeer::accept(
        endpoint,
        NodeName::new("A"),
        NodeName::new("B"),
        Epoch(0),
        revision,
    );
    let peer = match tokio::time::timeout(WAIT, accept).await {
        Ok(result) => result?,
        Err(_) => {
            let _ = child.kill().await;
            return Err("timed out accepting the child connection".into());
        }
    };

    let mut host = CoordinatorHost::new(&fixture.plan, &registry, peer, "A")?;
    host.start().await?;

    let mut at_ms = 0i64;
    let mut quiet_levels = Vec::new();
    for reading in &quiet.rms {
        at_ms += 20;
        host.submit(
            Duration::from_millis(at_ms),
            vec![(fixture.rms.clone(), Value::F64(reading.rms))],
        )
        .await?;
        quiet_levels.push(read_level(&mut sacn)?);
    }
    let mut loud_levels = Vec::new();
    for reading in &loud.rms {
        at_ms += 20;
        host.submit(
            Duration::from_millis(at_ms),
            vec![(fixture.rms.clone(), Value::F64(reading.rms))],
        )
        .await?;
        loud_levels.push(read_level(&mut sacn)?);
    }
    assert!(host.fault().is_none(), "{:?}", host.fault());
    assert!(
        quiet_levels
            .iter()
            .all(|quiet| loud_levels.iter().all(|loud| quiet < loud)),
        "quiet {quiet_levels:?}, loud {loud_levels:?}"
    );

    host.close();
    let status = tokio::time::timeout(WAIT, child.wait()).await??;
    assert!(status.success(), "child exited with {status}");

    let _ = std::fs::remove_dir_all(&pki.dir);
    let _ = std::fs::remove_dir_all(&work);
    Ok(())
}
