//! Fixed-seed randomized tests of the packet engine.
//!
//! These do not check particular rules. They check that no input, command
//! sequence or timer combination can leave the engine holding packets once
//! everything is off, that malformed packets always pass through, and that
//! held TCP data is replayed in order without gaps or changes.

mod common;

use std::time::Duration;

use common::*;
use limiter_core::*;

/// A small linear congruential generator. Fixed seeds make failures repeatable.
struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        u32::try_from(self.0 >> 32).unwrap()
    }

    fn below(&mut self, limit: u32) -> u32 {
        self.next() % limit
    }

    fn byte(&mut self) -> u8 {
        u8::try_from(self.next() >> 24).unwrap()
    }

    fn flag(&mut self) -> bool {
        self.next() & 1 == 1
    }
}

/// Every switch, in the same order as the core enum.
const ALL_SWITCHES: [Switch; 26] = [
    Switch::PveInbound,
    Switch::PveOutbound,
    Switch::PveSlowInbound,
    Switch::PveSlowOutbound,
    Switch::PvpInbound,
    Switch::PvpOutbound,
    Switch::Revive,
    Switch::Solo,
    Switch::Instance,
    Switch::Api,
    Switch::Perma,
    Switch::Motes,
    Switch::PveAltInbound,
    Switch::PveAltOutbound,
    Switch::PvpAltInbound,
    Switch::PvpAltOutbound,
    Switch::RateLimit,
    Switch::Slow30k,
    Switch::Infinite30k,
    Switch::Ron30k,
    Switch::AutoJoin,
    Switch::LoadHold,
    Switch::SizeFilter3074,
    Switch::SizeFilter27k,
    Switch::SizeFilter30k,
    Switch::SizeFilter7500,
];

const ALL_OPTIONS: [ModuleOption; 8] = [
    ModuleOption::PveBuffer,
    ModuleOption::PveAutoResync,
    ModuleOption::PvpBuffer,
    ModuleOption::PvpAutoResync,
    ModuleOption::InstanceBuffer,
    ModuleOption::ApiBuffer,
    ModuleOption::ApiSelfDisable,
    ModuleOption::LoadKeepalives,
];

fn modules_of(provider: ProviderId) -> Vec<ModuleId> {
    ModuleId::ALL
        .into_iter()
        .filter(|module| module.provider() == provider)
        .collect()
}

fn switches_of(provider: ProviderId) -> Vec<Switch> {
    ALL_SWITCHES
        .into_iter()
        .filter(|switch| switch.module().provider() == provider)
        .collect()
}

fn options_of(provider: ProviderId) -> Vec<ModuleOption> {
    ALL_OPTIONS
        .into_iter()
        .filter(|option| option.module().provider() == provider)
        .collect()
}

fn random_payload(rng: &mut Lcg, length: usize) -> Vec<u8> {
    let mut payload = vec![0u8; length];
    for byte in &mut payload {
        *byte = rng.byte();
    }
    payload
}

fn random_port(rng: &mut Lcg, provider: ProviderId) -> u16 {
    let ports = provider.ports();
    let span = u32::from(*ports.end() - *ports.start()) + 1;
    ports.start() + u16::try_from(rng.below(span)).unwrap()
}

fn random_packet(rng: &mut Lcg, provider: ProviderId, length: usize) -> RawPacket {
    let inbound = rng.flag();
    let port = random_port(rng, provider);
    let payload = random_payload(rng, length);
    if provider.is_tcp() {
        let seq = rng.next();
        let ack = rng.next();
        let flags = match rng.below(8) {
            0 => ACK,
            1 => SYN,
            2 => FIN | ACK,
            3 => RST,
            4 => 0,
            _ => PSH | ACK,
        };
        let segment = Segment {
            inbound,
            seq,
            ack,
            flags,
            length: payload.len(),
        };
        if rng.below(4) == 0 {
            tcp6(port, segment, rng.flag())
        } else {
            tcp_with(
                port,
                segment,
                u16::try_from(rng.next() & 0xFFFF).unwrap(),
                &payload,
            )
        }
    } else {
        udp(PEER, port, inbound, &payload)
    }
}

