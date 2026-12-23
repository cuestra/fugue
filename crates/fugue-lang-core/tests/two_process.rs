//! Two real processes: parent = coordinator + node A, child = node B, over
//! authenticated QUIC on loopback.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration as StdDuration;

use fugue_lang_core::dist::fixture;
use fugue_lang_core::dist::{CoordinatorHost, QuicPeer, TlsFiles, server_endpoint};
use fugue_lang_core::ir::{Duration, Epoch, NodeName, Value};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use tokio::process::{Child, Command};

struct TestPki {
    dir: PathBuf,
    parent: TlsFiles,
}

fn write(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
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
        "fugue-quic-{}-{}",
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
    write(&ca_path, ca_cert.der())?;

    let (a_cert, a_key) = leaf(&issuer, "A", true)?;
    let (b_cert, b_key) = leaf(&issuer, "B", false)?;
    let a_cert_path = dir.join("a.der");
    let a_key_path = dir.join("a.key");
    let b_cert_path = dir.join("b.der");
    let b_key_path = dir.join("b.key");
    write(&a_cert_path, &a_cert)?;
    write(&a_key_path, &a_key)?;
    write(&b_cert_path, &b_cert)?;
    write(&b_key_path, &b_key)?;

    Ok(TestPki {
        dir,
        parent: TlsFiles::from_paths(&ca_path, &a_cert_path, &a_key_path)?,
    })
}

fn spawn_child(
    pki: &TestPki,
    addr: SocketAddr,
    revision: u64,
    cert: &Path,
    key: &Path,
) -> std::io::Result<Child> {
    Command::new(env!("CARGO_BIN_EXE_fugue-node-slice"))
        .arg("--connect")
        .arg(addr.to_string())
        .arg("--node")
        .arg("B")
        .arg("--expected")
        .arg("A")
        .arg("--ca")
        .arg(pki.dir.join("ca.der"))
        .arg("--cert")
        .arg(cert)
        .arg("--key")
        .arg(key)
        .arg("--revision")
        .arg(revision.to_string())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
}

