//! 3074 and 27K.

mod common;

use common::*;
use limiter_core::*;

/// Large enough not to look like a service packet.
const DATA_ID: u32 = 5000;

fn xbox() -> Rig {
    Rig::new(ProviderId::Xbox3074, &[ModuleId::Pve])
}

fn game(inbound: bool, id: u32, length: usize) -> RawPacket {
    udp(PEER, 3074, inbound, &message(id, length))
}

fn data(inbound: bool, length: usize) -> RawPacket {
    game(inbound, DATA_ID, length)
}

fn players(modules: &[ModuleId]) -> Rig {
    Rig::new(ProviderId::Players27k, modules)
}

fn player(peer: [u8; 4], inbound: bool, length: usize) -> RawPacket {
    udp(peer, 27_100, inbound, &message(DATA_ID, length))
}

#[test]
fn pve_blocks_one_direction_and_replays_on_untick() {
    let mut rig = xbox();
    assert!(rig.passes(data(true, 500)));
    rig.set(Switch::PveInbound, true);
    let held: Vec<_> = (0..3).map(|n| data(true, 500 + n)).collect();
    for (n, raw) in held.iter().enumerate() {
        rig.run_to(u64::try_from(n).unwrap() * 100);
        assert!(!rig.passes(raw.clone()));
    }
    assert!(rig.passes(data(false, 500)));
    assert_eq!(rig.held(), 3);
    let sent = rig.set(Switch::PveInbound, false);
    let raws: Vec<_> = sent.into_iter().map(|packet| packet.raw).collect();
    assert_eq!(raws, held);
    assert_eq!(rig.held(), 0);
    assert!(rig.passes(data(true, 500)));
}

#[test]
fn pve_without_buffering_drops() {
    let mut rig = xbox();
    rig.command(Command::SetOption(ModuleOption::PveBuffer, false));
    rig.set(Switch::PveOutbound, true);
    assert!(!rig.passes(data(false, 500)));
    assert_eq!(rig.held(), 0);
    assert!(rig.set(Switch::PveOutbound, false).is_empty());
}

#[test]
fn pve_holds_for_35_seconds_and_until_every_switch_is_off() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    rig.set(Switch::PveOutbound, true);
    rig.packet(data(true, 500));
    // Turning off one direction does not release it yet.
    assert!(rig.set(Switch::PveInbound, false).is_empty());
    assert_eq!(times(&rig.run_to(60_000)), [35_000]);
}

#[test]
fn pve_block_and_slow_exclude_each_other() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    rig.set(Switch::PveSlowInbound, true);
    assert!(!rig.is_on(Switch::PveInbound) && rig.is_on(Switch::PveSlowInbound));
    rig.set(Switch::PveOutbound, true);
    assert!(rig.is_on(Switch::PveSlowInbound));
    rig.set(Switch::PveSlowOutbound, true);
    assert!(!rig.is_on(Switch::PveOutbound));
    assert!(rig.saw(|event| *event
        == Event::SwitchChanged {
            switch: Switch::PveOutbound,
            on: false,
            reason: Reason::Replaced
        }));
}

#[test]
fn pve_drops_possible_reconnect_requests_while_active() {
    let mut rig = xbox();
    assert!(rig.passes(data(false, 1166)));
    rig.set(Switch::PveSlowInbound, true);
    assert!(!rig.passes(data(false, 1166)));
    assert!(rig.passes(data(false, 1165)));
    assert_eq!(rig.held(), 0);
}

#[test]
fn slow_spaces_packets_and_bursts() {
    let mut rig = xbox();
    rig.set(Switch::PveSlowInbound, true);
    rig.set(Switch::PveSlowOutbound, true);
    let mut arrive = |time: u64, inbound: bool| {
        rig.run_to(time);
        assert!(!rig.passes(data(inbound, 500)));
    };
    arrive(0, true);
    arrive(100, true);
    // Within 10 ms of the last call: 10 ms spacing instead of 1 s.
    arrive(109, true);
    // Exactly 10 ms later is no longer a burst.
    arrive(119, true);
    // The other direction has its own spacing.
    arrive(120, false);
    let sent = rig.run_to(20_000);
    assert_eq!(times(&sent), [1000, 1120, 2000, 2010, 3010]);

    // With nothing queued, spacing counts from the packet itself.
    assert!(!rig.passes(data(true, 500)));
    assert_eq!(times(&rig.run_to(30_000)), [21_000]);
}