fn random_config(rng: &mut Lcg, provider: ProviderId) -> Config {
    let duration = |rng: &mut Lcg| match rng.below(8) {
        0 => ms(1),
        1 => ms(10),
        2 => ms(100),
        3 => ms(500),
        4 => Duration::from_secs(1),
        5 => Duration::from_secs(3),
        6 => Duration::from_secs(20),
        _ => Duration::from_secs(86_400),
    };
    let optional = |rng: &mut Lcg| rng.flag().then(|| duration(rng));
    let near = |rng: &mut Lcg| {
        (rng.below(3) != 0).then(|| NearSize {
            size: rng.below(1600),
            tolerance: rng.below(64),
        })
    };
    let filter = |rng: &mut Lcg| {
        let min = rng.below(2000);
        Config::SizeFilter {
            provider,
            min,
            max: min + rng.below(2000),
            invert: rng.flag(),
            delay_min: duration(rng),
            delay_max: duration(rng),
        }
    };
    if rng.below(5) == 0 {
        return filter(rng);
    }
    match provider {
        ProviderId::Xbox3074 => Config::Slow3074 {
            inbound: duration(rng),
            outbound: duration(rng),
        },
        ProviderId::Players27k => filter(rng),
        ProviderId::Tcp30k => match rng.below(5) {
            0 => Config::Instance {
                auto_untick: optional(rng),
            },
            1 => Config::RateLimit {
                bytes_per_second: [1, 100, 125_000, 1_000_000][rng.below(4) as usize],
            },
            2 => Config::Slow30k {
                delay: duration(rng),
            },
            3 => Config::LoadHold {
                delay: duration(rng),
            },
            _ => Config::AutoJoin {
                start: near(rng),
                end: near(rng),
                untick_delay: duration(rng),
            },
        },
        ProviderId::Tcp7500 => match rng.below(2) {
            0 => Config::Api {
                auto_untick: optional(rng),
            },
            _ => filter(rng),
        },
    }
}

fn check_all_off(rig: &mut Rig, provider: ProviderId) {
    assert_eq!(rig.held(), 0, "{provider:?}");
    assert!(!rig.engine.wants_capture(), "{provider:?}");
    assert_eq!(rig.engine.next_deadline(), None, "{provider:?}");
    let snapshot = rig.engine.snapshot();
    for module in &snapshot.modules {
        assert!(!module.enabled, "{provider:?} {module:?}");
        assert!(
            module.switches.iter().all(|(_, on)| !on),
            "{provider:?} {module:?}"
        );
        assert_eq!(module.held, 0, "{provider:?} {module:?}");
    }
    let mut rng = Lcg::new(0xC0FF_EE00 ^ u64::from(provider as u8));
    for _ in 0..10 {
        let packet = random_packet(&mut rng, provider, 60);
        assert!(rig.passes(packet), "{provider:?}");
        assert_eq!(rig.held(), 0, "{provider:?}");
    }
}

#[test]
fn random_unparsable_packets_always_pass_unchanged() {
    assert_eq!(ALL_SWITCHES.len(), ModuleId::ALL.len() + 5);
    for provider in ProviderId::ALL {
        let mut rig = Rig::new(provider, &modules_of(provider));
        for switch in switches_of(provider) {
            rig.set(switch, true);
        }
        let mut rng = Lcg::new(0x1234_5678_9ABC_DEF0 ^ u64::from(provider as u8));
        for step in 0..1000 {
            let length = usize::try_from(rng.below(65)).unwrap();
            let mut data = random_payload(&mut rng, length);
            if let Some(first) = data.first_mut() {
                // Version 3 is neither IPv4 nor IPv6, so it can never parse.
                *first = (*first & 0x0F) | 0x30;
            }
            let raw = RawPacket {
                data,
                addr: addr(rng.flag()),
            };
            assert!(rig.passes(raw), "{provider:?} step {step} len {length}");
            assert_eq!(rig.held(), 0, "{provider:?} step {step}");
        }
        let counters = rig.engine.snapshot().counters;
        assert_eq!(counters.unparsed_packets, 1000, "{provider:?}");
        assert_eq!(
            counters.inbound_packets + counters.outbound_packets,
            0,
            "{provider:?}"
        );
    }
}

