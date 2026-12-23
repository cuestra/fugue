//! Two-process milestone-5 demo: prepare, arm and start local audio on both
//! nodes at one show timestamp, then report the start skew.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use fugue_lang_core::clock::{
    ClockService, ClockSource, LeadBudget, MonotonicClock, SystemShowClock,
};
use fugue_lang_core::demo::fixture;
use fugue_lang_core::demo::scheduled::ScheduledAudioLifecycle;
use fugue_lang_core::dist::{CoordinatorHost, LifecycleState, QuicPeer, TlsFiles, server_endpoint};
use fugue_lang_core::ir::{Epoch, NodeName};
use fugue_lang_core::media::{
    AssetId, AssetStore, AudioBuffer, AudioFormat, DecodeLimits, OfflineRenderConfig, decode_asset,
    encode_wav, render_offline,
};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use tokio::process::{Child, Command};

const WAIT: StdDuration = StdDuration::from_secs(10);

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
        "fugue-m5-pki-{}-{}",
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
    store: &Path,
    id: &AssetId,
) -> std::io::Result<Child> {
    Command::new(env!("CARGO_BIN_EXE_fugue-audio-node"))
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
        .arg("--revision")
        .arg(revision.to_string())
        .arg("--asset-store")
        .arg(store)
        .arg("--asset-id")
        .arg(id.to_hex())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
}

fn wav() -> Vec<u8> {
    let format = AudioFormat::new(48_000, 1);
    let frames = 4_800;
    let mut audio = AudioBuffer::silent(format, frames);
    for (frame, sample) in audio.channel_mut(0).unwrap().iter_mut().enumerate() {
        let phase = std::f64::consts::TAU * 1_000.0 * frame as f64 / format.sample_rate as f64;
        *sample = 0.5 * phase.sin() as f32;
    }
    encode_wav(&audio).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_nodes_prepare_arm_and_start_at_one_show_instant()
-> Result<(), Box<dyn std::error::Error>> {
    let work = std::env::temp_dir().join(format!(
        "fugue-m5-assets-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir_all(&work)?;
    let store_path = work.join("assets");
    let mut store = AssetStore::open(&store_path)?;
    let id = store.put(&wav())?;

    let mut check_store = AssetStore::open(&store_path)?;
    let decoded = decode_asset(&mut check_store, &id, &DecodeLimits::default())?;
    let render = render_offline(
        &decoded,
        &OfflineRenderConfig {
            block_frames: 128,
            gain: 1.0,
            duration_frames: Some(960),
            rms_window_frames: 960,
        },
    )?;
    assert!(render.overall_rms > 0.1);

    let registry = fixture::registry();
    let fixture = fixture::fixture(&registry);
    let revision = fixture.plan.revision();
    let pki = pki()?;
    let endpoint = server_endpoint(&pki.parent, "127.0.0.1:0".parse()?)?;
    let addr = endpoint.local_addr()?;
    let mut child = spawn_child(&pki, addr, revision, &store_path, &id)?;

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

    let local_clock = ClockService::new(
        Arc::new(SystemShowClock::new()),
        Arc::new(MonotonicClock::new()),
    );
    let at_show_ns = SystemShowClock::new().now_ns() + 300_000_000;
    let local_handler =
        ScheduledAudioLifecycle::open(&store_path, &id, local_clock, LeadBudget::default())
            .map_err(std::io::Error::other)?;
    let mut host = CoordinatorHost::new(&fixture.plan, &registry, peer, "A")?;
    host.set_local_lifecycle(Box::new(local_handler));
    host.prepare().await?;
    assert_eq!(host.lifecycle_state(), LifecycleState::Prepared);
    host.arm().await?;
    assert_eq!(host.lifecycle_state(), LifecycleState::Armed);

    let report = host.start_at(at_show_ns).await?;
    assert_eq!(host.lifecycle_state(), LifecycleState::Running);
    assert!(report.local.actual_show_ns >= report.local.requested_show_ns);
    assert!(report.remote.actual_show_ns >= report.remote.requested_show_ns);
    assert!(report.skew_ns < 100_000_000, "skew {}ns", report.skew_ns);
    assert!(host.fault().is_none(), "{:?}", host.fault());

    host.stop("demo complete").await?;
    assert_eq!(host.lifecycle_state(), LifecycleState::Stopped);
    host.close();
    let status = tokio::time::timeout(WAIT, child.wait()).await??;
    assert!(status.success(), "child exited with {status}");

    let _ = std::fs::remove_dir_all(&pki.dir);
    let _ = std::fs::remove_dir_all(&work);
    Ok(())
}
