//! Deployment sessions between a controller and a node
//! (`docs/DISTRIBUTED.md` §13 and §15).
//!
//! This is a separate protocol from show control, with its own ALPN, so
//! neither can be used to send the other's messages. One request uses one
//! bidirectional stream:
//!
//! ```text
//! controller                    node
//!   Hello         ------------>
//!                 <------------  Hello
//!   Status | Stop | Rollback -->
//!                 <------------  Report | Error
//! or
//!   BundleBegin   ------------>
//!                 <------------  Continue
//!   chunks, BundleEnd, Verify ->
//!                 <------------  Verified
//!   Prepare       ------------>
//!                 <------------  Prepared
//!   Switch        ------------>
//!                 <------------  Report
//! ```
//!
//! The controller asks for each step, so a node whose controller has gone
//! never gets as far as switching. Once a switch has begun it always finishes.
//!
//! Every frame is `length:u32 kind:u8 body`, at most [`MAX_FRAME`] bytes. Kind
//! 0 is a JSON message and kind 1 is a chunk, `offset:u64 bytes`. Either side
//! may open the QUIC connection; the controller always opens the stream.

use std::fmt;
use std::io::Read;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use quinn::crypto::rustls::QuicClientConfig;
use quinn::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use quinn::rustls::client::verify_server_cert_signed_by_trust_anchor;
use quinn::rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use quinn::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use quinn::rustls::server::ParsedCertificate;
use quinn::rustls::{
    ClientConfig, DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::dist::quic::{QuicError, TlsFiles, crypto_provider, private_key, roots, server_config};
use crate::dist::wire::MAX_FRAME;

const DEPLOY_ALPN: &[u8] = b"fugue-deploy/1";
pub const DELIVERY_PROTOCOL: u32 = 1;
const JSON_FRAME: u8 = 0;
const CHUNK_FRAME: u8 = 1;
const CHUNK: usize = 32 * 1024;
const MAX_CONNECTIONS: usize = 32;
const MAX_STREAMS: u32 = 4;

/// Limit on connecting and on waiting for a peer's next message.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the node keeps a finished connection open for the controller to
/// acknowledge the reply. A controller that has already exited never will,
/// and must not hold one of the node's connection slots for `REPLY_TIMEOUT`.
const REPLY_ACK_TIMEOUT: Duration = Duration::from_secs(1);
/// Limit on a whole upload.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// How long a lost connection takes to be noticed.
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const KEEP_ALIVE: Duration = Duration::from_secs(3);

/// A refusal or failure with a stable code from `docs/DISTRIBUTED.md` §16.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub code: String,
    /// The step that failed, such as `receiving` or `switching`.
    pub stage: String,
    pub message: String,
    /// What the node is doing as a result, when that is not obvious.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl Failure {
    pub fn new(code: &str, stage: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            stage: stage.to_owned(),
            message: message.into(),
            details: None,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)
    }
}

impl std::error::Error for Failure {}

/// The node's status report, or why the request failed.
pub type Outcome = Result<Value, Failure>;

fn protocol(message: impl Into<String>) -> Failure {
    Failure::new("E_DEPLOY_PROTOCOL", "session", message)
}

fn tls_failure(error: impl fmt::Display) -> Failure {
    Failure::new("E_DEPLOY_TLS", "connecting", error.to_string())
}

impl From<QuicError> for Failure {
    fn from(error: QuicError) -> Self {
        tls_failure(error)
    }
}

