//! Changing between watching and diverting: no packet may be lost, doubled or
//! counted twice, and no switch may look active before it works.

use std::sync::atomic::{AtomicBool, Ordering};

use limiter_core::Counters;

use super::*;
use crate::divert::WinDivert;
use crate::{CaptureMode, Health};

const PVP: ProviderId = ProviderId::Players27k;
/// Long enough to do something in, and short enough to wait for.
const SHORT: Duration = Duration::from_millis(40);

/// An inbound 27K packet that can be told from others.
fn numbered(number: u32) -> RawPacket {
    let mut packet = udp(27_100, 1);
    packet.data[100..104].copy_from_slice(&number.to_be_bytes());
    packet
}

fn number(packet: &RawPacket) -> u32 {
    u32::from_be_bytes(packet.data[100..104].try_into().unwrap())
}

fn numbers(packets: &[RawPacket]) -> Vec<u32> {
    packets.iter().map(number).collect()
}

fn all_numbers(count: u32) -> Vec<u32> {
    (0..count).collect()
}

/// Reads events until this many packets were judged, and returns all of them.
fn judged(events: &Events, count: usize) -> Vec<Notice> {
    let limit = Instant::now() + PATIENCE;
    let mut seen = Vec::new();
    while outcomes(&seen).len() < count {
        let left = limit.saturating_duration_since(Instant::now());
        let event = events.recv_timeout(left).expect("a packet is missing");
        seen.push(event.notice);
    }
    seen
}

/// Reads events up to the first that matches, and returns all of them.
fn read_to(events: &Events, wanted: impl Fn(&Notice) -> bool) -> Vec<Notice> {
    let mut seen = Vec::new();
    while !seen.last().is_some_and(&wanted) {
        let event = events.recv_timeout(PATIENCE).expect("it never came");
        seen.push(event.notice);
    }
    seen
}

fn outcomes(notices: &[Notice]) -> Vec<PacketOutcome> {
    notices
        .iter()
        .filter_map(|notice| match notice {
            Notice::Engine(Event::Packet { outcome, .. }) => Some(*outcome),
            _ => None,
        })
        .collect()
}

fn is_packet(notice: &Notice) -> bool {
    matches!(notice, Notice::Engine(Event::Packet { .. }))
}

fn released(notices: &[Notice]) -> usize {
    let released = |n: &&Notice| matches!(n, Notice::Engine(Event::PacketReleased { .. }));
    notices.iter().filter(released).count()
}

fn rest(events: &Events) -> Vec<Notice> {
    events.try_iter().map(|event| event.notice).collect()
}

fn captures(notices: &[Notice]) -> usize {
    let about = |n: &&Notice| matches!(n, Notice::CaptureStarted | Notice::CaptureStopped);
    notices.iter().filter(about).count()
}

fn counters(limiter: &Limiter, provider: ProviderId) -> Counters {
    limiter.snapshot(provider).unwrap().counters
}

/// Waits for the next snapshot, and checks that each packet was counted once.
fn assert_counted(limiter: &Limiter, provider: ProviderId, packets: u64) {
    let limit = Instant::now() + PATIENCE;
    while counters(limiter, provider).inbound_packets < packets {
        assert!(Instant::now() < limit, "not every packet was counted");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(70));
    assert_eq!(counters(limiter, provider).inbound_packets, packets);
    assert_eq!(limiter.health(provider).unwrap().packets, packets);
}

