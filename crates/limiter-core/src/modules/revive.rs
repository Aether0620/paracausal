//! Revive 27K (`ResModule`): blocks the connection that uses a revive token.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use super::{changed, Module};
use crate::command::{Event, ModuleId, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::Traffic;

/// Gives up if no revive is seen for this long.
const NOTHING_FOUND: Duration = Duration::from_secs(10);
/// Turns off this long after the last revive packet.
const AFTER_LAST: Duration = Duration::from_millis(2500);
/// How long other inbound packets are held back meanwhile.
const HOLD: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub(super) struct Revive {
    since: Option<Instant>,
    last_revive: Option<Instant>,
    found: HashSet<SocketAddr>,
}

impl Revive {
    fn turn_off(&mut self, reason: Reason, traffic: &mut Traffic) {
        self.since = None;
        self.last_revive = None;
        self.found.clear();
        changed(traffic, Switch::Revive, false, reason);
    }
}

impl Module for Revive {
    fn id(&self) -> ModuleId {
        ModuleId::Revive
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(Switch::Revive, self.since.is_some())]
    }

    /// As in the original, the switch stays on. Packets it delayed still go out
    /// within a second, or are dropped if no 27K module is left.
    fn disable(&mut self, _traffic: &mut Traffic, _now: Instant) {}

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch != Switch::Revive || self.since.is_some() == on {
            return;
        }
        if on {
            self.since = Some(now);
            self.last_revive = None;
            self.found.clear();
            changed(traffic, switch, true, reason);
        } else {
            self.turn_off(reason, traffic);
        }
    }

    fn allow(&mut self, packet: &Packet, traffic: &mut Traffic, now: Instant) -> bool {
        let Some(since) = self.since else {
            return true;
        };
        if now.saturating_duration_since(since) > NOTHING_FOUND && self.found.is_empty() {
            self.turn_off(Reason::TimedOut, traffic);
            return true;
        }
        if !packet.inbound {
            return true;
        }
        let remote = packet.remote;
        if (1215..=1225).contains(&packet.len()) {
            self.last_revive = Some(now);
            if self.found.insert(remote) {
                traffic.drop_held_for(remote);
                traffic.event(Event::ReviveFound { remote });
            }
            return false;
        }
        let read_only = traffic
            .connection(remote)
            .is_some_and(|connection| connection.is_read_only());
        if !self.found.contains(&remote) && !read_only {
            traffic.delay(ModuleId::Revive, packet, HOLD, now);
        }
        false
    }

    fn ends_at(&self) -> Option<Instant> {
        self.last_revive.map(|last| last + AFTER_LAST)
    }

    fn poll(&mut self, traffic: &mut Traffic, now: Instant) {
        if self
            .deadline(traffic)
            .is_some_and(|deadline| now >= deadline)
        {
            self.turn_off(Reason::Finished, traffic);
        }
    }

    fn deadline(&self, _traffic: &Traffic) -> Option<Instant> {
        self.ends_at()
    }
}
