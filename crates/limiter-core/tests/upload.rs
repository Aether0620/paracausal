//! Counting what goes out on 30K.

mod common;

use common::*;
use limiter_core::*;

fn rig() -> Rig {
    Rig::new(ProviderId::Tcp30k, &[ModuleId::Instance])
}

/// The last report: sent, acknowledged and open.
fn total(rig: &Rig) -> (u64, u64, bool) {
    let last = rig.events.iter().rev().find_map(|event| match event {
        Event::Upload {
            sent,
            acknowledged,
            open,
            ..
        } => Some((*sent, *acknowledged, *open)),
        _ => None,
    });
    last.expect("nothing was reported")
}

fn reports(rig: &Rig) -> usize {
    let all = rig.events.iter();
    all.filter(|event| matches!(event, Event::Upload { .. }))
        .count()
}

fn up(rig: &mut Rig, seq: u32, length: usize) {
    rig.packet(tcp(30_000, segment(false, seq, 1, length)));
}

/// An acknowledgement without payload.
fn ack(rig: &mut Rig, number: u32) {
    let part = Segment {
        flags: ACK,
        ..segment(true, 1, number, 0)
    };
    rig.packet(tcp(30_000, part));
}

#[test]
fn counts_new_bytes_and_empty_acknowledgements() {
    let mut rig = rig();
    up(&mut rig, 1000, 1400);
    up(&mut rig, 2400, 600);
    assert_eq!(total(&rig), (2000, 0, true));
    ack(&mut rig, 2400);
    assert_eq!(total(&rig), (2000, 1400, true));
    ack(&mut rig, 3000);
    assert_eq!(total(&rig), (2000, 2000, true));
    // Nothing new, so no report until a second has passed.
    let before = reports(&rig);
    ack(&mut rig, 3000);
    ack(&mut rig, 2400);
    assert_eq!(reports(&rig), before);
    rig.run_to(1000);
    ack(&mut rig, 3000);
    assert_eq!(reports(&rig), before + 1);
    assert_eq!(total(&rig), (2000, 2000, true));
}

#[test]
fn data_sent_again_counts_once() {
    let mut rig = rig();
    up(&mut rig, 1000, 1000);
    up(&mut rig, 1000, 1000);
    assert_eq!(total(&rig), (1000, 0, true));
    // Partly new.
    up(&mut rig, 1500, 1000);
    assert_eq!(total(&rig), (1500, 0, true));
    // A keepalive probe repeats the last byte.
    up(&mut rig, 2499, 1);
    up(&mut rig, 2499, 0);
    assert_eq!(total(&rig), (1500, 0, true));
    ack(&mut rig, 2000);
    assert_eq!(total(&rig), (1500, 1000, true));
}

#[test]
fn order_does_not_matter() {
    let mut rig = rig();
    up(&mut rig, 1000, 100);
    up(&mut rig, 1300, 100);
    up(&mut rig, 1100, 100);
    up(&mut rig, 1200, 100);
    assert_eq!(total(&rig), (400, 0, true));
    ack(&mut rig, 1400);
    // An older acknowledgement that comes late.
    ack(&mut rig, 1100);
    assert_eq!(total(&rig), (400, 400, true));
}

#[test]
fn numbers_wrap_around() {
    let mut rig = rig();
    let start = u32::MAX - 499;
    up(&mut rig, start, 400);
    up(&mut rig, start + 400, 1000);
    up(&mut rig, start, 400);
    assert_eq!(total(&rig), (1400, 0, true));
    ack(&mut rig, start + 400);
    assert_eq!(total(&rig), (1400, 400, true));
    ack(&mut rig, 900);
    assert_eq!(total(&rig), (1400, 1400, true));
    up(&mut rig, 900, 50);
    assert_eq!(total(&rig), (1450, 1400, true));
}

#[test]
fn starts_in_the_middle_of_a_connection() {
    let mut rig = rig();
    // The first thing seen is the server's side.
    ack(&mut rig, 5000);
    assert_eq!(total(&rig), (0, 0, true));
    up(&mut rig, 5000, 300);
    assert_eq!(total(&rig), (300, 0, true));
    // It has something that was not seen here.
    ack(&mut rig, 5400);
    assert_eq!(total(&rig), (400, 400, true));
}

