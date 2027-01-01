//! Per-connection TCP state, so that held segments can be replayed later.
//!
//! Port of `TcpReordering`. "Remote" there is the inbound direction and "Local"
//! the outbound one.
//!
//! Several modules can hold the same segment. Each has its own claim on it, and
//! the segment leaves when the last claim is given up.

use std::time::Instant;

use crate::packet::{Packet, ACK};

/// A number this far behind the highest one means the connection started over.
const RESET: u32 = 20_000;

/// Most segments and bytes held per direction. Beyond this new segments are
/// dropped, and the sender transmits them again because nothing acknowledged
/// them.
const MAX_BLOCKED: usize = 8192;
const MAX_BLOCKED_BYTES: usize = 16 * 1024 * 1024;
/// Sequence numbers further apart than this belong to different connections.
const MAX_GAP: u32 = 16 * 1024 * 1024;

/// A held segment.
#[derive(Debug)]
pub(crate) struct Blocked {
    pub packet: Packet,
    /// The modules holding it, one bit each. Never zero.
    pub claims: u32,
    /// When its data was first held. A longer retransmission that replaces it
    /// does not change this.
    pub since: Instant,
}

/// State for one direction.
#[derive(Debug, Default)]
pub(crate) struct Lane {
    pub high_seq: u32,
    pub high_ack: u32,
    /// The port on this PC that `high_ack` belongs to. Two connections to the same
    /// server are not told apart otherwise.
    ack_port: u16,
    pub last_length: u32,
    pub blocked: Vec<Blocked>,
}

/// State for one connection.
#[derive(Debug, Default)]
pub(crate) struct TcpCache {
    pub outbound: Lane,
    pub inbound: Lane,
}

/// Payload length as a TCP sequence distance.
fn length(packet: &Packet) -> u32 {
    u32::try_from(packet.len()).unwrap_or(u32::MAX)
}

impl TcpCache {
    fn lane(&mut self, inbound: bool) -> &mut Lane {
        if inbound {
            &mut self.inbound
        } else {
            &mut self.outbound
        }
    }

    /// Brings the acknowledgement of a segment that was held up to date. The
    /// original always wrote the highest one that had passed, which is 0 if the
    /// connection was held from its first packet, and can be older than the
    /// segment's own. The game would throw such a segment away, and also one with the
    /// number of another connection to the same server.
    pub fn raise_ack(&self, packet: &mut Packet) {
        let Some(own) = packet.ack.filter(|_| packet.has(ACK)) else {
            return;
        };
        let high = self.inbound.high_ack;
        let same = self.inbound.ack_port == packet.local_port();
        let newer = same && high != 0 && (1..MAX_GAP).contains(&high.wrapping_sub(own));
        packet.set_ack(if newer { high } else { own });
    }

    /// Fills in the zero numbers of a built packet (`onNewPacket`).
    /// The original also did this to captured packets that had a zero there,
    /// which changed genuine resets.
    pub fn renumber(&mut self, packet: &mut Packet) {
        let acked = self.lane(!packet.inbound).high_ack;
        let lane = self.lane(packet.inbound);
        if packet.seq == Some(0) {
            let next = lane.high_seq.wrapping_add(lane.last_length);
            // A segment that overtook held ones is not in `high_seq`, but once
            // the gap before it is filled the receiver acknowledges it.
            let further = (1..MAX_GAP).contains(&acked.wrapping_sub(next));
            packet.set_seq(if acked != 0 && further { acked } else { next });
        }
        if packet.has(ACK) && packet.ack == Some(0) {
            packet.set_ack(lane.high_ack);
        }
    }

    /// Keeps a copy of a held segment (`onBlock`). Returns false if there is no
    /// room.
    pub fn on_block(&mut self, packet: &Packet, claims: u32) -> bool {
        let Some(seq) = packet.seq else { return false };
        let blocked = &mut self.lane(packet.inbound).blocked;
        let same = blocked
            .iter_mut()
            .find(|held| held.packet.seq == Some(seq) && held.packet.len() >= packet.len());
        if let Some(held) = same {
            held.claims |= claims;
            return true;
        }
        let mut new = Blocked {
            packet: packet.clone(),
            claims,
            since: packet.created_at,
        };
        new.packet.delayed = true;
        // Held segments that the new one covers completely make way for it.
        blocked.retain(|held| {
            let offset = held.packet.seq.unwrap_or(0).wrapping_sub(seq);
            let end = u64::from(offset) + u64::from(length(&held.packet));
            let covered = end <= u64::from(length(packet));
            if covered {
                new.claims |= held.claims;
                new.since = new.since.min(held.since);
            }
            !covered
        });
        let bytes: usize = blocked.iter().map(|held| held.packet.len()).sum();
        let room = blocked.len() < MAX_BLOCKED && bytes + packet.len() <= MAX_BLOCKED_BYTES;
        if room {
            blocked.push(new);
        }
        room
    }

    /// Notes the numbers of a segment that is being sent (`onPass`).
    pub fn on_pass(&mut self, packet: &Packet) {
        let lane = self.lane(packet.inbound);
        let Some(seq) = packet.seq else { return };
        // A segment that overtakes held ones leaves a gap. What the receiver
        // expects next is still the first held one.
        let overtakes = lane.blocked.iter().any(|held| {
            let ahead = seq.wrapping_sub(held.packet.seq.unwrap_or(seq));
            (1..MAX_GAP).contains(&ahead)
        });
        if overtakes {
            return;
        }
        if seq >= lane.high_seq || lane.high_seq.wrapping_sub(seq) > RESET {
            lane.high_seq = seq;
            lane.last_length = length(packet);
        }

        let Some(ack) = packet.ack.filter(|ack| *ack != 0) else {
            return;
        };
        if ack >= lane.high_ack {
            lane.high_ack = ack;
            lane.ack_port = packet.local_port();
        } else if lane.high_ack.wrapping_sub(ack) > RESET {
            lane.high_ack = ack;
            lane.ack_port = packet.local_port();
            lane.last_length = length(packet);
        }
        // The original returns here when the payload is empty. What followed
        // had no effect.
    }
}
