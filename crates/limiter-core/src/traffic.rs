//! Connections, held packets and outgoing actions, shared by a provider's modules.
//!
//! Port of `PacketProviderBase` without its tasks and database.
//!
//! There are three places a packet can wait:
//!
//! - `held`: UDP copies with a due time, owned by the module that held them.
//! - a connection's blocked TCP segments, which can have several owners. See
//!   [`crate::tcp`].
//! - `queue`: packets every module let through, but that a size filter delays.
//!   Later packets of the same connection and direction queue up behind them.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::command::{Action, Counters, Event, ModuleId, PacketOutcome, ReconnectProblem};
use crate::packet::{Packet, RawPacket, ResetTemplate, FIN, RST};
use crate::provider::ProviderId;
use crate::resync::Resync;
use crate::tcp::{Blocked, TcpCache};

/// History entries per connection. Nothing looks further back than 100.
const MAX_HISTORY: usize = 256;
/// Held packets per provider before the oldest are dropped.
const MAX_HELD: usize = 2048;
const DROP_WHEN_FULL: usize = 16;
/// Delay calls closer together than this are one burst.
const BURST: Duration = Duration::from_millis(10);
/// How long an idle connection's sequence and resync state is kept.
const FORGET_AFTER: Duration = Duration::from_secs(10 * 60);
const MAX_CONNECTIONS: usize = 1024;
const TIDY_EVERY: Duration = Duration::from_secs(1);

/// A packet that was seen.
#[derive(Debug)]
pub(crate) struct Record {
    pub id: u64,
    pub inbound: bool,
    pub length: usize,
    pub sent: bool,
    pub created_at: Instant,
    /// Kept for blocked 3074 packets, which a resync may still send.
    packet: Option<Packet>,
}

#[derive(Debug)]
pub(crate) struct Connection {
    pub history: VecDeque<Record>,
    pub tcp: TcpCache,
    pub resync: Resync,
    /// Last delay call per direction, outbound first.
    last_delay: [Option<Instant>; 2],
    /// Last packet with data per direction, outbound first.
    template: [Option<ResetTemplate>; 2],
    ip_id: [Option<u16>; 2],
    seen: Instant,
}

impl Connection {
    fn new(now: Instant) -> Self {
        Self {
            history: VecDeque::new(),
            tcp: TcpCache::default(),
            resync: Resync::default(),
            last_delay: [None; 2],
            template: [None, None],
            ip_id: [None; 2],
            seen: now,
        }
    }

    fn holds_packets(&self) -> bool {
        !self.tcp.inbound.blocked.is_empty() || !self.tcp.outbound.blocked.is_empty()
    }

    /// The last 50 packets were all small inbound ones.
    pub fn is_read_only(&self) -> bool {
        self.history
            .iter()
            .rev()
            .take(50)
            .all(|record| record.inbound && record.length < 100)
    }
}

/// A delayed packet. It is due at its `created_at`.
#[derive(Debug)]
struct Held {
    packet: Packet,
    owner: ModuleId,
}

/// One connection's held packets being sent with a gap between them.
#[derive(Debug)]
struct PacedFlush {
    packets: VecDeque<Packet>,
    gap: Duration,
    next: Instant,
}

/// What happens to a TCP segment once nothing holds it any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Release {
    Send,
    /// Send it unless it would close the connection.
    SendOpen,
    Drop,
}

/// A packet delayed by a size filter.
#[derive(Debug)]
struct Queued {
    packet: Packet,
    due: Instant,
}

/// One module's bit in a set of claims.
fn claim(owner: ModuleId) -> u32 {
    1 << (owner as u32)
}

