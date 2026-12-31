//! Builds packets and drives an engine with a fake clock.
#![allow(dead_code)]

use std::time::{Duration, Instant};

use limiter_core::*;

pub const LOCAL: [u8; 4] = [192, 168, 1, 10];
pub const PEER: [u8; 4] = [10, 0, 0, 1];
pub const OTHER: [u8; 4] = [10, 0, 0, 2];
const LOCAL_PORT: u16 = 50_000;

pub fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// A payload whose first four bytes are a big-endian message id.
pub fn message(id: u32, length: usize) -> Vec<u8> {
    let mut data = vec![0xAB; length];
    let bytes = id.to_be_bytes();
    let count = length.min(4);
    data[..count].copy_from_slice(&bytes[..count]);
    data
}

pub fn addr(inbound: bool) -> DivertAddress {
    let mut bytes = [0x55; 80];
    // The Outbound flag. The bits around it are set and must not matter.
    bytes[10] = if inbound { 0xFD } else { 0x02 };
    DivertAddress(bytes)
}

fn ends(peer: [u8; 4], port: u16, inbound: bool) -> ([u8; 4], [u8; 4], u16, u16) {
    if inbound {
        (peer, LOCAL, port, LOCAL_PORT)
    } else {
        (LOCAL, peer, LOCAL_PORT, port)
    }
}

fn ipv4(protocol: u8, source: [u8; 4], target: [u8; 4], id: u16, body: &[u8]) -> Vec<u8> {
    let total = u16::try_from(20 + body.len()).unwrap();
    let mut data = vec![0x45, 0];
    data.extend(total.to_be_bytes());
    data.extend(id.to_be_bytes());
    data.extend([0x40, 0, 57, protocol, 0, 0]);
    data.extend(source);
    data.extend(target);
    data.extend(body);
    data
}

pub fn udp(peer: [u8; 4], port: u16, inbound: bool, payload: &[u8]) -> RawPacket {
    let (source, target, from, to) = ends(peer, port, inbound);
    let mut body = Vec::new();
    body.extend(from.to_be_bytes());
    body.extend(to.to_be_bytes());
    body.extend(u16::try_from(8 + payload.len()).unwrap().to_be_bytes());
    body.extend([0, 0]);
    body.extend(payload);
    RawPacket {
        data: ipv4(17, source, target, 1, &body),
        addr: addr(inbound),
    }
}

#[derive(Clone, Copy)]
pub struct Segment {
    pub inbound: bool,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub length: usize,
}

pub const DATA: u8 = PSH | ACK;

pub fn segment(inbound: bool, seq: u32, ack: u32, length: usize) -> Segment {
    Segment {
        inbound,
        seq,
        ack,
        flags: DATA,
        length,
    }
}

fn tcp_body(port: u16, segment: Segment, fill: &[u8]) -> Vec<u8> {
    let (_, _, from, to) = ends(PEER, port, segment.inbound);
    let mut body = Vec::new();
    body.extend(from.to_be_bytes());
    body.extend(to.to_be_bytes());
    body.extend(segment.seq.to_be_bytes());
    body.extend(segment.ack.to_be_bytes());
    body.extend([5 << 4, segment.flags, 0x12, 0x34, 0, 0, 0, 0]);
    body.extend(fill);
    body.resize(20 + segment.length.max(fill.len()), 0x55);
    body
}

pub fn tcp(port: u16, segment: Segment) -> RawPacket {
    tcp_with(port, segment, 100, &[])
}

pub fn tcp_with(port: u16, segment: Segment, id: u16, fill: &[u8]) -> RawPacket {
    tcp_on(LOCAL_PORT, PEER, port, segment, id, fill)
}

pub fn tcp_on(
    local_port: u16,
    peer: [u8; 4],
    port: u16,
    segment: Segment,
    id: u16,
    fill: &[u8],
) -> RawPacket {
    let (source, target) = if segment.inbound {
        (peer, LOCAL)
    } else {
        (LOCAL, peer)
    };
    let (from, to) = if segment.inbound {
        (port, local_port)
    } else {
        (local_port, port)
    };
    let mut body = Vec::new();
    body.extend(from.to_be_bytes());
    body.extend(to.to_be_bytes());
    body.extend(segment.seq.to_be_bytes());
    body.extend(segment.ack.to_be_bytes());
    body.extend([5 << 4, segment.flags, 0x12, 0x34, 0, 0, 0, 0]);
    body.extend(fill);
    body.resize(20 + segment.length.max(fill.len()), 0x55);
    RawPacket {
        data: ipv4(6, source, target, id, &body),
        addr: addr(segment.inbound),
    }
}

/// An IPv6 packet, with a hop-by-hop header in front if asked.
pub fn ipv6(protocol: u8, inbound: bool, extension: bool, body: &[u8]) -> RawPacket {
    let local = [0xFD; 16];
    let peer = [0x20; 16];
    let (source, target) = if inbound {
        (peer, local)
    } else {
        (local, peer)
    };
    let extra: &[u8] = if extension {
        &[protocol, 0, 0, 0, 0, 0, 0, 0]
    } else {
        &[]
    };
    let mut data = vec![0x60, 0, 0, 0];
    data.extend(
        u16::try_from(extra.len() + body.len())
            .unwrap()
            .to_be_bytes(),
    );
    data.extend([if extension { 0 } else { protocol }, 64]);
    data.extend(source);
    data.extend(target);
    data.extend(extra);
    data.extend(body);
    RawPacket {
        data,
        addr: addr(inbound),
    }
}