fn wait_mode(limiter: &Limiter, provider: ProviderId, mode: CaptureMode) -> Health {
    let limit = Instant::now() + PATIENCE;
    loop {
        let health = limiter.health(provider).unwrap();
        if health.mode == mode {
            return health;
        }
        assert!(Instant::now() < limit, "still {health:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// 27K is being watched.
fn watching(quiet: Duration) -> (Limiter, Arc<Fake>, Events) {
    let (limiter, fake, events) = start_with(quiet);
    enable(&limiter, ModuleId::Pvp, true);
    expect(&events, |n| *n == Notice::CaptureStarted);
    assert_eq!(fake.state().live(PVP), [Mode::Watch]);
    (limiter, fake, events)
}

#[test]
fn nothing_is_sent_while_nothing_is_ticked() {
    let (limiter, fake, events) = start();
    for module in ModuleId::ALL {
        enable(&limiter, module, true);
    }
    fake.wait(|state| state.handles.len() == 4);
    for provider in ProviderId::ALL {
        wait_mode(&limiter, provider, CaptureMode::Watching);
    }
    for n in 0..50 {
        fake.inject(udp(3074, n));
        fake.inject(udp(27_100, n));
        fake.inject(tcp(30_000, u32::from(n) * 100));
        fake.inject(tcp(7500, u32::from(n) * 100));
    }
    let seen = judged(&events, 200);
    assert_eq!(outcomes(&seen), [PacketOutcome::Passed; 200]);
    for provider in ProviderId::ALL {
        assert_counted(&limiter, provider, 50);
        let snapshot = limiter.snapshot(provider).unwrap();
        assert_eq!((snapshot.held, snapshot.counters.blocked_packets), (0, 0));
        let health = limiter.health(provider).unwrap();
        assert_eq!((health.switches, health.longest_delay), (0, Duration::ZERO));
    }
    // Settings and unticks do not change that.
    for switch in [Switch::PvpInbound, Switch::Instance, Switch::Api] {
        set(&limiter, switch, false);
    }
    set(&limiter, Switch::RateLimit, true);
    expect(&events, |n| switched(n, Switch::RateLimit, true));
    limiter.stop();
    let state = fake.state();
    assert!(state.sent.is_empty());
    assert_eq!(state.wire.len(), 200);
    assert_eq!(state.modes, [Mode::Watch; 4]);
    assert_eq!(state.closed, 4);
}

/// Opening takes a while, but the driver diverts from early on. What came before
/// that has passed, and what came after is judged with the switch on.
#[test]
fn a_tick_during_a_burst_splits_it_cleanly() {
    let (limiter, fake, events) = watching(QUIET);
    fake.change(|state| {
        state.hold = Some(Mode::Divert);
        (0..20).for_each(|n| state.arrive(numbered(n)));
    });
    set(&limiter, Switch::PvpInbound, true);
    fake.change(|state| (20..40).for_each(|n| state.arrive(numbered(n))));
    fake.wait_live(PVP, &[Mode::Watch, Mode::Divert]);
    fake.change(|state| (40..60).for_each(|n| state.arrive(numbered(n))));
    std::thread::sleep(Duration::from_millis(60));
    // It does not work yet, so it is not on.
    let mut seen = rest(&events);
    assert!(!seen.iter().any(|n| switched(n, Switch::PvpInbound, true)));
    let snapshot = limiter.snapshot(PVP).unwrap();
    assert!(snapshot.modules.iter().all(|m| m.active_since.is_none()));
    let works = Instant::now();
    fake.change(|state| state.hold = None);
    while outcomes(&seen).len() < 60 {
        seen.extend(judged(&events, 1));
    }
    let on = seen
        .iter()
        .position(|n| switched(n, Switch::PvpInbound, true));
    let (before, after) = seen.split_at(on.unwrap());
    let passed = outcomes(before).len();
    assert!((20..=40).contains(&passed), "{passed}");
    assert_eq!(outcomes(before), vec![PacketOutcome::Passed; passed]);
    assert_eq!(outcomes(after), vec![PacketOutcome::Held; 60 - passed]);
    assert_eq!(captures(&seen), 0);
    wait_held(&limiter, PVP, 60 - passed);
    let snapshot = limiter.snapshot(PVP).unwrap();
    let since = snapshot.modules.iter().find_map(|m| m.active_since);
    assert!(since.unwrap() >= works, "its clock ran too early");
    assert_counted(&limiter, PVP, 60);

    let passed = u32::try_from(passed).unwrap();
    assert_eq!(numbers(&fake.state().wire), all_numbers(passed));
    set(&limiter, Switch::PvpInbound, false);
    fake.wait(|state| state.wire.len() == 60);
    assert_eq!(numbers(&fake.state().wire), all_numbers(60));
    assert_eq!(fake.state().sent.len(), 60 - passed as usize);
}

/// The upload switch is flipped while download flows, which passes either way.
#[test]
fn a_stream_survives_many_switches() {
    let (limiter, fake, events) = watching(Duration::ZERO);
    let running = Arc::new(AtomicBool::new(true));
    let stream = std::thread::spawn({
        let (fake, running) = (Arc::clone(&fake), Arc::clone(&running));
        move || {
            let mut count = 0;
            while running.load(Ordering::SeqCst) {
                for _ in 0..=count % 4 {
                    fake.inject(numbered(count));
                    count += 1;
                }
                std::thread::sleep(Duration::from_micros(200));
            }
            count
        }
    });
    for round in 0..60 {
        set(&limiter, Switch::PvpOutbound, true);
        wait_mode(&limiter, PVP, CaptureMode::Diverting);
        // Now and then it is flipped again before it is back to watching.
        set(&limiter, Switch::PvpOutbound, false);
        if round % 3 != 0 {
            wait_mode(&limiter, PVP, CaptureMode::Watching);
        }
    }
    running.store(false, Ordering::SeqCst);
    let count = stream.join().unwrap();
    wait_mode(&limiter, PVP, CaptureMode::Watching);
    assert_counted(&limiter, PVP, count.into());
    let notices = rest(&events);
    let seen = outcomes(&notices);
    assert_eq!(seen, vec![PacketOutcome::Passed; count as usize]);
    assert_eq!(captures(&notices), 0);
    let health = limiter.health(PVP).unwrap();
    assert!(health.switches >= 40, "{health:?}");
    limiter.stop();

    let state = fake.state();
    let wire = numbers(&state.wire);
    let mut sorted = wire.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, all_numbers(count), "lost or doubled");
    // Once a diverting handle is shut, the driver lets packets go around one that
    // is being sent at that moment. That cannot be avoided, but it is rare.
    let swapped = wire.windows(2).filter(|pair| pair[0] > pair[1]).count() as u64;
    assert!(swapped <= health.switches / 4, "{swapped} of {health:?}");
    assert_eq!(state.open, state.closed);
}

/// The handle that watches sees what the diverting one still sends.
#[test]
fn going_back_to_watching_counts_every_packet_once() {
    let (limiter, fake, events) = watching(SHORT);
    fake.change(|state| state.hold = Some(Mode::Watch));
    set(&limiter, Switch::PvpOutbound, true);
    set(&limiter, Switch::PvpOutbound, false);
    fake.wait_live(PVP, &[Mode::Divert]);
    (0..10).for_each(|n| fake.inject(numbered(n)));
    fake.wait_live(PVP, &[Mode::Divert, Mode::Watch]);
    // Opening takes long, and packets do not wait for it.
    (10..20).for_each(|n| fake.inject(numbered(n)));
    fake.wait(|state| state.sent.len() == 20);
    judged(&events, 20);
    std::thread::sleep(SHORT);
    // These come when it has just decided which copies count, and are still
    // diverted.
    fake.change(|state| {
        state.hold = None;
        state.after_clock = (20..40).map(numbered).collect();
    });
    wait_mode(&limiter, PVP, CaptureMode::Watching);
    fake.wait_live(PVP, &[Mode::Watch]);
    (40..50).for_each(|n| fake.inject(numbered(n)));
    let seen = judged(&events, 30);
    assert_eq!(outcomes(&seen), [PacketOutcome::Passed; 30]);
    assert_eq!(captures(&seen), 0);
    assert_counted(&limiter, PVP, 50);
    let state = fake.state();
    assert_eq!(numbers(&state.wire), all_numbers(50));
    // The last ten were not touched.
    assert_eq!(numbers(&state.sent), all_numbers(40));
}

#[test]
fn a_tick_while_going_back_goes_on_diverting() {
    let (limiter, fake, events) = watching(SHORT);
    fake.change(|state| state.hold = Some(Mode::Watch));
    set(&limiter, Switch::PvpInbound, true);
    set(&limiter, Switch::PvpInbound, false);
    fake.wait_live(PVP, &[Mode::Divert, Mode::Watch]);
    set(&limiter, Switch::PvpInbound, true);
    (0..10).for_each(|n| fake.inject(numbered(n)));
    let seen = judged(&events, 10);
    assert_eq!(outcomes(&seen), [PacketOutcome::Held; 10]);
    fake.change(|state| state.hold = None);
    fake.wait_live(PVP, &[Mode::Divert]);
    assert_counted(&limiter, PVP, 10);
    assert!(fake.state().wire.is_empty());
    assert_eq!(limiter.health(PVP).unwrap().switches, 1);
    set(&limiter, Switch::PvpInbound, false);
    fake.wait(|state| numbers(&state.wire) == all_numbers(10));
    // And it does go back later.
    wait_mode(&limiter, PVP, CaptureMode::Watching);
}

#[test]
fn quick_ticks_share_one_diverting_handle() {
    let (limiter, fake, events) = watching(QUIET);
    for n in 0..50 {
        set(&limiter, Switch::PvpInbound, true);
        expect(&events, |n| switched(n, Switch::PvpInbound, true));
        fake.inject(numbered(n));
        expect(&events, held_notice);
        set(&limiter, Switch::PvpInbound, false);
    }
    fake.wait(|state| state.wire.len() == 50);
    assert_eq!(numbers(&fake.state().wire), all_numbers(50));
    assert_eq!(fake.state().modes, [Mode::Watch, Mode::Divert]);
    assert_eq!(limiter.health(PVP).unwrap().mode, CaptureMode::Diverting);
    limiter.stop();
    assert!(!rest(&events).contains(&Notice::CaptureStarted));
}

#[test]
fn a_tick_that_cannot_divert_never_looks_active() {
    let (limiter, fake, events) = watching(QUIET);
    fake.change(|state| {
        let error = (Mode::Divert, NetError::DriverBlocked);
        state.mode_errors.push(error);
    });
    set(&limiter, Switch::PvpInbound, true);
    let mut seen = read_to(&events, |n| *n == Notice::CaptureStopped);
    seen.extend(rest(&events));
    assert_eq!(seen[0], Notice::Error(NetError::DriverBlocked));
    assert!(!seen.iter().any(|n| switched(n, Switch::PvpInbound, true)));
    let ignored = Event::CommandIgnored(Command::Set(Switch::PvpInbound, true));
    assert!(seen.contains(&Notice::Engine(ignored)));
    let off = Event::ModuleEnabled {
        module: ModuleId::Pvp,
        on: false,
    };
    assert!(seen.contains(&Notice::Engine(off)));
    assert_eq!(fake.handles(), (1, 1));
    assert_eq!(wait_mode(&limiter, PVP, CaptureMode::Off).switches, 0);
    // A new attempt works, here with the switch in the same breath.
    enable(&limiter, ModuleId::Pvp, true);
    set(&limiter, Switch::PvpInbound, true);
    expect(&events, |n| switched(n, Switch::PvpInbound, true));
    fake.inject(numbered(0));
    expect(&events, held_notice);
}

#[test]
fn diverting_is_retried_like_any_other_handle() {
    let (limiter, fake, events) = watching(QUIET);
    let error = (Mode::Divert, NetError::from_open(1234));
    fake.change(|state| state.mode_errors.extend([error.clone(), error.clone()]));
    set(&limiter, Switch::PvpInbound, true);
    // Copies go on being counted afterwards, and nothing waits meanwhile.
    (0..5).for_each(|n| fake.inject(numbered(n)));
    fake.wait(|state| state.wire.len() == 5);
    expect(&events, |n| switched(n, Switch::PvpInbound, true));
    assert_counted(&limiter, PVP, 5);
    assert_eq!(fake.state().modes.len(), 4);

    let (limiter, fake, events) = watching(QUIET);
    fake.change(|state| state.mode_errors.extend(vec![error; 6]));
    set(&limiter, Switch::PvpInbound, true);
    expect(&events, |n| *n == Notice::Error(NetError::from_open(1234)));
    expect(&events, |n| *n == Notice::CaptureStopped);
    assert_eq!(fake.state().modes.len(), 7);
}

#[test]
fn if_it_cannot_watch_again_it_goes_on_diverting() {
    let (limiter, fake, events) = watching(SHORT);
    fake.change(|state| {
        let error = (Mode::Watch, NetError::DriverBlocked);
        state.mode_errors.extend([error.clone(), error]);
    });
    set(&limiter, Switch::PvpOutbound, true);
    set(&limiter, Switch::PvpOutbound, false);
    fake.wait(|state| state.modes.len() >= 3);
    fake.inject(numbered(0));
    fake.wait(|state| state.sent.len() == 1);
    wait_mode(&limiter, PVP, CaptureMode::Watching);
    assert_eq!(
        fake.state().modes[2..],
        [Mode::Watch, Mode::Watch, Mode::Watch]
    );
    fake.inject(numbered(1));
    let seen = judged(&events, 2);
    assert!(!seen.iter().any(|n| matches!(n, Notice::Error(_))));
    assert_eq!(captures(&seen), 0);
    assert_eq!(fake.state().sent.len(), 1);
    assert_counted(&limiter, PVP, 2);
}

#[test]
fn it_goes_back_only_after_a_quiet_time() {
    let quiet = Duration::from_millis(600);
    let (limiter, _fake, _events) = watching(quiet);
    set(&limiter, Switch::PvpOutbound, true);
    wait_mode(&limiter, PVP, CaptureMode::Diverting);
    let start = Instant::now();
    set(&limiter, Switch::PvpOutbound, false);
    wait_mode(&limiter, PVP, CaptureMode::Watching);
    assert!(start.elapsed() >= quiet, "{:?}", start.elapsed());
}

/// The reader can be done before the worker hears that the handle is open. It
/// would wait for copies forever.
#[test]
fn a_handle_that_broke_while_it_was_opened_is_not_used() {
    let (limiter, fake, events) = watching(SHORT);
    fake.change(|state| state.hold = Some(Mode::Watch));
    set(&limiter, Switch::PvpOutbound, true);
    set(&limiter, Switch::PvpOutbound, false);
    fake.wait_live(PVP, &[Mode::Divert, Mode::Watch]);
    let broken = Message::ReaderDone {
        capture: 3,
        error: Some(31),
    };
    limiter.worker(PVP).unwrap().messages.send(broken).unwrap();
    fake.change(|state| state.hold = None);
    wait_mode(&limiter, PVP, CaptureMode::Watching);
    use Mode::{Divert, Watch};
    assert_eq!(fake.state().modes, [Watch, Divert, Watch, Watch]);
    assert_eq!(captures(&rest(&events)), 0);
}

/// Whether it breaks before or after it is put to use, it is replaced.
#[test]
fn a_handle_for_watching_that_breaks_is_replaced() {
    for _ in 0..20 {
        let (limiter, fake, events) = watching(Duration::ZERO);
        fake.change(|state| state.hold = Some(Mode::Watch));
        set(&limiter, Switch::PvpOutbound, true);
        set(&limiter, Switch::PvpOutbound, false);
        fake.wait_live(PVP, &[Mode::Divert, Mode::Watch]);
        // The reader of the other one waits, and is not woken before this is used up.
        {
            let mut state = fake.state();
            state.recv_errors = 11;
            state.hold = None;
        }
        fake.changed.notify_all();
        fake.wait(|state| state.recv_errors == 0);
        fake.wait(|state| state.closed >= 2);
        wait_mode(&limiter, PVP, CaptureMode::Watching);
        fake.wait_live(PVP, &[Mode::Watch]);
        wait_mode(&limiter, PVP, CaptureMode::Watching);
        rest(&events);
        fake.inject(numbered(0));
        judged(&events, 1);
        limiter.stop();
        assert_eq!(fake.handles().0, fake.handles().1);
    }
}

#[test]
fn preparing_diverts_ahead_and_ends_by_itself() {
    let (limiter, fake, events) = watching(SHORT);
    let start = Instant::now();
    limiter.prepare(PVP, Duration::from_millis(400)).unwrap();
    // A shorter one does not cut it short.
    limiter.prepare(PVP, Duration::from_millis(1)).unwrap();
    fake.wait_live(PVP, &[Mode::Divert]);
    assert_eq!(wait_mode(&limiter, PVP, CaptureMode::Diverting).switches, 1);
    // Packets pass, now through here.
    fake.inject(numbered(0));
    fake.wait(|state| state.sent.len() == 1);
    // The tick needs no new handle.
    fake.change(|state| state.hold = Some(Mode::Divert));
    set(&limiter, Switch::PvpInbound, true);
    expect(&events, |n| switched(n, Switch::PvpInbound, true));
    fake.inject(numbered(1));
    expect(&events, held_notice);
    set(&limiter, Switch::PvpInbound, false);
    expect(&events, |n| switched(n, Switch::PvpInbound, false));
    fake.change(|state| state.hold = None);
    wait_mode(&limiter, PVP, CaptureMode::Watching);
    assert!(start.elapsed() >= Duration::from_millis(400));
    assert_eq!(fake.state().modes, [Mode::Watch, Mode::Divert, Mode::Watch]);
    fake.inject(numbered(2));
    fake.wait(|state| numbers(&state.wire) == all_numbers(3));
    assert_eq!(fake.state().sent.len(), 2);
    assert_eq!(captures(&rest(&events)), 0);
}

#[test]
fn preparing_can_fail_without_any_harm() {
    let (limiter, fake, events) = watching(QUIET);
    fake.change(|state| {
        let error = (Mode::Divert, NetError::from_open(1234));
        state.mode_errors.push(error);
    });
    limiter.prepare(PVP, PATIENCE).unwrap();
    fake.wait(|state| state.modes.len() == 2);
    fake.inject(numbered(0));
    assert_eq!(outcomes(&judged(&events, 1)), [PacketOutcome::Passed]);
    assert!(fake.state().sent.is_empty());
    assert_eq!(limiter.health(PVP).unwrap().mode, CaptureMode::Watching);
    set(&limiter, Switch::PvpInbound, true);
    expect(&events, |n| switched(n, Switch::PvpInbound, true));

    // Without an enabled module there is nothing to capture.
    limiter.prepare(ProviderId::Tcp7500, PATIENCE).unwrap();
    std::thread::sleep(SHORT);
    assert!(fake.state().live(ProviderId::Tcp7500).is_empty());
    // But if one is enabled soon, it diverts from the start.
    enable(&limiter, ModuleId::Api, true);
    wait_mode(&limiter, ProviderId::Tcp7500, CaptureMode::Diverting);
    assert_eq!(fake.state().live(ProviderId::Tcp7500), [Mode::Divert]);
}

/// What 75 Damage and swaps do: short holds, one after the other, some of them
/// close together and some after it went back to watching.
#[test]
fn short_holds_release_everything_in_order() {
    let (limiter, fake, events) = start_with(SHORT);
    let holds = [
        (ModuleId::Instance, Switch::Instance, 30_000),
        (ModuleId::Api, Switch::Api, 7500),
    ];
    for (module, _, _) in holds {
        enable(&limiter, module, true);
        expect(&events, |n| *n == Notice::CaptureStarted);
    }
    let mut next = 1000;
    for round in 0..8 {
        for (module, switch, port) in holds {
            let provider = module.provider();
            if round == 4 {
                limiter.prepare(provider, SHORT).unwrap();
            }
            let before = fake.state().wire.len();
            fake.inject(tcp(port, next));
            judged(&events, 1);
            set(&limiter, switch, true);
            expect(&events, |n| switched(n, switch, true));
            (1..=3).for_each(|n| fake.inject(tcp(port, next + n * 100)));
            assert_eq!(outcomes(&judged(&events, 3)), [PacketOutcome::Held; 3]);
            assert_eq!(fake.state().wire.len(), before + 1);
            set(&limiter, switch, false);
            fake.wait(|state| state.wire.len() == before + 4);
            let state = fake.state();
            for (packet, seq) in state.wire[before..].iter().zip((next..).step_by(100)) {
                assert_eq!(packet.data[24..28], seq.to_be_bytes());
            }
            drop(state);
            if round % 2 == 1 {
                wait_mode(&limiter, provider, CaptureMode::Watching);
            }
        }
        next += 400;
    }
    for (module, _, _) in holds {
        assert_counted(&limiter, module.provider(), 32);
        assert!(limiter.health(module.provider()).unwrap().switches >= 4);
    }
}

/// The same traffic and the same ticks, once with copies until the tick and once
/// diverted all the time.
#[test]
fn watching_gives_the_same_results_as_diverting() {
    let play = |always: bool| {
        let (limiter, fake, events) = start_with(Duration::ZERO);
        let mut results = Vec::new();
        for (module, port, switches) in [
            (ModuleId::Pve, 3074, vec![Switch::PveInbound]),
            (ModuleId::Pvp, 27_100, vec![Switch::PvpInbound]),
            (
                ModuleId::Instance,
                30_000,
                vec![Switch::Instance, Switch::Ron30k, Switch::AutoJoin],
            ),
            (ModuleId::Api, 7500, vec![Switch::Api]),
        ] {
            let provider = module.provider();
            if always {
                limiter.prepare(provider, PATIENCE * 6).unwrap();
            }
            for module in ModuleId::ALL {
                if module.provider() == provider {
                    enable(&limiter, module, true);
                }
            }
            expect(&events, |n| *n == Notice::CaptureStarted);
            let mut seen = Vec::new();
            let mut sequence = 1000;
            let mut traffic = |count: u32, seen: &mut Vec<Notice>| {
                for _ in 0..count {
                    sequence += 100;
                    if provider.is_tcp() {
                        fake.inject(tcp(port, sequence));
                    } else {
                        // The reconnect packets of a resync are among them.
                        let mut packet = udp(port, u8::try_from(sequence % 251).unwrap());
                        let length = [500, 42, 128, 136, 233][sequence as usize / 100 % 5];
                        packet.data.truncate(28 + length);
                        let total = u16::try_from(packet.data.len()).unwrap();
                        packet.data[2..4].copy_from_slice(&total.to_be_bytes());
                        fake.inject(packet);
                    }
                    seen.extend(judged(&events, 1));
                }
            };
            for switch in switches {
                traffic(7, &mut seen);
                let mode = if always {
                    CaptureMode::Diverting
                } else {
                    CaptureMode::Watching
                };
                wait_mode(&limiter, provider, mode);
                // Each step is over before the next one, or the results depend on
                // how fast the threads are.
                set(&limiter, switch, true);
                seen.extend(read_to(&events, |n| switched(n, switch, true)));
                traffic(5, &mut seen);
                let held = seen.iter().filter(|n| held_notice(n)).count() - released(&seen);
                set(&limiter, switch, false);
                let mut left = Vec::new();
                while released(&left) < held {
                    left.extend(read_to(&events, |n| released(std::slice::from_ref(n)) == 1));
                }
                seen.extend(left);
                traffic(6, &mut seen);
            }
            assert_counted(
                &limiter,
                provider,
                seen.iter().filter(|n| is_packet(n)).count() as u64,
            );
            let counters = counters(&limiter, provider);
            // Some come before the capture starts.
            seen.retain(|n| !matches!(n, Notice::Engine(Event::ModuleEnabled { .. })));
            results.push((seen, counters));
        }
        let state = fake.state();
        let (wire, sent) = (state.wire.clone(), state.sent.len());
        drop(state);
        (results, wire, sent)
    };
    let (watched, wire, sent) = play(false);
    let (diverted, same_wire, all) = play(true);
    for (watched, diverted) in watched.iter().zip(&diverted) {
        assert_eq!(watched, diverted);
    }
    assert_eq!(wire, same_wire);
    assert_eq!(all, same_wire.len());
    assert!(sent < all, "{sent} of {all}");
}

#[test]
fn stopping_works_in_every_state() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum At {
        Watching,
        StartingToDivert,
        Diverting,
        Prepared,
        GoingBack,
        Back,
    }
    for at in [
        At::Watching,
        At::StartingToDivert,
        At::Diverting,
        At::Prepared,
        At::GoingBack,
        At::Back,
    ] {
        for dropped in [false, true] {
            let (limiter, fake, events) = watching(SHORT);
            let hold = match at {
                At::StartingToDivert => Some(Mode::Divert),
                At::GoingBack => Some(Mode::Watch),
                _ => None,
            };
            fake.change(|state| state.hold = hold);
            match at {
                At::Watching => {}
                At::Prepared => limiter.prepare(PVP, PATIENCE).unwrap(),
                _ => set(&limiter, Switch::PvpOutbound, true),
            }
            if matches!(at, At::GoingBack | At::Back) {
                set(&limiter, Switch::PvpOutbound, false);
            }
            match at {
                At::Watching => {}
                At::StartingToDivert => fake.wait_live(PVP, &[Mode::Watch, Mode::Divert]),
                At::Diverting | At::Prepared => fake.wait_live(PVP, &[Mode::Divert]),
                At::GoingBack => fake.wait_live(PVP, &[Mode::Divert, Mode::Watch]),
                At::Back => {
                    fake.wait(|state| state.modes.len() == 3);
                    fake.wait_live(PVP, &[Mode::Watch]);
                }
            }
            fake.change(|state| (0..30).for_each(|n| state.arrive(numbered(n))));
            let stop = std::thread::spawn(move || {
                if dropped {
                    drop(limiter);
                } else {
                    limiter.stop();
                }
            });
            std::thread::sleep(Duration::from_millis(10));
            fake.change(|state| state.hold = None);
            stop.join().unwrap();
            let state = fake.state();
            assert_eq!(numbers(&state.wire), all_numbers(30), "{at:?}");
            assert_eq!(state.open, state.closed, "{at:?}");
            drop(state);
            let seen = rest(&events);
            assert_eq!(outcomes(&seen).len(), 30, "{at:?}");
            assert_eq!(captures(&seen), 1, "{at:?}");
        }
    }
}

#[test]
fn a_crash_closes_both_handles() {
    let (limiter, fake, events) = watching(SHORT);
    fake.change(|state| state.hold = Some(Mode::Watch));
    set(&limiter, Switch::PvpOutbound, true);
    set(&limiter, Switch::PvpOutbound, false);
    fake.wait_live(PVP, &[Mode::Divert, Mode::Watch]);
    fake.change(|state| state.panic_on_send = true);
    fake.inject(numbered(0));
    std::thread::sleep(Duration::from_millis(10));
    fake.change(|state| state.hold = None);
    expect(&events, |n| *n == Notice::Error(NetError::WorkerCrashed));
    assert!(fake.state().handles.is_empty());
    assert_eq!(limiter.health(PVP).unwrap().mode, CaptureMode::Off);
}

#[test]
fn health_tells_how_it_goes() {
    let (limiter, fake, events) = start();
    let health = limiter.health(PVP).unwrap();
    assert_eq!((health.mode, health.packets), (CaptureMode::Off, 0));
    enable(&limiter, ModuleId::Pvp, true);
    wait_mode(&limiter, PVP, CaptureMode::Watching);
    fake.change(|state| state.hold = Some(Mode::Divert));
    set(&limiter, Switch::PvpOutbound, true);
    fake.wait_live(PVP, &[Mode::Watch, Mode::Divert]);
    fake.inject(numbered(0));
    std::thread::sleep(Duration::from_millis(30));
    // The fake clock: one tick is a microsecond.
    fake.change(|state| {
        state.clock += 5000;
        state.hold = None;
    });
    fake.wait(|state| state.sent.len() == 1);
    judged(&events, 1);
    fake.wait_live(PVP, &[Mode::Divert]);
    // The time is noted right after the packet is sent.
    std::thread::sleep(SHORT);
    let health = limiter.health(PVP).unwrap();
    assert_eq!((health.mode, health.switches), (CaptureMode::Diverting, 1));
    assert!(health.last_switch >= Duration::from_millis(30));
    assert_eq!(health.last_switch, health.longest_switch);
    let delay = health.longest_delay;
    assert!((5000..5100).contains(&delay.as_micros()), "{delay:?}");
    assert_eq!(health.packets, 1);
    // It starts over, and held packets do not count as slow.
    set(&limiter, Switch::PvpInbound, true);
    fake.inject(numbered(1));
    wait_held(&limiter, PVP, 1);
    let health = limiter.health(PVP).unwrap();
    assert_eq!((health.longest_delay, health.held), (Duration::ZERO, 1));
}

#[test]
fn waiting_events_and_packets_are_counted() {
    let (limiter, fake, events) = watching(QUIET);
    rest(&events);
    limiter.health(PVP).unwrap();
    (0..50).for_each(|n| fake.inject(numbered(n)));
    assert_counted(&limiter, PVP, 50);
    // `assert_counted` has asked for the numbers too, so the most is from then on.
    let health = limiter.health(PVP).unwrap();
    assert_eq!((health.events_waiting, health.most_events), (50, 50));
    assert_eq!(health.packets_waiting, 0);
    assert_eq!(judged(&events, 50).len(), 50);
    let health = limiter.health(PVP).unwrap();
    assert_eq!((health.events_waiting, health.most_events), (0, 50));
    assert_eq!(limiter.health(PVP).unwrap().most_events, 0);

    // The worker waits for the new handle, and packets wait for the worker.
    fake.change(|state| state.hold = Some(Mode::Divert));
    set(&limiter, Switch::PvpOutbound, true);
    fake.wait_live(PVP, &[Mode::Watch, Mode::Divert]);
    fake.change(|state| state.handles[0].queue.extend((0..20).map(numbered)));
    let wait_packets = |count| {
        let limit = Instant::now() + PATIENCE / 2;
        while limiter.health(PVP).unwrap().packets_waiting != count {
            assert!(Instant::now() < limit, "not {count}");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    wait_packets(20);
    fake.change(|state| state.hold = None);
    wait_packets(0);

    // What a subscriber leaves behind does not count.
    drop(events);
    assert_eq!(limiter.health(PVP).unwrap().events_waiting, 0);
}

/// For a person to run, as administrator and with Destiny closed. It opens real
/// handles for 3074, but sends nothing that it did not get there.
///
/// ```text
/// $env:LIMITER_WINDIVERT = "C:\path\to\WinDivert.dll"
/// cargo test -p limiter-net --release -- --ignored --nocapture real_handles
/// ```
#[test]
#[ignore = "opens real WinDivert handles and needs administrator rights"]
fn how_long_real_handles_take() {
    const TIMES: usize = 20;
    fn empty(channel: &dyn Channel, send: bool) -> usize {
        let mut buffer = vec![0; 40 + 0xFFFF];
        let mut count = 0;
        channel.stop_receiving();
        while let Ok(Some((length, addr))) = channel.recv(&mut buffer) {
            count += 1;
            if send {
                let _ = channel.send(&buffer[..length], &addr);
            }
        }
        count
    }
    let path = std::env::var_os("LIMITER_WINDIVERT").expect("set LIMITER_WINDIVERT to the DLL");
    let driver = WinDivert::load(Path::new(&path)).unwrap();
    let filter = ProviderId::Xbox3074.filter();
    let names = [
        "open to watch",
        "open to divert",
        "empty the old one",
        "close the old one",
        "open to watch again",
        "empty the diverting one",
        "close the diverting one",
    ];
    let mut times: Vec<Vec<Duration>> = vec![Vec::new(); names.len()];
    let mut packets = 0;
    for _ in 0..TIMES {
        let mut step = 0;
        let mut last = Instant::now();
        let mut lap = || {
            times[step].push(last.elapsed());
            step += 1;
            last = Instant::now();
        };
        let watch = driver.open(filter, Mode::Watch).unwrap();
        lap();
        let divert = driver.open(filter, Mode::Divert).unwrap();
        lap();
        packets += empty(&*watch, false);
        lap();
        drop(watch);
        lap();
        let again = driver.open(filter, Mode::Watch).unwrap();
        lap();
        packets += empty(&*divert, true);
        lap();
        drop(divert);
        lap();
        drop(again);
    }
    println!("{TIMES} times each, {packets} packets seen. Shortest, middle, longest:");
    for (name, times) in names.iter().zip(&mut times) {
        let first = times[0];
        times.sort_unstable();
        let (low, middle, high) = (times[0], times[TIMES / 2], times[TIMES - 1]);
        println!("{name:24} {low:>10.1?} {middle:>10.1?} {high:>10.1?}   (first {first:.1?})");
    }
}