#[derive(Debug)]
pub(crate) struct Traffic {
    pub provider: ProviderId,
    connections: HashMap<SocketAddr, Connection>,
    held: Vec<Held>,
    flushes: Vec<PacedFlush>,
    out: Vec<Action>,
    queue: VecDeque<Queued>,
    /// 3074 Perma is on: nothing that was held may go out.
    pub sealed: bool,
    /// 3074 Motes is on: Buffering and Auto-resync count as off.
    pub no_buffering: bool,
    /// Set when a UDP packet is kept, to how. The engine clears it.
    pub kept: Option<PacketOutcome>,
    next_record: u64,
    next_tidy: Option<Instant>,
    pub counters: Counters,
    pub instance_started: Option<Instant>,
    pub last_packet: Option<Instant>,
}

impl Traffic {
    pub fn new(provider: ProviderId) -> Self {
        Self {
            provider,
            connections: HashMap::new(),
            held: Vec::new(),
            flushes: Vec::new(),
            out: Vec::new(),
            queue: VecDeque::new(),
            sealed: false,
            no_buffering: false,
            kept: None,
            next_record: 1,
            next_tidy: None,
            counters: Counters::default(),
            instance_started: None,
            last_packet: None,
        }
    }

    pub fn take(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.out)
    }

    pub fn event(&mut self, event: Event) {
        self.out.push(Action::Event(event));
    }

    pub fn connection(&self, remote: SocketAddr) -> Option<&Connection> {
        self.connections.get(&remote)
    }

    pub fn resync(&mut self, remote: SocketAddr) -> Option<&mut Resync> {
        self.connections
            .get_mut(&remote)
            .map(|connection| &mut connection.resync)
    }

    /// Connections with recent traffic.
    pub fn live_connections(&self) -> usize {
        self.connections
            .values()
            .filter(|connection| !connection.history.is_empty())
            .count()
    }

    /// Packets waiting in any queue.
    pub fn held_packets(&self) -> usize {
        let blocked = |c: &Connection| c.tcp.inbound.blocked.len() + c.tcp.outbound.blocked.len();
        self.held.len()
            + self.queue.len()
            + self.flushes.iter().map(|f| f.packets.len()).sum::<usize>()
            + self.connections.values().map(blocked).sum::<usize>()
    }

    /// Whether something here is still to be sent, or may be: a 3074 resync can
    /// send a blocked packet for as long as it is in the history.
    ///
    /// Nothing else is left over from a block. Packets that come after released
    /// or dropped TCP segments keep their own numbers.
    pub fn needs_divert(&self) -> bool {
        let unsent = |record: &Record| record.packet.is_some() && !record.sent;
        self.held_packets() > 0
            || self
                .connections
                .values()
                .any(|connection| connection.history.iter().any(unsent))
    }

    /// Packets one module holds. A TCP segment counts for each of its owners.
    pub fn held_by(&self, owner: ModuleId) -> usize {
        let segments: usize = self
            .connections
            .values()
            .flat_map(|connection| &connection.tcp.inbound.blocked)
            .filter(|blocked| blocked.claims & claim(owner) != 0)
            .count();
        let held = self.held.iter().filter(|held| held.owner == owner);
        segments + held.count()
    }

    /// Packets waiting for a size filter.
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    pub fn flushing(&self) -> bool {
        !self.flushes.is_empty()
    }

    /// Passes on a packet that could not be parsed.
    pub fn pass_raw(&mut self, raw: RawPacket) {
        self.counters.unparsed_packets += 1;
        self.out.push(Action::Send(crate::packet::OutPacket {
            raw,
            recalculate: false,
        }));
    }

    /// Adds a packet to its connection's history (`StorePacket`).
    pub fn store(&mut self, packet: &mut Packet, now: Instant) {
        let id = self.next_record;
        self.next_record += 1;
        packet.record = id;

        let connection = self
            .connections
            .entry(packet.remote)
            .or_insert_with(|| Connection::new(now));
        connection.seen = now;
        connection.history.push_back(Record {
            id,
            inbound: packet.inbound,
            length: packet.len(),
            sent: false,
            created_at: packet.created_at,
            packet: None,
        });
        if connection.history.len() > MAX_HISTORY {
            connection.history.pop_front();
        }
        let direction = usize::from(packet.inbound);
        if self.provider.is_tcp() {
            connection.ip_id[direction] = packet.ip_id();
            if !packet.is_empty() {
                connection.template[direction] = ResetTemplate::new(packet);
            }
        }

        if self.provider == ProviderId::Xbox3074 {
            let quiet = self
                .last_packet
                .is_none_or(|last| now.saturating_duration_since(last) > Duration::from_secs(10));
            if quiet {
                self.instance_started = Some(now);
                self.event(Event::InstanceStarted);
            }
            self.last_packet = Some(packet.created_at);
        }
    }

    /// When the last queued packet of the same connection and direction is due.
    fn last_queued(&self, packet: &Packet) -> Option<Instant> {
        self.queue
            .iter()
            .rev()
            .find(|q| q.packet.remote == packet.remote && q.packet.inbound == packet.inbound)
            .map(|queued| queued.due)
    }

    /// Whether [`Self::forward`] would not send this packet right away.
    pub fn must_queue(&self, packet: &Packet, delay: Option<Duration>) -> bool {
        delay.is_some() || self.last_queued(packet).is_some()
    }

    /// Sends a stored packet after `delay`, or behind earlier packets of its
    /// connection and direction that are still queued.
    pub fn forward(&mut self, mut packet: Packet, delay: Option<Duration>, now: Instant) {
        let last = self.last_queued(&packet);
        if delay.is_none() && last.is_none() {
            self.send(packet);
            return;
        }
        if self.queue.len() >= MAX_HELD {
            // Better early than never. The oldest is first in its direction.
            if let Some(oldest) = self.queue.pop_front() {
                self.send(oldest.packet);
            }
        }
        packet.waited = true;
        let due = now + delay.unwrap_or(Duration::ZERO);
        self.queue.push_back(Queued {
            packet,
            due: last.map_or(due, |last| last.max(due)),
        });
    }

    /// Sends queued packets that are due, or all that match.
    fn run_queue(&mut self, ready: impl Fn(&Queued) -> bool) {
        // Due times never decrease within a direction, so this keeps the order.
        for queued in std::mem::take(&mut self.queue) {
            if !ready(&queued) {
                self.queue.push_back(queued);
            } else if self.sealed {
                self.event(Event::HeldDropped { packets: 1 });
            } else {
                self.send(queued.packet);
            }
        }
    }

    /// Sends everything the size filter delayed.
    pub fn drain_queue(&mut self) {
        self.run_queue(|_| true);
    }

    /// Sends a stored packet (`SendPacket` with `force`).
    pub fn send(&mut self, packet: Packet) {
        if let Some(connection) = self.connections.get_mut(&packet.remote) {
            if self.provider.is_tcp() && !packet.delayed {
                connection.tcp.on_pass(&packet);
            }
            let record = connection
                .history
                .iter_mut()
                .rev()
                .find(|record| record.id == packet.record);
            if let Some(record) = record {
                record.sent = true;
            }
        }
        let released = packet.waited.then(|| Event::PacketReleased {
            remote: packet.remote,
            inbound: packet.inbound,
            length: packet.len(),
        });
        self.out.push(Action::Send(packet.into_out()));
        self.out.extend(released.map(Action::Event));
    }

    /// Sends an earlier blocked packet, unless it was sent already.
    pub fn send_record(&mut self, remote: SocketAddr, id: u64, now: Instant) {
        let packet = self
            .connections
            .get_mut(&remote)
            .and_then(|connection| connection.history.iter_mut().find(|r| r.id == id))
            .filter(|record| !record.sent)
            .and_then(|record| record.packet.take());
        if let Some(packet) = packet {
            self.forward(packet, None, now);
        }
    }

    /// Finishes with a packet that these modules did not let through. Returns
    /// whether it is a TCP segment that is now held.
    pub fn block(&mut self, mut packet: Packet, owners: &[ModuleId]) -> bool {
        self.counters.blocked_packets += 1;
        let Some(connection) = self.connections.get_mut(&packet.remote) else {
            return false;
        };
        packet.waited = true;
        if self.provider.is_tcp() {
            let claims = owners.iter().fold(0, |all, owner| all | claim(*owner));
            return connection.tcp.on_block(&packet, claims);
        } else if self.provider == ProviderId::Xbox3074 && !self.sealed {
            let record = connection
                .history
                .iter_mut()
                .rev()
                .find(|record| record.id == packet.record);
            if let Some(record) = record {
                record.packet = Some(packet);
            }
        }
        false
    }

    /// Holds a copy of a packet until `delay` after it was captured.
    pub fn delay(&mut self, owner: ModuleId, packet: &Packet, delay: Duration, now: Instant) {
        let due = packet.created_at + delay;
        self.hold(owner, packet, due, now);
        self.kept = Some(PacketOutcome::Held);
    }

    /// Holds a copy of a packet until `spacing` after the last one held for the
    /// same connection and direction, so that a stream comes out evenly spaced.
    pub fn delay_after_last(
        &mut self,
        owner: ModuleId,
        packet: &Packet,
        spacing: Duration,
        now: Instant,
    ) {
        let last_call = self
            .connections
            .get(&packet.remote)
            .and_then(|connection| connection.last_delay[usize::from(packet.inbound)]);
        let burst = last_call.is_some_and(|last| now.saturating_duration_since(last) < BURST);
        self.make_room();
        let last = self
            .held
            .iter()
            .rev()
            .map(|held| &held.packet)
            .find(|held| held.remote == packet.remote && held.inbound == packet.inbound);
        let from = last.map_or(packet.created_at, |last| last.created_at);
        let due = from + if burst { BURST } else { spacing };
        self.hold(owner, packet, due, now);
        self.kept = Some(PacketOutcome::Delayed);
    }

    fn make_room(&mut self) {
        if self.held.len() > MAX_HELD {
            self.held.drain(..DROP_WHEN_FULL);
            self.event(Event::HeldDropped {
                packets: DROP_WHEN_FULL,
            });
        }
    }

    fn hold(&mut self, owner: ModuleId, packet: &Packet, due: Instant, now: Instant) {
        self.make_room();
        let mut copy = packet.clone();
        copy.created_at = due;
        copy.delayed = true;
        copy.waited = true;
        self.held.push(Held {
            packet: copy,
            owner,
        });
        if let Some(connection) = self.connections.get_mut(&packet.remote) {
            connection.last_delay[usize::from(packet.inbound)] = Some(now);
        }
    }

    /// Throws away held packets that match.
    fn drop_held(&mut self, matches: impl Fn(&Held) -> bool) {
        let before = self.held.len();
        self.held.retain(|held| !matches(held));
        let packets = before - self.held.len();
        if packets > 0 {
            self.event(Event::HeldDropped { packets });
        }
    }

    pub fn drop_all_held(&mut self) {
        self.drop_held(|_| true);
    }

    /// For a connection that starts over.
    pub fn drop_held_for(&mut self, remote: SocketAddr) {
        self.drop_held(|held| held.packet.remote == remote);
    }

    pub fn drop_held_by(&mut self, owner: ModuleId) {
        self.drop_held(|held| held.owner == owner);
    }

    /// Sends what a module holds, connection by connection, without gaps.
    pub fn flush_held_by(&mut self, owner: ModuleId, now: Instant) {
        self.flush_held(|held| held.owner == owner, now);
    }

    fn flush_held(&mut self, matches: impl Fn(&Held) -> bool, now: Instant) {
        let mut remotes = Vec::new();
        for held in self.held.iter().filter(|held| matches(held)) {
            if !remotes.contains(&held.packet.remote) {
                remotes.push(held.packet.remote);
            }
        }
        for remote in remotes {
            for packet in self.take_held(|held| held.packet.remote == remote && matches(held)) {
                self.release(packet, now);
            }
        }
    }

    /// Sends every packet that is waiting anywhere, in one direction or both.
    /// Does nothing while 3074 Perma is on.
    pub fn flush_everything(&mut self, inbound: Option<bool>, now: Instant) {
        if self.sealed {
            return;
        }
        let wanted = |packet: &Packet| inbound.is_none_or(|inbound| packet.inbound == inbound);
        self.run_queue(|queued| wanted(&queued.packet));
        for mut flush in std::mem::take(&mut self.flushes) {
            let (now_due, later): (VecDeque<Packet>, VecDeque<Packet>) =
                flush.packets.into_iter().partition(wanted);
            for packet in now_due {
                self.release(packet, now);
            }
            flush.packets = later;
            if !flush.packets.is_empty() {
                self.flushes.push(flush);
            }
        }
        self.flush_held(|held| wanted(&held.packet), now);
        if inbound != Some(false) {
            self.release_segments(u32::MAX, Release::Send, |_| true, now);
        }
    }

    /// Starts sending what a module holds for a connection, one packet every
    /// `gap`. The caller sees to it that [`Self::run`] sends the first one.
    pub fn flush_held_paced(
        &mut self,
        owner: ModuleId,
        remote: SocketAddr,
        gap: Duration,
        now: Instant,
    ) {
        let packets = self.take_held(|held| held.owner == owner && held.packet.remote == remote);
        if !packets.is_empty() {
            self.flushes.push(PacedFlush {
                packets,
                gap,
                next: now,
            });
        }
    }

    fn take_held(&mut self, matches: impl Fn(&Held) -> bool) -> VecDeque<Packet> {
        let (mut taken, rest): (Vec<Held>, Vec<Held>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|held| matches(held));
        self.held = rest;
        taken.sort_by_key(|held| held.packet.created_at);
        taken.into_iter().map(|held| held.packet).collect()
    }

    /// Sends a held packet now.
    fn release(&mut self, mut packet: Packet, now: Instant) {
        if self.sealed {
            self.event(Event::HeldDropped { packets: 1 });
            return;
        }
        packet.created_at = now;
        self.store(&mut packet, now);
        self.forward(packet, None, now);
    }

    /// Connections whose last packet is less than `age` old.
    pub fn recent(&self, age: Duration, now: Instant) -> Vec<SocketAddr> {
        let mut recent: Vec<SocketAddr> = self
            .connections
            .iter()
            .filter(|(_, connection)| {
                connection
                    .history
                    .back()
                    .is_some_and(|last| now.saturating_duration_since(last.created_at) < age)
            })
            .map(|(remote, _)| *remote)
            .collect();
        recent.sort_unstable();
        recent
    }

    /// Gives up a module's claims on held TCP segments. Those that no other
    /// module holds are then sent or thrown away. Sent segments keep their
    /// sequence numbers and acknowledge the highest number seen so far, or
    /// their own if that is higher.
    pub fn release_claims(&mut self, owner: ModuleId, how: Release, now: Instant) {
        self.release_segments(claim(owner), how, |_| true, now);
    }

    /// The same for segments held at `before` or earlier.
    pub fn release_claims_until(&mut self, owner: ModuleId, before: Instant, now: Instant) {
        self.release_segments(
            claim(owner),
            Release::Send,
            |blocked| blocked.since <= before,
            now,
        );
    }

    /// When the oldest segment a module holds was first held.
    pub fn oldest_claim(&self, owner: ModuleId) -> Option<Instant> {
        self.connections
            .values()
            .flat_map(|connection| &connection.tcp.inbound.blocked)
            .filter(|blocked| blocked.claims & claim(owner) != 0)
            .map(|blocked| blocked.since)
            .min()
    }

    /// Gives up a module's claim on the next segment in sequence of the
    /// connection that has waited longest. Returns its length.
    pub fn release_next_claim(&mut self, owner: ModuleId, now: Instant) -> Option<usize> {
        let claims = claim(owner);
        let first = |connection: &Connection| {
            let mut mine = connection
                .tcp
                .inbound
                .blocked
                .iter()
                .filter(|blocked| blocked.claims & claims != 0);
            let mut first = mine.next()?;
            for blocked in mine {
                let (a, b) = (blocked.packet.seq?, first.packet.seq?);
                // Earlier in the sequence, also across the wraparound.
                if b.wrapping_sub(a).wrapping_sub(1) < u32::MAX / 2 {
                    first = blocked;
                }
            }
            Some((first.since, first.packet.seq?, first.packet.len()))
        };
        let (_, remote, seq, length) = self
            .connections
            .iter()
            .filter_map(|(remote, connection)| {
                let (since, seq, length) = first(connection)?;
                Some((since, *remote, seq, length))
            })
            .min()?;
        self.release_segments(
            claims,
            Release::Send,
            |blocked| blocked.packet.remote == remote && blocked.packet.seq == Some(seq),
            now,
        );
        Some(length)
    }

    fn release_segments(
        &mut self,
        claims: u32,
        how: Release,
        wanted: impl Fn(&Blocked) -> bool,
        now: Instant,
    ) {
        let mut remotes: Vec<SocketAddr> = self
            .connections
            .iter()
            .filter(|(_, connection)| !connection.tcp.inbound.blocked.is_empty())
            .map(|(remote, _)| *remote)
            .collect();
        remotes.sort_unstable();
        for remote in remotes {
            let Some(connection) = self.connections.get_mut(&remote) else {
                continue;
            };
            let mut free = Vec::new();
            for mut blocked in std::mem::take(&mut connection.tcp.inbound.blocked) {
                if wanted(&blocked) {
                    blocked.claims &= !claims;
                }
                if blocked.claims == 0 {
                    free.push(blocked.packet);
                } else {
                    connection.tcp.inbound.blocked.push(blocked);
                }
            }
            if free.is_empty() {
                continue;
            }
            let mut sent = 0;
            let mut dropped = 0;
            for mut packet in free {
                packet.created_at = now;
                packet.delayed = false;
                let closing = packet.has(FIN) || packet.has(RST);
                let send = match how {
                    Release::Send => true,
                    Release::SendOpen => !closing,
                    Release::Drop => false,
                };
                if let Some(connection) = self.connections.get(&remote) {
                    connection.tcp.raise_ack(&mut packet);
                }
                self.store(&mut packet, now);
                if send {
                    self.forward(packet, None, now);
                    sent += 1;
                } else {
                    dropped += 1;
                }
            }
            self.event(Event::Replayed {
                remote,
                sent,
                dropped,
            });
        }
    }

    /// Throws away the segments held for a connection that is gone.
    pub fn drop_segments(&mut self, remote: SocketAddr) {
        let Some(connection) = self.connections.get_mut(&remote) else {
            return;
        };
        let dropped = std::mem::take(&mut connection.tcp.inbound.blocked).len();
        if dropped > 0 {
            self.event(Event::Replayed {
                remote,
                sent: 0,
                dropped,
            });
        }
    }

    /// Resets a TCP connection from both ends.
    pub fn reset(&mut self, remote: SocketAddr, now: Instant) {
        let history = self.provider.history();
        let example = |connection: &Connection, inbound: bool| {
            let template = connection.template[usize::from(inbound)].clone()?;
            let fresh = now.saturating_duration_since(template.created_at) <= history;
            fresh.then_some(template)
        };
        let Some(connection) = self.connections.get(&remote) else {
            return;
        };
        let ids = connection.ip_id;
        let (Some(outbound), Some(inbound)) =
            (example(connection, false), example(connection, true))
        else {
            self.event(Event::ReconnectSkipped {
                remote,
                problem: ReconnectProblem::NoRecentData,
            });
            return;
        };
        if !outbound.is_ipv4() || !inbound.is_ipv4() {
            self.event(Event::ReconnectSkipped {
                remote,
                problem: ReconnectProblem::Ipv6,
            });
            return;
        }
        for (template, id) in [outbound, inbound].into_iter().zip(ids) {
            let id = id.unwrap_or(0).wrapping_add(1);
            if let Some(mut packet) = template.build(self.provider, id, now) {
                if let Some(connection) = self.connections.get_mut(&remote) {
                    connection.tcp.renumber(&mut packet);
                }
                self.store(&mut packet, now);
                self.send(packet);
            }
        }
        self.event(Event::Reconnected { remote });
    }

    /// Sends every packet that is due.
    pub fn run(&mut self, now: Instant) {
        loop {
            let due = self
                .held
                .iter()
                .enumerate()
                .filter(|(_, held)| held.packet.created_at <= now)
                .min_by_key(|(_, held)| held.packet.created_at)
                .map(|(index, _)| index);
            let Some(index) = due else { break };
            // Like the original, the packet keeps its due time and is not
            // judged by the modules again.
            let mut packet = self.held.remove(index).packet;
            if self.sealed {
                self.event(Event::HeldDropped { packets: 1 });
                continue;
            }
            self.store(&mut packet, now);
            self.forward(packet, None, now);
        }
        let mut flushes = std::mem::take(&mut self.flushes);
        for flush in &mut flushes {
            while now >= flush.next {
                let Some(packet) = flush.packets.pop_front() else {
                    break;
                };
                self.release(packet, now);
                flush.next = now + flush.gap;
            }
        }
        flushes.retain(|flush| !flush.packets.is_empty());
        self.flushes = flushes;
        self.run_queue(|queued| queued.due <= now);
        self.tidy(now);
    }

    /// Sends the rest of every paced flush at once.
    pub fn finish_flushes(&mut self, now: Instant) {
        for flush in std::mem::take(&mut self.flushes) {
            for packet in flush.packets {
                self.release(packet, now);
            }
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        let held = self.held.iter().map(|held| held.packet.created_at);
        let flushes = self.flushes.iter().map(|flush| flush.next);
        let queue = self.queue.iter().map(|queued| queued.due);
        held.chain(flushes).chain(queue).min()
    }

    /// Drops old history and idle connections.
    fn tidy(&mut self, now: Instant) {
        if self.next_tidy.is_some_and(|at| now < at) {
            return;
        }
        self.next_tidy = Some(now + TIDY_EVERY);
        let keep = self.provider.history();
        for connection in self.connections.values_mut() {
            connection
                .history
                .retain(|record| now.saturating_duration_since(record.created_at) <= keep);
        }
        self.connections.retain(|_, connection| {
            connection.holds_packets()
                || now.saturating_duration_since(connection.seen) < FORGET_AFTER
        });
        let excess = self.connections.len().saturating_sub(MAX_CONNECTIONS);
        if excess > 0 {
            let mut idle: Vec<(Instant, SocketAddr)> = self
                .connections
                .iter()
                .filter(|(_, connection)| !connection.holds_packets())
                .map(|(remote, connection)| (connection.seen, *remote))
                .collect();
            idle.sort_unstable();
            for (_, remote) in idle.into_iter().take(excess) {
                self.connections.remove(&remote);
            }
        }
    }

    /// Clears history once nothing is captured any more. Sequence numbers and
    /// resync times are kept, as in the original.
    pub fn clear_history(&mut self) {
        for connection in self.connections.values_mut() {
            connection.history.clear();
            connection.template = [None, None];
        }
    }
}