pub fn tcp6(port: u16, segment: Segment, extension: bool) -> RawPacket {
    let body = tcp_body(port, segment, &[]);
    ipv6(6, segment.inbound, extension, &body)
}

pub fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

/// Sequence number, acknowledgement number and flags of an IPv4 segment.
pub fn numbers(packet: &OutPacket) -> (u32, u32, u8) {
    let data = &packet.raw.data;
    (be32(data, 24), be32(data, 28), data[33])
}

fn sum(parts: &[&[u8]]) -> u16 {
    let bytes: Vec<u8> = parts.concat();
    let total: u64 = bytes
        .chunks(2)
        .map(|pair| u64::from(pair[0]) * 256 + u64::from(*pair.get(1).unwrap_or(&0)))
        .sum();
    // One's complement sum by arithmetic instead of folding.
    u16::try_from(total % 0xFFFF).unwrap()
}

/// Checks the checksums of a TCP packet: with them included, the sum is zero.
pub fn assert_checksums(packet: &OutPacket) {
    let data = &packet.raw.data;
    let (addresses, start) = if data[0] >> 4 == 4 {
        assert_eq!(sum(&[&data[..20]]), 0, "IP checksum");
        (&data[12..20], 20)
    } else {
        (&data[8..40], 40)
    };
    let length = u32::try_from(data.len() - start).unwrap().to_be_bytes();
    assert_eq!(
        sum(&[addresses, &[0, 0, 0, 6], &length, &data[start..]]),
        0,
        "TCP checksum"
    );
}

pub struct Rig {
    pub engine: ProviderEngine,
    pub t0: Instant,
    pub now: Instant,
    pub events: Vec<Event>,
}

impl Rig {
    /// An engine with these modules enabled.
    pub fn new(provider: ProviderId, modules: &[ModuleId]) -> Self {
        let now = Instant::now();
        let mut rig = Self {
            engine: ProviderEngine::new(provider),
            t0: now,
            now,
            events: Vec::new(),
        };
        for module in modules {
            rig.command(Command::Enable(*module, true));
        }
        rig.events.clear();
        rig
    }

    fn sort(&mut self, actions: Vec<Action>) -> Vec<OutPacket> {
        let mut sent = Vec::new();
        for action in actions {
            match action {
                Action::Send(packet) => sent.push(packet),
                Action::Event(event) => self.events.push(event),
            }
        }
        sent
    }

    pub fn command(&mut self, command: Command) -> Vec<OutPacket> {
        let actions = self.engine.command(command, self.now);
        self.sort(actions)
    }

    pub fn set(&mut self, switch: Switch, on: bool) -> Vec<OutPacket> {
        self.command(Command::Set(switch, on))
    }

    /// Shuts the engine down as the app does when it quits.
    pub fn shutdown(&mut self) -> Vec<OutPacket> {
        let actions = self.engine.shutdown(self.now);
        self.sort(actions)
    }

    pub fn packet(&mut self, raw: RawPacket) -> Vec<OutPacket> {
        let actions = self.engine.on_packet(raw, self.now);
        self.sort(actions)
    }

    /// Whether a packet goes straight through, unchanged and alone.
    pub fn passes(&mut self, raw: RawPacket) -> bool {
        let sent = self.packet(raw.clone());
        assert!(sent.len() <= 1, "something else was sent too");
        sent.first().is_some_and(|packet| packet.raw == raw)
    }

    /// Moves the clock to `time` ms, polling at each deadline. Returns what was
    /// sent and when.
    pub fn run_to(&mut self, time: u64) -> Vec<(u64, OutPacket)> {
        let end = self.t0 + ms(time);
        let mut sent = Vec::new();
        let mut polls = 0;
        while let Some(due) = self.engine.next_deadline().filter(|due| *due <= end) {
            self.now = self.now.max(due);
            let actions = self.engine.poll(self.now);
            let at = u64::try_from((self.now - self.t0).as_millis()).unwrap();
            sent.extend(self.sort(actions).into_iter().map(|packet| (at, packet)));
            polls += 1;
            assert!(polls < 100_000, "poll makes no progress");
        }
        self.now = end;
        let actions = self.engine.poll(self.now);
        assert!(self.sort(actions).is_empty(), "missed a deadline");
        sent
    }

    pub fn is_on(&self, switch: Switch) -> bool {
        self.engine
            .snapshot()
            .modules
            .iter()
            .any(|module| module.switches.contains(&(switch, true)))
    }

    pub fn held(&self) -> usize {
        self.engine.snapshot().held
    }

    pub fn saw(&self, wanted: impl Fn(&Event) -> bool) -> bool {
        self.events.iter().any(wanted)
    }
}

pub fn times(sent: &[(u64, OutPacket)]) -> Vec<u64> {
    sent.iter().map(|(time, _)| *time).collect()
}
