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
