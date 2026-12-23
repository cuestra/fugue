//! QUIC carrier with mutual TLS and the control handshake.
//!
//! One bidirectional stream per process pair carries length-prefixed
//! [`Envelope`] values. Both sides present a certificate signed by the test CA;
//! the handshake then identifies the process's node and plan revision. The
//! coordinator and a node may share a process, so the connection is
//! authenticated at process level and routes frames by their `PeerId`.
//!
//! A dropped connection is treated as closed: the current slice faults the tag
//! rather than resending pending markers. The memory carrier's partition/heal
//! covers the resume semantics until a sent-frame log is added.

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use crate::ir::{Epoch, NodeName};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::rustls::crypto::CryptoProvider;
use quinn::rustls::pki_types::pem::PemObject;
use quinn::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use quinn::rustls::server::WebPkiClientVerifier;
use quinn::rustls::{ClientConfig, RootCertStore, ServerConfig};

use crate::dist::error::DistError;
use crate::dist::protocol::{Envelope, Frame, PeerId};
use crate::dist::wire::{self, MAX_FRAME, WireError};

const ALPN: &[u8] = b"fugue/1";
const MAX_ENVELOPE: usize = MAX_FRAME + 512;

#[derive(Clone, Debug)]
pub enum QuicError {
    Io(String),
    Tls(String),
    Transport(String),
    Wire(WireError),
    Protocol(String),
    Closed,
}

impl fmt::Display for QuicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QuicError::Io(message) => write!(f, "io: {message}"),
            QuicError::Tls(message) => write!(f, "tls: {message}"),
            QuicError::Transport(message) => write!(f, "quic: {message}"),
            QuicError::Wire(error) => write!(f, "wire: {error}"),
            QuicError::Protocol(message) => write!(f, "handshake: {message}"),
            QuicError::Closed => f.write_str("connection closed"),
        }
    }
}

impl std::error::Error for QuicError {}

impl From<std::io::Error> for QuicError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

impl From<WireError> for QuicError {
    fn from(error: WireError) -> Self {
        Self::Wire(error)
    }
}

impl From<QuicError> for DistError {
    fn from(error: QuicError) -> Self {
        Self::Quic(error)
    }
}

/// DER-encoded certificate material for one process. The key is PKCS#8.
#[derive(Clone, Debug)]
pub struct TlsFiles {
    pub ca: Vec<u8>,
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
}

impl TlsFiles {
    /// Read certificate files, each either PEM or DER.
    pub fn from_paths(
        ca: impl AsRef<std::path::Path>,
        cert: impl AsRef<std::path::Path>,
        key: impl AsRef<std::path::Path>,
    ) -> Result<Self, QuicError> {
        Ok(Self {
            ca: read_der(ca.as_ref(), |pem| {
                CertificateDer::from_pem_slice(pem).map(|der| der.to_vec())
            })?,
            cert: read_der(cert.as_ref(), |pem| {
                CertificateDer::from_pem_slice(pem).map(|der| der.to_vec())
            })?,
            key: read_der(key.as_ref(), |pem| {
                PrivatePkcs8KeyDer::from_pem_slice(pem).map(|der| der.secret_pkcs8_der().to_vec())
            })?,
        })
    }
}

fn read_der<E: fmt::Display>(
    path: &std::path::Path,
    from_pem: impl Fn(&[u8]) -> Result<Vec<u8>, E>,
) -> Result<Vec<u8>, QuicError> {
    let bytes = std::fs::read(path)
        .map_err(|error| QuicError::Io(format!("cannot read `{}`: {error}", path.display())))?;
    let marker = b"-----BEGIN ";
    if !bytes.windows(marker.len()).any(|window| window == marker) {
        return Ok(bytes);
    }
    from_pem(&bytes).map_err(|error| QuicError::Tls(format!("`{}`: {error}", path.display())))
}

pub fn server_endpoint(tls: &TlsFiles, addr: SocketAddr) -> Result<quinn::Endpoint, QuicError> {
    quinn::Endpoint::server(server_config(tls, ALPN)?, addr)
        .map_err(|error| QuicError::Transport(error.to_string()))
}