#[test]
fn random_bytes_never_panic_or_vanish() {
    for provider in ProviderId::ALL {
        let mut rig = Rig::new(provider, &modules_of(provider));
        for switch in switches_of(provider) {
            rig.set(switch, true);
        }
        let mut rng = Lcg::new(0xDEAD_BEEF_CAFE_F00D ^ u64::from(provider as u8));
        for step in 0..2000 {
            let length = usize::try_from(rng.below(101)).unwrap();
            let raw = RawPacket {
                data: random_payload(&mut rng, length),
                addr: addr(rng.flag()),
            };
            let before = rig.engine.snapshot().counters;
            let sent = rig.packet(raw.clone());
            let after = rig.engine.snapshot().counters;
            let unparsed = after.unparsed_packets - before.unparsed_packets;
            let parsed = (after.inbound_packets + after.outbound_packets)
                - (before.inbound_packets + before.outbound_packets);
            assert_eq!(parsed + unparsed, 1, "{provider:?} step {step}");
            if unparsed == 1 {
                assert_eq!(sent.len(), 1, "{provider:?} step {step}");
                assert_eq!(sent[0].raw, raw, "{provider:?} step {step}");
            }
        }
    }
}

#[test]
fn all_modules_enabled_with_switches_off_pass_packets_unchanged() {
    let special = [
        0, 1, 4, 42, 73, 99, 100, 128, 233, 500, 1166, 1258, 1300, 1460,
    ];
    for provider in ProviderId::ALL {
        let mut rig = Rig::new(provider, &modules_of(provider));
        // All switches start out off. Setting them off again must not change
        // that.
        for switch in switches_of(provider) {
            assert!(!rig.is_on(switch), "{provider:?} {switch:?}");
            assert!(rig.set(switch, false).is_empty(), "{provider:?} {switch:?}");
            assert!(!rig.is_on(switch), "{provider:?} {switch:?}");
        }
        let mut rng = Lcg::new(0x0BAD_F00D_1234_5678 ^ u64::from(provider as u8));
        for step in 0..400 {
            let length = match rng.below(6) {
                0 => special[usize::try_from(rng.below(special.len() as u32)).unwrap()],
                1 => 9000,
                _ => usize::try_from(rng.below(600)).unwrap(),
            };
            let raw = random_packet(&mut rng, provider, length);
            let before = rig.engine.snapshot().counters;
            assert!(rig.passes(raw), "{provider:?} step {step} len {length}");
            let after = rig.engine.snapshot().counters;
            assert_eq!(after.unparsed_packets, before.unparsed_packets);
            assert_eq!(
                (after.inbound_packets + after.outbound_packets)
                    - (before.inbound_packets + before.outbound_packets),
                1,
                "{provider:?} step {step}"
            );
            assert_eq!(rig.held(), 0, "{provider:?} step {step}");
            assert_eq!(rig.engine.next_deadline(), None, "{provider:?} step {step}");
        }
    }
}

