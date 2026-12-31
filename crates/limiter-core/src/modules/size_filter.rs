//! Size filter: delays packets inside, or outside, a size range by a random time.
//!
//! It works on what the other modules let through. Later packets of the same
//! connection and direction wait behind a delayed one, so the order stays.

use std::time::{Duration, Instant};

use super::{capped, changed, Module};
use crate::command::{Config, ModuleId, Reason, Switch};
use crate::packet::Packet;
use crate::provider::ProviderId;
use crate::traffic::Traffic;

#[derive(Debug)]
pub(super) struct SizeFilter {
    id: ModuleId,
    switch: Switch,
    provider: ProviderId,
    /// State of the random number generator.
    random: u64,
    since: Option<Instant>,
    min: u32,
    max: u32,
    invert: bool,
    delay_min: Duration,
    delay_max: Duration,
}

impl SizeFilter {
    pub fn new(id: ModuleId, switch: Switch, provider: ProviderId, seed: u64) -> Self {
        Self {
            id,
            switch,
            provider,
            random: seed,
            since: None,
            min: 0,
            max: 0,
            invert: false,
            delay_min: Duration::from_millis(200),
            delay_max: Duration::from_millis(800),
        }
    }

    /// SplitMix64.
    fn next_random(&mut self) -> u64 {
        self.random = self.random.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.random;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }
}

impl Module for SizeFilter {
    fn id(&self) -> ModuleId {
        self.id
    }

    fn active_since(&self) -> Option<Instant> {
        self.since
    }

    fn switches(&self) -> Vec<(Switch, bool)> {
        vec![(self.switch, self.since.is_some())]
    }

    fn disable(&mut self, traffic: &mut Traffic, now: Instant) {
        self.set(self.switch, false, Reason::ModuleDisabled, traffic, now);
    }

    fn set(
        &mut self,
        switch: Switch,
        on: bool,
        reason: Reason,
        traffic: &mut Traffic,
        now: Instant,
    ) {
        if switch != self.switch || self.since.is_some() == on {
            return;
        }
        self.since = on.then_some(now);
        changed(traffic, switch, on, reason);
        if !on {
            traffic.drain_queue();
        }
    }

    fn configure(&mut self, config: &Config) {
        let Config::SizeFilter {
            provider,
            min,
            max,
            invert,
            delay_min,
            delay_max,
        } = *config
        else {
            return;
        };
        if provider == self.provider {
            self.min = min;
            self.max = max;
            self.invert = invert;
            self.delay_min = capped(delay_min);
            self.delay_max = capped(delay_max);
        }
    }

    fn allow(&mut self, _packet: &Packet, _traffic: &mut Traffic, _now: Instant) -> bool {
        true
    }

    /// Packets without data never match. Delaying bare acknowledgements would
    /// only slow the connection down.
    fn postpone(&mut self, packet: &Packet) -> Option<Duration> {
        if self.since.is_none() || self.max == 0 || packet.is_empty() {
            return None;
        }
        let length = u32::try_from(packet.len()).unwrap_or(u32::MAX);
        if (self.min..=self.max).contains(&length) == self.invert {
            return None;
        }
        let spread = self.delay_max.saturating_sub(self.delay_min).as_nanos();
        let choices = u64::try_from(spread).unwrap_or(u64::MAX).saturating_add(1);
        let extra = Duration::from_nanos(self.next_random() % choices);
        Some(self.delay_min + extra)
    }
}