#[test]
fn a_burst_on_an_empty_queue_waits_10_ms() {
    let mut rig = xbox();
    rig.set(Switch::PveSlowInbound, true);
    rig.packet(data(true, 500));
    // The first packet is dropped by turning slow off without buffering.
    rig.command(Command::SetOption(ModuleOption::PveBuffer, false));
    rig.set(Switch::PveSlowInbound, false);
    rig.set(Switch::PveSlowInbound, true);
    rig.run_to(5);
    rig.packet(data(true, 500));
    assert_eq!(times(&rig.run_to(5000)), [15]);
}

#[test]
fn held_queue_is_capped() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    for _ in 0..2049 {
        rig.packet(data(true, 500));
    }
    assert_eq!(rig.held(), 2049);
    rig.packet(data(true, 501));
    assert_eq!(rig.held(), 2049 - 16 + 1);
    assert!(rig.saw(|event| *event == Event::HeldDropped { packets: 16 }));
}

#[test]
fn resync_on_a_new_connection() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    rig.set(Switch::PveOutbound, true);
    assert!(!rig.passes(data(true, 500)));
    assert_eq!(rig.held(), 1);
    rig.run_to(100);
    assert!(rig.passes(game(true, 1, 60)));
    assert!(rig.saw(|event| matches!(event, Event::ResyncStarted { .. })));

    // Service packets pass; data does not, and is not kept.
    rig.run_to(200);
    assert!(rig.passes(data(true, 42)));
    assert!(!rig.passes(data(true, 700)));
    assert!(rig.passes(game(true, 4, 700)));
    assert_eq!(rig.held(), 1);
    assert!(rig.passes(data(true, 233)));
    // After 233, one data packet passes and ends it, dropping what was held.
    assert!(rig.passes(data(true, 700)));
    assert_eq!(rig.held(), 0);
    assert!(rig.saw(|event| matches!(event, Event::ResyncFinished { inbound: true, .. })));
    assert!(!rig.passes(data(true, 700)));

    // Upload finishes on its own.
    assert!(rig.passes(data(false, 1166)));
    assert!(rig.passes(data(false, 1258)));
    assert!(rig.passes(data(false, 700)));
    assert!(!rig.passes(data(false, 700)));
}

#[test]
fn resync_lets_everything_out_of_the_filter_after_a_second() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    rig.packet(game(true, 1, 60));
    rig.run_to(999);
    assert!(!rig.passes(data(true, 700)));
    rig.run_to(1000);
    assert!(rig.passes(data(true, 1258)));
    // Right after 1258, even a service packet ends it.
    assert!(rig.passes(data(true, 42)));
    assert!(!rig.passes(data(true, 42)));
}

#[test]
fn a_stuck_resync_sends_one_blocked_upload() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    rig.set(Switch::PveOutbound, true);
    rig.packet(game(true, 1, 60));
    rig.run_to(100);
    assert!(rig.passes(data(false, 700)));
    let upload = data(false, 710);
    assert!(!rig.passes(upload.clone()));
    assert!(rig.passes(data(true, 42)));
    assert!(rig.passes(data(true, 42)));
    rig.run_to(1600);
    let last = data(true, 43);
    let sent = rig.packet(last.clone());
    let raws: Vec<_> = sent.into_iter().map(|packet| packet.raw).collect();
    assert_eq!(raws, [upload, last]);
    // It is only sent once.
    assert_eq!(rig.packet(data(true, 43)).len(), 1);
}

#[test]
fn two_different_reconnect_packets_start_a_resync() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    let first = data(true, 42);
    let second = data(true, 128);
    assert!(!rig.passes(first.clone()));
    // The same length again does not count, and neither does upload.
    assert!(!rig.passes(first.clone()));
    assert!(rig.passes(data(false, 128)));
    let sent = rig.packet(second.clone());
    let raws: Vec<_> = sent.into_iter().map(|packet| packet.raw).collect();
    assert_eq!(raws, [first, second]);
    rig.run_to(100);
    assert!(rig.passes(data(true, 136)));

    // Without auto-resync they stay blocked.
    let mut rig = xbox();
    rig.command(Command::SetOption(ModuleOption::PveAutoResync, false));
    rig.set(Switch::PveInbound, true);
    for length in [42, 128, 136] {
        assert!(!rig.passes(data(true, length)));
    }
    assert!(!rig.passes(game(true, 1, 60)));
}