#[test]
fn random_commands_then_everything_off_holds_nothing() {
    for provider in ProviderId::ALL {
        let modules = modules_of(provider);
        let switches = switches_of(provider);
        let options = options_of(provider);
        let mut rig = Rig::new(provider, &modules);
        let mut rng = Lcg::new(0xFEED_FACE_5A5A_A5A5 ^ u64::from(provider as u8));
        let mut now_ms = 0u64;
        for _ in 0..250 {
            match rng.below(12) {
                0 => {
                    let module = modules[usize::try_from(rng.below(modules.len() as u32)).unwrap()];
                    rig.command(Command::Enable(module, rng.flag()));
                }
                1 | 2 => {
                    let switch =
                        switches[usize::try_from(rng.below(switches.len() as u32)).unwrap()];
                    rig.set(switch, rng.flag());
                }
                3 => {
                    let switch =
                        switches[usize::try_from(rng.below(switches.len() as u32)).unwrap()];
                    rig.command(Command::Toggle(switch));
                }
                4 => {
                    if !options.is_empty() {
                        let option =
                            options[usize::try_from(rng.below(options.len() as u32)).unwrap()];
                        rig.command(Command::SetOption(option, rng.flag()));
                    }
                }
                5 | 6 => {
                    let config = random_config(&mut rng, provider);
                    rig.command(Command::Configure(config));
                }
                7 => {
                    let inbound = match rng.below(3) {
                        0 => None,
                        1 => Some(true),
                        _ => Some(false),
                    };
                    rig.command(Command::Flush { provider, inbound });
                }
                8 => {
                    let command = if provider == ProviderId::Tcp7500 {
                        Command::Reset7500
                    } else {
                        Command::Reconnect
                    };
                    rig.command(command);
                }
                9 | 10 => {
                    let length = usize::try_from(rng.below(400)).unwrap();
                    let packet = random_packet(&mut rng, provider, length);
                    rig.packet(packet);
                }
                _ => {
                    now_ms += u64::from(rng.below(300));
                    rig.run_to(now_ms);
                }
            }
            if rng.below(50) == 0 {
                now_ms += u64::from(rng.below(1000));
                rig.run_to(now_ms);
            }
        }

        // Turning everything off from whatever state the random phase left.
        for switch in &switches {
            rig.set(*switch, false);
        }
        for module in &modules {
            rig.command(Command::Enable(*module, false));
        }
        rig.shutdown();
        check_all_off(&mut rig, provider);

        // The same, with every module and switch explicitly on and a packet
        // that is likely to be held before everything is turned off.
        for module in &modules {
            rig.command(Command::Enable(*module, true));
        }
        for switch in &switches {
            rig.set(*switch, true);
        }
        let packet = random_packet(&mut rng, provider, 500);
        rig.packet(packet);
        now_ms += 50;
        rig.run_to(now_ms);
        for switch in &switches {
            rig.set(*switch, false);
        }
        for module in &modules {
            rig.command(Command::Enable(*module, false));
        }
        rig.shutdown();
        check_all_off(&mut rig, provider);
    }
}

#[derive(Debug, Clone, Copy)]
enum Release {
    SwitchOff,
    Disable,
    Shutdown,
}

/// The payload starts with the segment's number so a mixed-up replay is easy
/// to see, followed by deterministic bytes.
fn marked_payload(index: u8, length: usize) -> Vec<u8> {
    (0..length)
        .map(|at| {
            u8::try_from(at)
                .unwrap()
                .wrapping_mul(7)
                .wrapping_add(index)
        })
        .collect()
}

/// One of the segments held in the replay tests.
struct HeldSegment {
    seq: u32,
    payload: Vec<u8>,
    raw: RawPacket,
}

/// Builds `count` consecutive inbound 30K segments starting at 10,000. Each
/// has its own payload bytes, so a reordered or truncated replay shows up.
fn consecutive_segments(count: usize) -> (u32, u32, Vec<HeldSegment>) {
    const BASE: u32 = 10_000;
    let mut segments = Vec::new();
    let mut seq = BASE;
    for index in 0..count {
        let length = 40 + index * 5;
        let payload = marked_payload(u8::try_from(index).unwrap(), length);
        let raw = tcp_with(
            30_000,
            Segment {
                inbound: true,
                seq,
                ack: 500,
                flags: DATA,
                length,
            },
            u16::try_from(index + 1).unwrap(),
            &payload,
        );
        segments.push(HeldSegment { seq, payload, raw });
        seq += u32::try_from(length).unwrap();
    }
    (BASE, seq, segments)
}

fn release(rig: &mut Rig, mode: Release) -> Vec<OutPacket> {
    match mode {
        Release::SwitchOff => rig.set(Switch::Instance, false),
        Release::Disable => rig.command(Command::Enable(ModuleId::Instance, false)),
        Release::Shutdown => rig.shutdown(),
    }
}

