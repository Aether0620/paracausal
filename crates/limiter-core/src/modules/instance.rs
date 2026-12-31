//! 30K block (`InstanceModule`): holds inbound data until it is turned off. With
//! the rate limit on, data goes out in order at a limited speed instead.

use std::time::{Duration, Instant};

use super::{capped, changed, Module, KEEPALIVE};
use crate::command::{Config, ModuleId, ModuleOption, Reason, Switch};
use crate::packet::Packet;
use crate::traffic::{Release, Traffic};

/// How far the rate limit may catch up after a late poll.
const CATCH_UP: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub(super) struct Instance30k {
    buffer: bool,
    auto_untick: Option<Duration>,
    since: Option<Instant>,
    rate_limit: bool,
    bytes_per_second: u32,
    /// When the rate limit may send again.
    next: Option<Instant>,
}

impl Instance30k {
    pub fn new() -> Self {
        Self {
            buffer: true,
            auto_untick: None,
            since: None,
            rate_limit: false,
            bytes_per_second: 125_000,
            next: None,
        }
    }
}

impl Module for Instance30k {
    fn id(&self) -> ModuleId {
        ModuleId::Instance
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![
            (Switch::Instance, self.since.is_some()),
            (Switch::RateLimit, self.rate_limit),
        ]
    }

    /// The rate limit switch only says how the block works, so it keeps its
    /// state.
    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        self.set(
            Switch::Instance,
            false,
            Reason::ModuleDisabled,
            traffic,
            now,
        );
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        match switch {
            Switch::RateLimit if self.rate_limit != on => {
                self.rate_limit = on;
                changed(traffic, switch, on, reason);
            }
            Switch::Instance if self.since.is_some() != on => {
                self.since = on.then_some(now);
                self.next = None;
                changed(traffic, switch, on, reason);
                if !on {
                    let how = if self.buffer {
                        Release::SendOpen
                    } else {
                        Release::Drop
                    };
                    traffic.release_claims(ModuleId::Instance, how, now);
                }
            }
            _ => {}
        }
    }

    fn set_option(&mut self, option: ModuleOption, on: bool) {
        if option == ModuleOption::InstanceBuffer {
            self.buffer = on;
        }
    }

    fn configure(&mut self, config: &Config) {
        match *config {
            Config::Instance { auto_untick } => self.auto_untick = auto_untick.map(capped),
            Config::RateLimit { bytes_per_second } => {
                self.bytes_per_second = bytes_per_second.max(1);
            }
            _ => {}
        }
    }

    fn allow(&mut self, packet: &Packet, _traffic: &mut Traffic, _now: Instant) -> bool {
        let passes = packet.is_empty() || packet.len() == KEEPALIVE;
        self.since.is_none() || !packet.inbound || passes
    }

    fn poll(&mut self, traffic: &mut Traffic, now: Instant) {
        if self.ends_at().is_some_and(|end| now >= end) {
            self.set(Switch::Instance, false, Reason::TimedOut, traffic, now);
        }
        if self.since.is_none() || !self.rate_limit {
            return;
        }
        while self.next.is_none_or(|next| now >= next) {
            let Some(length) = traffic.release_next_claim(ModuleId::Instance, now) else {
                // Idle time is not saved up.
                self.next = None;
                break;
            };
            let bytes = u32::try_from(length).unwrap_or(u32::MAX);
            let time = Duration::from_secs(1) * bytes / self.bytes_per_second;
            let earliest = now.checked_sub(CATCH_UP).unwrap_or(now);
            let from = self.next.map_or(now, |next| next.max(earliest));
            self.next = Some(from + time);
        }
    }

    fn ends_at(&self) -> Option<Instant> {
        let (since, after) = self.since.zip(self.auto_untick)?;
        Some(since + after)
    }

    fn deadline(&self, traffic: &Traffic) -> Option<Instant> {
        let waiting = if self.since.is_some() && self.rate_limit {
            traffic.oldest_claim(ModuleId::Instance)
        } else {
            None
        };
        let send = waiting.map(|since| self.next.map_or(since, |next| next.max(since)));
        self.ends_at().into_iter().chain(send).min()
    }
}