#[test]
fn slow_switches_also_allow_resyncs() {
    let mut rig = xbox();
    rig.command(Command::SetOption(ModuleOption::PveAutoResync, false));
    rig.set(Switch::PveSlowInbound, true);
    assert!(rig.passes(game(true, 1, 60)));
}

#[test]
fn packets_too_short_for_an_id_always_pass() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    for length in 0..4 {
        assert!(rig.passes(game(true, 0, length)));
    }
}

#[test]
fn pve_keeps_its_switches_while_disabled() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    rig.packet(data(true, 500));
    assert!(rig
        .command(Command::Enable(ModuleId::Pve, false))
        .is_empty());
    assert_eq!(rig.held(), 0);
    assert!(!rig.engine.wants_capture());
    assert!(rig.passes(data(true, 500)));
    rig.command(Command::Enable(ModuleId::Pve, true));
    assert!(!rig.passes(data(true, 500)));

    // As in the original, slow upload alone does not come back.
    let mut rig = xbox();
    rig.set(Switch::PveSlowOutbound, true);
    rig.command(Command::Enable(ModuleId::Pve, false));
    rig.command(Command::Enable(ModuleId::Pve, true));
    assert!(rig.is_on(Switch::PveSlowOutbound));
    assert!(rig.passes(data(false, 500)));
}

#[test]
fn instance_time_follows_3074_traffic() {
    let mut rig = xbox();
    rig.packet(data(true, 500));
    rig.run_to(5000);
    rig.packet(data(true, 500));
    rig.run_to(5500);
    let snapshot = rig.engine.snapshot();
    assert_eq!(snapshot.instance_duration(rig.now), ms(5500));
    assert_eq!(snapshot.instance_duration(rig.now + ms(1000)), ms(5000));
    assert_eq!(snapshot.instance_duration(rig.now + ms(10_000)), ms(0));
    rig.run_to(15_001);
    rig.packet(data(true, 500));
    let starts = rig
        .events
        .iter()
        .filter(|event| **event == Event::InstanceStarted);
    assert_eq!(starts.count(), 2);
}

#[test]
fn pvp_replays_each_connection_10_ms_apart() {
    let mut rig = players(&[ModuleId::Pvp]);
    rig.set(Switch::PvpInbound, true);
    for peer in [PEER, OTHER] {
        for length in [500, 501, 502] {
            assert!(!rig.passes(player(peer, true, length)));
        }
    }
    assert!(rig.passes(player(PEER, false, 500)));
    let first = rig.set(Switch::PvpInbound, false);
    assert_eq!(first.len(), 2);
    assert_eq!(times(&rig.run_to(1000)), [10, 10, 20, 20]);
    assert_eq!(rig.held(), 0);
}

#[test]
fn pvp_only_replays_connections_active_in_the_last_5_seconds() {
    let mut rig = players(&[ModuleId::Pvp]);
    rig.set(Switch::PvpInbound, true);
    rig.packet(player(OTHER, true, 500));
    rig.run_to(1);
    rig.packet(player(PEER, true, 500));
    rig.run_to(5000);
    let sent = rig.set(Switch::PvpInbound, false);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].raw, player(PEER, true, 500));
    assert!(rig.saw(|event| *event == Event::HeldDropped { packets: 1 }));
    assert_eq!(rig.held(), 0);
}

#[test]
fn a_replay_finishes_after_the_module_is_disabled() {
    let mut rig = players(&[ModuleId::Pvp]);
    rig.set(Switch::PvpInbound, true);
    for _ in 0..3 {
        rig.packet(player(PEER, true, 500));
    }
    rig.set(Switch::PvpInbound, false);
    rig.command(Command::Enable(ModuleId::Pvp, false));
    assert!(rig.engine.wants_capture());
    assert_eq!(rig.run_to(100).len(), 2);
    assert!(!rig.engine.wants_capture());
}

#[test]
fn shutdown_finishes_a_replay_at_once() {
    let mut rig = players(&[ModuleId::Pvp]);
    rig.set(Switch::PvpInbound, true);
    for _ in 0..3 {
        rig.packet(player(PEER, true, 500));
    }
    rig.set(Switch::PvpInbound, false);
    let actions = rig.engine.shutdown(rig.now);
    let sent = actions.iter().filter(|a| matches!(a, Action::Send(_)));
    assert_eq!(sent.count(), 2);
    assert!(!rig.engine.wants_capture());
    assert_eq!(rig.engine.next_deadline(), None);
}

