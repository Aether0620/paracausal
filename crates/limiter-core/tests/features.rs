//! Modules that are not in the original C#, idle behaviour, and modules running
//! side by side.

mod common;

use std::time::Duration;

use common::*;
use limiter_core::*;

const DATA_ID: u32 = 5000;

fn all(provider: ProviderId) -> Rig {
    let modules: Vec<_> = ModuleId::ALL
        .into_iter()
        .filter(|module| module.provider() == provider)
        .collect();
    Rig::new(provider, &modules)
}

fn xbox() -> Rig {
    all(ProviderId::Xbox3074)
}

fn instance() -> Rig {
    all(ProviderId::Tcp30k)
}

fn game(inbound: bool, length: usize) -> RawPacket {
    udp(PEER, 3074, inbound, &message(DATA_ID, length))
}

fn player(inbound: bool, length: usize) -> RawPacket {
    udp(PEER, 27_100, inbound, &message(DATA_ID, length))
}

fn data(seq: u32, length: usize) -> RawPacket {
    tcp(30_000, segment(true, seq, 5, length))
}

fn seqs(sent: &[OutPacket]) -> Vec<u32> {
    sent.iter().map(|packet| numbers(packet).0).collect()
}

fn timed_seqs(sent: &[(u64, OutPacket)]) -> Vec<(u64, u32)> {
    sent.iter()
        .map(|(time, packet)| (*time, numbers(packet).0))
        .collect()
}

fn configure(rig: &mut Rig, config: Config) {
    assert!(rig.command(Command::Configure(config)).is_empty());
}

fn flush(provider: ProviderId, inbound: Option<bool>) -> Command {
    Command::Flush { provider, inbound }
}

fn held_by(rig: &Rig, id: ModuleId) -> usize {
    let snapshot = rig.engine.snapshot();
    let module = snapshot.modules.iter().find(|m| m.module == id);
    module.unwrap().held
}

#[test]
fn every_module_belongs_to_one_engine() {
    let mut seen = Vec::new();
    for provider in ProviderId::ALL {
        for module in ProviderEngine::new(provider).snapshot().modules {
            assert_eq!(module.module.provider(), provider);
            for (switch, on) in module.switches {
                assert_eq!(switch.module(), module.module);
                assert!(!on);
            }
            seen.push(module.module);
        }
    }
    seen.sort_unstable();
    let mut expected = ModuleId::ALL.to_vec();
    expected.sort_unstable();
    assert_eq!(seen, expected);
}

#[test]
fn idle_3074_and_27k_pass_everything_unchanged() {
    for (provider, port) in [
        (ProviderId::Xbox3074, 3074),
        (ProviderId::Players27k, 27_100),
    ] {
        let mut rig = all(provider);
        // Ids below 5 are what a resync is made of; the lengths include all
        // service packets, 1166, 1300 and the revive sizes.
        for id in [0, 1, 3, 4, 5, 39, 41, DATA_ID] {
            for length in (0..1400).step_by(7).chain([
                36, 42, 43, 51, 57, 64, 128, 136, 233, 1166, 1185, 1220, 1258, 1300,
            ]) {
                for inbound in [true, false] {
                    let raw = udp(PEER, port, inbound, &message(id, length));
                    assert!(rig.passes(raw), "{port}: id {id}, {length} bytes");
                }
                rig.now += ms(3);
            }
        }
        assert_eq!(rig.held(), 0);
        assert_eq!(rig.engine.snapshot().counters.blocked_packets, 0);
    }
}

#[test]
fn idle_30k_and_7500_pass_everything_unchanged() {
    for (provider, port) in [(ProviderId::Tcp30k, 30_000), (ProviderId::Tcp7500, 7500)] {
        let mut rig = all(provider);
        for flags in [0, SYN, SYN | ACK, ACK, DATA, FIN | ACK, RST, RST | ACK] {
            for length in [0, 1, 40, 718, 1460] {
                // Zero is a legal sequence number, and what a reset can carry.
                for (seq, ack) in [(0, 0), (0, 77), (1000, 0), (1000, 5), (500, 5)] {
                    for inbound in [true, false] {
                        let part = Segment {
                            inbound,
                            seq,
                            ack,
                            flags,
                            length,
                        };
                        assert!(rig.passes(tcp(port, part)), "{port}: flags {flags:#x}");
                        assert!(rig.passes(tcp6(port, part, true)));
                    }
                    rig.now += ms(120);
                }
            }
        }
        assert_eq!(rig.held(), 0);
        assert_eq!(rig.engine.next_deadline(), None);
    }
}

#[test]
fn direction_comes_from_the_address() {
    let mut rig = xbox();
    // 3074 on both ends.
    let mut both = |inbound: bool| {
        let mut raw = udp(PEER, 3074, inbound, &message(DATA_ID, 500));
        raw.data[20..24].copy_from_slice(&[0x0C, 0x02, 0x0C, 0x02]);
        rig.passes(raw)
    };
    assert!(both(false) && both(true));
    let remotes: Vec<_> = rig
        .events
        .iter()
        .filter_map(|event| match event {
            Event::Packet {
                remote, inbound, ..
            } => Some((remote.to_string(), *inbound)),
            _ => None,
        })
        .collect();
    let peer = "10.0.0.1:3074".to_owned();
    assert_eq!(remotes, [(peer.clone(), false), (peer, true)]);

    rig.set(Switch::PveOutbound, true);
    let mut raw = udp(PEER, 3074, false, &message(DATA_ID, 500));
    raw.data[20..24].copy_from_slice(&[0x0C, 0x02, 0x0C, 0x02]);
    assert!(!rig.passes(raw.clone()));
    let mut reply = udp(PEER, 3074, true, &message(DATA_ID, 500));
    reply.data[20..24].copy_from_slice(&[0x0C, 0x02, 0x0C, 0x02]);
    assert!(rig.passes(reply));
    let snapshot = rig.engine.snapshot();
    assert_eq!(snapshot.connections, 1);
    assert_eq!(snapshot.counters.outbound_packets, 2);
    assert_eq!(rig.set(Switch::PveOutbound, false)[0].raw, raw);
}

