//! 30K, 7500, reconnect, parsing and engine housekeeping.

mod common;

use common::*;
use limiter_core::*;

fn instance() -> Rig {
    Rig::new(
        ProviderId::Tcp30k,
        &[ModuleId::Instance, ModuleId::Reconnect],
    )
}

fn api() -> Rig {
    Rig::new(ProviderId::Tcp7500, &[ModuleId::Api])
}

fn i30k(part: Segment) -> RawPacket {
    tcp(30_000, part)
}

fn i7500(part: Segment) -> RawPacket {
    tcp(7500, part)
}

fn with_flags(part: Segment, flags: u8) -> Segment {
    Segment { flags, ..part }
}

fn seqs(sent: &[OutPacket]) -> Vec<u32> {
    sent.iter().map(|packet| numbers(packet).0).collect()
}

#[test]
fn instance_holds_inbound_data_and_replays_it() {
    let mut rig = instance();
    assert!(rig.passes(i30k(segment(true, 1000, 70, 100))));
    rig.set(Switch::Instance, true);
    for seq in [1100, 1200] {
        assert!(!rig.passes(i30k(segment(true, seq, 60, 100))));
    }
    assert!(rig.passes(i30k(segment(false, 70, 1100, 50))));
    // A bare acknowledgement passes and raises the highest one seen.
    assert!(rig.passes(i30k(segment(true, 1100, 90, 0))));
    let sent = rig.set(Switch::Instance, false);
    assert_eq!(seqs(&sent), [1100, 1200]);
    for packet in &sent {
        // The sequence number stays; the acknowledgement is the highest seen.
        assert_eq!(numbers(packet).1, 90);
        assert!(packet.recalculate);
        assert_checksums(packet);
        assert_eq!(packet.raw.addr, addr(true));
    }
    assert_eq!(rig.held(), 0);
    assert!(rig.passes(i30k(segment(true, 1300, 90, 100))));
}

#[test]
fn held_segments_are_kept_once_and_the_longest_wins() {
    let mut rig = instance();
    rig.set(Switch::Instance, true);
    for (seq, length) in [(1000, 100), (1000, 100), (1000, 50), (1100, 100)] {
        rig.packet(i30k(segment(true, seq, 5, length)));
    }
    assert_eq!(rig.held(), 2);
    // A longer retransmission covers both.
    rig.packet(i30k(segment(true, 1000, 5, 300)));
    assert_eq!(rig.held(), 1);
    // One that starts earlier but ends inside does not cover it.
    rig.packet(i30k(segment(true, 900, 5, 200)));
    let sent = rig.set(Switch::Instance, false);
    assert_eq!(seqs(&sent), [1000, 900]);
    assert_eq!(sent[0].raw.data.len(), 40 + 300);
}

#[test]
fn covering_works_across_sequence_wraparound() {
    let mut rig = instance();
    rig.set(Switch::Instance, true);
    let start = u32::MAX - 49;
    rig.packet(i30k(segment(true, start, 5, 100)));
    rig.packet(i30k(segment(true, 50, 5, 100)));
    assert_eq!(rig.held(), 2);
    rig.packet(i30k(segment(true, start, 5, 200)));
    assert_eq!(rig.held(), 1);
}

#[test]
fn instance_replay_skips_closing_segments() {
    let mut rig = instance();
    rig.set(Switch::Instance, true);
    rig.packet(i30k(segment(true, 1000, 5, 100)));
    rig.packet(i30k(with_flags(segment(true, 1100, 5, 100), FIN | ACK)));
    rig.packet(i30k(with_flags(segment(true, 1200, 5, 100), RST)));
    assert_eq!(seqs(&rig.set(Switch::Instance, false)), [1000]);
    assert!(rig.saw(|event| matches!(
        event,
        Event::Replayed {
            sent: 1,
            dropped: 2,
            ..
        }
    )));
}

#[test]
fn instance_without_buffering_drops() {
    let mut rig = instance();
    rig.command(Command::SetOption(ModuleOption::InstanceBuffer, false));
    rig.set(Switch::Instance, true);
    rig.packet(i30k(segment(true, 1000, 5, 100)));
    assert!(rig.set(Switch::Instance, false).is_empty());
    assert_eq!(rig.held(), 0);
}