pub(crate) fn roots(tls: &TlsFiles) -> Result<RootCertStore, QuicError> {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(tls.ca.clone()))
        .map_err(|error| QuicError::Tls(error.to_string()))?;
    Ok(roots)
}

pub(crate) fn private_key(tls: &TlsFiles) -> PrivateKeyDer<'static> {
    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(tls.key.clone()))
}

#[allow(deprecated)] // quinn's default ring feature does not enable aws-lc-rs.
pub(crate) fn crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(quinn::rustls::crypto::ring::default_provider())
}

pub(crate) fn server_config(tls: &TlsFiles, alpn: &[u8]) -> Result<quinn::ServerConfig, QuicError> {
    let provider = crypto_provider();
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots(tls)?), provider.clone())
            .build()
            .map_err(|error| QuicError::Tls(error.to_string()))?;
    let mut crypto = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| QuicError::Tls(error.to_string()))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![CertificateDer::from(tls.cert.clone())],
            private_key(tls),
        )
        .map_err(|error| QuicError::Tls(error.to_string()))?;
    crypto.alpn_protocols = vec![alpn.to_vec()];
    let crypto =
        QuicServerConfig::try_from(crypto).map_err(|error| QuicError::Tls(error.to_string()))?;
    Ok(quinn::ServerConfig::with_crypto(Arc::new(crypto)))
}

fn client_config(tls: &TlsFiles) -> Result<quinn::ClientConfig, QuicError> {
    let provider = crypto_provider();
    let mut crypto = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| QuicError::Tls(error.to_string()))?
        .with_root_certificates(roots(tls)?)
        .with_client_auth_cert(
            vec![CertificateDer::from(tls.cert.clone())],
            private_key(tls),
        )
        .map_err(|error| QuicError::Tls(error.to_string()))?;
    crypto.alpn_protocols = vec![ALPN.to_vec()];
    let crypto =
        QuicClientConfig::try_from(crypto).map_err(|error| QuicError::Tls(error.to_string()))?;
    Ok(quinn::ClientConfig::new(Arc::new(crypto)))
}

/// One established, mutually authenticated control connection.
pub struct QuicPeer {
    _endpoint: quinn::Endpoint,
    _connection: quinn::Connection,
    send: quinn::SendStream,
    recv: quinn::RecvStream,
}

impl QuicPeer {
    /// Accept a child process. `local` is this process's node, `expected` the
    /// peer's node.
    pub async fn accept(
        endpoint: quinn::Endpoint,
        local: NodeName,
        expected: NodeName,
        epoch: Epoch,
        revision: u64,
    ) -> Result<Self, QuicError> {
        let incoming = endpoint
            .accept()
            .await
            .ok_or_else(|| QuicError::Transport("listener closed".to_owned()))?;
        let connection = incoming
            .await
            .map_err(|error| QuicError::Transport(error.to_string()))?;
        let (send, recv) = connection
            .accept_bi()
            .await
            .map_err(|error| QuicError::Transport(error.to_string()))?;
        let mut peer = Self {
            _endpoint: endpoint,
            _connection: connection,
            send,
            recv,
        };
        peer.handshake(&local, &expected, epoch, revision).await?;
        Ok(peer)
    }

    /// Dial a parent process.
    pub async fn connect(
        tls: &TlsFiles,
        addr: SocketAddr,
        local: NodeName,
        expected: NodeName,
        epoch: Epoch,
        revision: u64,
    ) -> Result<Self, QuicError> {
        let mut endpoint = quinn::Endpoint::client("0.0.0.0:0".parse().expect("valid bind addr"))
            .map_err(|error| QuicError::Transport(error.to_string()))?;
        endpoint.set_default_client_config(client_config(tls)?);
        let connection = endpoint
            .connect(addr, "localhost")
            .map_err(|error| QuicError::Transport(error.to_string()))?
            .await
            .map_err(|error| QuicError::Transport(error.to_string()))?;
        let (send, recv) = connection
            .open_bi()
            .await
            .map_err(|error| QuicError::Transport(error.to_string()))?;
        let mut peer = Self {
            _endpoint: endpoint,
            _connection: connection,
            send,
            recv,
        };
        peer.handshake(&local, &expected, epoch, revision).await?;
        Ok(peer)
    }