#[test]
fn reinject_sends_everything_and_unticks_nothing() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    rig.set(Switch::PveSlowOutbound, true);
    for n in 0..3 {
        rig.packet(game(true, 500 + n));
        rig.packet(game(false, 600 + n));
    }
    // One direction only.
    let sent = rig.command(flush(ProviderId::Xbox3074, Some(false)));
    let raws: Vec<_> = sent.into_iter().map(|packet| packet.raw).collect();
    assert_eq!(raws, [600, 601, 602].map(|n| game(false, n)));
    assert_eq!(rig.held(), 3);
    assert_eq!(rig.command(flush(ProviderId::Xbox3074, None)).len(), 3);
    assert_eq!(rig.held(), 0);
    assert!(rig.is_on(Switch::PveInbound) && rig.is_on(Switch::PveSlowOutbound));
    assert!(!rig.passes(game(true, 500)));
}

#[test]
fn flush_works_on_every_provider() {
    let mut rig = all(ProviderId::Players27k);
    rig.set(Switch::PvpInbound, true);
    for _ in 0..3 {
        rig.packet(player(true, 500));
    }
    // It also hurries a paced release.
    assert_eq!(rig.set(Switch::PvpInbound, false).len(), 1);
    let command = flush(ProviderId::Players27k, None);
    assert_eq!(rig.command(command).len(), 2);

    let mut rig = instance();
    rig.set(Switch::Instance, true);
    rig.set(Switch::Super30k, true);
    rig.packet(data(1000, 100));
    assert_eq!(rig.command(flush(ProviderId::Tcp30k, Some(false))).len(), 0);
    let sent = rig.command(flush(ProviderId::Tcp30k, Some(true)));
    assert_eq!(seqs(&sent), [1000]);
    assert!(!rig.passes(data(1100, 100)));

    // 7500 then holds the next message.
    let mut rig = all(ProviderId::Tcp7500);
    rig.set(Switch::Api, true);
    let api = |seq| tcp(7500, segment(true, seq, 5, 100));
    rig.packet(api(1000));
    rig.run_to(500);
    assert!(rig.passes(api(1100)));
    let sent = rig.command(flush(ProviderId::Tcp7500, None));
    assert_eq!(seqs(&sent), [1000]);
    assert!(rig.is_on(Switch::Api));
    assert!(!rig.passes(api(1200)));
}

#[test]
fn alt_blocks_without_buffering_next_to_the_main_block() {
    let mut rig = xbox();
    rig.set(Switch::PveAltInbound, true);
    assert!(!rig.passes(game(true, 500)));
    assert!(rig.passes(game(false, 500)));
    assert_eq!(rig.held(), 0);
    rig.set(Switch::PveAltOutbound, true);
    assert!(!rig.passes(game(false, 500)));
    rig.set(Switch::PveAltInbound, false);
    assert!(rig.passes(game(true, 500)));

    // The main block still keeps its packets, and unticking it does not touch
    // the alt block.
    rig.set(Switch::PveOutbound, true);
    rig.packet(game(false, 700));
    assert_eq!(rig.set(Switch::PveOutbound, false).len(), 1);
    assert!(!rig.passes(game(false, 700)));
    assert!(rig.set(Switch::PveAltOutbound, false).is_empty());
    assert!(rig.passes(game(false, 700)));

    let mut rig = all(ProviderId::Players27k);
    rig.set(Switch::PvpAltInbound, true);
    assert!(!rig.passes(player(true, 500)) && rig.passes(player(false, 500)));
    rig.set(Switch::PvpAltInbound, false);
    rig.set(Switch::PvpAltOutbound, true);
    assert!(rig.passes(player(true, 500)) && !rig.passes(player(false, 500)));
    assert_eq!(rig.held(), 0);
}

#[test]
fn perma_lets_nothing_out() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    rig.set(Switch::PveSlowOutbound, true);
    rig.packet(game(true, 500));
    rig.packet(game(false, 500));
    rig.set(Switch::Perma, true);
    // Not even resyncs and packets too short for an id.
    for length in [0, 3, 42, 128, 136, 500] {
        for inbound in [true, false] {
            assert!(!rig.passes(game(inbound, length)));
            assert!(!rig.passes(udp(PEER, 3074, inbound, &message(1, length))));
        }
    }
    assert!(rig.command(flush(ProviderId::Xbox3074, None)).is_empty());
    assert_eq!(rig.held(), 2);
    // The slowed packet comes due while it is on and is thrown away.
    assert!(rig.run_to(5000).is_empty());
    assert_eq!(rig.held(), 1);
    // Nothing is replayed, but what the main block holds is still its own.
    assert!(rig.set(Switch::Perma, false).is_empty());
    assert_eq!(rig.set(Switch::PveInbound, false).len(), 0);
    let sent = rig.set(Switch::PveSlowOutbound, false);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].raw, game(true, 500));
}

#[test]
fn motes_suspends_buffering_and_auto_resync() {
    let mut rig = xbox();
    configure(
        &mut rig,
        Config::Motes {
            auto_untick: Some(ms(5000)),
        },
    );
    rig.set(Switch::PveOutbound, true);
    rig.set(Switch::Motes, true);
    assert!(!rig.passes(game(true, 500)));
    assert!(!rig.passes(game(false, 500)));
    assert_eq!(rig.held(), 0);
    // A new connection is not let through.
    assert!(!rig.passes(udp(PEER, 3074, true, &message(1, 60))));
    assert_eq!(
        rig.engine.snapshot().modules[1].ends_at,
        Some(rig.t0 + ms(5000))
    );
    rig.run_to(5000);
    assert!(!rig.is_on(Switch::Motes));
    assert!(rig.passes(game(true, 500)));
    rig.packet(game(false, 500));
    assert_eq!(rig.held(), 1);
    assert!(rig.passes(udp(PEER, 3074, true, &message(1, 60))));

    // The settings come back as they are, not all turned on.
    let mut rig = xbox();
    rig.set(Switch::Motes, true);
    rig.command(Command::SetOption(ModuleOption::PveBuffer, false));
    rig.command(Command::Enable(ModuleId::Motes, false));
    rig.set(Switch::PveInbound, true);
    rig.packet(game(true, 500));
    assert_eq!(rig.held(), 0);
}

#[test]
fn slow_gaps_can_be_set() {
    let mut rig = xbox();
    configure(
        &mut rig,
        Config::Slow3074 {
            inbound: ms(200),
            outbound: ms(300),
        },
    );
    rig.set(Switch::PveSlowInbound, true);
    rig.set(Switch::PveSlowOutbound, true);
    for time in [0, 50] {
        rig.run_to(time);
        rig.packet(game(true, 500));
        rig.packet(game(false, 500));
    }
    assert_eq!(times(&rig.run_to(5000)), [200, 300, 400, 600]);
}