#[test]
fn disabling_replays_what_is_held() {
    let mut rig = instance();
    rig.set(Switch::Instance, true);
    rig.packet(i30k(segment(true, 1000, 5, 100)));
    let sent = rig.command(Command::Enable(ModuleId::Instance, false));
    assert_eq!(seqs(&sent), [1000]);

    let mut rig = api();
    rig.set(Switch::Api, true);
    rig.packet(i7500(segment(true, 1000, 5, 100)));
    let actions = rig.engine.shutdown(rig.now);
    let sent = actions.iter().filter(|a| matches!(a, Action::Send(_)));
    assert_eq!(sent.count(), 1);
    assert_eq!(rig.held(), 0);
}

/// Holds one full segment and lets it repeat at 200 ms.
fn captured() -> Rig {
    let mut rig = api();
    rig.set(Switch::Api, true);
    assert!(!rig.passes(i7500(segment(true, 1000, 5, 1460))));
    rig.run_to(200);
    assert!(!rig.passes(i7500(segment(true, 1000, 5, 1460))));
    assert!(rig.saw(|event| matches!(event, Event::Captured { .. })));
    assert!(rig.saw(|event| matches!(event, Event::CapacityReached { .. })));
    rig
}

#[test]
fn api_captures_one_message_and_lets_the_rest_through() {
    let mut rig = api();
    rig.set(Switch::Api, true);
    // Without PSH it is not part of the message.
    assert!(rig.passes(i7500(with_flags(segment(true, 900, 5, 100), ACK))));
    assert!(!rig.passes(i7500(segment(true, 1000, 5, 100))));
    rig.run_to(100);
    // Exactly 100 ms is still the same message.
    assert!(!rig.passes(i7500(segment(true, 1100, 5, 100))));
    rig.run_to(201);
    assert!(rig.passes(i7500(segment(true, 1200, 5, 100))));
    assert!(!rig.passes(i7500(segment(true, 1000, 5, 100))));
    assert!(rig.passes(i7500(segment(false, 5, 1000, 100))));
    assert_eq!(seqs(&rig.set(Switch::Api, false)), [1000, 1100]);
}

#[test]
fn api_has_no_time_limit() {
    let mut rig = captured();
    for time in (10_000..=200_000).step_by(10_000) {
        assert!(rig.run_to(time).is_empty());
        assert!(!rig.passes(i7500(segment(true, 1000, 5, 1460))));
    }
    assert!(rig.is_on(Switch::Api));
    assert_eq!(rig.engine.next_deadline(), None);
}

#[test]
fn api_self_disable_can_be_turned_off() {
    let mut rig = captured();
    rig.command(Command::SetOption(ModuleOption::ApiSelfDisable, false));
    rig.run_to(200_000);
    assert!(rig.is_on(Switch::Api));
    rig.packet(i7500(with_flags(segment(true, 3000, 5, 0), RST)));
    assert!(rig.is_on(Switch::Api));
}

#[test]
fn api_releases_when_the_server_resets_the_connection() {
    let mut rig = captured();
    let reset = i7500(with_flags(segment(true, 3000, 5, 0), RST));
    let sent = rig.packet(reset.clone());
    assert_eq!(seqs(&sent), [1000, 3000]);
    assert_eq!(sent[1].raw, reset);
    assert!(rig.saw(|event| matches!(
        event,
        Event::SwitchChanged {
            on: false,
            reason: Reason::ConnectionReset,
            ..
        }
    )));
}

/// Traffic both ways on 30K, last at 20 ms.
fn connected() -> Rig {
    let mut rig = instance();
    rig.packet(tcp_with(30_000, segment(false, 500, 900, 40), 7, &[]));
    rig.run_to(10);
    rig.packet(tcp_with(30_000, segment(true, 900, 540, 60), 80, &[]));
    rig.run_to(20);
    rig.packet(tcp_with(30_000, segment(false, 540, 960, 0), 8, &[]));
    rig
}

