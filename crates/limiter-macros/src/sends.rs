//! Recognises loadouts in what the game sends on 30K.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::types::Event;

/// This many new bytes within this time are a loadout.
const SEND_BYTES: u64 = 2000;
const SEND_TIME: Duration = Duration::from_millis(20);
/// What follows a loadout this closely is still part of it.
const SEND_GAP: Duration = Duration::from_millis(15);
/// A connection that was silent for longer is not used. The game sends something
/// every few seconds.
const SILENT: Duration = Duration::from_secs(60);
/// How long after a click its bytes are measured.
const MEASURE: Duration = Duration::from_millis(500);
const MAX_CONNECTIONS: usize = 64;
/// Loadouts of one connection that can wait for their acknowledgement.
const MAX_WAITING: usize = 64;

/// What an event showed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct News {
    /// A loadout was sent. Its number, which is never used again.
    pub sent: Option<u64>,
    /// The server has these.
    pub acknowledged: Vec<u64>,
}

#[derive(Debug)]
struct Connection {
    remote: SocketAddr,
    local_port: u16,
    sent: u64,
    open: bool,
    heard: Instant,
    /// The total before each of the last increases, with its time.
    recent: VecDeque<(Instant, u64)>,
    last_send: Option<Instant>,
    /// Loadouts without an acknowledgement, and the byte where each ends.
    waiting: VecDeque<(u64, u64)>,
    /// New bytes since [`Sends::measure`].
    measured: u64,
}

/// Follows all 30K connections.
#[derive(Debug, Default)]
pub(crate) struct Sends {
    connections: Vec<Connection>,
    next: u64,
    /// The click that is being measured.
    clicked: Option<Instant>,
}

impl Sends {
    /// Whether there is a connection to go by.
    pub fn live(&self, now: Instant) -> bool {
        self.connections
            .iter()
            .any(|c| c.open && now.saturating_duration_since(c.heard) < SILENT)
    }

    /// Starts to measure what is sent for a click.
    pub fn measure(&mut self, clicked: Instant) {
        self.clicked = Some(clicked);
        for connection in &mut self.connections {
            connection.measured = 0;
        }
    }

    /// New bytes since then, on the connection that sent most.
    pub fn measured(&self) -> u64 {
        let all = self.connections.iter().map(|c| c.measured);
        all.max().unwrap_or(0)
    }

    /// Takes in an [`Event::Upload`]; ignores the others.
    pub fn see(&mut self, event: &Event) -> News {
        let mut news = News::default();
        let Event::Upload {
            remote,
            local_port,
            sent,
            acknowledged,
            open,
            at,
        } = *event
        else {
            return news;
        };
        let known = self
            .connections
            .iter()
            .position(|c| c.remote == remote && c.local_port == local_port);
        let Some(index) = known else {
            // What it sent before is not known, so it counts from here.
            self.add(Connection {
                remote,
                local_port,
                sent,
                open,
                heard: at,
                recent: VecDeque::new(),
                last_send: None,
                waiting: VecDeque::new(),
                measured: 0,
            });
            return news;
        };
        let connection = &mut self.connections[index];
        connection.heard = at;
        connection.open = open;
        if sent < connection.sent {
            // A new connection with the same ports.
            connection.sent = 0;
            connection.recent.clear();
            connection.last_send = None;
            connection.waiting.clear();
        }
        let since = self
            .clicked
            .and_then(|from| at.checked_duration_since(from));
        if since.is_some_and(|since| since <= MEASURE) {
            connection.measured += sent - connection.sent;
        }
        if connection.grow(sent, at) {
            news.sent = Some(self.next);
            connection.waiting.push_back((self.next, sent));
            if connection.waiting.len() > MAX_WAITING {
                connection.waiting.pop_front();
            }
            self.next += 1;
        }
        while let Some((number, end)) = connection.waiting.front().copied() {
            if end > acknowledged {
                break;
            }
            connection.waiting.pop_front();
            news.acknowledged.push(number);
        }
        if !open {
            // Nothing more will be acknowledged.
            connection.waiting.clear();
        }
        news
    }

    fn add(&mut self, connection: Connection) {
        if self.connections.len() >= MAX_CONNECTIONS {
            let oldest = self.connections.iter().enumerate();
            if let Some((index, _)) = oldest.min_by_key(|(_, c)| (c.open, c.heard)) {
                self.connections.remove(index);
            }
        }
        self.connections.push(connection);
    }
}