/// SHA-256 of a certificate's public key (its DER `SubjectPublicKeyInfo`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    pub fn of_certificate(der: &[u8]) -> Result<Self, String> {
        let certificate = CertificateDer::from(der);
        let certificate =
            ParsedCertificate::try_from(&certificate).map_err(|error| error.to_string())?;
        let digest = ring::digest::digest(
            &ring::digest::SHA256,
            certificate.subject_public_key_info().as_ref(),
        );
        Ok(Self(
            digest.as_ref().try_into().expect("SHA-256 is 32 bytes"),
        ))
    }

    /// Parse 64 lowercase hex digits.
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text
            .bytes()
            .map(|byte| match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        let bytes = digits
            .chunks(2)
            .map(|pair| pair.iter().fold(0, |byte, digit| (byte << 4) | digit))
            .collect::<Vec<_>>();
        (digits.len() == 64).then(|| Self(bytes.try_into().expect("64 digits are 32 bytes")))
    }

    fn of_peer(connection: &quinn::Connection) -> Result<Self, Failure> {
        let chain = connection
            .peer_identity()
            .and_then(|identity| identity.downcast::<Vec<CertificateDer<'static>>>().ok());
        let certificate = chain
            .as_ref()
            .and_then(|chain| chain.first())
            .ok_or_else(|| tls_failure("the peer presented no certificate"))?;
        Self::of_certificate(certificate).map_err(tls_failure)
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Status,
    Deploy,
    Stop,
    Rollback,
}

impl Permission {
    pub fn name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Deploy => "deploy",
            Self::Stop => "stop",
            Self::Rollback => "rollback",
        }
    }
}

/// Who a certificate belongs to, according to the node's own configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub permissions: Vec<Permission>,
    /// Node names this identity may address.
    pub nodes: Vec<String>,
}

/// The upload a controller announces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Announcement {
    /// Chosen by the controller. Repeating a committed transaction reports its
    /// result instead of deploying again.
    pub txn_id: String,
    /// `blake3:<content_hash>`.
    pub digest: String,
    pub manifest_bytes: u64,
    pub entry_count: u64,
    /// Bytes of payload, not counting the manifest.
    pub total_bytes: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Request {
    Hello { protocol: u32, target_node: String },
    BundleBegin(Announcement),
    BundleEnd { txn_id: String },
    Verify { txn_id: String },
    Prepare { txn_id: String },
    Switch { txn_id: String, digest: String },
    Stop { txn_id: String },
    Rollback { txn_id: String },
    Status {},
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Reply {
    Hello { protocol: u32, node: String },
    Continue {},
    Verified { digest: String },
    Prepared {},
    Report { status: Value },
    Error { error: Failure },
}

/// What a controller asks a node to do.
#[derive(Clone, Copy, Debug)]
pub enum Action<'a> {
    Status,
    Stop,
    Rollback,
    Deploy {
        packed: &'a Path,
        announcement: &'a Announcement,
    },
}

/// An upload in progress. Methods may block, and are called in order.
pub trait Upload: Send + 'static {
    fn write(&mut self, bytes: &[u8]) -> Result<(), Failure>;
    fn verify(&mut self) -> Result<(), Failure>;
    fn prepare(&mut self) -> Result<(), Failure>;
    fn switch(self: Box<Self>) -> Outcome;
    /// Discard the upload. The running show is not affected.
    fn abandon(self: Box<Self>, reason: &Failure);
}

pub enum Begun {
    Upload(Box<dyn Upload>),
    /// This transaction has already been committed.
    Committed(Value),
}

/// The node side of the protocol. Methods may block.
pub trait Target: Send + Sync + 'static {
    fn node(&self) -> &str;
    fn identity(&self, peer: &Fingerprint) -> Option<Identity>;
    fn status(&self) -> Value;
    fn stop(&self, txn_id: &str) -> Outcome;
    fn rollback(&self, txn_id: &str) -> Outcome;
    fn begin(&self, announcement: Announcement) -> Result<Begun, Failure>;
}