fn bad_child_cert(dir: &Path) -> Result<(PathBuf, PathBuf), Box<dyn std::error::Error>> {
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
    std::fs::write(dir.join("bad-ca.der"), ca_cert.der())?;

    let (cert, key) = leaf(&issuer, "B", false)?;
    let cert_path = dir.join("bad-b.der");
    let key_path = dir.join("bad-b.key");
    std::fs::write(&cert_path, cert)?;
    std::fs::write(&key_path, key)?;
    Ok((cert_path, key_path))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_processes_run_the_diamond_over_quic() -> Result<(), Box<dyn std::error::Error>> {
    let registry = fixture::registry();
    let fixture = fixture::diamond(&registry);
    let revision = fixture.plan.revision();

    let pki = pki()?;
    let endpoint = server_endpoint(&pki.parent, "127.0.0.1:0".parse()?)?;
    let addr = endpoint.local_addr()?;
    let mut child = spawn_child(
        &pki,
        addr,
        revision,
        &pki.dir.join("b.der"),
        &pki.dir.join("b.key"),
    )?;

    let accept = QuicPeer::accept(
        endpoint,
        NodeName::new("A"),
        NodeName::new("B"),
        Epoch(0),
        revision,
    );
    let peer = match tokio::time::timeout(StdDuration::from_secs(10), accept).await {
        Ok(result) => result?,
        Err(_) => {
            let _ = child.kill().await;
            return Err("timed out accepting the child connection".into());
        }
    };

    let mut host = CoordinatorHost::new(&fixture.plan, &registry, peer, "A")?;
    host.start().await?;
    host.submit(Duration::ZERO, vec![(fixture.x.clone(), Value::F64(10.0))])
        .await?;
    host.submit(Duration::ZERO, vec![(fixture.x.clone(), Value::F64(20.0))])
        .await?;

    assert!(host.fault().is_none(), "{:?}", host.fault());
    let c_values: Vec<f64> = host
        .node()
        .executor()
        .history(&fixture.c)
        .iter()
        .map(|(_, value)| value.as_f64().unwrap())
        .collect();
    assert_eq!(c_values, vec![1.0, 31.0, 61.0]);
    assert!(!c_values.contains(&51.0));

    host.close();
    let status = tokio::time::timeout(StdDuration::from_secs(5), child.wait()).await??;
    assert!(status.success(), "child exited with {status}");

    let _ = std::fs::remove_dir_all(&pki.dir);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_lifecycle_handshake_reaches_both_processes() -> Result<(), Box<dyn std::error::Error>>
{
    let registry = fixture::registry();
    let fixture = fixture::diamond(&registry);
    let revision = fixture.plan.revision();
    let pki = pki()?;
    let endpoint = server_endpoint(&pki.parent, "127.0.0.1:0".parse()?)?;
    let addr = endpoint.local_addr()?;
    let mut child = spawn_child(
        &pki,
        addr,
        revision,
        &pki.dir.join("b.der"),
        &pki.dir.join("b.key"),
    )?;

    let accept = QuicPeer::accept(
        endpoint,
        NodeName::new("A"),
        NodeName::new("B"),
        Epoch(0),
        revision,
    );
    let peer = match tokio::time::timeout(StdDuration::from_secs(10), accept).await {
        Ok(result) => result?,
        Err(_) => {
            let _ = child.kill().await;
            return Err("timed out accepting the child connection".into());
        }
    };

    let mut host = CoordinatorHost::new(&fixture.plan, &registry, peer, "A")?;
    host.prepare().await?;
    assert_eq!(
        host.lifecycle_state(),
        fugue_lang_core::dist::LifecycleState::Prepared
    );
    assert!(host.prepared_clock().is_some());
    host.arm().await?;
    assert_eq!(
        host.lifecycle_state(),
        fugue_lang_core::dist::LifecycleState::Armed
    );
    assert!(host.armed_clock().is_some());
    let report = host.start_at(1_000_000_000).await?;
    assert_eq!(
        host.lifecycle_state(),
        fugue_lang_core::dist::LifecycleState::Running
    );
    assert_eq!(report.local.requested_show_ns, 1_000_000_000);
    assert_eq!(report.remote.requested_show_ns, 1_000_000_000);
    assert_eq!(report.skew_ns, 0);
    assert_eq!(report.max_uncertainty_ns(), 0);
    assert_eq!(report.max_late_ns(), 0);
    host.stop("test complete").await?;
    assert_eq!(
        host.lifecycle_state(),
        fugue_lang_core::dist::LifecycleState::Stopped
    );

    host.close();
    let status = tokio::time::timeout(StdDuration::from_secs(5), child.wait()).await??;
    assert!(status.success(), "child exited with {status}");
    let _ = std::fs::remove_dir_all(&pki.dir);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_drop_faults_instead_of_publishing() -> Result<(), Box<dyn std::error::Error>> {
    let registry = fixture::registry();
    let fixture = fixture::diamond(&registry);
    let revision = fixture.plan.revision();
    let pki = pki()?;
    let endpoint = server_endpoint(&pki.parent, "127.0.0.1:0".parse()?)?;
    let addr = endpoint.local_addr()?;
    let mut child = spawn_child(
        &pki,
        addr,
        revision,
        &pki.dir.join("b.der"),
        &pki.dir.join("b.key"),
    )?;

    let accept = QuicPeer::accept(
        endpoint,
        NodeName::new("A"),
        NodeName::new("B"),
        Epoch(0),
        revision,
    );
    let peer = match tokio::time::timeout(StdDuration::from_secs(10), accept).await {
        Ok(result) => result?,
        Err(_) => {
            let _ = child.kill().await;
            return Err("timed out accepting the child connection".into());
        }
    };

    let mut host = CoordinatorHost::new(&fixture.plan, &registry, peer, "A")?;
    host.start().await?;
    let before = host.node().executor().latest(&fixture.c).cloned();

    host.close();
    let error = host
        .submit(Duration::ZERO, vec![(fixture.x.clone(), Value::F64(10.0))])
        .await;
    assert!(error.is_err(), "a dropped link must not commit a tag");
    assert_eq!(
        host.node().executor().latest(&fixture.c),
        before.as_ref(),
        "the failed tag published nothing"
    );

    let _ = tokio::time::timeout(StdDuration::from_secs(3), child.wait()).await;
    let _ = child.kill().await;
    let _ = std::fs::remove_dir_all(&pki.dir);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unauthorized_client_is_rejected() -> Result<(), Box<dyn std::error::Error>> {
    let registry = fixture::registry();
    let fixture = fixture::diamond(&registry);
    let revision = fixture.plan.revision();
    let pki = pki()?;
    let (bad_cert, bad_key) = bad_child_cert(&pki.dir)?;

    let endpoint = server_endpoint(&pki.parent, "127.0.0.1:0".parse()?)?;
    let addr = endpoint.local_addr()?;
    let mut child = spawn_child(&pki, addr, revision, &bad_cert, &bad_key)?;

    let accept = QuicPeer::accept(
        endpoint,
        NodeName::new("A"),
        NodeName::new("B"),
        Epoch(0),
        revision,
    );
    let result = tokio::time::timeout(StdDuration::from_secs(5), accept).await;
    let rejected = match result {
        Ok(Ok(_peer)) => false,
        Ok(Err(_)) | Err(_) => true,
    };
    if !rejected {
        let _ = child.kill().await;
        return Err("an unauthorized client certificate was accepted".into());
    }

    // The child must not report a successful run either.
    match tokio::time::timeout(StdDuration::from_secs(3), child.wait()).await {
        Ok(Ok(status)) => assert!(!status.success()),
        _ => {
            let _ = child.kill().await;
        }
    }

    let _ = std::fs::remove_dir_all(&pki.dir);
    Ok(())
}