#[test]
fn turning_27k_off_leaves_what_revive_holds() {
    let mut rig = all(ProviderId::Players27k);
    rig.set(Switch::PvpOutbound, true);
    rig.packet(player(false, 500));
    rig.set(Switch::Revive, true);
    rig.packet(player(true, 500));
    assert_eq!(rig.held(), 2);
    let sent = rig.set(Switch::PvpOutbound, false);
    assert_eq!(sent.len(), 1);
    assert_eq!(times(&rig.run_to(5000)), [1000]);
}

#[test]
fn reset_7500_starts_over() {
    let mut rig = all(ProviderId::Tcp7500);
    let api = |inbound, seq, ack| tcp(7500, segment(inbound, seq, ack, 100));
    rig.packet(api(false, 5, 1000));
    rig.set(Switch::Api, true);
    rig.packet(api(true, 1000, 105));
    rig.run_to(500);
    assert!(rig.passes(api(true, 1100, 105)));
    let sent = rig.command(Command::Reset7500);
    assert_eq!(sent.len(), 2);
    for packet in &sent {
        assert_eq!(numbers(packet).2, RST);
        assert_checksums(packet);
    }
    assert!(rig.saw(|event| matches!(event, Event::Reconnected { .. })));
    // The old connection's data is gone, and the new one's is held.
    assert_eq!(rig.held(), 0);
    assert!(!rig.passes(api(true, 9000, 7)));
    assert_eq!(seqs(&rig.set(Switch::Api, false)), [9000]);
}

#[test]
fn blocks_untick_themselves() {
    let mut rig = all(ProviderId::Tcp7500);
    let auto_untick = Some(ms(4000));
    configure(&mut rig, Config::Api { auto_untick });
    rig.set(Switch::Api, true);
    rig.packet(tcp(7500, segment(true, 1000, 5, 100)));
    assert_eq!(timed_seqs(&rig.run_to(9000)), [(4000, 1000)]);
    assert!(rig.saw(|event| matches!(
        event,
        Event::SwitchChanged {
            switch: Switch::Api,
            on: false,
            reason: Reason::TimedOut
        }
    )));

    let mut rig = instance();
    configure(&mut rig, Config::Instance { auto_untick });
    rig.set(Switch::Instance, true);
    rig.packet(data(1000, 100));
    rig.run_to(1000);
    // A change applies at once.
    configure(
        &mut rig,
        Config::Instance {
            auto_untick: Some(ms(2000)),
        },
    );
    assert_eq!(timed_seqs(&rig.run_to(9000)), [(2000, 1000)]);
    assert!(!rig.is_on(Switch::Instance));
}

#[test]
fn slow_30k_delays_data_and_passes_keepalives() {
    let mut rig = instance();
    rig.set(Switch::Slow30k, true);
    assert!(!rig.passes(data(1000, 100)));
    assert!(!rig.passes(data(1100, 1)));
    for size in [0, 52, 53, 73] {
        assert!(rig.passes(data(1101, size)));
    }
    assert!(rig.passes(tcp(30_000, segment(false, 5, 1000, 500))));
    rig.run_to(500);
    assert!(!rig.passes(data(1101, 100)));
    rig.run_to(1000);
    // A retransmission of what is held does not make it later.
    assert!(!rig.passes(data(1000, 100)));
    let sent = rig.run_to(10_000);
    assert_eq!(
        timed_seqs(&sent),
        [(6000, 1000), (6000, 1100), (6500, 1101)]
    );

    configure(&mut rig, Config::Slow30k { delay: ms(200) });
    rig.packet(data(2000, 100));
    assert_eq!(times(&rig.run_to(12_000)), [10_200]);
}

#[test]
fn delayed_30k_packets_keep_their_time_after_the_untick() {
    for (switch, config) in [
        (Switch::Slow30k, Config::Slow30k { delay: ms(2500) }),
        (Switch::LoadHold, Config::LoadHold { delay: ms(2500) }),
    ] {
        for (delay, configured) in [(6000, false), (2500, true)] {
            let mut rig = instance();
            if configured {
                configure(&mut rig, config);
            }
            rig.set(switch, true);
            rig.packet(data(1000, 100));
            rig.run_to(1000);
            rig.packet(data(1100, 100));
            rig.run_to(2000);
            assert!(rig.set(switch, false).is_empty());
            assert!(rig.passes(data(1200, 100)));
            assert_eq!(held_by(&rig, switch.module()), 2);
            let sent = timed_seqs(&rig.run_to(20_000));
            assert_eq!(sent, [(delay, 1000), (delay + 1000, 1100)]);

            // Stopping the module or the engine does not leave any behind.
            rig.set(switch, true);
            rig.packet(data(2000, 100));
            rig.set(switch, false);
            let sent = rig.command(Command::Enable(switch.module(), false));
            assert_eq!(seqs(&sent), [2000]);
            rig.command(Command::Enable(switch.module(), true));
            rig.set(switch, true);
            rig.packet(data(3000, 100));
            let actions = rig.engine.shutdown(rig.now);
            let sent = actions.iter().filter(|a| matches!(a, Action::Send(_)));
            assert_eq!(sent.count(), 1);
            assert_eq!(rig.held(), 0);
        }
    }
}

#[test]
fn rate_limit_sends_in_order_at_the_set_speed() {
    let mut rig = instance();
    configure(
        &mut rig,
        Config::RateLimit {
            bytes_per_second: 10_000,
        },
    );
    rig.set(Switch::RateLimit, true);
    // It does nothing by itself.
    assert!(rig.passes(data(900, 100)));
    rig.set(Switch::RateLimit, false);
    rig.set(Switch::Instance, true);
    let start = u32::MAX - 1500;
    // Out of order, and across the wraparound.
    for n in [2_u32, 0, 1, 3] {
        rig.packet(data(start.wrapping_add(n * 1000), 1000));
    }
    let order: Vec<u32> = (0..4).map(|n| start.wrapping_add(n * 1000)).collect();
    assert_eq!(seqs(&rig.set(Switch::RateLimit, true)), order[..1]);
    let sent = timed_seqs(&rig.run_to(10_000));
    assert_eq!(sent, [(100, order[1]), (200, order[2]), (300, order[3])]);
    // After a pause the next one does not wait, but the time that
    // passed is not saved up for a burst.
    rig.packet(data(5000, 1000));
    assert_eq!(timed_seqs(&rig.run_to(10_000)), [(10_000, 5000)]);
    rig.packet(data(6000, 1000));
    assert_eq!(times(&rig.run_to(20_000)), [10_100]);

    // Turned off, everything is held again.
    rig.set(Switch::RateLimit, false);
    rig.packet(data(7000, 1000));
    assert!(rig.run_to(30_000).is_empty());
    assert_eq!(seqs(&rig.set(Switch::Instance, false)), [7000]);
}