/// Accepts any server certificate the CA signed. Names in certificates are
/// not identities here: both sides check the public key instead.
#[derive(Debug)]
struct SignedByCa {
    roots: RootCertStore,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for SignedByCa {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        verify_server_cert_signed_by_trust_anchor(
            &ParsedCertificate::try_from(certificate)?,
            &self.roots,
            intermediates,
            now,
            self.provider.signature_verification_algorithms.all,
        )?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            message,
            certificate,
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_idle_timeout(Some(
            IDLE_TIMEOUT.try_into().expect("the timeout fits a varint"),
        ))
        .keep_alive_interval(Some(KEEP_ALIVE))
        .max_concurrent_bidi_streams(MAX_STREAMS.into())
        .max_concurrent_uni_streams(0u32.into());
    Arc::new(transport)
}

/// Listen for deployment connections.
pub fn listen(tls: &TlsFiles, addr: SocketAddr) -> Result<quinn::Endpoint, QuicError> {
    let mut config = server_config(tls, DEPLOY_ALPN)?;
    config.transport_config(transport());
    quinn::Endpoint::server(config, addr)
        .map_err(|error| QuicError::Io(format!("cannot listen on {addr}: {error}")))
}

fn client_config(tls: &TlsFiles) -> Result<quinn::ClientConfig, Failure> {
    let provider = crypto_provider();
    let mut crypto = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(tls_failure)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(SignedByCa {
            roots: roots(tls)?,
            provider,
        }))
        .with_client_auth_cert(
            vec![CertificateDer::from(tls.cert.clone())],
            private_key(tls),
        )
        .map_err(tls_failure)?;
    crypto.alpn_protocols = vec![DEPLOY_ALPN.to_vec()];
    let crypto = QuicClientConfig::try_from(crypto).map_err(tls_failure)?;
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(transport());
    Ok(config)
}

/// Open a deployment connection to `HOST:PORT`, where HOST is a DNS name or an
/// IP address.
/// Connect to `address`. The endpoint is returned so the caller can wait for
/// the connection to close cleanly before it exits.
pub async fn dial(
    tls: &TlsFiles,
    address: &str,
) -> Result<(quinn::Connection, quinn::Endpoint), Failure> {
    let unreachable = |message: String| Failure::new("E_DEPLOY_DISCONNECT", "connecting", message);
    let config = client_config(tls)?;
    let host = address
        .rsplit_once(':')
        .map(|(host, _)| host.trim_start_matches('[').trim_end_matches(']'))
        .filter(|host| !host.is_empty())
        .ok_or_else(|| unreachable(format!("`{address}` must be HOST:PORT")))?;
    let addresses = tokio::net::lookup_host(address)
        .await
        .map_err(|error| unreachable(format!("cannot resolve `{address}`: {error}")))?;
    // All at once: a host often has an IPv6 address nothing listens on, and
    // QUIC only finds that out by waiting.
    let mut attempts = JoinSet::new();
    for addr in addresses {
        let config = config.clone();
        let host = host.to_owned();
        attempts.spawn(async move { (addr, dial_one(config, addr, &host).await) });
    }
    let mut last = unreachable(format!("`{address}` has no addresses"));
    while let Some(attempt) = attempts.join_next().await {
        match attempt {
            Ok((_, Ok(dialed))) => return Ok(dialed),
            Ok((addr, Err(mut failure))) => {
                failure.message = format!("cannot connect to {addr}: {}", failure.message);
                // A refused certificate says more than a silent address.
                if last.code != "E_DEPLOY_TLS" {
                    last = failure;
                }
            }
            Err(error) => last = unreachable(error.to_string()),
        }
    }
    Err(last)
}

