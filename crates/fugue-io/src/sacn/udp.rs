//! UDP transport and level effects for sACN.

use std::io;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use super::{
    SACN_MAX_PACKET_SIZE, SACN_MAX_PRIORITY, SACN_MAX_UNIVERSE, SacnError, SacnPacket,
    encode_packet, validate_source_name,
};

const RECEIVE_BUFFER: usize = 2_048;

/// One lighting effect: one universe/channel/level with a priority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SacnLevel {
    pub universe: u16,
    pub channel: u16,
    pub level: u8,
    pub priority: u8,
}

impl SacnLevel {
    pub fn new(universe: u16, channel: u16, level: u8, priority: u8) -> Self {
        Self {
            universe,
            channel,
            level,
            priority,
        }
    }

    pub fn intensity(universe: u16, level: u8) -> Self {
        Self::new(universe, 1, level, 100)
    }

    pub fn validate(&self) -> Result<(), SacnError> {
        if !(1..=SACN_MAX_UNIVERSE).contains(&self.universe) {
            return Err(SacnError::InvalidUniverse(self.universe));
        }
        if !(1..=super::SACN_SLOTS as u16).contains(&self.channel) {
            return Err(SacnError::InvalidChannel(self.channel));
        }
        if self.priority > SACN_MAX_PRIORITY {
            return Err(SacnError::InvalidPriority(self.priority));
        }
        Ok(())
    }
}

impl Default for SacnLevel {
    fn default() -> Self {
        Self::intensity(1, 0)
    }
}

pub struct SacnSender {
    socket: UdpSocket,
    destination: SocketAddr,
    cid: [u8; 16],
    source_name: String,
    sequence: AtomicU8,
}

impl SacnSender {
    pub fn new(
        destination: impl ToSocketAddrs,
        cid: [u8; 16],
        source_name: impl Into<String>,
    ) -> Result<Self, SacnError> {
        let source_name = source_name.into();
        validate_source_name(&source_name)?;
        let mut addresses = destination
            .to_socket_addrs()
            .map_err(|error| SacnError::Io(error.to_string()))?;
        let destination = addresses
            .next()
            .ok_or_else(|| SacnError::Io("destination resolved to no addresses".to_owned()))?;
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
            cid,
            source_name,
            sequence: AtomicU8::new(0),
        })
    }

    pub fn destination(&self) -> SocketAddr {
        self.destination
    }

    pub fn local_addr(&self) -> Result<SocketAddr, SacnError> {
        Ok(self.socket.local_addr()?)
    }

    /// Send a fully specified packet; the caller owns its sequence number.
    pub fn send(&self, packet: &SacnPacket) -> Result<usize, SacnError> {
        let bytes = encode_packet(packet)?;
        if bytes.len() > SACN_MAX_PACKET_SIZE {
            return Err(SacnError::PacketTooLarge {
                len: bytes.len(),
                max: SACN_MAX_PACKET_SIZE,
            });
        }
        Ok(self.socket.send(&bytes)?)
    }

    /// Send one channel level, assigning the next sequence number. Slots are
    /// zero except for the requested channel.
    pub fn send_level(&self, level: &SacnLevel) -> Result<usize, SacnError> {
        level.validate()?;
        self.send_channels(
            level.universe,
            &[(level.channel, level.level)],
            level.priority,
        )
    }

    /// Send one universe frame with several channel levels. This is the path
    /// used by a fixture adapter: pan, tilt and dimmer land in one packet
    /// rather than as separate single-channel packets.
    pub fn send_channels(
        &self,
        universe: u16,
        channels: &[(u16, u8)],
        priority: u8,
    ) -> Result<usize, SacnError> {
        if !(1..=SACN_MAX_UNIVERSE).contains(&universe) {
            return Err(SacnError::InvalidUniverse(universe));
        }
        if priority > SACN_MAX_PRIORITY {
            return Err(SacnError::InvalidPriority(priority));
        }
        let mut packet = SacnPacket::new(self.cid, self.source_name.clone(), universe);
        packet.priority = priority;
        packet.sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        for (channel, level) in channels {
            packet.set_channel(*channel, *level)?;
        }
        self.send(&packet)
    }

    pub fn send_intensity(&self, universe: u16, level: u8) -> Result<usize, SacnError> {
        self.send_level(&SacnLevel::intensity(universe, level))
    }
}

pub struct SacnReceiver {
    socket: UdpSocket,
    buffer: Vec<u8>,
}

impl SacnReceiver {
    pub fn bind(address: impl ToSocketAddrs) -> Result<Self, SacnError> {
        let socket = UdpSocket::bind(address)?;
        Ok(Self {
            socket,
            buffer: vec![0u8; RECEIVE_BUFFER],
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, SacnError> {
        Ok(self.socket.local_addr()?)
    }

    pub fn recv(&mut self) -> Result<SacnPacket, SacnError> {
        self.socket.set_read_timeout(None)?;
        self.recv_from().map(|(packet, _)| packet)
    }

    pub fn recv_from(&mut self) -> Result<(SacnPacket, SocketAddr), SacnError> {
        let (len, source) = self.socket.recv_from(&mut self.buffer)?;
        let packet = super::decode_packet(&self.buffer[..len])?;
        Ok((packet, source))
    }

    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<SacnPacket, SacnError> {
        self.recv_timeout_from(timeout).map(|(packet, _)| packet)
    }

    pub fn recv_timeout_from(
        &mut self,
        timeout: Duration,
    ) -> Result<(SacnPacket, SocketAddr), SacnError> {
        self.socket.set_read_timeout(Some(timeout))?;
        match self.socket.recv_from(&mut self.buffer) {
            Ok((len, source)) => {
                let packet = super::decode_packet(&self.buffer[..len])?;
                Ok((packet, source))
            }
            Err(error) if is_timeout(&error) => Err(SacnError::Timeout),
            Err(error) => Err(SacnError::Io(error.to_string())),
        }
    }
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}