#[test]
fn a_new_or_closed_connection_starts_over() {
    let mut rig = rig();
    up(&mut rig, 1000, 500);
    let flags = |flags, part| Segment { flags, ..part };
    rig.packet(tcp(30_000, flags(RST, segment(true, 1, 0, 0))));
    assert_eq!(total(&rig), (500, 0, false));
    let before = reports(&rig);
    ack(&mut rig, 1500);
    assert_eq!(reports(&rig), before, "it stays closed");
    rig.packet(tcp(30_000, flags(SYN, segment(false, 9_999_999, 0, 0))));
    assert_eq!(total(&rig), (0, 0, true));
    up(&mut rig, 10_000_000, 700);
    ack(&mut rig, 10_000_700);
    assert_eq!(total(&rig), (700, 700, true));
    rig.packet(tcp(
        30_000,
        flags(FIN | ACK, segment(false, 10_000_700, 1, 0)),
    ));
    assert_eq!(total(&rig), (700, 700, false));

    // Another stream with the same ports and no SYN.
    let mut rig = rig_with(1000);
    up(&mut rig, 2_000_000_000, 100);
    assert_eq!(total(&rig), (0, 0, true));
    up(&mut rig, 2_000_000_100, 100);
    assert_eq!(total(&rig), (100, 0, true));
}

fn rig_with(seq: u32) -> Rig {
    let mut rig = rig();
    up(&mut rig, seq, 100);
    rig
}

#[test]
fn several_local_ports_peers_and_remote_ports_are_separate() {
    let mut rig = rig();
    let conns = [
        (50_000u16, PEER, 30_000u16),
        (50_001, PEER, 30_000),
        (50_000, OTHER, 30_000),
        (50_000, PEER, 30_001),
    ];
    for (index, (local, peer, port)) in conns.iter().enumerate() {
        rig.events.clear();
        let part = segment(false, 1000, 0, 100 + index);
        rig.packet(tcp_on(*local, *peer, *port, part, 100, &[]));
        assert_eq!(total(&rig), ((100 + index) as u64, 0, true));
    }
    // Each one keeps its own count afterwards.
    for (index, (local, peer, port)) in conns.iter().enumerate() {
        rig.events.clear();
        let part = segment(false, 1000 + (100 + index) as u32, 0, 10);
        rig.packet(tcp_on(*local, *peer, *port, part, 100, &[]));
        assert_eq!(total(&rig), ((110 + index) as u64, 0, true));
    }
}

#[test]
fn more_than_sixty_four_connections_drop_the_oldest() {
    let mut rig = rig();
    for local in 40_000..40_065u16 {
        rig.events.clear();
        let part = segment(false, 1000, 0, 100);
        rig.packet(tcp_on(local, PEER, 30_000, part, 100, &[]));
        assert_eq!(total(&rig), (100, 0, true), "local {local}");
    }
    // The first one was forgotten, so it starts again.
    rig.events.clear();
    let part = segment(false, 1100, 0, 100);
    rig.packet(tcp_on(40_000, PEER, 30_000, part, 100, &[]));
    assert_eq!(total(&rig), (100, 0, true));
    // The connections still in the table were kept.
    rig.events.clear();
    rig.packet(tcp_on(40_002, PEER, 30_000, part, 100, &[]));
    assert_eq!(total(&rig), (200, 0, true));
}

#[test]
fn a_quiet_connection_is_forgotten_after_ten_minutes() {
    // Just under ten minutes, with another connection to trigger looking.
    let mut active = rig();
    active.packet(tcp(30_000, segment(false, 1000, 0, 100)));
    active.run_to(599_999);
    active.events.clear();
    active.packet(tcp(30_002, segment(false, 1000, 0, 50)));
    assert_eq!(total(&active), (50, 0, true));
    active.events.clear();
    active.packet(tcp(30_000, segment(false, 1100, 0, 100)));
    assert_eq!(total(&active), (200, 0, true), "still remembered");

    // At ten minutes it is gone.
    let mut old = rig();
    old.packet(tcp(30_000, segment(false, 1000, 0, 100)));
    old.run_to(600_000);
    old.events.clear();
    old.packet(tcp(30_003, segment(false, 1000, 0, 50)));
    old.events.clear();
    old.packet(tcp(30_000, segment(false, 1200, 0, 100)));
    assert_eq!(total(&old), (100, 0, true), "it was forgotten");
}

