//! Child process for the milestone-4 audio/lighting demo.
//!
//! It builds the shared fixture, dials the parent, drains committed sACN
//! effects and sends them to the parent-provided UDP address. This is a test
//! harness, not the eventual CLI.

#[cfg(not(target_arch = "wasm32"))]
use std::net::SocketAddr;

#[cfg(not(target_arch = "wasm32"))]
use fugue_lang_core::demo::fixture::{self, SACN_EFFECT_LABEL};
#[cfg(not(target_arch = "wasm32"))]
use fugue_lang_core::dist::{DistError, EffectRecord, NodeHost, QuicPeer, TlsFiles};
#[cfg(not(target_arch = "wasm32"))]
use fugue_lang_core::io::{SacnLevel, SacnSender};
#[cfg(not(target_arch = "wasm32"))]
use fugue_lang_core::ir::{Epoch, NodeName};

#[cfg(not(target_arch = "wasm32"))]
const CID: [u8; 16] = [0x4d; 16];
#[cfg(not(target_arch = "wasm32"))]
const SOURCE_NAME: &str = "fugue-light";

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
    let mut sacn = None;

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
            "--sacn" => sacn = Some(value),
            other => return Err(format!("unknown argument {other}").into()),
        }
    }

    let connect: SocketAddr = connect
        .ok_or("missing --connect")?
        .parse()
        .map_err(|error| format!("bad --connect: {error}"))?;
    let sacn: SocketAddr = sacn
        .ok_or("missing --sacn")?
        .parse()
        .map_err(|error| format!("bad --sacn: {error}"))?;
    let node = NodeName::new(node.ok_or("missing --node")?);
    let expected = NodeName::new(expected.ok_or("missing --expected")?);
    let revision = revision.ok_or("missing --revision")?;
    let tls = TlsFiles::from_paths(
        ca.ok_or("missing --ca")?,
        cert.ok_or("missing --cert")?,
        key.ok_or("missing --key")?,
    )?;

    let registry = fixture::registry();
    let fixture = fixture::fixture(&registry);
    let peer = QuicPeer::connect(&tls, connect, node.clone(), expected, Epoch(0), revision).await?;
    let mut host = NodeHost::new(&fixture.plan, &registry, peer, node.as_str())?;
    let sender = SacnSender::new(sacn, CID, SOURCE_NAME)?;

    host.run_with_effects(move |effects| {
        for effect in effects {
            send_effect(&sender, effect)?;
        }
        Ok(())
    })
    .await?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn send_effect(sender: &SacnSender, effect: &EffectRecord) -> Result<(), DistError> {
    if effect.label != SACN_EFFECT_LABEL {
        return Ok(());
    }
    let universe = field(effect, "universe")?;
    let channel = field(effect, "channel")?;
    let level = field(effect, "level")?;
    let priority = field(effect, "priority")?;
    let universe = u16::try_from(universe)
        .map_err(|_| DistError::Protocol(format!("invalid sACN universe {universe}")))?;
    let channel = u16::try_from(channel)
        .map_err(|_| DistError::Protocol(format!("invalid sACN channel {channel}")))?;
    let level = u8::try_from(level)
        .map_err(|_| DistError::Protocol(format!("invalid sACN level {level}")))?;
    let priority = u8::try_from(priority)
        .map_err(|_| DistError::Protocol(format!("invalid sACN priority {priority}")))?;
    sender
        .send_level(&SacnLevel::new(universe, channel, level, priority))
        .map_err(|error| DistError::Protocol(format!("sACN send: {error}")))?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn field(effect: &EffectRecord, name: &str) -> Result<i64, DistError> {
    effect
        .payload
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_i64())
        .ok_or_else(|| DistError::Protocol(format!("sACN effect lacks `{name}`")))
}

#[cfg(target_arch = "wasm32")]
fn main() {}