#[test]
fn pvp_lets_read_only_connections_through() {
    let mut rig = players(&[ModuleId::Pvp]);
    rig.set(Switch::PvpInbound, true);
    assert!(rig.passes(player(PEER, true, 99)));
    assert!(!rig.passes(player(PEER, true, 100)));
    assert!(!rig.passes(player(PEER, true, 99)));
}

#[test]
fn breathe_lets_a_reconnection_through() {
    let mut rig = players(&[ModuleId::Pvp]);
    rig.set(Switch::PvpInbound, true);
    assert!(!rig.passes(player(PEER, true, 500)));
    assert_eq!(rig.held(), 1);
    // The start drops what was held for the connection.
    assert!(rig.passes(player(PEER, false, 1300)));
    assert_eq!(rig.held(), 0);
    assert!(rig.saw(|event| matches!(event, Event::BreatheStarted { .. })));
    rig.run_to(1000);
    for length in [500, 1100, 1300] {
        assert!(rig.passes(player(PEER, true, length)));
    }
    for length in [1175, 1195] {
        assert!(rig.passes(player(PEER, false, length)));
    }
    // Inbound is blocked, so the last packet passes; the next one is held.
    assert!(rig.passes(player(PEER, true, 1101)));
    assert!(rig.saw(|event| matches!(event, Event::BreatheFinished { .. })));
    assert!(!rig.passes(player(PEER, true, 500)));
}

#[test]
fn the_last_breathe_packet_is_held_when_its_direction_is_not_blocked() {
    for length in [1176, 1194] {
        let mut rig = players(&[ModuleId::Pvp]);
        rig.set(Switch::PvpInbound, true);
        rig.packet(player(PEER, false, 1300));
        assert!(!rig.passes(player(PEER, false, length)));
        assert_eq!(rig.held(), 1);
        assert!(rig.passes(player(PEER, false, length)));
    }
    for length in [1101, 1299] {
        let mut rig = players(&[ModuleId::Pvp]);
        rig.set(Switch::PvpOutbound, true);
        // Held because upload is blocked, but it still starts breathing.
        assert!(!rig.passes(player(PEER, false, 1300)));
        assert_eq!(rig.held(), 1);
        assert!(rig.passes(player(PEER, false, 500)));
        assert!(!rig.passes(player(PEER, true, length)));
        assert_eq!(rig.held(), 2);
        assert!(!rig.passes(player(PEER, false, 500)));
    }
}

#[test]
fn breathe_times_out_after_5_seconds() {
    let mut rig = players(&[ModuleId::Pvp]);
    rig.set(Switch::PvpInbound, true);
    // Two connections within 5 ms of each other stop together.
    rig.packet(player(PEER, false, 1300));
    rig.run_to(4);
    rig.packet(player(OTHER, false, 1300));
    rig.run_to(5000);
    assert!(rig.passes(player(PEER, true, 500)));
    rig.run_to(5001);
    assert!(!rig.passes(player(PEER, true, 500)));
    assert!(!rig.passes(player(OTHER, true, 500)));
    let finished = rig
        .events
        .iter()
        .filter(|event| matches!(event, Event::BreatheFinished { .. }));
    assert_eq!(finished.count(), 2);
}

#[test]
fn breathe_needs_auto_resync() {
    let mut rig = players(&[ModuleId::Pvp]);
    rig.command(Command::SetOption(ModuleOption::PvpAutoResync, false));
    rig.set(Switch::PvpInbound, true);
    assert!(rig.passes(player(PEER, false, 1300)));
    assert!(!rig.passes(player(PEER, true, 500)));
}

#[test]
fn disabling_pvp_never_strands_packets() {
    let mut rig = players(&[ModuleId::Pvp, ModuleId::Solo]);
    rig.set(Switch::PvpInbound, true);
    rig.packet(player(PEER, true, 500));
    rig.command(Command::Enable(ModuleId::Pvp, false));
    assert_eq!(rig.held(), 0);
    assert!(rig.engine.wants_capture());
}