#[test]
fn rate_limit_keeps_up_with_late_polls() {
    let mut rig = instance();
    configure(
        &mut rig,
        Config::RateLimit {
            bytes_per_second: 1_000_000,
        },
    );
    rig.set(Switch::RateLimit, true);
    rig.set(Switch::Instance, true);
    for n in 0..200 {
        rig.packet(data(1000 + n * 1000, 1000));
    }
    // 1 ms per packet, polled only every 10 ms.
    let mut sent = 0;
    for _ in 0..10 {
        rig.now += ms(10);
        let actions = rig.engine.poll(rig.now);
        sent += actions
            .iter()
            .filter(|action| matches!(action, Action::Send(_)))
            .count();
    }
    assert!((99..=102).contains(&sent), "{sent}");
}

#[test]
fn timed_block_overrides_the_ordinary_block() {
    let mut rig = instance();
    configure(&mut rig, Config::Timed30k { hold: ms(4000) });
    rig.command(Command::SetOption(ModuleOption::InstanceBuffer, false));
    rig.set(Switch::RateLimit, true);
    rig.set(Switch::Instance, true);
    rig.set(Switch::Timed30k, true);
    rig.packet(data(1000, 100));
    // The rate limit lets go of it, but the timed block does not.
    assert!(rig.run_to(1000).is_empty());
    // Neither does unticking 30K without buffering throw it away.
    rig.packet(data(1100, 100));
    assert!(rig.set(Switch::Instance, false).is_empty());
    assert_eq!(timed_seqs(&rig.run_to(9000)), [(4000, 1000), (4000, 1100)]);
    assert!(!rig.is_on(Switch::Timed30k));

    // Pressing again stops it early.
    rig.command(Command::Toggle(Switch::Timed30k));
    rig.packet(data(1200, 100));
    let sent = rig.command(Command::Toggle(Switch::Timed30k));
    assert_eq!(seqs(&sent), [1200]);
}

/// Sends a segment every 100 ms and returns the times nothing came through.
fn stalls(rig: &mut Rig, until: u64) -> Vec<(u64, u64)> {
    let mut stalls = Vec::new();
    let mut from = None;
    for time in (0..until).step_by(100) {
        rig.run_to(time);
        let seq = 1000 + u32::try_from(time).unwrap();
        let passed = !rig.packet(data(seq, 100)).is_empty();
        match (passed, from) {
            (false, None) => from = Some(time),
            (true, Some(start)) => {
                stalls.push((start, time));
                from = None;
            }
            _ => {}
        }
    }
    stalls
}

#[test]
fn infinite_30k_closes_the_window_for_15_and_then_14_seconds() {
    let mut rig = instance();
    // Settings of Super 30K are not for this one.
    configure(
        &mut rig,
        Config::Super30k {
            stall: ms(2000),
            auto_untick: Some(ms(3000)),
        },
    );
    rig.set(Switch::Infinite30k, true);
    let mut from = 0;
    for stall in [15_000, 14_000, 14_000, 14_000] {
        for time in (from..=from + stall).step_by(250) {
            rig.run_to(time);
            assert_eq!(window(&mut rig, 5, 0), CLOSED, "at {time}");
            // Nothing is held.
            assert!(rig.passes(data(1000, 100)));
        }
        // The pause ends after three packets, however long that takes.
        from += stall + 1;
        for (number, length) in (0..).zip([100, 0, 1400]) {
            rig.run_to(from + number * 700);
            assert_eq!(window(&mut rig, 5, length), PAUSE);
        }
        from += 3000;
        rig.run_to(from);
    }
    assert_eq!(window(&mut rig, 5, 0), CLOSED);
    assert_eq!(rig.held(), 0);
    assert!(rig.is_on(Switch::Infinite30k));

    assert!(rig.set(Switch::Infinite30k, false).is_empty());
    assert_eq!(window(&mut rig, 5, 100), NORMAL);

    // Super 30K has the last word.
    rig.set(Switch::Infinite30k, true);
    rig.set(Switch::Super30k, true);
    let start = u64::try_from((rig.now - rig.t0).as_millis()).unwrap();
    rig.run_to(start + 2001);
    assert_eq!(window(&mut rig, 5, 0), PAUSE);
    rig.set(Switch::Super30k, false);
    assert_eq!(window(&mut rig, 5, 0), CLOSED);
}

#[test]
fn default_times_and_the_keepalive() {
    for (switch, blocks) in [
        (Switch::Timed30k, vec![(0, 13_000)]),
        (Switch::Deploy30k, vec![(0, 11_000), (14_000, 21_000)]),
    ] {
        let mut rig = instance();
        rig.set(switch, true);
        assert!(rig.passes(data(1, 73)));
        assert_eq!(stalls(&mut rig, 30_000), blocks);
        assert!(!rig.is_on(switch));
        assert_eq!(rig.held(), 0);
    }
}

#[test]
fn fourth_deploy_blocks_twice_and_stops() {
    let mut rig = instance();
    configure(
        &mut rig,
        Config::Deploy30k {
            first: ms(3000),
            release: ms(400),
            second: ms(1000),
        },
    );
    rig.set(Switch::Deploy30k, true);
    let ends_at = |rig: &Rig| {
        let snapshot = rig.engine.snapshot();
        let mut modules = snapshot.modules.iter();
        let module = modules.find(|m| m.module == ModuleId::Deploy30k).unwrap();
        module.ends_at
    };
    assert_eq!(ends_at(&rig), Some(rig.t0 + ms(4400)));
    assert_eq!(stalls(&mut rig, 9000), [(0, 3000), (3400, 4400)]);
    assert!(!rig.is_on(Switch::Deploy30k));
    assert_eq!(ends_at(&rig), None);
}