async fn dial_one(
    config: quinn::ClientConfig,
    addr: SocketAddr,
    host: &str,
) -> Result<(quinn::Connection, quinn::Endpoint), Failure> {
    let unreachable = |message: String| Failure::new("E_DEPLOY_DISCONNECT", "connecting", message);
    let any: SocketAddr = if addr.is_ipv4() {
        ([0, 0, 0, 0], 0).into()
    } else {
        (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let mut endpoint = quinn::Endpoint::client(any)
        .map_err(|error| unreachable(format!("cannot open a socket: {error}")))?;
    endpoint.set_default_client_config(config);
    let connecting = endpoint
        .connect(addr, host)
        .map_err(|error| unreachable(error.to_string()))?;
    let connection = timeout(REPLY_TIMEOUT, connecting)
        .await
        .map_err(|_| unreachable("timed out".to_owned()))?
        .map_err(|error| connection_failure(&error, "E_DEPLOY_DISCONNECT", "connecting"))?;
    Ok((connection, endpoint))
}

/// Wait for the node with this key to connect to `endpoint`. Other peers are
/// turned away.
pub async fn accept_node(
    endpoint: &quinn::Endpoint,
    expected: &Fingerprint,
    limit: Duration,
) -> Result<quinn::Connection, Failure> {
    let gone =
        |message: &str| Failure::new("E_DEPLOY_DISCONNECT", "connecting", message.to_owned());
    timeout(limit, async {
        loop {
            let incoming = endpoint
                .accept()
                .await
                .ok_or_else(|| gone("the listener closed"))?;
            let Ok(Ok(connection)) = timeout(REPLY_TIMEOUT, incoming).await else {
                continue;
            };
            if Fingerprint::of_peer(&connection).is_ok_and(|peer| peer == *expected) {
                return Ok(connection);
            }
            connection.close(1u32.into(), b"unexpected node");
        }
    })
    .await
    .unwrap_or_else(|_| Err(gone("the node did not connect in time")))
}

/// Ask a node to do something and wait for the result.
///
/// The peer must hold the `expected` key. That is checked before anything is
/// sent. `progress` is called as each step begins.
pub async fn request(
    connection: &quinn::Connection,
    node: &str,
    expected: &Fingerprint,
    action: Action<'_>,
    progress: &(dyn Fn(&str) + Send + Sync),
) -> Outcome {
    let peer = Fingerprint::of_peer(connection)?;
    if peer != *expected {
        return Err(Failure::new(
            "E_DEPLOY_IDENTITY",
            "connecting",
            format!("expected a node with key {expected}, reached {peer}"),
        ));
    }
    let (send, recv) = connection
        .open_bi()
        .await
        .map_err(|error| connection_failure(&error, "E_DEPLOY_DISCONNECT", "connecting"))?;
    let mut channel = Channel {
        connection,
        send,
        recv,
        step: Step::Session,
    };
    channel
        .send(&Request::Hello {
            protocol: DELIVERY_PROTOCOL,
            target_node: node.to_owned(),
        })
        .await?;
    match channel.reply(REPLY_TIMEOUT).await? {
        Reply::Hello {
            protocol: DELIVERY_PROTOCOL,
            node: name,
        } if name == node => {}
        Reply::Hello { protocol, node } => {
            return Err(self::protocol(format!(
                "unexpected greeting from node `{node}`, protocol {protocol}"
            )));
        }
        _ => return Err(protocol("the node did not greet")),
    }
    let txn_id = new_txn_id();
    let request = match action {
        Action::Status => Request::Status {},
        Action::Stop => {
            channel.step = Step::Stop;
            Request::Stop { txn_id }
        }
        Action::Rollback => {
            channel.step = Step::Rollback;
            Request::Rollback { txn_id }
        }
        Action::Deploy {
            packed,
            announcement,
        } => return channel.deploy(packed, announcement, progress).await,
    };
    channel.send(&request).await?;
    match channel.reply(Duration::MAX).await? {
        Reply::Report { status } => {
            let _ = channel.recv.stop(0u32.into());
            Ok(status)
        }
        _ => Err(protocol("the node did not report")),
    }
}

/// A random transaction id.
pub fn new_txn_id() -> String {
    let mut bytes = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .expect("the system has a random number generator");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Abort the controller at a named point, so tests can lose one there. Waits
/// first, so that what was just sent arrives. Debug builds only.
async fn crash_point(name: &str) {
    if cfg!(debug_assertions) && std::env::var("FUGUE_DEPLOY_CRASH_AT").is_ok_and(|at| at == name) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        std::process::abort();
    }
}

/// What a lost connection interrupts, which decides its code.
#[derive(Clone, Copy)]
enum Step {
    Session,
    Receive,
    Verify,
    Prepare,
    Switch,
    Stop,
    Rollback,
}

impl Step {
    fn disconnect(self) -> (&'static str, &'static str) {
        match self {
            Self::Session => ("E_DEPLOY_DISCONNECT", "session"),
            Self::Receive => ("E_DEPLOY_DISCONNECT_RECEIVE", "receiving"),
            Self::Verify => ("E_DEPLOY_DISCONNECT_VERIFY", "verifying"),
            Self::Prepare => ("E_DEPLOY_DISCONNECT_PREPARE", "preparing"),
            Self::Switch => ("E_DEPLOY_DISCONNECT_SWITCH", "switching"),
            Self::Stop => ("E_DEPLOY_DISCONNECT_STOP", "stopping"),
            Self::Rollback => ("E_DEPLOY_DISCONNECT_ROLLBACK", "rolling_back"),
        }
    }
}

fn connection_failure(error: &quinn::ConnectionError, code: &str, stage: &str) -> Failure {
    // QUIC reports TLS alerts as transport errors 0x100 to 0x1ff.
    let is_tls = |code: quinn::TransportErrorCode| (0x100..0x200).contains(&u64::from(code));
    let tls = match error {
        quinn::ConnectionError::TransportError(error) => is_tls(error.code),
        quinn::ConnectionError::ConnectionClosed(close) => is_tls(close.error_code),
        _ => false,
    };
    if tls {
        return Failure::new("E_DEPLOY_TLS", "connecting", error.to_string());
    }
    Failure::new(code, stage, format!("the connection was lost: {error}"))
}

enum Frame {
    Json(Vec<u8>),
    Chunk { offset: u64, bytes: Vec<u8> },
}

/// One stream and the step it has reached.
struct Channel<'a> {
    connection: &'a quinn::Connection,
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    step: Step,
}

impl Channel<'_> {
    fn lost(&self, error: impl fmt::Display) -> Failure {
        let (code, stage) = self.step.disconnect();
        match self.connection.close_reason() {
            Some(reason) => connection_failure(&reason, code, stage),
            None => Failure::new(code, stage, format!("the connection was lost: {error}")),
        }
    }

    async fn write(&mut self, kind: u8, parts: &[&[u8]]) -> Result<(), Failure> {
        let len = 1 + parts.iter().map(|part| part.len()).sum::<usize>();
        if len > MAX_FRAME {
            return Err(protocol("message is too large"));
        }
        let mut frame = Vec::with_capacity(4 + len);
        frame.extend_from_slice(&(len as u32).to_le_bytes());
        frame.push(kind);
        for part in parts {
            frame.extend_from_slice(part);
        }
        let written = self.send.write_all(&frame).await;
        written.map_err(|error| self.lost(error))
    }

    async fn send(&mut self, message: &impl Serialize) -> Result<(), Failure> {
        let body = serde_json::to_vec(message).expect("messages are serializable");
        self.write(JSON_FRAME, &[&body]).await
    }

    async fn frame(&mut self, limit: Duration) -> Result<Frame, Failure> {
        let mut header = [0u8; 5];
        let read = timeout(limit, self.recv.read_exact(&mut header)).await;
        read.map_err(|_| self.lost("the peer went quiet"))?
            .map_err(|error| self.lost(error))?;
        let len = u32::from_le_bytes(header[..4].try_into().expect("four bytes")) as usize;
        if len == 0 || len > MAX_FRAME {
            return Err(protocol(format!("frame of {len} bytes is not allowed")));
        }
        let mut body = vec![0u8; len - 1];
        let read = timeout(REPLY_TIMEOUT, self.recv.read_exact(&mut body)).await;
        read.map_err(|_| self.lost("the peer went quiet"))?
            .map_err(|error| self.lost(error))?;
        match header[4] {
            JSON_FRAME => Ok(Frame::Json(body)),
            CHUNK_FRAME if body.len() > 8 => {
                let bytes = body.split_off(8);
                let offset = u64::from_le_bytes(body.try_into().expect("eight bytes"));
                Ok(Frame::Chunk { offset, bytes })
            }
            kind => Err(protocol(format!("unexpected frame of kind {kind}"))),
        }
    }

    async fn message<T: for<'de> Deserialize<'de>>(
        &mut self,
        limit: Duration,
    ) -> Result<T, Failure> {
        match self.frame(limit).await? {
            Frame::Json(body) => serde_json::from_slice(&body)
                .map_err(|error| protocol(format!("unexpected message: {error}"))),
            Frame::Chunk { .. } => Err(protocol("unexpected bundle data")),
        }
    }

    async fn reply(&mut self, limit: Duration) -> Result<Reply, Failure> {
        match self.message(limit).await? {
            Reply::Error { error } => {
                let _ = self.recv.stop(0u32.into());
                Err(error)
            }
            reply => Ok(reply),
        }
    }

    /// Why a write failed. A node that refuses an upload says why before it
    /// stops reading.
    async fn refusal(&mut self, lost: Failure) -> Failure {
        match self.reply(REPLY_TIMEOUT).await {
            Err(refusal) if self.connection.close_reason().is_none() => refusal,
            _ => lost,
        }
    }

    async fn deploy(
        &mut self,
        packed: &Path,
        announcement: &Announcement,
        progress: &(dyn Fn(&str) + Send + Sync),
    ) -> Outcome {
        let txn_id = announcement.txn_id.clone();
        let unexpected = || protocol("the node sent an unexpected reply");
        let mut file = std::fs::File::open(packed).map_err(|error| {
            Failure::new(
                "E_DEPLOY_STORAGE",
                "receiving",
                format!("cannot read `{}`: {error}", packed.display()),
            )
        })?;
        self.step = Step::Receive;
        progress("receiving");
        self.send(&Request::BundleBegin(announcement.clone()))
            .await?;
        match self.reply(REPLY_TIMEOUT).await? {
            Reply::Continue {} => {}
            Reply::Report { status } => {
                let _ = self.recv.stop(0u32.into());
                return Ok(status);
            }
            _ => return Err(unexpected()),
        }
        let mut offset = 0u64;
        let mut buffer = vec![0u8; CHUNK];
        loop {
            let read = file.read(&mut buffer).map_err(|error| {
                Failure::new("E_DEPLOY_STORAGE", "receiving", error.to_string())
            })?;
            if read == 0 {
                break;
            }
            let sent = self
                .write(CHUNK_FRAME, &[&offset.to_le_bytes(), &buffer[..read]])
                .await;
            if let Err(lost) = sent {
                return Err(self.refusal(lost).await);
            }
            offset += read as u64;
            crash_point("receiving").await;
        }
        let ended = self
            .send(&Request::BundleEnd {
                txn_id: txn_id.clone(),
            })
            .await;
        if let Err(lost) = ended {
            return Err(self.refusal(lost).await);
        }

        self.step = Step::Verify;
        progress("verifying");
        self.send(&Request::Verify {
            txn_id: txn_id.clone(),
        })
        .await?;
        crash_point("verifying").await;
        // From here the node may take as long as it needs. A dead one is
        // noticed by the connection's idle timeout.
        let Reply::Verified { .. } = self.reply(Duration::MAX).await? else {
            return Err(unexpected());
        };
        self.step = Step::Prepare;
        progress("preparing");
        self.send(&Request::Prepare {
            txn_id: txn_id.clone(),
        })
        .await?;
        crash_point("preparing").await;
        let Reply::Prepared {} = self.reply(Duration::MAX).await? else {
            return Err(unexpected());
        };
        self.step = Step::Switch;
        progress("switching");
        self.send(&Request::Switch {
            txn_id,
            digest: announcement.digest.clone(),
        })
        .await?;
        crash_point("switching").await;
        match self.reply(Duration::MAX).await? {
            Reply::Report { status } => {
                let _ = self.recv.stop(0u32.into());
                Ok(status)
            }
            _ => Err(unexpected()),
        }
    }
}