#[test]
fn reconnect_resets_both_ends() {
    let mut rig = connected();
    let sent = rig.command(Command::Reconnect);
    assert_eq!(sent.len(), 2);
    for (packet, inbound, seq, id) in [(&sent[0], false, 540, 9), (&sent[1], true, 960, 81)] {
        let data = &packet.raw.data;
        assert_eq!(data.len(), 40);
        assert_eq!(data[..4], [0x45, 0, 0, 40]);
        assert_eq!(u16::from_be_bytes([data[4], data[5]]), id);
        assert_eq!((data[8], data[9]), (128, 6));
        let example = tcp(30_000, segment(inbound, 0, 0, 0)).data;
        assert_eq!(data[12..24], example[12..24], "addresses and ports");
        assert_eq!(numbers(packet), (seq, 0, RST));
        assert_eq!(data[32], 5 << 4);
        assert_eq!(data[34..36], [0x12, 0x34], "window");
        assert_checksums(packet);
        assert!(packet.recalculate);
        assert_eq!(packet.raw.addr, addr(inbound));
    }
    assert!(rig.saw(|event| matches!(event, Event::Reconnected { .. })));

    // It shows as active for 150 ms.
    let active = |rig: &Rig| rig.engine.snapshot().modules[0].active_since.is_some();
    assert!(active(&rig));
    rig.run_to(170);
    assert!(!active(&rig));
}

#[test]
fn reconnect_skips_what_it_cannot_reset() {
    // No traffic for 10 s.
    let mut rig = connected();
    rig.run_to(10_020);
    assert!(rig.command(Command::Reconnect).is_empty());

    // Data in one direction only.
    let mut rig = instance();
    rig.packet(i30k(segment(false, 500, 900, 40)));
    assert!(rig.command(Command::Reconnect).is_empty());
    assert!(rig.saw(|event| matches!(
        event,
        Event::ReconnectSkipped {
            problem: ReconnectProblem::NoRecentData,
            ..
        }
    )));

    // IPv6.
    let mut rig = instance();
    for inbound in [false, true] {
        let raw = tcp6(30_000, segment(inbound, 500, 900, 40), false);
        assert!(rig.passes(raw));
    }
    assert!(rig.command(Command::Reconnect).is_empty());
    assert!(rig.saw(|event| matches!(
        event,
        Event::ReconnectSkipped {
            problem: ReconnectProblem::Ipv6,
            ..
        }
    )));

    // Not enabled.
    let mut rig = Rig::new(ProviderId::Tcp30k, &[ModuleId::Instance]);
    rig.command(Command::Reconnect);
    assert!(rig.saw(|event| *event == Event::CommandIgnored(Command::Reconnect)));
}

#[test]
fn ipv6_segments_are_held_and_replayed() {
    for extension in [false, true] {
        let mut rig = instance();
        rig.packet(tcp6(30_000, segment(true, 1000, 70, 0), extension));
        rig.set(Switch::Instance, true);
        assert!(!rig.passes(tcp6(30_000, segment(true, 1000, 60, 101), extension)));
        let sent = rig.set(Switch::Instance, false);
        assert_eq!(sent.len(), 1);
        let start = if extension { 48 } else { 40 };
        assert_eq!(be32(&sent[0].raw.data, start + 4), 1000);
        assert_eq!(be32(&sent[0].raw.data, start + 8), 70);
        if !extension {
            assert_checksums(&sent[0]);
        }
    }
}

#[test]
fn a_new_instance_is_announced() {
    for (text, expected) in [
        (&b"\x01\x02DESTINY2_live"[..], true),
        (b"12DESTINY", true),
        (b"somebody DESTINY2", false),
        (b"DESTIN Y", false),
        (b"", false),
    ] {
        let mut rig = instance();
        let raw = tcp_with(30_000, segment(true, 1, 1, 0), 1, text);
        assert!(rig.passes(raw));
        let seen = rig.saw(|event| matches!(event, Event::NewInstance { .. }));
        assert_eq!(seen, expected, "{text:?}");
    }
}

