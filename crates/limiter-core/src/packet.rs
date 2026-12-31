//! Parsing and editing captured packets.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Instant;

use crate::provider::ProviderId;

const TCP: u8 = 6;
const UDP: u8 = 17;

/// TCP FIN flag.
pub const FIN: u8 = 0x01;
/// TCP SYN flag.
pub const SYN: u8 = 0x02;
/// TCP RST flag.
pub const RST: u8 = 0x04;
/// TCP PSH flag.
pub const PSH: u8 = 0x08;
/// TCP ACK flag.
pub const ACK: u8 = 0x10;

/// A `WINDIVERT_ADDRESS`, carried along so that a packet goes back the way it
/// came. Only the direction is read.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C, align(8))]
pub struct DivertAddress(pub [u8; 80]);

impl DivertAddress {
    /// Whether the packet was leaving this PC: the `Outbound` flag, bit 17 of
    /// the little-endian flags after the 8-byte timestamp.
    pub fn is_outbound(&self) -> bool {
        self.0[10] & 0x02 != 0
    }
}

impl Default for DivertAddress {
    fn default() -> Self {
        Self([0; 80])
    }
}

impl std::fmt::Debug for DivertAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DivertAddress(..)")
    }
}

/// Packet bytes as captured, from the IP header on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPacket {
    /// The bytes.
    pub data: Vec<u8>,
    /// Where it came from and which way it goes.
    pub addr: DivertAddress,
}

/// A packet to put back on the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutPacket {
    /// Bytes and address.
    pub raw: RawPacket,
    /// The packet was built or edited. Its checksums are already right, but the
    /// address must be updated to say so (`WinDivertHelperCalcChecksums`).
    pub recalculate: bool,
}

/// A parsed UDP or TCP packet.
#[derive(Debug, Clone)]
pub struct Packet {
    raw: RawPacket,
    transport: usize,
    payload: usize,
    end: usize,
    edited: bool,
    /// True if it was coming in.
    pub inbound: bool,
    /// The far end.
    pub remote: SocketAddr,
    /// TCP sequence number.
    pub seq: Option<u32>,
    /// TCP acknowledgement number, if the ACK flag is set.
    pub ack: Option<u32>,
    /// TCP flags.
    pub flags: u8,
    /// When it was captured, or when a held packet is due.
    pub created_at: Instant,
    /// It is, or was, held back.
    pub(crate) delayed: bool,
    /// It was not sent when it was captured.
    pub(crate) waited: bool,
    /// Its entry in the connection history.
    pub(crate) record: u64,
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn put(data: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(target) = data.get_mut(at..at + bytes.len()) {
        target.copy_from_slice(bytes);
    }
}

/// What the IP header says.
struct Network {
    protocol: u8,
    transport: usize,
    end: usize,
    source: IpAddr,
    target: IpAddr,
}

fn parse_v4(data: &[u8]) -> Option<Network> {
    let header = usize::from(data.first()? & 0x0F) * 4;
    let end = usize::from(be16(data, 2)?);
    // Later fragments have no port numbers.
    let fragment = be16(data, 6)? & 0x1FFF;
    if header < 20 || end < header || end > data.len() || fragment != 0 {
        return None;
    }
    Some(Network {
        protocol: *data.get(9)?,
        transport: header,
        end,
        source: Ipv4Addr::from(be32(data, 12)?).into(),
        target: Ipv4Addr::from(be32(data, 16)?).into(),
    })
}

fn parse_v6(data: &[u8]) -> Option<Network> {
    let address = |at: usize| -> Option<IpAddr> {
        let bytes: [u8; 16] = data.get(at..at + 16)?.try_into().ok()?;
        Some(Ipv6Addr::from(bytes).into())
    };
    let end = 40 + usize::from(be16(data, 4)?);
    if end > data.len() {
        return None;
    }
    let mut protocol = *data.get(6)?;
    let mut transport = 40;
    // Skip extension headers. Real packets have very few.
    for _ in 0..8 {
        let length = || Some(usize::from(*data.get(transport + 1)?));
        let skip = match protocol {
            0 | 43 | 60 => (length()? + 1) * 8,
            44 if be16(data, transport + 2)? & 0xFFF8 == 0 => 8,
            44 => return None,
            51 => (length()? + 2) * 4,
            _ => break,
        };
        protocol = *data.get(transport)?;
        transport += skip;
    }
    Some(Network {
        protocol,
        transport,
        end,
        source: address(8)?,
        target: address(24)?,
    })
}

impl Packet {
    /// Parses a captured packet, or hands it back if it is not a complete
    /// packet of the provider's protocol.
    ///
    /// Direction comes from the address. The original looked at the source port,
    /// which gets uploads wrong when the local port is in the range as well.
    pub fn parse(provider: ProviderId, raw: RawPacket, now: Instant) -> Result<Self, RawPacket> {
        let Some(parts) = Parts::read(provider, &raw) else {
            return Err(raw);
        };
        Ok(Self {
            transport: parts.transport,
            payload: parts.payload,
            end: parts.end,
            edited: false,
            inbound: parts.inbound,
            remote: parts.remote,
            seq: parts.seq,
            ack: parts.ack,
            flags: parts.flags,
            created_at: now,
            delayed: false,
            waited: false,
            record: 0,
            raw,
        })
    }

