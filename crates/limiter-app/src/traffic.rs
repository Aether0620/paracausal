//! Totals and speeds of each port. All in memory and never sent anywhere.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use limiter_core::{PacketOutcome, ProviderId};
use limiter_model::{Port, PortRate, PortStats};

use crate::map;

/// Speeds are averages over this time.
const RATE_WINDOW: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct Traffic {
    stats: BTreeMap<Port, PortStats>,
    rates: BTreeMap<Port, PortRate>,
    /// Bytes in and out since `window`.
    counted: BTreeMap<Port, (u64, u64)>,
    window: Option<Instant>,
}

impl Traffic {
    /// A packet was captured.
    pub fn packet(
        &mut self,
        provider: ProviderId,
        inbound: bool,
        size: u32,
        outcome: PacketOutcome,
        now: Instant,
    ) {
        let port = map::port(provider);
        let stats = self.stats.entry(port).or_default();
        stats.packets += 1;
        match outcome {
            PacketOutcome::Held | PacketOutcome::Delayed => stats.held += 1,
            PacketOutcome::Dropped => stats.dropped += 1,
            // Everything else is counted when it goes out, if it does.
            PacketOutcome::Passed | PacketOutcome::Modified => {
                self.deliver(port, inbound, size, now);
            }
        }
    }

    /// A packet that was kept goes out after all.
    pub fn released(&mut self, provider: ProviderId, inbound: bool, size: u32, now: Instant) {
        self.deliver(map::port(provider), inbound, size, now);
    }

    /// Packets that were kept have been thrown away.
    pub fn dropped(&mut self, provider: ProviderId, packets: usize) {
        self.stats.entry(map::port(provider)).or_default().dropped += packets as u64;
    }

    fn deliver(&mut self, port: Port, inbound: bool, size: u32, now: Instant) {
        self.window.get_or_insert(now);
        let stats = self.stats.entry(port).or_default();
        let counted = self.counted.entry(port).or_default();
        let bytes = u64::from(size);
        if inbound {
            stats.download_bytes += bytes;
            counted.0 += bytes;
        } else {
            stats.upload_bytes += bytes;
            counted.1 += bytes;
        }
    }

    /// When [`Self::tick`] next has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        self.window.map(|start| start + RATE_WINDOW)
    }

    /// Updates the speeds if that is due. True if there is something to show.
    pub fn tick(&mut self, now: Instant) -> bool {
        let Some(start) = self.window else {
            return false;
        };
        let time = now.saturating_duration_since(start);
        if time < RATE_WINDOW {
            return false;
        }
        let mut moving = false;
        for port in Port::ALL {
            let (down, up) = self.counted.remove(&port).unwrap_or_default();
            moving |= down + up > 0;
            let speed = |bytes: u64| bytes as f32 / time.as_secs_f32();
            let rate = PortRate {
                download: speed(down),
                upload: speed(up),
            };
            self.rates.insert(port, rate);
            let stats = self.stats.entry(port).or_default();
            stats.peak = stats.peak.max(rate.download).max(rate.upload);
        }
        // One more window after the last packet brings the speeds to zero.
        self.window = moving.then_some(now);
        true
    }

    pub fn reset_stats(&mut self) {
        self.stats.clear();
    }

    pub fn stats(&self) -> BTreeMap<Port, PortStats> {
        self.stats.clone()
    }

    pub fn rates(&self) -> BTreeMap<Port, PortRate> {
        self.rates.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: ProviderId = ProviderId::Tcp30k;

    #[test]
    fn a_held_packet_counts_once() {
        let mut traffic = Traffic::default();
        let now = Instant::now();
        traffic.packet(ID, true, 100, PacketOutcome::Held, now);
        assert_eq!(traffic.stats()[&Port::P30k].download_bytes, 0);
        traffic.released(ID, true, 100, now);
        traffic.packet(ID, false, 30, PacketOutcome::Modified, now);
        traffic.packet(ID, true, 50, PacketOutcome::Dropped, now);
        traffic.dropped(ID, 2);
        let stats = traffic.stats()[&Port::P30k];
        assert_eq!((stats.download_bytes, stats.upload_bytes), (100, 30));
        assert_eq!((stats.packets, stats.held, stats.dropped), (3, 1, 3));
    }
    #[test]
    fn speeds_fall_back_to_zero() {
        let mut traffic = Traffic::default();
        let start = Instant::now();
        traffic.packet(ID, true, 1000, PacketOutcome::Passed, start);
        assert!(!traffic.tick(start));
        assert_eq!(traffic.deadline(), Some(start + RATE_WINDOW));
        assert!(traffic.tick(start + RATE_WINDOW));
        assert_eq!(traffic.rates()[&Port::P30k].download, 2000.0);
        assert!(traffic.tick(start + 2 * RATE_WINDOW));
        assert_eq!(traffic.rates()[&Port::P30k].download, 0.0);
        assert_eq!(traffic.deadline(), None);
        assert_eq!(traffic.stats()[&Port::P30k].peak, 2000.0);
    }
}