#[test]
fn solo_blocks_everything() {
    let mut rig = players(&[ModuleId::Solo]);
    rig.set(Switch::Solo, true);
    assert!(!rig.passes(player(PEER, true, 50)));
    assert!(!rig.passes(player(PEER, false, 500)));
    assert_eq!(rig.held(), 0);
    rig.command(Command::Enable(ModuleId::Solo, false));
    assert!(!rig.is_on(Switch::Solo));
}

#[test]
fn revive_blocks_the_token_and_turns_itself_off() {
    let mut rig = players(&[ModuleId::Revive]);
    rig.set(Switch::Revive, true);
    // Other inbound packets are a second late; upload passes.
    assert!(!rig.passes(player(PEER, true, 500)));
    assert!(!rig.passes(player(OTHER, true, 500)));
    assert!(rig.passes(player(PEER, false, 1220)));
    rig.run_to(500);
    // Finding the revive drops what was waiting on that connection.
    assert!(!rig.passes(player(PEER, true, 1215)));
    assert!(rig.saw(|event| matches!(event, Event::ReviveFound { .. })));
    assert_eq!(rig.held(), 1);
    assert!(!rig.passes(player(PEER, true, 500)));
    assert_eq!(rig.held(), 1);
    assert_eq!(times(&rig.run_to(2000)), [1000]);
    // Each repeat restarts the 2.5 s.
    assert!(!rig.passes(player(PEER, true, 1225)));
    rig.run_to(4499);
    assert!(rig.is_on(Switch::Revive));
    rig.run_to(4500);
    assert!(!rig.is_on(Switch::Revive));
    assert!(rig.passes(player(PEER, true, 1220)));
}

#[test]
fn revive_gives_up_after_10_seconds() {
    let mut rig = players(&[ModuleId::Revive]);
    rig.set(Switch::Revive, true);
    rig.run_to(10_000);
    assert!(!rig.passes(player(PEER, true, 1214)));
    rig.run_to(10_001);
    assert_eq!(rig.packet(player(PEER, true, 1214)).len(), 1);
    assert!(!rig.is_on(Switch::Revive));
    // What it had delayed still goes out.
    assert_eq!(times(&rig.run_to(20_000)), [11_000]);
}

#[test]
fn revive_drops_read_only_traffic() {
    let mut rig = players(&[ModuleId::Revive]);
    rig.set(Switch::Revive, true);
    assert!(!rig.passes(player(PEER, true, 50)));
    assert_eq!(rig.held(), 0);
}

#[test]
fn players_modules_run_in_order_and_the_first_block_wins() {
    let mut rig = players(&[ModuleId::Pvp, ModuleId::Solo, ModuleId::Revive]);
    let order: Vec<_> = rig
        .engine
        .snapshot()
        .modules
        .iter()
        .map(|module| module.module)
        .collect();
    assert_eq!(
        order[..3],
        [ModuleId::Revive, ModuleId::Solo, ModuleId::Pvp]
    );
    rig.set(Switch::Revive, true);
    rig.set(Switch::Solo, true);
    rig.set(Switch::PvpInbound, true);
    // Only Revive sees it: one copy held for a second, none by PVP.
    rig.packet(player(PEER, true, 500));
    assert_eq!(rig.held(), 1);
    assert_eq!(times(&rig.run_to(5000)), [1000]);
}

#[test]
fn pve_drops_held_packets_once_buffering_is_turned_off() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    for n in 0..3u32 {
        assert!(!rig.passes(data(true, 500 + n as usize)));
    }
    assert_eq!(rig.held(), 3);
    // Turning buffering off does not touch what is already held right away.
    rig.command(Command::SetOption(ModuleOption::PveBuffer, false));
    assert_eq!(rig.held(), 3);
    // New data is dropped at once instead of being kept.
    assert!(!rig.passes(data(true, 600)));
    assert_eq!(rig.held(), 3);
    // Turning the block off drops all of it; nothing is replayed.
    let sent = rig.set(Switch::PveInbound, false);
    assert!(sent.is_empty());
    assert_eq!(rig.held(), 0);
    assert!(rig.saw(|event| *event == Event::HeldDropped { packets: 3 }));
    assert!(rig.passes(data(true, 500)));
}