#[test]
fn truncated_and_damaged_packets_pass_unchanged() {
    let udp_packet = udp(PEER, 3074, true, &message(5000, 60));
    let tcp_packet = i30k(segment(true, 1000, 5, 60));
    let v6 = tcp6(30_000, segment(true, 1000, 5, 60), true);
    for (provider, module, switch, raw) in [
        (
            ProviderId::Xbox3074,
            ModuleId::Pve,
            Switch::PveInbound,
            udp_packet,
        ),
        (
            ProviderId::Tcp30k,
            ModuleId::Instance,
            Switch::Instance,
            tcp_packet,
        ),
        (ProviderId::Tcp30k, ModuleId::Instance, Switch::Instance, v6),
    ] {
        let mut rig = Rig::new(provider, &[module]);
        rig.set(switch, true);
        assert!(!rig.passes(raw.clone()));
        for length in 0..raw.data.len() {
            let mut cut = raw.clone();
            cut.data.truncate(length);
            assert!(rig.passes(cut), "{provider:?} cut to {length}");
        }
        let cuts = u64::try_from(raw.data.len()).unwrap();
        assert_eq!(rig.engine.snapshot().counters.unparsed_packets, cuts);

        // Any damage: never a panic, and never lost without being counted.
        let mut random: u32 = 12345;
        for _ in 0..3_000 {
            let mut bad = raw.clone();
            for _ in 0..3 {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = usize::try_from(random >> 8).unwrap() % bad.data.len().min(80);
                bad.data[at] = random.to_be_bytes()[0];
            }
            let blocked = rig.engine.snapshot().counters.blocked_packets;
            let sent = rig.packet(bad).len();
            let blocked = rig.engine.snapshot().counters.blocked_packets - blocked;
            assert!(sent >= 1 || blocked == 1);
        }
    }
}

#[test]
fn other_protocols_and_later_fragments_pass() {
    let mut rig = instance();
    rig.set(Switch::Instance, true);
    let mut fragment = i30k(segment(true, 1000, 5, 60));
    fragment.data[7] = 1;
    assert!(rig.passes(fragment));
    assert!(rig.passes(udp(PEER, 30_000, true, &[0; 60])));
    assert_eq!(rig.engine.snapshot().counters.unparsed_packets, 2);
}

#[test]
fn commands_for_other_providers_or_disabled_modules_are_ignored() {
    let mut rig = Rig::new(ProviderId::Tcp7500, &[]);
    for command in [
        Command::Set(Switch::Api, true),
        Command::Set(Switch::Solo, true),
        Command::Enable(ModuleId::Pve, true),
    ] {
        rig.command(command);
        assert!(rig.saw(|event| *event == Event::CommandIgnored(command)));
    }
    assert!(!rig.engine.wants_capture());
}

#[test]
fn toggle_flips_a_switch() {
    let mut rig = api();
    rig.command(Command::Toggle(Switch::Api));
    assert!(rig.is_on(Switch::Api));
    rig.command(Command::Toggle(Switch::Api));
    assert!(!rig.is_on(Switch::Api));
}

#[test]
fn idle_connections_are_forgotten_but_held_packets_are_not() {
    let mut rig = instance();
    rig.packet(i30k(segment(true, 1000, 5, 100)));
    assert_eq!(rig.engine.snapshot().connections, 1);
    rig.run_to(21_000);
    assert_eq!(rig.engine.snapshot().connections, 0);

    rig.set(Switch::Instance, true);
    rig.packet(i30k(segment(true, 1100, 5, 100)));
    rig.run_to(3_600_000);
    assert_eq!(rig.held(), 1);
    assert_eq!(rig.set(Switch::Instance, false).len(), 1);
}

#[test]
fn filters_match_the_port_ranges() {
    for provider in ProviderId::ALL {
        let filter = provider.filter();
        let ports = provider.ports();
        assert!(filter.contains(&ports.start().to_string()));
        assert!(filter.contains(&ports.end().to_string()));
        let protocol = if provider.is_tcp() { "tcp" } else { "udp" };
        assert!(filter.starts_with(protocol));
        assert!(filter.contains("remotePort"));
    }
}

#[test]
fn a_replay_never_lowers_an_acknowledgement() {
    // Held from the first packet on, so no number has been seen yet.
    let mut rig = instance();
    rig.set(Switch::Instance, true);
    rig.packet(i30k(segment(true, 1000, 70, 100)));
    let sent = rig.set(Switch::Instance, false);
    assert_eq!(numbers(&sent[0]).1, 70);
    assert_checksums(&sent[0]);

    // The held segment acknowledges more than the last one that passed, also
    // across the wraparound.
    for (passed, held) in [(70, 500), (u32::MAX - 10, 20)] {
        let mut rig = instance();
        rig.packet(i30k(segment(true, 1000, passed, 100)));
        rig.set(Switch::Instance, true);
        rig.packet(i30k(segment(true, 1100, held, 100)));
        let sent = rig.set(Switch::Instance, false);
        assert_eq!(numbers(&sent[0]).1, held);
    }
}