#[test]
fn held_tcp_data_replays_in_order_with_no_gaps_or_changes() {
    const COUNT: usize = 24;
    for mode in [Release::SwitchOff, Release::Disable, Release::Shutdown] {
        let mut rig = Rig::new(ProviderId::Tcp30k, &[ModuleId::Instance]);
        rig.set(Switch::Instance, true);
        let (base, end, segments) = consecutive_segments(COUNT);
        for (at, held) in segments.iter().enumerate() {
            let seq = held.seq;
            assert!(
                rig.packet(held.raw.clone()).is_empty(),
                "{mode:?} seq {seq}"
            );
            assert_eq!(rig.held(), at + 1, "{mode:?} seq {seq}");
        }

        let sent = release(&mut rig, mode);
        assert_eq!(sent.len(), COUNT, "{mode:?}");
        assert_eq!(rig.held(), 0, "{mode:?}");

        let mut expected_seq = base;
        for (at, packet) in sent.iter().enumerate() {
            let (seq, ack, flags) = numbers(packet);
            let payload = &segments[at].payload;
            assert_eq!(seq, expected_seq, "{mode:?} segment {at}");
            assert_eq!(ack, 500, "{mode:?} segment {at}");
            assert_eq!(flags, DATA, "{mode:?} segment {at}");
            assert_eq!(packet.raw.addr, addr(true), "{mode:?} segment {at}");
            let data = &packet.raw.data;
            assert_eq!(data.len(), 40 + payload.len(), "{mode:?} segment {at}");
            assert_eq!(&data[40..], &payload[..], "{mode:?} segment {at}");
            assert!(packet.recalculate, "{mode:?} segment {at}");
            assert_checksums(packet);
            expected_seq += u32::try_from(payload.len()).unwrap();
        }
        assert_eq!(expected_seq, end, "{mode:?}");

        // Afterwards a new segment goes straight through as usual.
        let next = tcp(30_000, segment(true, end, 500, 60));
        assert!(rig.passes(next), "{mode:?}");
    }
}

#[test]
fn held_tcp_data_arriving_out_of_order_is_replayed_complete_and_unchanged() {
    const COUNT: usize = 24;
    for mode in [Release::SwitchOff, Release::Disable, Release::Shutdown] {
        let mut rig = Rig::new(ProviderId::Tcp30k, &[ModuleId::Instance]);
        rig.set(Switch::Instance, true);
        let (base, end, segments) = consecutive_segments(COUNT);
        let mut order: Vec<usize> = (0..COUNT).collect();
        let mut rng = Lcg::new(0x5EED_1234_5678_9ABC);
        for at in (1..COUNT).rev() {
            let swap = usize::try_from(rng.below(u32::try_from(at + 1).unwrap())).unwrap();
            order.swap(at, swap);
        }
        for (held, &index) in order.iter().enumerate() {
            let segment = &segments[index];
            let seq = segment.seq;
            assert!(
                rig.packet(segment.raw.clone()).is_empty(),
                "{mode:?} seq {seq}"
            );
            assert_eq!(rig.held(), held + 1, "{mode:?} seq {seq}");
        }

        let sent = release(&mut rig, mode);
        assert_eq!(rig.held(), 0, "{mode:?}");
        // Every held segment comes back once, with its own sequence number and
        // payload, and together they cover the whole range without a gap.
        let mut replayed = Vec::new();
        for packet in &sent {
            let (seq, ack, flags) = numbers(packet);
            let segment = segments
                .iter()
                .find(|held| held.seq == seq)
                .unwrap_or_else(|| panic!("{mode:?} unexpected seq {seq}"));
            let payload = &segment.payload;
            assert_eq!(ack, 500, "{mode:?} seq {seq}");
            assert_eq!(flags, DATA, "{mode:?} seq {seq}");
            assert_eq!(packet.raw.addr, addr(true), "{mode:?} seq {seq}");
            let data = &packet.raw.data;
            assert_eq!(data.len(), 40 + payload.len(), "{mode:?} seq {seq}");
            assert_eq!(&data[40..], &payload[..], "{mode:?} seq {seq}");
            assert!(packet.recalculate, "{mode:?} seq {seq}");
            assert_checksums(packet);
            replayed.push(seq);
        }
        replayed.sort_unstable();
        replayed.dedup();
        assert_eq!(replayed.len(), COUNT, "{mode:?}");
        assert_eq!(replayed.first(), Some(&base), "{mode:?}");
        let mut seen = base;
        for seq in &replayed {
            assert_eq!(*seq, seen, "{mode:?}");
            let segment = segments.iter().find(|held| held.seq == *seq).unwrap();
            seen += u32::try_from(segment.payload.len()).unwrap();
        }
        assert_eq!(seen, end, "{mode:?}");
    }
}