    async fn handshake(
        &mut self,
        local: &NodeName,
        expected: &NodeName,
        epoch: Epoch,
        revision: u64,
    ) -> Result<(), QuicError> {
        self.send(&Envelope::new(
            PeerId::Node(local.clone()),
            PeerId::Node(expected.clone()),
            Frame::Hello {
                protocol: wire::PROTOCOL_VERSION,
                epoch,
                node: local.clone(),
                revision,
            },
        ))
        .await?;
        let envelope = self
            .recv()
            .await?
            .ok_or_else(|| QuicError::Protocol("peer closed during Hello".to_owned()))?;
        let Frame::Hello {
            protocol,
            epoch: peer_epoch,
            node,
            revision: peer_revision,
        } = envelope.frame
        else {
            return Err(QuicError::Protocol("first frame was not Hello".to_owned()));
        };
        if protocol != wire::PROTOCOL_VERSION {
            return Err(QuicError::Protocol(format!(
                "peer protocol {protocol} is not {}",
                wire::PROTOCOL_VERSION
            )));
        }
        if &node != expected {
            return Err(QuicError::Protocol(format!(
                "expected peer `{expected}`, got `{node}`"
            )));
        }
        if peer_epoch != epoch {
            return Err(QuicError::Protocol(format!(
                "peer is in {peer_epoch}, expected {epoch}"
            )));
        }
        if peer_revision != revision {
            return Err(QuicError::Protocol(format!(
                "peer revision {peer_revision} differs from {revision}"
            )));
        }
        Ok(())
    }

    pub async fn send(&mut self, envelope: &Envelope) -> Result<(), QuicError> {
        let bytes = wire::encode_envelope(envelope)?;
        if bytes.len() > MAX_ENVELOPE {
            return Err(QuicError::Wire(WireError::Oversized {
                len: bytes.len(),
                max: MAX_ENVELOPE,
            }));
        }
        self.send
            .write_all(&(bytes.len() as u32).to_le_bytes())
            .await
            .map_err(|error| QuicError::Transport(error.to_string()))?;
        self.send
            .write_all(&bytes)
            .await
            .map_err(|error| QuicError::Transport(error.to_string()))?;
        Ok(())
    }

    pub async fn recv(&mut self) -> Result<Option<Envelope>, QuicError> {
        let mut len = [0u8; 4];
        match self.recv.read_exact(&mut len).await {
            Ok(()) => {}
            Err(error) if is_stream_closed(&error) => return Ok(None),
            Err(error) => return Err(QuicError::Transport(error.to_string())),
        }
        let len = u32::from_le_bytes(len) as usize;
        if len == 0 || len > MAX_ENVELOPE {
            return Err(QuicError::Protocol(format!(
                "invalid framed envelope length {len}"
            )));
        }
        let mut bytes = vec![0u8; len];
        match self.recv.read_exact(&mut bytes).await {
            Ok(()) => {}
            Err(error) if is_stream_closed(&error) => return Ok(None),
            Err(error) => return Err(QuicError::Transport(error.to_string())),
        }
        Ok(Some(wire::decode_envelope(&bytes)?))
    }

    pub fn close(&self) {
        self._connection.close(0u32.into(), b"done");
    }

    pub async fn wait_closed(&self) {
        self._connection.closed().await;
    }

    pub async fn idle_for(&self, duration: StdDuration) {
        tokio::time::sleep(duration).await;
    }
}

fn is_stream_closed(error: &quinn::ReadExactError) -> bool {
    match error {
        quinn::ReadExactError::FinishedEarly(_) => true,
        quinn::ReadExactError::ReadError(
            quinn::ReadError::ConnectionLost(_)
            | quinn::ReadError::ClosedStream
            | quinn::ReadError::Reset(_),
        ) => true,
        quinn::ReadExactError::ReadError(_) => false,
    }
}