/// The window an outbound segment leaves with. Checks that nothing else changed.
fn window(rig: &mut Rig, seq: u32, length: usize) -> [u8; 2] {
    let raw = tcp(30_000, segment(false, seq, 77, length));
    let sent = rig.packet(raw.clone());
    assert_eq!(sent.len(), 1);
    let data = &sent[0].raw.data;
    let window = [data[34], data[35]];
    if window == [0x12, 0x34] {
        assert_eq!(sent[0].raw, raw);
        assert!(!sent[0].recalculate);
    } else {
        assert!(sent[0].recalculate);
        assert_checksums(&sent[0]);
        let mut same = raw.data;
        for at in [10, 11, 34, 35, 36, 37] {
            same[at] = data[at];
        }
        assert_eq!(*data, same);
    }
    window
}

const CLOSED: [u8; 2] = [0, 0];
const PAUSE: [u8; 2] = [0, 1];
const NORMAL: [u8; 2] = [0x12, 0x34];

#[test]
fn super_30k_closes_the_window_and_pauses_for_three_packets() {
    let mut rig = instance();
    configure(
        &mut rig,
        Config::Super30k {
            stall: ms(3000),
            auto_untick: None,
        },
    );
    rig.set(Switch::Super30k, true);
    let mut from = 0;
    for stall in [3000, 2000, 2000] {
        for time in (from..=from + stall).step_by(100) {
            rig.run_to(time);
            assert_eq!(window(&mut rig, 5, 0), CLOSED, "at {time}");
            // Nothing is held.
            assert!(rig.passes(data(1000, 100)));
        }
        // It only moves on when a packet goes out, and counts packets, not time.
        rig.run_to(from + stall + 500);
        for length in [0, 100, 0] {
            assert_eq!(window(&mut rig, 5, length), PAUSE);
        }
        from += stall + 500;
    }
    assert_eq!(window(&mut rig, 5, 0), CLOSED);
    assert_eq!(rig.held(), 0);

    // A stall is never shorter than 1 s.
    configure(
        &mut rig,
        Config::Super30k {
            stall: ms(0),
            auto_untick: None,
        },
    );
    rig.set(Switch::Super30k, false);
    rig.set(Switch::Super30k, true);
    let start = u64::try_from((rig.now - rig.t0).as_millis()).unwrap();
    rig.run_to(start + 1000);
    assert_eq!(window(&mut rig, 5, 0), CLOSED);
    rig.run_to(start + 1001);
    assert_eq!(window(&mut rig, 5, 0), PAUSE);
}

#[test]
fn super_30k_leaves_packets_alone_once_it_is_off() {
    let mut rig = instance();
    rig.set(Switch::Super30k, true);
    assert_eq!(window(&mut rig, 5, 100), CLOSED);
    assert!(rig.set(Switch::Super30k, false).is_empty());
    assert_eq!(window(&mut rig, 105, 100), NORMAL);

    configure(
        &mut rig,
        Config::Super30k {
            stall: ms(15_000),
            auto_untick: Some(ms(4000)),
        },
    );
    rig.set(Switch::Super30k, true);
    rig.run_to(3999);
    assert_eq!(window(&mut rig, 205, 100), CLOSED);
    rig.run_to(4000);
    assert!(!rig.is_on(Switch::Super30k));
    assert!(rig.saw(|event| matches!(
        event,
        Event::SwitchChanged {
            switch: Switch::Super30k,
            on: false,
            reason: Reason::TimedOut
        }
    )));
    assert_eq!(window(&mut rig, 305, 100), NORMAL);

    rig.set(Switch::Super30k, true);
    assert_eq!(window(&mut rig, 405, 100), CLOSED);
    rig.engine.shutdown(rig.now);
    assert!(!rig.engine.wants_capture());
    assert_eq!(window(&mut rig, 505, 100), NORMAL);
}

#[test]
fn super_30k_works_with_every_other_30k_module() {
    for other in HOLDERS
        .into_iter()
        .chain([Switch::Slow30k, Switch::LoadHold])
    {
        let mut rig = instance();
        rig.set(Switch::Super30k, true);
        rig.set(other, true);
        assert_eq!(window(&mut rig, 5, 100), CLOSED);
        assert!(!rig.passes(data(1000, 100)), "{other:?}");
        // Neither takes the other along.
        rig.set(Switch::Super30k, false);
        assert_eq!(held_by(&rig, other.module()), 1);
        assert_eq!(window(&mut rig, 105, 100), NORMAL);
        rig.set(Switch::Super30k, true);
        rig.command(Command::Enable(other.module(), false));
        assert_eq!(window(&mut rig, 205, 100), CLOSED);
        assert_eq!(rig.held(), 0);
    }

    // A size filter delays the changed packet. IPv6 works as well.
    let mut rig = instance();
    configure(&mut rig, size_filter(ProviderId::Tcp30k, 1, 5000, false));
    rig.set(Switch::Super30k, true);
    rig.set(Switch::SizeFilter30k, true);
    let raw = tcp6(30_000, segment(false, 5, 77, 100), false);
    assert!(rig.packet(raw).is_empty());
    let sent = rig.run_to(1000);
    assert_eq!(sent.len(), 1);
    assert_checksums(&sent[0].1);
    let part = sent[0].1.raw.data.len() - 120;
    assert_eq!(sent[0].1.raw.data[part + 14..part + 16], CLOSED);
}

/// Puts segments together the way the game's TCP stack does.
fn received(sent: &[OutPacket], from: u32) -> u32 {
    let mut parts: Vec<(u32, u32)> = sent
        .iter()
        .map(|packet| {
            let length = u32::try_from(packet.raw.data.len() - 40).unwrap();
            (numbers(packet).0, length)
        })
        .collect();
    parts.sort_unstable();
    parts.iter().fold(from, |next, (seq, length)| {
        if *seq <= next {
            next.max(seq + length)
        } else {
            next
        }
    })
}