/// The worker only looks at copies while `needs_divert` is false. Then no packet may
/// be touched, nothing else may be sent, and only a command that announced it may
/// change that.
#[test]
fn nothing_is_touched_while_packets_need_not_wait() {
    fn pick<T: Copy>(rng: &mut Lcg, from: &[T]) -> T {
        from[usize::try_from(rng.below(u32::try_from(from.len()).unwrap())).unwrap()]
    }
    for provider in ProviderId::ALL {
        let (modules, switches) = (modules_of(provider), switches_of(provider));
        let options = options_of(provider);
        let (mut watched, mut diverted) = (0, 0);
        for seed in 0..40 {
            let mut rng = Lcg::new(0x5EED_0000 + seed * 7919 + u64::from(provider as u8));
            let mut rig = Rig::new(provider, &modules);
            for step in 0..600 {
                let name = format!("{provider:?} seed {seed} step {step}");
                let idle = !rig.engine.needs_divert();
                // Mostly off, so that it often gets idle.
                let command = match rng.below(40) {
                    0 => Some(Command::Set(pick(&mut rng, &switches), true)),
                    1 => Some(Command::Toggle(pick(&mut rng, &switches))),
                    2..=7 => Some(Command::Set(pick(&mut rng, &switches), false)),
                    8 => Some(Command::Enable(pick(&mut rng, &modules), false)),
                    9..=11 => Some(Command::Enable(pick(&mut rng, &modules), true)),
                    12 => Some(Command::SetOption(pick(&mut rng, &options), rng.flag())),
                    13 => Some(Command::Configure(random_config(&mut rng, provider))),
                    14 => Some(Command::Flush {
                        provider,
                        inbound: None,
                    }),
                    15 if provider == ProviderId::Tcp30k => Some(Command::Reconnect),
                    15 if provider == ProviderId::Tcp7500 => Some(Command::Reset7500),
                    _ => None,
                };
                if let Some(command) = command {
                    let announced = rig.engine.command_needs_divert(command);
                    let sent = rig.command(command);
                    if idle && !announced {
                        assert!(sent.is_empty(), "{name} {command:?}");
                        assert!(!rig.engine.needs_divert(), "{name} {command:?}");
                    }
                    continue;
                }
                if rng.below(4) == 0 {
                    let time = u64::try_from((rig.now - rig.t0).as_millis()).unwrap();
                    let sent = rig.run_to(time + pick(&mut rng, &[20, 300, 3000, 9000]));
                    assert!(!idle || sent.is_empty(), "{name}");
                    continue;
                }
                let sizes = [0, 42, 73, 128, 136, 233, 718, 1166, 1220, 1258, 1300];
                let length = pick(&mut rng, &sizes);
                let raw = random_packet(&mut rng, provider, length);
                if idle {
                    watched += 1;
                    assert!(rig.passes(raw), "{name}");
                    assert!(!rig.engine.needs_divert(), "{name}");
                } else {
                    diverted += 1;
                    rig.packet(raw);
                }
            }
        }
        assert!(watched > 1000 && diverted > 1000, "{watched} {diverted}");
    }
}

/// Every switch asks for it by itself, except the rate limit, which needs 30K.
#[test]
fn every_switch_makes_packets_wait() {
    for provider in ProviderId::ALL {
        for switch in switches_of(provider) {
            let wanted = switch != Switch::RateLimit;
            let mut rig = Rig::new(provider, &[]);
            let on = Command::Set(switch, true);
            assert!(!rig.engine.command_needs_divert(on), "{switch:?} disabled");
            rig = Rig::new(provider, &modules_of(provider));
            assert!(!rig.engine.needs_divert());
            for command in [on, Command::Toggle(switch)] {
                assert_eq!(rig.engine.command_needs_divert(command), wanted);
            }
            rig.command(on);
            assert_eq!(rig.engine.needs_divert(), wanted, "{switch:?}");
            rig.set(switch, false);
            assert!(!rig.engine.needs_divert(), "{switch:?}");
        }
    }
}

/// A resync may still send a 3074 packet that was dropped before the untick.
#[test]
fn dropped_3074_packets_make_later_ones_wait() {
    let mut rig = Rig::new(ProviderId::Xbox3074, &[ModuleId::Pve]);
    rig.command(Command::SetOption(ModuleOption::PveBuffer, false));
    rig.set(Switch::PveInbound, true);
    rig.packet(udp(PEER, 3074, true, &message(9, 128)));
    rig.set(Switch::PveInbound, false);
    assert_eq!(rig.held(), 0);
    assert!(rig.engine.needs_divert());
    // It is out of the history.
    rig.run_to(7000);
    assert!(!rig.engine.needs_divert());
}