impl Connection {
    /// Takes in the new total. Returns whether that completes a loadout.
    fn grow(&mut self, sent: u64, at: Instant) -> bool {
        let before = std::mem::replace(&mut self.sent, sent);
        if sent == before {
            return false;
        }
        let since = |time: Instant| at.saturating_duration_since(time);
        if self.last_send.is_some_and(|last| since(last) < SEND_GAP) {
            // The rest of the last one.
            if let Some((_, end)) = self.waiting.back_mut() {
                *end = sent;
            }
            return false;
        }
        while self.recent.front().is_some_and(|r| since(r.0) > SEND_TIME) {
            self.recent.pop_front();
        }
        self.recent.push_back((at, before));
        let start = self.recent.front().map_or(before, |(_, total)| *total);
        if sent - start < SEND_BYTES {
            return false;
        }
        self.recent.clear();
        self.last_send = Some(at);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Line {
        t0: Instant,
        sends: Sends,
    }

    impl Line {
        /// A connection that has been seen once, `sent` bytes in.
        fn new(sent: u64) -> Self {
            let mut line = Self {
                t0: Instant::now(),
                sends: Sends::default(),
            };
            line.see(0, sent, sent);
            line
        }

        fn event(&mut self, port: u16, time: u64, sent: u64, acknowledged: u64) -> News {
            self.sends.see(&Event::Upload {
                remote: SocketAddr::from(([192, 0, 2, 1], 30_000)),
                local_port: port,
                sent,
                acknowledged,
                open: true,
                at: self.t0 + Duration::from_millis(time),
            })
        }

        fn see(&mut self, time: u64, sent: u64, acknowledged: u64) -> News {
            self.event(50_000, time, sent, acknowledged)
        }
    }

    #[test]
    fn two_thousand_bytes_in_twenty_ms_are_a_loadout() {
        let mut line = Line::new(5000);
        assert_eq!(line.see(10, 6400, 5000), News::default());
        let news = line.see(12, 7000, 5000);
        assert_eq!(news.sent, Some(0));
        // The rest belongs to it, also for the acknowledgement.
        assert_eq!(line.see(20, 7300, 7000), News::default());
        assert_eq!(line.see(60, 7300, 7300).acknowledged, [0]);
        // One byte short, and too slow.
        assert_eq!(line.see(100, 9299, 7300).sent, None);
        assert_eq!(line.see(121, 9399, 7300).sent, None);
        assert_eq!(line.see(141, 11_298, 7300).sent, None);
        // Exactly 20 ms.
        assert_eq!(line.see(161, 11_399, 7300).sent, Some(1));
    }

    #[test]
    fn two_in_a_row_need_fifteen_ms_between_them() {
        let mut line = Line::new(0);
        assert_eq!(line.see(100, 3000, 0).sent, Some(0));
        assert_eq!(line.see(114, 6000, 0).sent, None);
        assert_eq!(line.see(115, 9000, 0).sent, Some(1));
        // The first one grew to 6000.
        assert_eq!(line.see(120, 9000, 5999), News::default());
        assert_eq!(line.see(125, 9000, 9000).acknowledged, [0, 1]);
    }

    #[test]
    fn measures_the_connection_that_sent_most() {
        let mut line = Line::new(1000);
        line.event(50_001, 0, 0, 0);
        // Before the first click.
        line.see(5, 1500, 0);
        assert_eq!(line.sends.measured(), 0);
        line.sends.measure(line.t0 + Duration::from_millis(10));
        // Captured before the click, but told later.
        line.see(9, 1600, 0);
        line.see(10, 1700, 0);
        line.event(50_001, 300, 250, 0);
        line.see(510, 1900, 0);
        line.see(511, 9000, 0);
        assert_eq!(line.sends.measured(), 300);
        line.sends.measure(line.t0 + Duration::from_millis(600));
        assert_eq!(line.sends.measured(), 0);
        // Starts over.
        line.see(610, 70, 0);
        assert_eq!(line.sends.measured(), 70);
    }

    #[test]
    fn connections_restart_close_and_go_silent() {
        let mut line = Line::new(9000);
        let at = |line: &Line, seconds| line.t0 + Duration::from_secs(seconds);
        assert!(line.sends.live(at(&line, 59)));
        assert!(!line.sends.live(at(&line, 60)));
        assert_eq!(line.see(100, 11_000, 9000).sent, Some(0));
        // Starts over: the old one is never acknowledged.
        assert_eq!(line.see(200, 100, 100), News::default());
        assert_eq!(line.see(300, 2100, 2100).acknowledged, [1]);
        // Each connection counts for itself.
        assert_eq!(line.event(50_001, 400, 2000, 0), News::default());
        assert_eq!(line.event(50_001, 420, 3000, 0).sent, None);
        assert_eq!(line.see(421, 3200, 2100).sent, None);
        for port in [50_000, 50_001] {
            line.sends.see(&Event::Upload {
                remote: SocketAddr::from(([192, 0, 2, 1], 30_000)),
                local_port: port,
                sent: 3200,
                acknowledged: 3200,
                open: false,
                at: at(&line, 1),
            });
        }
        assert!(!line.sends.live(at(&line, 1)));
    }
}
