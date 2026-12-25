//! Child process for the two-process QUIC test.
//!
//! It builds the shared diamond fixture, selects the requested node plan and
//! dials the parent. This is a test harness binary, not the eventual CLI.

#[cfg(not(target_arch = "wasm32"))]
use std::net::SocketAddr;

#[cfg(not(target_arch = "wasm32"))]
use fugue_lang_core::dist::{NodeHost, QuicPeer, TlsFiles, fixture};
#[cfg(not(target_arch = "wasm32"))]
use fugue_lang_core::ir::{Epoch, NodeName};

#[cfg(not(target_arch = "wasm32"))]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut connect = None;
    let mut node = None;
    let mut expected = None;
    let mut cert = None;
    let mut key = None;
    let mut ca = None;
    let mut revision = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {arg}"))?;
        match arg.as_str() {
            "--connect" => connect = Some(value),
            "--node" => node = Some(value),
            "--expected" => expected = Some(value),
            "--cert" => cert = Some(value),
            "--key" => key = Some(value),
            "--ca" => ca = Some(value),
            "--revision" => revision = Some(value.parse::<u64>()?),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }

    let connect: SocketAddr = connect
        .ok_or("missing --connect")?
        .parse()
        .map_err(|error| format!("bad --connect: {error}"))?;
    let node = NodeName::new(node.ok_or("missing --node")?);
    let expected = NodeName::new(expected.ok_or("missing --expected")?);
    let revision = revision.ok_or("missing --revision")?;
    let tls = TlsFiles::from_paths(
        ca.ok_or("missing --ca")?,
        cert.ok_or("missing --cert")?,
        key.ok_or("missing --key")?,
    )?;

    let registry = fixture::registry();
    let fixture = fixture::diamond(&registry);
    let peer = QuicPeer::connect(&tls, connect, node.clone(), expected, Epoch(0), revision).await?;

    let mut host = NodeHost::new(&fixture.plan, &registry, peer, node.as_str())?;
    host.run().await?;
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {}
