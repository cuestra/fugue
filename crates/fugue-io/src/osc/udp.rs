//! Bounded UDP transport for OSC packets.

use std::io;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvError, RecvTimeoutError, SyncSender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::{
    MAX_PACKET_SIZE, OscError, OscMessage, OscPacket, decode_packet_with_limit,
    encode_packet_with_limit,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OscDiagnostic {
    pub source: SocketAddr,
    pub error: OscError,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OscEvent {
    Packet(OscPacket),
    Diagnostic(OscDiagnostic),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OscStats {
    pub received: u64,
    pub decoded: u64,
    pub malformed: u64,
    pub oversized: u64,
    pub dropped: u64,
    pub io_errors: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OscListenerConfig {
    pub channel_capacity: usize,
    pub max_packet_size: usize,
    pub read_timeout: Duration,
}

impl Default for OscListenerConfig {
    fn default() -> Self {
        Self {
            channel_capacity: 64,
            max_packet_size: MAX_PACKET_SIZE,
            read_timeout: Duration::from_millis(10),
        }
    }
}

impl OscListenerConfig {
    fn validate(&self) -> Result<(), OscError> {
        if self.channel_capacity == 0 {
            return Err(OscError::InvalidConfig(
                "listener channel capacity must be positive".to_owned(),
            ));
        }
        if self.max_packet_size == 0 {
            return Err(OscError::InvalidConfig(
                "listener packet size must be positive".to_owned(),
            ));
        }
        if self.read_timeout.is_zero() {
            return Err(OscError::InvalidConfig(
                "listener read timeout must be positive".to_owned(),
            ));
        }
        Ok(())
    }
}

/// A UDP OSC listener running on its own thread.
///
/// Decoded packets and malformed/oversized diagnostics are forwarded through a
/// bounded `sync_channel` with `try_send`; the worker never blocks a consumer.
/// The socket only receives datagrams in this slice; sending is separate.
pub struct OscListener {
    receiver: Receiver<OscEvent>,
    local_addr: SocketAddr,
    counters: Arc<Counters>,
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl OscListener {
    pub fn bind(address: impl ToSocketAddrs) -> Result<Self, OscError> {
        Self::bind_with_config(address, OscListenerConfig::default())
    }

    pub fn bind_with_config(
        address: impl ToSocketAddrs,
        config: OscListenerConfig,
    ) -> Result<Self, OscError> {
        config.validate()?;
        let socket = UdpSocket::bind(address)?;
        socket.set_read_timeout(Some(config.read_timeout))?;
        let local_addr = socket.local_addr()?;
        let (sender, receiver) = mpsc::sync_channel(config.channel_capacity);
        let counters = Arc::new(Counters::default());
        let stop_flag = Arc::new(AtomicBool::new(false));

        let thread_counters = counters.clone();
        let thread_stop = stop_flag.clone();
        let handle = thread::Builder::new()
            .name("fugue-osc-listener".to_owned())
            .spawn(move || {
                listen_loop(socket, sender, config, thread_counters, thread_stop);
            })
            .map_err(|error| OscError::Io(error.to_string()))?;

        Ok(Self {
            receiver,
            local_addr,
            counters,
            stop_flag,
            handle: Some(handle),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn stats(&self) -> OscStats {
        self.counters.snapshot()
    }

    pub fn recv(&self) -> Result<OscEvent, RecvError> {
        self.receiver.recv()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<OscEvent, RecvTimeoutError> {
        self.receiver.recv_timeout(timeout)
    }

    pub fn try_recv(&self) -> Result<OscEvent, TryRecvError> {
        self.receiver.try_recv()
    }

    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for OscListener {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct OscSender {
    socket: UdpSocket,
    destination: SocketAddr,
}

impl OscSender {
    pub fn new(destination: impl ToSocketAddrs) -> Result<Self, OscError> {
        let mut addresses = destination
            .to_socket_addrs()
            .map_err(|error| OscError::Io(error.to_string()))?;
        let destination = addresses.next().ok_or_else(|| {
            OscError::InvalidConfig("destination resolved to no addresses".to_owned())
        })?;
        let bind = if destination.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = UdpSocket::bind(bind)?;
        socket.connect(destination)?;
        Ok(Self {
            socket,
            destination,
        })
    }

    pub fn destination(&self) -> SocketAddr {
        self.destination
    }

    pub fn local_addr(&self) -> Result<SocketAddr, OscError> {
        Ok(self.socket.local_addr()?)
    }

    pub fn send(&self, packet: &OscPacket) -> Result<usize, OscError> {
        let bytes = encode_packet_with_limit(packet, MAX_PACKET_SIZE)?;
        self.send_raw(&bytes)
    }

    pub fn send_message(&self, message: &OscMessage) -> Result<usize, OscError> {
        self.send(&OscPacket::Message(message.clone()))
    }

    /// Send bytes that the caller encoded, or malformed test data. The same
    /// packet limit applies.
    pub fn send_raw(&self, bytes: &[u8]) -> Result<usize, OscError> {
        if bytes.len() > MAX_PACKET_SIZE {
            return Err(OscError::PacketTooLarge {
                len: bytes.len(),
                max: MAX_PACKET_SIZE,
            });
        }
        Ok(self.socket.send(bytes)?)
    }
}

struct Counters {
    received: AtomicU64,
    decoded: AtomicU64,
    malformed: AtomicU64,
    oversized: AtomicU64,
    dropped: AtomicU64,
    io_errors: AtomicU64,
}

impl Default for Counters {
    fn default() -> Self {
        Self {
            received: AtomicU64::new(0),
            decoded: AtomicU64::new(0),
            malformed: AtomicU64::new(0),
            oversized: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            io_errors: AtomicU64::new(0),
        }
    }
}

impl Counters {
    fn snapshot(&self) -> OscStats {
        OscStats {
            received: self.received.load(Ordering::Relaxed),
            decoded: self.decoded.load(Ordering::Relaxed),
            malformed: self.malformed.load(Ordering::Relaxed),
            oversized: self.oversized.load(Ordering::Relaxed),
            dropped: self.dropped.load(Ordering::Relaxed),
            io_errors: self.io_errors.load(Ordering::Relaxed),
        }
    }
}

fn listen_loop(
    socket: UdpSocket,
    sender: SyncSender<OscEvent>,
    config: OscListenerConfig,
    counters: Arc<Counters>,
    stop: Arc<AtomicBool>,
) {
    let mut buffer = vec![0u8; config.max_packet_size.saturating_add(1)];
    while !stop.load(Ordering::Relaxed) {
        match socket.recv_from(&mut buffer) {
            Ok((len, source)) => {
                counters.received.fetch_add(1, Ordering::Relaxed);
                if len > config.max_packet_size {
                    counters.oversized.fetch_add(1, Ordering::Relaxed);
                    send_diagnostic(
                        &sender,
                        &counters,
                        source,
                        OscError::PacketTooLarge {
                            len,
                            max: config.max_packet_size,
                        },
                    );
                    continue;
                }
                match decode_packet_with_limit(&buffer[..len], config.max_packet_size) {
                    Ok(packet) => {
                        counters.decoded.fetch_add(1, Ordering::Relaxed);
                        if sender.try_send(OscEvent::Packet(packet)).is_err() {
                            counters.dropped.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    Err(error) => {
                        counters.malformed.fetch_add(1, Ordering::Relaxed);
                        send_diagnostic(&sender, &counters, source, error);
                    }
                }
            }
            Err(error) if is_timeout(&error) => continue,
            Err(_) => {
                counters.io_errors.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

fn send_diagnostic(
    sender: &SyncSender<OscEvent>,
    counters: &Counters,
    source: SocketAddr,
    error: OscError,
) {
    if sender
        .try_send(OscEvent::Diagnostic(OscDiagnostic { source, error }))
        .is_err()
    {
        counters.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}
