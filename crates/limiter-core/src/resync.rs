//! 3074 resync: lets the packets of a reconnection through a block.
//!
//! Port of `XboxProvider.AllowPacket`, which runs before the modules.

use std::time::{Duration, Instant};

use crate::command::Event;
use crate::packet::Packet;
use crate::traffic::{Connection, Record, Traffic};

const RECONNECT: [usize; 3] = [42, 128, 136];
const SERVICE: [usize; 9] = [36, 42, 43, 51, 57, 64, 128, 136, 233];
/// Length of an outbound packet that may be a reconnect request.
pub(crate) const RECONNECT_REQUEST: usize = 1166;
/// The one data packet that has to be accepted.
const FIRST_DATA: usize = 1258;
const LAST_SERVICE: usize = 233;

/// Resync times for one connection.
#[derive(Debug, Default)]
pub(crate) struct Resync {
    started: Option<Instant>,
    ended_inbound: Option<Instant>,
    ended_outbound: Option<Instant>,
}

impl Resync {
    fn inbound_active(&self) -> bool {
        self.ended_inbound < self.started
    }

    fn outbound_active(&self) -> bool {
        self.ended_outbound < self.started
    }
}

/// The first four payload bytes, big-endian.
fn message_id(packet: &Packet) -> Option<u32> {
    let bytes = packet.payload().get(..4)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

/// The last 100 packets of a connection, oldest first.
fn last_hundred(connection: &Connection) -> impl DoubleEndedIterator<Item = &Record> {
    let skip = connection.history.len().saturating_sub(100);
    connection.history.iter().skip(skip)
}

/// Judges a packet, or returns `None` to leave it to the modules. `enabled` is
/// whether auto-resync or a slow switch is on.
pub(crate) fn check(
    traffic: &mut Traffic,
    packet: &Packet,
    enabled: bool,
    now: Instant,
) -> Option<bool> {
    let remote = packet.remote;
    let Some(id) = message_id(packet) else {
        return Some(true);
    };
    let resync = traffic.resync(remote)?;

    if id < 4 && enabled && !resync.inbound_active() && !resync.outbound_active() {
        resync.started = Some(now);
        traffic.event(Event::ResyncStarted { remote });
    }

    let resync = traffic.resync(remote)?;
    let started = resync.started;
    let inbound_active = resync.inbound_active();
    let outbound_active = resync.outbound_active();
    match started {
        Some(started) if packet.inbound && inbound_active => {
            check_inbound(traffic, packet, id, started, outbound_active, now)
        }
        Some(_) if !packet.inbound && outbound_active => {
            let service = SERVICE.contains(&packet.len());
            let pass = [RECONNECT_REQUEST, FIRST_DATA].contains(&packet.len());
            if id >= 5 && !service && !pass {
                finish(traffic, packet);
            }
            Some(true)
        }
        _ => check_new(traffic, packet, enabled, now),
    }
}

fn finish(traffic: &mut Traffic, packet: &Packet) {
    let remote = packet.remote;
    if let Some(resync) = traffic.resync(remote) {
        if packet.inbound {
            resync.ended_inbound = Some(packet.created_at);
        } else {
            resync.ended_outbound = Some(packet.created_at);
        }
    }
    traffic.event(Event::ResyncFinished {
        remote,
        inbound: packet.inbound,
    });
    traffic.drop_held_for(remote);
}

fn check_inbound(
    traffic: &mut Traffic,
    packet: &Packet,
    id: u32,
    started: Instant,
    outbound_active: bool,
    now: Instant,
) -> Option<bool> {
    if id < 5 {
        return Some(true);
    }
    // The packet that started the resync does not count: in the original the
    // start time is read after that packet's own time.
    let recent: Vec<&Record> = last_hundred(traffic.connection(packet.remote)?)
        .filter(|record| record.created_at > started)
        .collect();
    let running = packet.created_at.saturating_duration_since(started);

    // Filter out data packets until the service packets are through.
    let length = packet.len();
    if id > 40
        && (length == LAST_SERVICE || !recent.iter().any(|r| r.length == LAST_SERVICE))
        && running < Duration::from_secs(1)
    {
        return Some(RECONNECT.contains(&length) || length == LAST_SERVICE);
    }
    if length == FIRST_DATA {
        return Some(true);
    }

    let inbound: Vec<&Record> = recent.iter().copied().filter(|r| r.inbound).collect();
    if let [.., previous, _] = inbound[..] {
        let service = previous.length != FIRST_DATA && SERVICE.contains(&length);
        // If upload has resynced and download still fails, pass one upload.
        let stuck = !outbound_active
            && inbound.len() > 2
            && running > Duration::from_millis(1500)
            && inbound.iter().rev().take(3).all(|r| r.length < 52);
        if stuck {
            let upload = recent.iter().find(|r| !r.inbound && !r.sent).map(|r| r.id);
            if let Some(upload) = upload {
                traffic.send_record(packet.remote, upload, now);
            }
        }
        if service {
            return Some(true);
        }
    }

    finish(traffic, packet);
    Some(true)
}

/// Two different reconnect packets in a row in one direction start a resync.
fn check_new(traffic: &mut Traffic, packet: &Packet, enabled: bool, now: Instant) -> Option<bool> {
    if !enabled || !RECONNECT.contains(&packet.len()) {
        return None;
    }
    let previous = last_hundred(traffic.connection(packet.remote)?)
        .rev()
        .filter(|record| record.inbound == packet.inbound)
        .nth(1)?;
    if !RECONNECT.contains(&previous.length) || previous.length == packet.len() {
        return None;
    }
    let previous = previous.id;
    traffic.send_record(packet.remote, previous, now);
    if let Some(resync) = traffic.resync(packet.remote) {
        resync.started = Some(now);
    }
    traffic.event(Event::ResyncStarted {
        remote: packet.remote,
    });
    Some(true)
}