#[test]
fn random_streams_report_what_the_sequence_numbers_say() {
    const MAX_GAP: i64 = 16 * 1024 * 1024;

    #[derive(Clone, Copy)]
    struct Model {
        known: bool,
        start: u32,
        frontier: u32,
        sent: u64,
        acknowledged: u64,
        open: bool,
        reported_at: Option<u64>,
    }

    impl Model {
        fn new() -> Self {
            Self {
                known: false,
                start: 0,
                frontier: 0,
                sent: 0,
                acknowledged: 0,
                open: true,
                reported_at: None,
            }
        }

        fn diff(to: u32, from: u32) -> i64 {
            i64::from(to.wrapping_sub(from) as i32)
        }

        fn restart(&mut self, next: u32) {
            self.known = true;
            self.start = next;
            self.frontier = next;
            self.sent = 0;
            self.acknowledged = 0;
            self.open = true;
        }

        fn outbound(&mut self, flags: u8, seq: u32, length: u32) {
            if flags & SYN != 0 {
                self.restart(seq.wrapping_add(1));
            } else {
                if !self.known {
                    self.restart(seq);
                    self.sent = 0;
                }
                let end = seq.wrapping_add(length);
                let ahead = Self::diff(end, self.frontier);
                if (0..MAX_GAP).contains(&ahead) {
                    self.frontier = end;
                    self.sent += ahead as u64;
                } else if ahead <= -MAX_GAP || ahead >= MAX_GAP {
                    self.restart(end);
                }
            }
            if flags & (FIN | RST) != 0 {
                self.open = false;
            }
        }

        fn inbound(&mut self, flags: u8, ack: u32) {
            if flags & RST == 0 {
                if !self.known {
                    self.restart(ack);
                    self.sent = 0;
                }
                let ahead = Self::diff(ack, self.frontier);
                let accepted = -MAX_GAP < ahead && ahead < MAX_GAP;
                if accepted {
                    if ahead > 0 {
                        self.frontier = ack;
                        self.sent += ahead as u64;
                    }
                    let up_to = Self::diff(ack, self.start);
                    let up_to = up_to.clamp(0, self.sent as i64) as u64;
                    self.acknowledged = self.acknowledged.max(up_to.min(self.sent));
                }
            }
            if flags & (FIN | RST) != 0 {
                self.open = false;
            }
        }

        fn tuple(&self) -> (u64, u64, bool) {
            (self.sent, self.acknowledged, self.open)
        }
    }

    let peer_of = |index: usize| match index {
        0 => PEER,
        1 => OTHER,
        _ => [10, 0, 0, 3],
    };
    let conns = |index: usize| (50_000 + index as u16, peer_of(index), 30_000 + index as u16);

    for seed in 1..=24u64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = || {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            state.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };
        let mut below = |n: u64| next() % n;
        let mut rig = rig();
        let mut models = [Model::new(); 3];
        let mut now_ms = 0u64;
        let mut reports_seen = 0usize;
        for step in 0..90 {
            now_ms += 1 + below(500);
            rig.run_to(now_ms);
            let index = below(3) as usize;
            let (local, peer, port) = conns(index);
            let model = &mut models[index];
            let remote = std::net::SocketAddr::from((peer, port));
            let closed = !model.open;
            let choice = if closed && below(100) < 75 {
                0 // traffic that must be ignored while closed
            } else {
                below(100)
            };
            let flags;
            let part;
            match choice {
                0..=54 => {
                    // Outbound data, often overlapping or out of order.
                    flags = if closed {
                        DATA
                    } else if below(100) < 2 {
                        FIN | ACK
                    } else if below(100) < 1 {
                        RST
                    } else {
                        DATA
                    };
                    let back = below(400) as i64;
                    let ahead = below(200) as i64;
                    let shift = if below(3) == 0 { ahead } else { -back };
                    let seq = if model.known {
                        model.frontier.wrapping_add(shift as u32)
                    } else {
                        // A sequence number near the wrap-around, sometimes.
                        if below(2) == 0 {
                            u32::MAX - below(2000) as u32
                        } else {
                            below(100_000) as u32
                        }
                    };
                    let length = if below(20) == 0 {
                        0
                    } else {
                        1 + below(1200) as u32
                    };
                    part = Segment {
                        flags,
                        ..segment(false, seq, 0, length as usize)
                    };
                }
                55..=79 => {
                    // Inbound acknowledgement, around the frontier.
                    flags = if below(100) < 3 {
                        RST | ACK
                    } else if below(100) < 2 {
                        FIN | ACK
                    } else {
                        ACK
                    };
                    let back = below(600) as i64;
                    let ahead = below(600) as i64;
                    let shift = if below(2) == 0 { ahead } else { -back };
                    let ack = if model.known {
                        model.frontier.wrapping_add(shift as u32)
                    } else {
                        below(100_000) as u32
                    };
                    part = Segment {
                        flags,
                        ..segment(true, 1, ack, 0)
                    };
                }
                80..=84 if !closed => {
                    // A huge jump: outbound starts a new stream, inbound is ignored.
                    let shift = if below(2) == 0 {
                        MAX_GAP + below(1000) as i64
                    } else {
                        -(MAX_GAP + below(1000) as i64)
                    };
                    if below(2) == 0 {
                        flags = DATA;
                        let seq = model.frontier.wrapping_add(shift as u32);
                        part = Segment {
                            flags,
                            ..segment(false, seq, 0, 100)
                        };
                    } else {
                        flags = ACK;
                        let ack = model.frontier.wrapping_add(shift as u32);
                        part = Segment {
                            flags,
                            ..segment(true, 1, ack, 0)
                        };
                    }
                }
                85..=89 => {
                    // A SYN restarts the stream; outbound also opens it again.
                    flags = SYN | ACK;
                    let seq = if below(2) == 0 {
                        u32::MAX - below(500) as u32
                    } else {
                        below(200_000) as u32
                    };
                    part = Segment {
                        flags,
                        ..segment(false, seq, 0, 0)
                    };
                }
                _ => {
                    // Outbound SYN on a closed connection: starts over.
                    flags = SYN;
                    let seq = below(50_000) as u32;
                    part = Segment {
                        flags,
                        ..segment(false, seq, 0, 0)
                    };
                }
            }

            let before = model.tuple();
            let was_ignored = closed && flags & SYN == 0;
            if !was_ignored {
                if part.inbound {
                    model.inbound(flags, part.ack);
                } else {
                    model.outbound(flags, part.seq, part.length as u32);
                }
            }
            let after = model.tuple();
            let quiet = model
                .reported_at
                .is_some_and(|at| now_ms.saturating_sub(at) < 1000);
            let expected_report = !was_ignored && (before != after || !quiet);

            rig.events.clear();
            let raw = tcp_on(local, peer, port, Segment { flags, ..part }, 100, &[]);
            rig.packet(raw);
            let uploads: Vec<_> = rig
                .events
                .iter()
                .filter_map(|event| match event {
                    Event::Upload {
                        remote: at,
                        local_port,
                        sent,
                        acknowledged,
                        open,
                    } => Some((*at, *local_port, *sent, *acknowledged, *open)),
                    _ => None,
                })
                .collect();
            assert!(uploads.len() <= 1, "seed {seed} step {step}: {uploads:?}");
            let label = format!("seed {seed} step {step} conn {index} flags {flags:#x}");
            if expected_report {
                let upload = uploads
                    .first()
                    .unwrap_or_else(|| panic!("{label}: no report, expected {after:?}"));
                assert_eq!(
                    *upload,
                    (remote, local, after.0, after.1, after.2),
                    "{label}"
                );
                model.reported_at = Some(now_ms);
                reports_seen += 1;
            } else {
                assert!(uploads.is_empty(), "{label}: unexpected report {uploads:?}");
            }
            let (sent, acknowledged) = (after.0, after.1);
            assert!(acknowledged <= sent, "{label}: {sent} {acknowledged}");
        }
        assert!(reports_seen > 0, "seed {seed} never reported");
    }
}

#[test]
fn a_block_does_not_hide_the_acknowledgement() {
    let mut rig = rig();
    up(&mut rig, 1000, 500);
    rig.set(Switch::Instance, true);
    // With data, so that it is held.
    assert!(!rig.passes(tcp(30_000, segment(true, 1, 1500, 200))));
    assert_eq!(total(&rig), (500, 500, true));
}

#[test]
fn connections_are_separate_and_only_30k_counts() {
    let mut rig = rig();
    up(&mut rig, 1000, 500);
    rig.packet(tcp(30_009, segment(false, 70_000, 1, 200)));
    assert_eq!(total(&rig), (200, 0, true));
    up(&mut rig, 1500, 100);
    assert_eq!(total(&rig), (600, 0, true));

    let mut rig = Rig::new(ProviderId::Tcp7500, &[ModuleId::Api]);
    rig.packet(tcp(7500, segment(false, 1000, 1, 500)));
    assert_eq!(reports(&rig), 0);
}