#[test]
fn a_73_byte_keepalive_passes_a_block_and_the_data_stays_complete() {
    // The clock blocks follow DarkLimiter, the others BobLimt. Both do this.
    for switch in [
        Switch::Instance,
        Switch::Ron30k,
        Switch::AutoJoin,
        Switch::Timed30k,
        Switch::Deploy30k,
    ] {
        for rate_limit in [false, true] {
            let mut rig = instance();
            rig.set(switch, true);
            let mut sent = Vec::new();
            sent.extend(rig.packet(data(1000, 72)));
            sent.extend(rig.packet(data(1072, 74)));
            assert!(sent.is_empty());
            let keepalive = rig.packet(data(1146, 73));
            assert_eq!(seqs(&keepalive), [1146], "{switch:?}");
            assert_eq!(keepalive[0].raw, data(1146, 73));
            sent.extend(keepalive);
            // The server sends the held data again, also glued together.
            sent.extend(rig.packet(data(1000, 72)));
            sent.extend(rig.packet(data(1000, 146)));
            sent.extend(rig.packet(data(1219, 300)));
            assert_eq!(received(&sent, 1000), 1000, "the gap is still open");
            if rate_limit {
                sent.extend(rig.set(Switch::RateLimit, true));
                let later = rig.run_to(1000);
                sent.extend(later.into_iter().map(|(_, packet)| packet));
            }
            sent.extend(rig.set(switch, false));
            assert_eq!(received(&sent, 1000), 1519, "{switch:?}");
            assert_eq!(rig.held(), 0);
        }
    }
}

#[test]
fn a_reconnect_uses_the_right_number_despite_a_keepalive() {
    let ack = |seq| tcp(30_000, segment(false, 5, seq, 0));
    let mut rig = instance();
    rig.packet(tcp(30_000, segment(false, 4, 900, 1)));
    rig.packet(data(900, 100));
    rig.packet(ack(1000));
    rig.set(Switch::Instance, true);
    rig.packet(data(1000, 30_000));
    rig.packet(data(31_000, 73));
    // The game still waits for 1000.
    let reset = rig.command(Command::Reconnect);
    let inbound = |sent: &[OutPacket]| numbers(&sent[1]).0;
    assert_eq!(inbound(&reset), 1000);

    let mut rig = instance();
    rig.packet(tcp(30_000, segment(false, 4, 900, 1)));
    rig.packet(data(900, 100));
    rig.set(Switch::Instance, true);
    rig.packet(data(1000, 30_000));
    rig.packet(data(31_000, 73));
    rig.set(Switch::Instance, false);
    rig.packet(ack(31_073));
    let reset = rig.command(Command::Reconnect);
    assert_eq!(inbound(&reset), 31_073);
}