/// Serve controllers that connect to `endpoint`, until it closes.
pub async fn serve(endpoint: quinn::Endpoint, target: Arc<dyn Target>) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    while let Some(incoming) = endpoint.accept().await {
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let target = target.clone();
        tokio::spawn(async move {
            if let Ok(Ok(connection)) = timeout(REPLY_TIMEOUT, incoming).await {
                serve_connection(connection, target).await;
            }
            drop(slot);
        });
    }
}

/// Serve one request on a connection, whichever side opened it. The
/// controller sends one request per connection and the node closes it after
/// the reply is acknowledged, so a finished status or deployment does not keep
/// one of the node's connection slots until the idle timeout.
pub async fn serve_connection(connection: quinn::Connection, target: Arc<dyn Target>) {
    let Ok((send, recv)) = connection.accept_bi().await else {
        return;
    };
    let handler_connection = connection.clone();
    let task = tokio::spawn(async move {
        let mut channel = Channel {
            connection: &handler_connection,
            send,
            recv,
            step: Step::Session,
        };
        let reply = match channel.handle(target).await {
            Ok(status) => Reply::Report { status },
            Err(error) => Reply::Error { error },
        };
        let _ = channel.send(&reply).await;
        let _ = channel.recv.stop(0u32.into());
        let _ = channel.send.finish();
        // Wait briefly for delivery before closing the connection.
        let _ = timeout(REPLY_ACK_TIMEOUT, channel.send.stopped()).await;
        handler_connection.close(0u32.into(), b"done");
    });
    let _ = task.await;
}

