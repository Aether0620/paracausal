//! Tells from the 30K connection whether the user is in an instance, and since
//! when. Works without the internet.
//!
//! The rules are guesses until they have been compared with the game: which
//! connection is an instance, how long it can be silent, and that a connection
//! to the same server right after the last one is a reconnect.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use limiter_model::{InstanceState, RunTime};

/// Without a packet for this long, the instance is over.
const SILENCE: Duration = Duration::from_secs(30);
/// A new connection to the same server within this time after its last packet is
/// a reconnect. So is any new connection within this time after our own reset.
const RECONNECT: Duration = Duration::from_secs(20);
/// Finished runs shown.
const MAX_RUNS: usize = 5;

#[derive(Debug, Clone, Copy)]
struct Current {
    server: SocketAddr,
    since: Instant,
    joined_late: bool,
    last_packet: Instant,
}

#[derive(Default)]
pub struct InstanceTracker {
    current: Option<Current>,
    /// When the 30K Reconnect module reset the connection.
    reset: Option<Instant>,
    runs: VecDeque<RunTime>,
}

impl InstanceTracker {
    /// A 30K packet. True if there is something new to show.
    pub fn packet(&mut self, server: SocketAddr, now: Instant) -> bool {
        match &mut self.current {
            Some(current) if current.server == server => {
                current.last_packet = now;
                false
            }
            // Another connection only counts once it has been greeted.
            Some(_) => false,
            None => {
                self.current = Some(Current {
                    server,
                    since: now,
                    joined_late: true,
                    last_packet: now,
                });
                true
            }
        }
    }

    /// The server greeted a new connection. The greeting comes just before the
    /// packet that it was in.
    pub fn connected(&mut self, server: SocketAddr, now: Instant) {
        let after_reset = self.reset.take().is_some_and(|at| now - at <= RECONNECT);
        if let Some(current) = &mut self.current {
            let same = current.server == server && now - current.last_packet <= RECONNECT;
            if same || after_reset {
                current.server = server;
                current.last_packet = now;
                return;
            }
        }
        self.current = Some(Current {
            server,
            since: now,
            joined_late: false,
            last_packet: now,
        });
    }

    /// We reset the connection ourselves.
    pub fn was_reset(&mut self, now: Instant) {
        self.reset = Some(now);
    }

    /// The game or the packet engine has stopped.
    pub fn stop(&mut self) {
        self.current = None;
        self.reset = None;
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.current.map(|current| current.last_packet + SILENCE)
    }

    /// Ends an instance that has gone silent. True if it did.
    pub fn tick(&mut self, now: Instant) -> bool {
        let over = self.deadline().is_some_and(|due| now >= due);
        if over {
            self.stop();
        }
        over
    }

    pub fn state(&self) -> InstanceState {
        self.current
            .map_or_else(InstanceState::default, |current| InstanceState {
                since: Some(current.since),
                joined_late: current.joined_late,
                server: Some(current.server.to_string()),
            })
    }

    /// Notes the time of a run of the run timer.
    pub fn add_run(&mut self, time: Duration, finished: bool) {
        self.runs.push_front(RunTime { time, finished });
        self.runs.truncate(MAX_RUNS);
    }

    /// Newest first.
    pub fn runs(&self) -> Vec<RunTime> {
        self.runs.iter().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(n: u8) -> SocketAddr {
        ([10, 0, 0, n], 30_000).into()
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn an_instance_lasts_from_its_greeting_until_silence() {
        let start = Instant::now();
        let mut t = InstanceTracker::default();
        assert_eq!(t.state(), InstanceState::default());
        assert_eq!(t.deadline(), None);
        t.connected(server(1), start);
        assert!(!t.packet(server(1), start + secs(25)));
        let state = t.state();
        assert_eq!((state.since, state.joined_late), (Some(start), false));
        assert_eq!(state.server.as_deref(), Some("10.0.0.1:30000"));
        assert!(!t.tick(start + secs(54)));
        assert!(t.tick(start + secs(55)));
        assert_eq!(t.state(), InstanceState::default());
        assert!(!t.tick(start + secs(56)));
    }

    #[test]
    fn a_connection_from_before_the_app_started_is_marked() {
        let start = Instant::now();
        let mut t = InstanceTracker::default();
        assert!(t.packet(server(1), start));
        assert!(t.state().joined_late);
        // Leftovers of another connection do not matter.
        assert!(!t.packet(server(2), start + secs(1)));
        assert_eq!(t.state().since, Some(start));
        t.connected(server(2), start + secs(2));
        let state = t.state();
        assert_eq!(
            (state.since, state.joined_late),
            (Some(start + secs(2)), false)
        );
    }

    #[test]
    fn a_reconnect_is_not_a_new_instance() {
        let start = Instant::now();
        let mut t = InstanceTracker::default();
        t.connected(server(1), start);
        // The same server soon after.
        t.connected(server(1), start + secs(20));
        assert_eq!(t.state().since, Some(start));
        // Our own reset, even to another server.
        t.was_reset(start + secs(30));
        t.connected(server(2), start + secs(35));
        assert_eq!(t.state().since, Some(start));
        assert_eq!(t.state().server.as_deref(), Some("10.0.0.2:30000"));
        // That counts once.
        t.connected(server(3), start + secs(40));
        assert_eq!(t.state().since, Some(start + secs(40)));
        // Too late for a reconnect.
        t.connected(server(3), start + secs(65));
        assert_eq!(t.state().since, Some(start + secs(65)));
        t.was_reset(start + secs(66));
        t.connected(server(4), start + secs(90));
        assert_eq!(t.state().since, Some(start + secs(90)));
    }

    #[test]
    fn only_the_last_runs_are_kept() {
        let mut t = InstanceTracker::default();
        for n in 0..9 {
            t.add_run(secs(n), n % 2 == 0);
        }
        let times: Vec<_> = t.runs().iter().map(|r| (r.time, r.finished)).collect();
        assert_eq!(times.len(), MAX_RUNS);
        assert_eq!(times[0], (secs(8), true));
        assert_eq!(times[1], (secs(7), false));
    }
}
