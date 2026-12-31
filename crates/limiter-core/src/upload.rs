//! How much the game has sent on each 30K connection, and how much of it the
//! server has acknowledged.
//!
//! Counts by TCP sequence number, so data that is sent twice counts once.
//! Packets count when the game sends them or when they arrive here, whatever a
//! module then does with them: an acknowledgement that 30K holds back still
//! shows that the server has the data.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::command::Event;
use crate::packet::{Packet, FIN, RST, SYN};

/// Numbers further apart than this do not belong to the same stream.
const MAX_GAP: u32 = 16 * 1024 * 1024;
/// A connection with traffic but no progress is reported this often.
const REPEAT: Duration = Duration::from_secs(1);
const FORGET_AFTER: Duration = Duration::from_secs(10 * 60);
const MAX_CONNECTIONS: usize = 64;

#[derive(Debug)]
struct Upload {
    remote: SocketAddr,
    local_port: u16,
    /// The number of the next new byte. `None` until it is known.
    next: Option<u32>,
    sent: u64,
    acknowledged: u64,
    open: bool,
    seen: Instant,
    reported: Option<Instant>,
}

impl Upload {
    /// Takes in a number up to which data has been sent. Returns whether it
    /// belongs to this stream.
    fn reach(&mut self, end: u32) -> bool {
        let next = *self.next.get_or_insert(end);
        let ahead = end.wrapping_sub(next);
        if ahead < MAX_GAP {
            self.sent += u64::from(ahead);
            self.next = Some(end);
            return true;
        }
        // Older data, sent again or late.
        next.wrapping_sub(end) < MAX_GAP
    }

    /// Starts counting again from this number.
    fn restart(&mut self, next: u32) {
        self.next = Some(next);
        self.sent = 0;
        self.acknowledged = 0;
        self.open = true;
    }

    fn outbound(&mut self, packet: &Packet, seq: u32) {
        if packet.has(SYN) {
            // The SYN itself takes one number.
            self.restart(seq.wrapping_add(1));
            return;
        }
        let length = u32::try_from(packet.len()).unwrap_or(0);
        if self.next.is_none() {
            self.next = Some(seq);
        }
        if !self.reach(seq.wrapping_add(length)) {
            self.restart(seq.wrapping_add(length));
        }
    }

    fn inbound(&mut self, ack: u32) {
        // Data can be acknowledged that was never seen here, for example from
        // before the capture started.
        if !self.reach(ack) {
            return;
        }
        let waiting = self.next.map_or(0, |next| next.wrapping_sub(ack));
        let acknowledged = self.sent.saturating_sub(waiting.into());
        self.acknowledged = self.acknowledged.max(acknowledged);
    }
}

/// All connections of a provider.
#[derive(Debug, Default)]
pub(crate) struct Uploads(Vec<Upload>);

impl Uploads {
    /// Counts a captured packet. Returns what to report.
    pub fn see(&mut self, packet: &Packet, now: Instant) -> Option<Event> {
        let (remote, local_port) = (packet.remote, packet.local_port());
        let known = self
            .0
            .iter()
            .position(|u| u.remote == remote && u.local_port == local_port);
        let index = known.unwrap_or_else(|| self.add(remote, local_port, now));
        let upload = self.0.get_mut(index)?;
        upload.seen = now;
        // What still arrives after the end does not open it again.
        if !upload.open && !packet.has(SYN) {
            return None;
        }
        let before = (upload.sent, upload.acknowledged, upload.open);
        if !packet.inbound {
            upload.outbound(packet, packet.seq?);
        } else if let Some(ack) = packet.ack.filter(|_| !packet.has(RST)) {
            upload.inbound(ack);
        }
        if packet.has(FIN) || packet.has(RST) {
            upload.open = false;
        }
        let after = (upload.sent, upload.acknowledged, upload.open);
        let quiet = upload
            .reported
            .is_some_and(|at| now.saturating_duration_since(at) < REPEAT);
        if before == after && quiet {
            return None;
        }
        upload.reported = Some(now);
        Some(Event::Upload {
            remote,
            local_port,
            sent: upload.sent,
            acknowledged: upload.acknowledged,
            open: upload.open,
        })
    }

    fn add(&mut self, remote: SocketAddr, local_port: u16, now: Instant) -> usize {
        self.0
            .retain(|u| now.saturating_duration_since(u.seen) < FORGET_AFTER);
        if self.0.len() >= MAX_CONNECTIONS {
            let oldest = self.0.iter().enumerate().min_by_key(|(_, u)| u.seen);
            if let Some((index, _)) = oldest {
                self.0.remove(index);
            }
        }
        self.0.push(Upload {
            remote,
            local_port,
            next: None,
            sent: 0,
            acknowledged: 0,
            open: true,
            seen: now,
            reported: None,
        });
        self.0.len() - 1
    }
}