    /// The data after the UDP or TCP header.
    pub fn payload(&self) -> &[u8] {
        self.raw.data.get(self.payload..self.end).unwrap_or(&[])
    }

    /// Payload length.
    pub fn len(&self) -> usize {
        self.end - self.payload
    }

    /// The port on this PC.
    pub(crate) fn local_port(&self) -> u16 {
        let at = self.transport + if self.inbound { 2 } else { 0 };
        be16(&self.raw.data, at).unwrap_or(0)
    }

    /// Whether there is no payload.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether all of these TCP flags are set.
    pub fn has(&self, flags: u8) -> bool {
        self.flags & flags == flags
    }

    pub(crate) fn set_seq(&mut self, seq: u32) {
        put(&mut self.raw.data, self.transport + 4, &seq.to_be_bytes());
        self.seq = Some(seq);
        self.edited = true;
    }

    pub(crate) fn set_ack(&mut self, ack: u32) {
        put(&mut self.raw.data, self.transport + 8, &ack.to_be_bytes());
        self.ack = Some(ack);
        self.edited = true;
    }

    /// Whether its header was changed.
    pub(crate) fn is_edited(&self) -> bool {
        self.edited
    }

    /// Changes how much data the sender of this TCP packet says it can take.
    pub(crate) fn set_window(&mut self, window: u16) {
        let bytes = window.to_be_bytes();
        put(&mut self.raw.data, self.transport + 14, &bytes);
        self.edited = true;
    }

    /// IPv4 identification field.
    pub(crate) fn ip_id(&self) -> Option<u16> {
        self.remote.is_ipv4().then(|| be16(&self.raw.data, 4))?
    }

    pub(crate) fn into_out(mut self) -> OutPacket {
        if self.edited {
            self.fix_checksums();
        }
        OutPacket {
            raw: self.raw,
            recalculate: self.edited,
        }
    }