fn outcomes(rig: &mut Rig) -> Vec<PacketOutcome> {
    let events = std::mem::take(&mut rig.events);
    events
        .iter()
        .filter_map(|event| match event {
            Event::Packet { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .collect()
}

fn released(rig: &Rig) -> usize {
    rig.events
        .iter()
        .filter(|event| matches!(event, Event::PacketReleased { .. }))
        .count()
}

#[test]
fn packets_report_what_was_done_with_them() {
    use PacketOutcome::{Delayed, Dropped, Held, Modified, Passed};

    let mut rig = xbox();
    rig.packet(game(true, 500));
    rig.set(Switch::PveInbound, true);
    rig.packet(game(true, 500));
    rig.packet(game(false, 500));
    rig.set(Switch::PveSlowOutbound, true);
    rig.packet(game(false, 500));
    rig.command(Command::SetOption(ModuleOption::PveBuffer, false));
    rig.packet(game(true, 500));
    assert_eq!(outcomes(&mut rig), [Passed, Held, Passed, Delayed, Dropped]);
    rig.command(Command::SetOption(ModuleOption::PveBuffer, true));
    // Late ones are reported when they go out.
    rig.run_to(1000);
    assert_eq!(released(&rig), 1);
    rig.set(Switch::PveInbound, false);
    rig.set(Switch::PveSlowOutbound, false);
    assert_eq!(released(&rig), 2);
    assert!(rig.saw(|event| matches!(
        event,
        Event::PacketReleased {
            inbound: true,
            length: 500,
            ..
        }
    )));
    rig.set(Switch::PveAltInbound, true);
    rig.packet(game(true, 500));
    rig.set(Switch::PveAltInbound, false);
    configure(&mut rig, size_filter(ProviderId::Xbox3074, 1, 5000, false));
    rig.set(Switch::SizeFilter3074, true);
    rig.packet(game(true, 500));
    rig.run_to(5000);
    assert_eq!(released(&rig), 3);
    assert_eq!(outcomes(&mut rig), [Dropped, Delayed]);

    let mut rig = instance();
    rig.packet(data(900, 100));
    rig.set(Switch::Super30k, true);
    rig.packet(tcp(30_000, segment(false, 5, 1000, 0)));
    rig.set(Switch::Slow30k, true);
    rig.packet(data(1000, 100));
    rig.set(Switch::Instance, true);
    rig.packet(data(1100, 100));
    rig.packet(data(1200, 73));
    assert_eq!(
        outcomes(&mut rig),
        [Passed, Modified, Delayed, Held, Passed]
    );
    rig.set(Switch::Instance, false);
    rig.run_to(10_000);
    assert_eq!(released(&rig), 2);

    let mut rig = all(ProviderId::Players27k);
    rig.set(Switch::PvpOutbound, true);
    rig.packet(player(false, 500));
    rig.set(Switch::Solo, true);
    rig.packet(player(true, 500));
    let seen = outcomes(&mut rig);
    assert_eq!(seen[0], Held);
}

#[test]
fn ron_30k_sends_up_to_the_trigger_and_holds_again() {
    let mut rig = instance();
    rig.set(Switch::Ron30k, true);
    rig.packet(data(1000, 100));
    rig.packet(data(1100, 739));
    assert_eq!(rig.held(), 2);
    let sent = rig.packet(data(1839, 738));
    assert_eq!(seqs(&sent), [1000, 1100, 1839]);
    assert!(!rig.passes(data(2577, 100)));
    // Only the first trigger packet counts.
    assert!(!rig.passes(data(2677, 718)));
    assert!(rig.is_on(Switch::Ron30k));
    assert_eq!(seqs(&rig.set(Switch::Ron30k, false)), [2577, 2677]);
    // Ticked again, it waits for the next one.
    rig.set(Switch::Ron30k, true);
    assert!(rig.passes(data(2700, 718)));
    rig.set(Switch::Ron30k, false);

    configure(&mut rig, Config::Ron30k { trigger: None });
    rig.set(Switch::Ron30k, true);
    assert!(!rig.passes(data(3000, 718)));
}

#[test]
fn auto_join_holds_between_its_packets() {
    let exact = |size| Some(NearSize { size, tolerance: 0 });
    let mut rig = instance();
    configure(
        &mut rig,
        Config::AutoJoin {
            start: Some(NearSize {
                size: 300,
                tolerance: 20,
            }),
            end: exact(500),
            untick_delay: ms(700),
        },
    );
    rig.set(Switch::AutoJoin, true);
    // Only armed: even the end packet passes.
    assert!(rig.passes(data(1000, 500)));
    assert!(rig.passes(data(1500, 320)));
    assert!(!rig.passes(data(1820, 501)));
    assert!(!rig.passes(data(2321, 500)));
    assert!(!rig.passes(data(2821, 100)));
    let sent = timed_seqs(&rig.run_to(5000));
    assert_eq!(sent, [(700, 1820), (700, 2321), (700, 2821)]);
    assert!(!rig.is_on(Switch::AutoJoin));

    // No start size: holds at once. No delay: the end packet goes along.
    configure(
        &mut rig,
        Config::AutoJoin {
            start: None,
            end: exact(500),
            untick_delay: ms(0),
        },
    );
    rig.set(Switch::AutoJoin, true);
    rig.packet(data(3000, 100));
    let sent = rig.packet(data(3100, 500));
    assert_eq!(seqs(&sent), [3000, 3100]);
    assert!(!rig.is_on(Switch::AutoJoin));

    // Unticked early.
    rig.set(Switch::AutoJoin, true);
    rig.packet(data(4000, 100));
    assert_eq!(seqs(&rig.set(Switch::AutoJoin, false)), [4000]);
}

#[test]
fn load_hold_can_pass_keepalives() {
    let mut rig = instance();
    rig.set(Switch::LoadHold, true);
    assert!(!rig.passes(data(1000, 73)));
    rig.command(Command::SetOption(ModuleOption::LoadKeepalives, true));
    for size in [52, 53, 73] {
        assert!(rig.passes(data(1073, size)));
    }
    assert!(!rig.passes(data(1073, 74)));
    let sent = timed_seqs(&rig.run_to(10_000));
    assert_eq!(sent, [(6000, 1000), (6000, 1073)]);
}

/// The modules that let everything go when they are turned off.
const HOLDERS: [Switch; 5] = [
    Switch::Instance,
    Switch::Timed30k,
    Switch::Deploy30k,
    Switch::Ron30k,
    Switch::AutoJoin,
];

#[test]
fn turning_off_one_30k_module_keeps_what_another_holds() {
    for first in HOLDERS {
        for second in HOLDERS {
            if first == second {
                continue;
            }
            for by_disabling in [false, true] {
                let mut rig = instance();
                rig.set(first, true);
                rig.packet(data(1000, 100));
                rig.set(second, true);
                rig.packet(data(1100, 100));
                assert_eq!(held_by(&rig, first.module()), 2);
                assert_eq!(held_by(&rig, second.module()), 1);
                // Only what the second one does not hold goes out.
                let sent = if by_disabling {
                    rig.command(Command::Enable(first.module(), false))
                } else {
                    rig.set(first, false)
                };
                assert_eq!(seqs(&sent), [1000], "{first:?} then {second:?}");
                assert_eq!(rig.held(), 1);
                assert!(!rig.passes(data(1200, 100)));
                assert_eq!(seqs(&rig.set(second, false)), [1100, 1200]);
                assert_eq!(rig.held(), 0, "{first:?} then {second:?}");
            }
        }
    }
}

#[test]
fn a_retransmission_joins_the_claims() {
    let mut rig = instance();
    rig.set(Switch::Instance, true);
    rig.packet(data(1000, 100));
    rig.set(Switch::Timed30k, true);
    // Longer, so it replaces the first copy, and it now belongs to both.
    rig.packet(data(1000, 300));
    assert_eq!(rig.held(), 1);
    assert!(rig.set(Switch::Instance, false).is_empty());
    assert_eq!(seqs(&rig.set(Switch::Timed30k, false)), [1000]);

    // A module turned off before the retransmission still counts for the data
    // it held.
    rig.set(Switch::Instance, true);
    rig.packet(data(2000, 100));
    rig.set(Switch::Instance, false);
    assert_eq!(rig.held(), 0);
}

#[test]
fn ron_flushes_only_its_own() {
    let mut rig = instance();
    rig.set(Switch::Ron30k, true);
    rig.packet(data(1000, 100));
    rig.set(Switch::Instance, true);
    rig.packet(data(1100, 100));
    // The trigger packet itself is held by 30K.
    assert_eq!(seqs(&rig.packet(data(1200, 718))), [1000]);
    assert_eq!(seqs(&rig.set(Switch::Instance, false)), [1100, 1200]);
}

#[test]
fn slow_and_block_together() {
    let mut rig = instance();
    rig.set(Switch::Slow30k, true);
    rig.set(Switch::Instance, true);
    rig.packet(data(1000, 100));
    assert!(rig.run_to(7000).is_empty());
    rig.packet(data(1100, 100));
    // The first is late enough already; the second has to wait for its turn.
    assert_eq!(seqs(&rig.set(Switch::Instance, false)), [1000]);
    assert_eq!(timed_seqs(&rig.run_to(20_000)), [(13_000, 1100)]);
}

#[test]
fn everything_at_once_loses_nothing() {
    let mut rig = instance();
    let provider = ProviderId::Tcp30k;
    configure(&mut rig, size_filter(provider, 1, 5000, false));
    for switch in HOLDERS {
        rig.set(switch, true);
    }
    for switch in [
        Switch::Slow30k,
        Switch::LoadHold,
        Switch::Super30k,
        Switch::RateLimit,
        Switch::SizeFilter30k,
    ] {
        rig.set(switch, true);
    }
    let mut seen = Vec::new();
    let mut seq = 1000;
    for step in 0..400_u32 {
        seen.extend(seqs(&rig.packet(data(seq, 100))));
        seq += 100;
        if step % 7 == 0 {
            let switch = HOLDERS[usize::try_from(step / 7).unwrap() % HOLDERS.len()];
            seen.extend(seqs(&rig.command(Command::Toggle(switch))));
        }
        let time = u64::from(step + 1) * 50;
        seen.extend(timed_seqs(&rig.run_to(time)).iter().map(|(_, seq)| *seq));
    }
    let actions = rig.engine.shutdown(rig.now);
    for action in actions {
        if let Action::Send(packet) = action {
            seen.push(numbers(&packet).0);
        }
    }
    assert_eq!(rig.held(), 0);
    seen.sort_unstable();
    let expected: Vec<u32> = (0..400).map(|n| 1000 + n * 100).collect();
    assert_eq!(seen, expected);
}

fn size_filter(provider: ProviderId, min: u32, max: u32, invert: bool) -> Config {
    Config::SizeFilter {
        provider,
        min,
        max,
        invert,
        delay_min: ms(200),
        delay_max: ms(800),
    }
}

#[test]
fn size_filter_delays_matching_packets_and_keeps_the_order() {
    let mut rig = xbox();
    let provider = ProviderId::Xbox3074;
    rig.set(Switch::SizeFilter3074, true);
    // Not set up yet.
    assert!(rig.passes(game(true, 500)));
    configure(&mut rig, size_filter(provider, 400, 600, false));
    assert!(rig.passes(game(true, 399)));
    assert!(rig.passes(game(true, 601)));
    let mut arrived = Vec::new();
    for n in 0..20 {
        rig.run_to(n * 10);
        let raw = game(true, if n % 3 == 0 { 500 } else { 700 });
        assert!(!rig.passes(raw.clone()), "it is behind a delayed one");
        arrived.push(raw);
        // The other direction is not affected.
        assert!(rig.passes(game(false, 700)));
    }
    assert_eq!(held_by(&rig, ModuleId::SizeFilter3074), 20);
    let sent = rig.run_to(5000);
    assert!(sent[0].0 >= 200 && sent[19].0 <= 190 + 800);
    let left: Vec<_> = sent.into_iter().map(|(_, packet)| packet.raw).collect();
    assert_eq!(left, arrived);
    assert!(rig.passes(game(true, 700)));

    // Inverted, and turned off with packets waiting.
    configure(&mut rig, size_filter(provider, 400, 600, true));
    assert!(rig.passes(game(true, 500)));
    assert!(!rig.passes(game(true, 700)));
    assert!(!rig.passes(game(true, 500)));
    let sent = rig.command(Command::Enable(ModuleId::SizeFilter3074, false));
    assert_eq!(sent.len(), 2);
    assert_eq!(rig.held(), 0);
}

#[test]
fn size_filter_repeats_with_the_same_seed() {
    let delays = |seed| {
        let mut engine = ProviderEngine::with_seed(ProviderId::Players27k, seed);
        let start = std::time::Instant::now();
        for command in [
            Command::Enable(ModuleId::SizeFilter27k, true),
            Command::Configure(size_filter(ProviderId::Players27k, 1, 5000, false)),
            Command::Set(Switch::SizeFilter27k, true),
        ] {
            engine.command(command, start);
        }
        let mut delays: Vec<Duration> = Vec::new();
        for n in 0..50 {
            let now = start + Duration::from_secs(n);
            engine.poll(now);
            engine.on_packet(player(true, 500), now);
            delays.push(engine.next_deadline().unwrap() - now);
        }
        delays
    };
    let first = delays(1);
    assert_eq!(first, delays(1));
    assert_ne!(first, delays(2));
    assert!(first.iter().all(|d| (ms(200)..=ms(800)).contains(d)));
    assert!(first.iter().max().unwrap() > &ms(650) && first.iter().min().unwrap() < &ms(350));
}

#[test]
fn a_replay_queues_behind_filtered_segments() {
    let mut rig = instance();
    let filter = size_filter(ProviderId::Tcp30k, 100, 100, false);
    configure(&mut rig, filter);
    rig.set(Switch::SizeFilter30k, true);
    assert!(!rig.passes(data(1000, 100)));
    rig.set(Switch::Instance, true);
    rig.packet(data(1100, 300));
    assert!(rig.set(Switch::Instance, false).is_empty());
    let sent = rig.run_to(5000);
    let order: Vec<_> = timed_seqs(&sent).iter().map(|(_, seq)| *seq).collect();
    assert_eq!(order, [1000, 1100]);
    // Bare acknowledgements are not delayed by size.
    assert!(rig.passes(data(1400, 0)));
}

#[test]
fn extreme_settings_are_safe() {
    let mut rig = instance();
    let huge = Duration::MAX;
    let none = Duration::ZERO;
    for (time, bytes_per_second) in [(huge, u32::MAX), (none, 0)] {
        for config in [
            Config::Instance {
                auto_untick: Some(time),
            },
            Config::RateLimit { bytes_per_second },
            Config::Slow30k { delay: time },
            Config::Timed30k { hold: time },
            Config::Deploy30k {
                first: time,
                release: time,
                second: time,
            },
            Config::LoadHold { delay: time },
            Config::Super30k {
                stall: time,
                auto_untick: Some(time),
            },
            Config::AutoJoin {
                start: None,
                end: None,
                untick_delay: time,
            },
            Config::SizeFilter {
                provider: ProviderId::Tcp30k,
                min: 1,
                max: u32::MAX,
                invert: false,
                delay_min: time,
                delay_max: none,
            },
        ] {
            configure(&mut rig, config);
        }
        for switch in HOLDERS {
            rig.set(switch, true);
        }
        rig.set(Switch::RateLimit, true);
        rig.set(Switch::Slow30k, true);
        rig.set(Switch::SizeFilter30k, true);
        rig.set(Switch::Super30k, true);
        rig.set(Switch::LoadHold, true);
        rig.packet(data(1000, 100));
        rig.packet(tcp(30_000, segment(false, 5, 1000, 100)));
        let time = u64::try_from((rig.now - rig.t0).as_millis()).unwrap();
        rig.run_to(time + 100);
        rig.engine.snapshot();
        for switch in HOLDERS {
            rig.set(switch, false);
        }
        rig.set(Switch::Super30k, false);
        for module in [
            ModuleId::Slow30k,
            ModuleId::LoadHold,
            ModuleId::SizeFilter30k,
        ] {
            rig.command(Command::Enable(module, false));
            rig.command(Command::Enable(module, true));
        }
        assert_eq!(rig.held(), 0);
    }
}
