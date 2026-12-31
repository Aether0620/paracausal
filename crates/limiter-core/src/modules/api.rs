//! 7500 block (`ApiModule`).
//!
//! Holds the first complete message from the server, then only blocks its
//! retransmissions so that the rest of the connection stays alive.

use std::time::{Duration, Instant};

use super::{capped, changed, Module};
use crate::command::{Config, Event, ModuleId, ModuleOption, Reason, Switch};
use crate::packet::{Packet, PSH, RST};
use crate::traffic::{Release, Traffic};

/// A pause this long after the last held packet ends the message.
const MESSAGE_GAP: Duration = Duration::from_millis(100);
/// One full TCP segment.
const SEGMENT: u32 = 1460;

#[derive(Debug)]
pub(super) struct Api {
    buffer: bool,
    self_disable: bool,
    auto_untick: Option<Duration>,
    since: Option<Instant>,
    captured: bool,
    /// The first full segment came again.
    capacity: bool,
}

impl Api {
    pub fn new() -> Self {
        Self {
            buffer: true,
            self_disable: true,
            auto_untick: None,
            since: None,
            captured: false,
            capacity: false,
        }
    }
}

impl Module for Api {
    fn id(&self) -> ModuleId {
        ModuleId::Api
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(Switch::Api, self.since.is_some())]
    }

    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        self.set(Switch::Api, false, Reason::ModuleDisabled, traffic, now);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch != Switch::Api || self.since.is_some() == on {
            return;
        }
        self.since = on.then_some(now);
        self.flushed();
        changed(traffic, switch, on, reason);
        if !on {
            let how = if self.buffer {
                Release::Send
            } else {
                Release::Drop
            };
            traffic.release_claims(ModuleId::Api, how, now);
        }
    }

    fn set_option(&mut self, option: ModuleOption, on: bool) {
        match option {
            ModuleOption::ApiBuffer => self.buffer = on,
            ModuleOption::ApiSelfDisable => self.self_disable = on,
            _ => {}
        }
    }

    fn configure(&mut self, config: &Config) {
        if let Config::Api { auto_untick } = *config {
            self.auto_untick = auto_untick.map(capped);
        }
    }

    /// Starts over with the next message.
    fn flushed(&mut self) {
        self.captured = false;
        self.capacity = false;
    }

    fn allow(&mut self, packet: &Packet, traffic: &mut Traffic, now: Instant) -> bool {
        if self.since.is_none() {
            return true;
        }
        let remote = packet.remote;
        if packet.inbound && packet.has(RST) && self.self_disable {
            // Held packets go out ahead of the reset.
            self.set(Switch::Api, false, Reason::ConnectionReset, traffic, now);
            return true;
        }

        let blocked = traffic
            .connection(remote)
            .map_or(&[][..], |connection| &connection.tcp.inbound.blocked);
        let mut captured_now = false;
        if !self.captured {
            let last = blocked.iter().map(|held| held.packet.created_at).max();
            captured_now = last.is_some_and(|last| {
                packet.created_at.saturating_duration_since(last) > MESSAGE_GAP
            });
            self.captured = captured_now;
        }

        let mut allow = true;
        let mut capacity_now = false;
        if packet.inbound {
            if !self.captured {
                allow = !(packet.has(PSH) && !packet.is_empty());
            } else if blocked.iter().any(|held| held.packet.seq == packet.seq) {
                allow = false;
                if !self.capacity {
                    let first = blocked.iter().filter_map(|held| held.packet.seq).min();
                    let end = packet
                        .seq
                        .zip(u32::try_from(packet.len()).ok())
                        .map(|(seq, length)| seq.wrapping_add(length));
                    if first.map(|first| first.wrapping_add(SEGMENT)) == end {
                        self.capacity = true;
                        capacity_now = true;
                    }
                }
            }
        }
        if captured_now {
            traffic.event(Event::Captured { remote });
        }
        if capacity_now {
            traffic.event(Event::CapacityReached { remote });
        }
        allow
    }

    fn poll(&mut self, traffic: &mut Traffic, now: Instant) {
        if self.ends_at().is_some_and(|end| now >= end) {
            self.set(Switch::Api, false, Reason::TimedOut, traffic, now);
        }
    }

    fn ends_at(&self) -> Option<Instant> {
        let (since, after) = self.since.zip(self.auto_untick)?;
        Some(since + after)
    }

    fn deadline(&self, _traffic: &Traffic) -> Option<Instant> {
        self.ends_at()
    }
}