#[test]
fn pve_held_packets_are_dropped_when_the_module_is_disabled() {
    let mut rig = xbox();
    rig.set(Switch::PveInbound, true);
    assert!(!rig.passes(data(true, 500)));
    assert!(!rig.passes(data(true, 501)));
    assert_eq!(rig.held(), 2);
    let sent = rig.command(Command::Enable(ModuleId::Pve, false));
    assert!(sent.is_empty());
    assert_eq!(rig.held(), 0);
    assert!(rig.saw(|event| *event == Event::HeldDropped { packets: 2 }));
    assert!(!rig.engine.wants_capture());
    assert!(rig.passes(data(true, 500)));
}

#[test]
fn pvp_drops_held_packets_once_buffering_is_turned_off() {
    let mut rig = players(&[ModuleId::Pvp]);
    rig.set(Switch::PvpInbound, true);
    for n in 0..3u32 {
        assert!(!rig.passes(player(PEER, true, 500 + n as usize)));
    }
    assert_eq!(rig.held(), 3);
    rig.command(Command::SetOption(ModuleOption::PvpBuffer, false));
    assert_eq!(rig.held(), 3);
    // New packets are dropped rather than kept.
    assert!(!rig.passes(player(PEER, true, 600)));
    assert_eq!(rig.held(), 3);
    // No paced replay is started, and what was held is thrown away.
    let sent = rig.set(Switch::PvpInbound, false);
    assert!(sent.is_empty());
    assert_eq!(rig.held(), 0);
    assert!(rig.saw(|event| *event == Event::HeldDropped { packets: 3 }));
    assert_eq!(rig.run_to(1000).len(), 0);
    assert_eq!(rig.held(), 0);
}

#[test]
fn pvp_held_packets_are_dropped_when_the_module_is_disabled() {
    let mut rig = players(&[ModuleId::Pvp]);
    rig.set(Switch::PvpInbound, true);
    assert!(!rig.passes(player(PEER, true, 500)));
    assert!(!rig.passes(player(OTHER, true, 500)));
    assert_eq!(rig.held(), 2);
    let sent = rig.command(Command::Enable(ModuleId::Pvp, false));
    assert!(sent.is_empty());
    assert_eq!(rig.held(), 0);
    assert!(rig.saw(|event| *event == Event::HeldDropped { packets: 2 }));
    assert!(!rig.engine.wants_capture());
    assert!(rig.passes(player(PEER, true, 500)));
}

#[test]
fn shutdown_drops_held_3074_and_27k_packets() {
    let cases = [
        (
            ProviderId::Xbox3074,
            ModuleId::Pve,
            Switch::PveInbound,
            data(true, 500),
        ),
        (
            ProviderId::Players27k,
            ModuleId::Pvp,
            Switch::PvpInbound,
            player(PEER, true, 500),
        ),
    ];
    for (provider, module, switch, packet) in cases {
        let mut rig = Rig::new(provider, &[module]);
        rig.set(switch, true);
        assert!(!rig.passes(packet), "{provider:?}");
        assert_eq!(rig.held(), 1, "{provider:?}");
        let actions = rig.engine.shutdown(rig.now);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::Send(_))),
            "{provider:?}"
        );
        assert!(
            actions.contains(&Action::Event(Event::HeldDropped { packets: 1 })),
            "{provider:?}"
        );
        assert_eq!(rig.held(), 0, "{provider:?}");
        assert!(!rig.engine.wants_capture(), "{provider:?}");
    }
}

#[test]
fn a_shutdown_leaves_no_switch_on() {
    for (provider, module, switch) in [
        (ProviderId::Xbox3074, ModuleId::Pve, Switch::PveInbound),
        (ProviderId::Players27k, ModuleId::Pvp, Switch::PvpInbound),
        (ProviderId::Players27k, ModuleId::Revive, Switch::Revive),
        (ProviderId::Tcp30k, ModuleId::Instance, Switch::RateLimit),
    ] {
        let mut rig = Rig::new(provider, &[module]);
        rig.set(switch, true);
        let off = Event::SwitchChanged {
            switch,
            on: false,
            reason: Reason::ModuleDisabled,
        };
        let actions = rig.engine.shutdown(rig.now);
        assert!(actions.contains(&Action::Event(off)), "{switch:?}");
        // Enabling the module again does not bring the block back.
        rig.command(Command::Enable(module, true));
        assert!(!rig.is_on(switch));
        let active = |m: &ModuleSnapshot| m.active_since.is_some();
        assert!(!rig.engine.snapshot().modules.iter().any(active));
    }
}