impl Channel<'_> {
    async fn handle(&mut self, target: Arc<dyn Target>) -> Outcome {
        let request = self.message(REPLY_TIMEOUT).await?;
        let Request::Hello {
            protocol: version,
            target_node,
        } = request
        else {
            return Err(protocol("the first message must be a greeting"));
        };
        if version != DELIVERY_PROTOCOL {
            return Err(protocol(format!(
                "deployment protocol {version} is not supported, expected {DELIVERY_PROTOCOL}"
            )));
        }
        let peer = Fingerprint::of_peer(self.connection)?;
        let refuse = |message: String| Failure::new("E_DEPLOY_IDENTITY", "session", message);
        let identity = target
            .identity(&peer)
            .ok_or_else(|| refuse(format!("key {peer} is not configured on this node")))?;
        let node = target.node().to_owned();
        if target_node != node {
            return Err(refuse(format!("this node is not `{target_node}`")));
        }
        if !identity.nodes.contains(&node) {
            return Err(refuse(format!(
                "`{}` may not address node `{node}`",
                identity.name
            )));
        }
        self.send(&Reply::Hello {
            protocol: DELIVERY_PROTOCOL,
            node,
        })
        .await?;

        let request = self.message(REPLY_TIMEOUT).await?;
        let permission = match &request {
            Request::Status {} => Permission::Status,
            Request::Stop { .. } => Permission::Stop,
            Request::Rollback { .. } => Permission::Rollback,
            Request::BundleBegin(_) => Permission::Deploy,
            _ => return Err(protocol("this message needs an upload")),
        };
        if !identity.permissions.contains(&permission) {
            return Err(Failure::new(
                "E_DEPLOY_FORBIDDEN",
                "session",
                format!("`{}` may not {}", identity.name, permission.name()),
            ));
        }
        match request {
            Request::Status {} => blocking(move || Ok(target.status())).await,
            Request::Stop { txn_id } => blocking(move || target.stop(&txn_id)).await,
            Request::Rollback { txn_id } => blocking(move || target.rollback(&txn_id)).await,
            Request::BundleBegin(announcement) => self.receive(target, announcement).await,
            _ => unreachable!("the permission check covers every request"),
        }
    }

    async fn receive(&mut self, target: Arc<dyn Target>, announcement: Announcement) -> Outcome {
        self.step = Step::Receive;
        let begun = {
            let announcement = announcement.clone();
            blocking(move || target.begin(announcement)).await?
        };
        let mut upload = match begun {
            Begun::Upload(upload) => Some(upload),
            Begun::Committed(status) => return Ok(status),
        };
        match self.advance(&mut upload, &announcement).await {
            // Not cancelled if the connection drops: once begun, a switch
            // must reach a known state.
            Ok(()) => {
                let upload = upload.take().expect("the upload is ready to switch");
                blocking(move || upload.switch()).await
            }
            Err(failure) => {
                if let Some(upload) = upload.take() {
                    let reason = failure.clone();
                    let _ = tokio::task::spawn_blocking(move || upload.abandon(&reason)).await;
                }
                Err(failure)
            }
        }
    }

    /// Everything up to the point where the controller asks for the switch.
    async fn advance(
        &mut self,
        upload: &mut Option<Box<dyn Upload>>,
        announcement: &Announcement,
    ) -> Result<(), Failure> {
        let txn = &announcement.txn_id;
        let out_of_order = || protocol("deployment messages are out of order");
        self.send(&Reply::Continue {}).await?;
        timeout(UPLOAD_TIMEOUT, self.receive_chunks(upload, txn))
            .await
            .unwrap_or_else(|_| Err(self.lost("the upload took too long")))?;

        match self.message(REPLY_TIMEOUT).await? {
            Request::Verify { txn_id } if txn_id == *txn => {}
            _ => return Err(out_of_order()),
        }
        self.step = Step::Verify;
        with_upload(upload, |upload| upload.verify()).await?;
        self.send(&Reply::Verified {
            digest: announcement.digest.clone(),
        })
        .await?;

        match self.message(REPLY_TIMEOUT).await? {
            Request::Prepare { txn_id } if txn_id == *txn => {}
            _ => return Err(out_of_order()),
        }
        self.step = Step::Prepare;
        with_upload(upload, |upload| upload.prepare()).await?;
        self.send(&Reply::Prepared {}).await?;

        match self.message(REPLY_TIMEOUT).await? {
            Request::Switch { txn_id, digest }
                if txn_id == *txn && digest == announcement.digest =>
            {
                self.step = Step::Switch;
                Ok(())
            }
            _ => Err(out_of_order()),
        }
    }

    async fn receive_chunks(
        &mut self,
        upload: &mut Option<Box<dyn Upload>>,
        txn: &str,
    ) -> Result<(), Failure> {
        let mut received = 0u64;
        loop {
            match self.frame(REPLY_TIMEOUT).await? {
                Frame::Chunk { offset, bytes } => {
                    if offset != received {
                        return Err(protocol("bundle data is out of order"));
                    }
                    received += bytes.len() as u64;
                    with_upload(upload, move |upload| upload.write(&bytes)).await?;
                }
                Frame::Json(body) => {
                    return match serde_json::from_slice(&body) {
                        Ok(Request::BundleEnd { txn_id }) if txn_id == txn => Ok(()),
                        _ => Err(protocol("expected bundle data or its end")),
                    };
                }
            }
        }
    }
}

/// Run a blocking step on the upload, which stays in place for later steps.
async fn with_upload(
    slot: &mut Option<Box<dyn Upload>>,
    step: impl FnOnce(&mut Box<dyn Upload>) -> Result<(), Failure> + Send + 'static,
) -> Result<(), Failure> {
    let mut upload = slot.take().expect("the upload is only taken to switch");
    let (upload, result) = tokio::task::spawn_blocking(move || {
        let result = step(&mut upload);
        (upload, result)
    })
    .await
    .map_err(bug)?;
    *slot = Some(upload);
    result
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    tokio::task::spawn_blocking(work).await.map_err(bug)?
}

fn bug(error: tokio::task::JoinError) -> Failure {
    let mut failure = protocol("the node hit an internal error");
    failure.details = Some(json!({ "error": error.to_string() }));
    failure
}
