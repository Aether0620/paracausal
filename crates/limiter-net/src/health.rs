//! Numbers about how a capture is doing, for logs.
//!
//! The worker writes them without a lock, so they cost next to nothing.

use std::sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::capture::Mode;

/// What happens to a provider's packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    /// Nothing is captured.
    Off,
    /// Packets go their way at once, and the engine gets copies.
    Watching,
    /// Packets wait until the engine has decided about them.
    Diverting,
}

/// How a provider's capture is doing. See [`Limiter::health`](crate::Limiter::health).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Health {
    /// What happens to the packets.
    pub mode: CaptureMode,
    /// Times it started to divert.
    pub switches: u64,
    /// How long the last of these took. Packets can only have waited for a part
    /// of it.
    pub last_switch: Duration,
    /// How long the slowest of these took.
    pub longest_switch: Duration,
    /// Packets seen since the start. Each counts once.
    pub packets: u64,
    /// The longest time between the driver getting a packet and this program
    /// sending it on, since the last call. Zero if none was diverted. Packets
    /// that were held on purpose do not count.
    pub longest_delay: Duration,
    /// Packets waiting to be sent or dropped, as in the snapshot.
    pub held: usize,
    /// Events that were not taken from [`Events`](crate::Events) yet, for all
    /// subscribers together.
    pub events_waiting: usize,
    /// The most of them since the last call.
    pub most_events: usize,
    /// Captured packets, or copies, that the engine has not finished with.
    pub packets_waiting: usize,
    /// The most of them since the last call.
    pub most_packets: usize,
}

/// Counts what is in a queue.
#[derive(Debug, Default)]
pub(crate) struct Queue {
    now: AtomicUsize,
    most: AtomicUsize,
}

/// Goes through a queue with an item, which counts until this is dropped.
#[derive(Debug)]
pub(crate) struct Waiting(Arc<Queue>);

impl Queue {
    pub fn enter(self: &Arc<Self>) -> Waiting {
        let now = self.now.fetch_add(1, Ordering::Relaxed) + 1;
        self.most.fetch_max(now, Ordering::Relaxed);
        Waiting(Arc::clone(self))
    }

    /// How many there are, and the most since the last call.
    fn read(&self) -> (usize, usize) {
        let now = self.now.load(Ordering::Relaxed);
        (now, self.most.swap(now, Ordering::Relaxed).max(now))
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.now.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Default)]
pub(crate) struct Meter {
    pub events: Arc<Queue>,
    pub packets_in: Arc<Queue>,
    mode: AtomicU8,
    switches: AtomicU64,
    /// Times are in microseconds.
    last_switch: AtomicU64,
    longest_switch: AtomicU64,
    packets: AtomicU64,
    longest_delay: AtomicU64,
    held: AtomicUsize,
}

fn micros(time: Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap_or(u64::MAX)
}

impl Meter {
    pub fn mode(&self, mode: Option<Mode>) {
        let mode = match mode {
            None => 0,
            Some(Mode::Watch) => 1,
            Some(Mode::Divert) => 2,
        };
        self.mode.store(mode, Ordering::Relaxed);
    }

    pub fn switched(&self, took: Duration) {
        let took = micros(took);
        self.switches.fetch_add(1, Ordering::Relaxed);
        self.last_switch.store(took, Ordering::Relaxed);
        self.longest_switch.fetch_max(took, Ordering::Relaxed);
    }

    pub fn packet(&self) {
        self.packets.fetch_add(1, Ordering::Relaxed);
    }

    pub fn delay(&self, time: Duration) {
        self.longest_delay
            .fetch_max(micros(time), Ordering::Relaxed);
    }

    pub fn held(&self, packets: usize) {
        self.held.store(packets, Ordering::Relaxed);
    }

    /// Starts over with what is counted since the last call.
    pub fn read(&self) -> Health {
        let time = |value: &AtomicU64| Duration::from_micros(value.load(Ordering::Relaxed));
        let (events_waiting, most_events) = self.events.read();
        let (packets_waiting, most_packets) = self.packets_in.read();
        Health {
            mode: match self.mode.load(Ordering::Relaxed) {
                0 => CaptureMode::Off,
                1 => CaptureMode::Watching,
                _ => CaptureMode::Diverting,
            },
            switches: self.switches.load(Ordering::Relaxed),
            last_switch: time(&self.last_switch),
            longest_switch: time(&self.longest_switch),
            packets: self.packets.load(Ordering::Relaxed),
            longest_delay: Duration::from_micros(self.longest_delay.swap(0, Ordering::Relaxed)),
            held: self.held.load(Ordering::Relaxed),
            events_waiting,
            most_events,
            packets_waiting,
            most_packets,
        }
    }
}