    /// Only TCP packets are ever edited.
    fn fix_checksums(&mut self) {
        let data = &mut self.raw.data;
        let (addresses, length) = if self.remote.is_ipv4() {
            put(data, 10, &[0, 0]);
            let header = data.get(..self.transport).unwrap_or(&[]);
            let sum = checksum(&[header]);
            put(data, 10, &sum.to_be_bytes());
            (12..20, self.end - self.transport)
        } else {
            (8..40, self.end - self.transport)
        };
        put(data, self.transport + 16, &[0, 0]);
        let sum = checksum(&[
            data.get(addresses).unwrap_or(&[]),
            &u32::from(TCP).to_be_bytes(),
            &u32::try_from(length).unwrap_or(0).to_be_bytes(),
            data.get(self.transport..self.end).unwrap_or(&[]),
        ]);
        put(data, self.transport + 16, &sum.to_be_bytes());
    }
}

/// Everything read from the headers.
struct Parts {
    transport: usize,
    payload: usize,
    end: usize,
    inbound: bool,
    remote: SocketAddr,
    seq: Option<u32>,
    ack: Option<u32>,
    flags: u8,
}

impl Parts {
    fn read(provider: ProviderId, raw: &RawPacket) -> Option<Self> {
        let data = &raw.data;
        let network = match data.first()? >> 4 {
            4 => parse_v4(data)?,
            6 => parse_v6(data)?,
            _ => return None,
        };
        let Network { transport, end, .. } = network;
        let source_port = be16(data, transport)?;
        let target_port = be16(data, transport + 2)?;

        let mut seq = None;
        let mut ack = None;
        let mut flags = 0;
        let header = if provider.is_tcp() {
            if network.protocol != TCP {
                return None;
            }
            flags = *data.get(transport + 13)?;
            seq = be32(data, transport + 4);
            if flags & ACK != 0 {
                ack = be32(data, transport + 8);
            }
            let header = usize::from(*data.get(transport + 12)? >> 4) * 4;
            if header < 20 {
                return None;
            }
            header
        } else {
            if network.protocol != UDP {
                return None;
            }
            8
        };
        let payload = transport + header;
        if payload > end {
            return None;
        }

        let inbound = !raw.addr.is_outbound();
        let remote = if inbound {
            SocketAddr::new(network.source, source_port)
        } else {
            SocketAddr::new(network.target, target_port)
        };
        if !provider.ports().contains(&remote.port()) {
            return None;
        }
        Some(Self {
            transport,
            payload,
            end,
            inbound,
            remote,
            seq,
            ack,
            flags,
        })
    }
}

/// The internet checksum. Every part but the last must have an even length.
fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum: u32 = 0;
    for part in parts {
        for pair in part.chunks(2) {
            let high = pair.first().copied().unwrap_or(0);
            let low = pair.get(1).copied().unwrap_or(0);
            sum += u32::from(u16::from_be_bytes([high, low]));
        }
    }
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !u16::try_from(sum).unwrap_or(0)
}

/// What a reset needs from an earlier packet in the same direction.
#[derive(Debug, Clone)]
pub(crate) struct ResetTemplate {
    /// Source and target address. `None` for IPv6, which is not supported.
    addresses: Option<[u8; 8]>,
    /// Source and target port.
    ports: [u8; 4],
    window: [u8; 2],
    /// The don't-fragment flag.
    fragment: u8,
    addr: DivertAddress,
    pub created_at: Instant,
}

impl ResetTemplate {
    pub fn new(packet: &Packet) -> Option<Self> {
        let data = &packet.raw.data;
        let addresses = if packet.remote.is_ipv4() {
            Some(data.get(12..20)?.try_into().ok()?)
        } else {
            None
        };
        let at = packet.transport;
        Some(Self {
            addresses,
            ports: data.get(at..at + 4)?.try_into().ok()?,
            window: data.get(at + 14..at + 16)?.try_into().ok()?,
            fragment: *data.get(6)? & 0x40,
            addr: packet.raw.addr,
            created_at: packet.created_at,
        })
    }

    pub fn is_ipv4(&self) -> bool {
        self.addresses.is_some()
    }

    /// Builds a bare 40-byte IPv4 reset. The sequence number is left at 0 for
    /// the TCP cache to fill in.
    pub fn build(&self, provider: ProviderId, ip_id: u16, now: Instant) -> Option<Packet> {
        let mut data = vec![0; 40];
        put(&mut data, 0, &[0x45, 0, 0, 40]);
        put(&mut data, 4, &ip_id.to_be_bytes());
        put(&mut data, 6, &[self.fragment, 0, 128, TCP]);
        put(&mut data, 12, &self.addresses?);
        put(&mut data, 20, &self.ports);
        put(&mut data, 32, &[5 << 4, RST]);
        put(&mut data, 34, &self.window);
        let raw = RawPacket {
            data,
            addr: self.addr,
        };
        let mut packet = Packet::parse(provider, raw, now).ok()?;
        packet.edited = true;
        Some(packet)
    }
}
