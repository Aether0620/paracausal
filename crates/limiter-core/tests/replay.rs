//! 7500 with a whole TCP connection around it: a server that sends again with growing
//! timeouts, a network that loses packets, and the TCP stack of this PC.

mod common;

use std::collections::BTreeMap;

use common::*;
use limiter_core::*;

const SEGMENT: u64 = 1460;
/// What the game's side can take ahead of the first missing byte.
const WINDOW: u64 = 65_535;
const ONE_WAY: u64 = 20;
const FIRST_TIMEOUT: u64 = 250;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % n
    }

    fn between(&mut self, low: u64, high: u64) -> u64 {
        low + self.below(high - low + 1)
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

fn to_usize(value: u64) -> usize {
    usize::try_from(value).unwrap()
}

/// The sequence number of a byte, which can wrap around.
fn number(first: u32, offset: u64) -> u32 {
    first.wrapping_add(u32::try_from(offset).unwrap())
}

/// One connection. Places in the two streams are counted from 0.
struct Link {
    peer: [u8; 4],
    local_port: u16,
    /// The first sequence numbers of the server and of the game.
    first: u32,
    game_first: u32,

    // The server.
    stream: Vec<u8>,
    /// Ends of messages, and whether they are marked with PSH.
    messages: BTreeMap<u64, bool>,
    acknowledged: u64,
    next: u64,
    timeout: u64,
    again_at: Option<u64>,
    /// After a timeout, everything up to here is sent again.
    recover: u64,
    repeats: u32,
    /// Bytes from the game.
    heard: u64,

    // This PC.
    /// What reached it, before the engine.
    arrived: Vec<bool>,
    /// What reached the game's TCP stack, and how much of it the game can read.
    received: Vec<bool>,
    readable: u64,
    asked: u64,
    /// Segments that a real stack throws away.
    refused: u32,
}

impl Link {
    fn new(peer: [u8; 4], local_port: u16, first: u32, game_first: u32) -> Self {
        Self {
            peer,
            local_port,
            first,
            game_first,
            stream: Vec::new(),
            messages: BTreeMap::new(),
            acknowledged: 0,
            next: 0,
            timeout: FIRST_TIMEOUT,
            again_at: None,
            recover: 0,
            repeats: 0,
            heard: 0,
            arrived: Vec::new(),
            received: Vec::new(),
            readable: 0,
            asked: 0,
            refused: 0,
        }
    }

    fn end(&self) -> u64 {
        self.stream.len() as u64
    }

    /// How much has reached this PC without a gap.
    fn complete(&self) -> u64 {
        let gap = self.arrived.iter().position(|there| !there);
        gap.map_or(self.end(), |gap| gap as u64)
    }

    fn packet(&self, inbound: bool, from: u64, to: u64, flags: u8) -> RawPacket {
        let (seq, ack) = if inbound {
            (
                number(self.first, from),
                number(self.game_first, self.heard),
            )
        } else {
            let ack = number(self.first, self.readable);
            (number(self.game_first, from), ack)
        };
        let fill = if inbound {
            self.stream[to_usize(from)..to_usize(to)].to_vec()
        } else {
            vec![1; to_usize(to - from)]
        };
        let part = Segment {
            inbound,
            seq,
            ack,
            flags,
            length: fill.len(),
        };
        tcp_on(self.local_port, self.peer, 7500, part, 1, &fill)
    }

    fn server_packet(&self, from: u64, to: u64) -> RawPacket {
        let mut ends = self.messages.range(from + 1..=to);
        let push = ends.any(|(_, marked)| *marked);
        self.packet(true, from, to, if push { DATA } else { ACK })
    }

    /// The game's TCP stack takes a segment. Returns its acknowledgement.
    fn take(&mut self, packet: &OutPacket) -> RawPacket {
        let (seq, ack, _) = numbers(packet);
        let from = u64::from(seq.wrapping_sub(self.first));
        let data = &packet.raw.data[40..];
        let acks = u64::from(ack.wrapping_sub(self.game_first));
        if packet.recalculate {
            assert_checksums(packet);
        }
        let fits = from + data.len() as u64 <= self.readable + WINDOW;
        // It acknowledges something that was never sent, or there is no room.
        if acks > self.asked || !fits {
            self.refused += 1;
        } else {
            for (at, byte) in (to_usize(from)..).zip(data) {
                assert_eq!(*byte, self.stream[at], "changed data");
                self.received[at] = true;
            }
            while self.received.get(to_usize(self.readable)) == Some(&true) {
                self.readable += 1;
            }
        }
        self.packet(false, self.asked, self.asked, ACK)
    }
}

enum Coming {
    ToPc(usize, RawPacket),
    /// Acknowledged, and how much the game has sent.
    ToServer(usize, u64, u64),
}

struct Net {
    rig: Rig,
    rng: Rng,
    links: Vec<Link>,
    coming: BTreeMap<(u64, u64), Coming>,
    number: u64,
    time: u64,
    /// In percent.
    loss: u64,
    /// What the server had to send again, and its longest wait for an acknowledgement.
    resent: u64,
    longest_timeout: u64,
}

impl Net {
    fn new(seed: u64, links: Vec<Link>, loss: u64) -> Self {
        Self {
            rig: Rig::new(ProviderId::Tcp7500, &[ModuleId::Api]),
            rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            links,
            coming: BTreeMap::new(),
            number: 0,
            time: 0,
            loss,
            resent: 0,
            longest_timeout: 0,
        }
    }

    fn add(&mut self, coming: Coming) {
        self.number += 1;
        // Some overtake others.
        let late = if self.rng.chance(5) { 3 } else { 0 };
        let at = self.time + ONE_WAY + late;
        self.coming.insert((at, self.number), coming);
    }

    /// The server sends a message, and the game asks for the next one.
    fn message(&mut self, link: usize, length: u64, marked: bool) {
        let data: Vec<u8> = (0..length).map(|_| self.rng.below(256) as u8).collect();
        let l = &mut self.links[link];
        l.stream.extend(data);
        l.arrived.resize(l.stream.len(), false);
        l.received.resize(l.stream.len(), false);
        l.messages.insert(l.end(), marked);
        let from = l.asked;
        l.asked += 100;
        let request = l.packet(false, from, from + 100, DATA);
        let sent = self.rig.packet(request);
        self.carry(sent);
    }

    /// Brings what the engine sends to where it goes.
    fn carry(&mut self, packets: Vec<OutPacket>) {
        let mut packets = std::collections::VecDeque::from(packets);
        while let Some(packet) = packets.pop_front() {
            let data = &packet.raw.data;
            let inbound = !packet.raw.addr.is_outbound();
            let at = if inbound { 22 } else { 20 };
            let port = u16::from_be_bytes([data[at], data[at + 1]]);
            let find = |l: &Link| l.local_port == port;
            let link = self.links.iter().position(find).unwrap();
            if inbound {
                let answer = self.links[link].take(&packet);
                packets.extend(self.rig.packet(answer));
            } else {
                let (seq, ack, _) = numbers(&packet);
                let l = &self.links[link];
                let acknowledged = u64::from(ack.wrapping_sub(l.first));
                let sent = u64::from(seq.wrapping_sub(l.game_first)) + data.len() as u64 - 40;
                self.add(Coming::ToServer(link, acknowledged, sent));
            }
        }
    }

    fn send(&mut self, link: usize, from: u64, to: u64) {
        let packet = self.links[link].server_packet(from, to);
        if !self.rng.chance(self.loss) {
            self.add(Coming::ToPc(link, packet));
        }
    }

    /// The server sends the first missing bytes again, cut differently.
    fn send_again(&mut self, link: usize) {
        self.resent += 1;
        let length = [SEGMENT, 700, 2 * SEGMENT, 5 * SEGMENT, 1][to_usize(self.rng.below(5))];
        let l = &self.links[link];
        let (from, to) = (l.acknowledged, l.next.min(l.acknowledged + length));
        self.send(link, from, to);
    }

    fn server(&mut self, link: usize) {
        loop {
            let l = &mut self.links[link];
            let end = l.messages.range(l.next + 1..).next();
            let Some(to) = end.map(|(end, _)| (l.next + SEGMENT).min(*end)) else {
                break;
            };
            if to > l.acknowledged + 20 * SEGMENT {
                break;
            }
            let from = std::mem::replace(&mut l.next, to);
            l.again_at.get_or_insert(self.time + l.timeout);
            self.send(link, from, to);
        }
        let l = &mut self.links[link];
        if l.again_at.is_some_and(|at| self.time >= at) {
            l.timeout *= 2;
            self.longest_timeout = self.longest_timeout.max(l.timeout);
            l.again_at = Some(self.time + l.timeout);
            l.recover = l.next;
            self.send_again(link);
        }
    }

    fn heard(&mut self, link: usize, acknowledged: u64, sent: u64) {
        let time = self.time;
        let l = &mut self.links[link];
        l.heard = l.heard.max(sent);
        let again = if acknowledged > l.acknowledged {
            l.acknowledged = acknowledged;
            l.timeout = FIRST_TIMEOUT;
            l.again_at = (l.acknowledged < l.next).then_some(time + FIRST_TIMEOUT);
            l.repeats = 0;
            l.acknowledged < l.recover
        } else {
            l.repeats += 1;
            l.repeats == 3 && l.acknowledged < l.next
        };
        if again {
            self.send_again(link);
        }
    }

    fn run_to(&mut self, time: u64) {
        while self.time < time {
            self.time += 1;
            assert!(self.rig.run_to(self.time).is_empty());
            while let Some(entry) = self.coming.first_entry() {
                if entry.key().0 > self.time {
                    break;
                }
                match entry.remove() {
                    Coming::ToPc(link, packet) => {
                        let l = &mut self.links[link];
                        let from =
                            to_usize(u64::from(be32(&packet.data, 24).wrapping_sub(l.first)));
                        l.arrived[from..from + packet.data.len() - 40].fill(true);
                        let sent = self.rig.packet(packet);
                        self.carry(sent);
                    }
                    Coming::ToServer(link, acknowledged, sent) => {
                        self.heard(link, acknowledged, sent);
                    }
                }
            }
            for link in 0..self.links.len() {
                self.server(link);
            }
        }
    }

    fn tick(&mut self, on: bool) {
        let sent = self.rig.set(Switch::Api, on);
        self.carry(sent);
    }

    /// The game can read everything that has reached this PC, right now.
    fn assert_released(&self, name: &str) {
        for (index, link) in self.links.iter().enumerate() {
            assert_eq!(link.refused, 0, "{name}, connection {index}");
            let (readable, complete) = (link.readable, link.complete());
            assert_eq!(readable, complete, "{name}, connection {index}");
        }
    }

    /// Like 75 Damage: holds for 1.1 to 1.5 s, and again 1 to 2 s later.
    fn rounds(&mut self, count: u64, name: &str) -> u32 {
        let mut held = 0;
        for round in 0..count {
            let name = format!("{name}, round {round}");
            self.tick(true);
            let from = self.time;
            let until = from + self.rng.between(1100, 1500);
            let mut at: Vec<u64> = (0..self.rng.between(1, 5))
                .map(|_| self.rng.between(from, until))
                .collect();
            at.sort_unstable();
            for time in at {
                self.run_to(time);
                self.any_message();
            }
            self.run_to(until);
            held += u32::from(self.rig.held() > 0);
            self.tick(false);
            self.assert_released(&name);
            if self.rng.chance(20) {
                // The next round begins at once.
                continue;
            }
            let next = self.time + self.rng.between(1000, 2000);
            if self.rng.chance(50) {
                self.run_to(self.time + 300);
                self.any_message();
            }
            self.run_to(next);
            self.assert_released(&name);
        }
        held
    }

    fn any_message(&mut self) {
        let link = to_usize(self.rng.below(self.links.len() as u64));
        let most = [300, 3000, 20_000][to_usize(self.rng.below(3))];
        let length = self.rng.between(1, most);
        let marked = self.rng.chance(85);
        self.message(link, length, marked);
    }

    /// Everything arrives in the end.
    fn finish(&mut self, name: &str) {
        self.loss = 0;
        self.run_to(self.time + 20_000);
        for (index, link) in self.links.iter().enumerate() {
            assert_eq!(link.readable, link.end(), "{name}, connection {index}");
        }
        assert_eq!(self.rig.held(), 0, "{name}");
    }
}

#[test]
fn every_byte_held_on_7500_reaches_the_game_at_the_untick() {
    let mut held = 0;
    for seed in 1..=81 {
        let mut links = Vec::new();
        for index in 0..=seed % 3 {
            let index = u8::try_from(index).unwrap();
            // Also from just before the sequence numbers start over.
            let first = [1000, u32::MAX - 9000, 0x8000_0000 - 700][to_usize(seed / 3 % 3)];
            let first = first.wrapping_add(u32::from(index) * 50_000_000);
            let game_first = u32::MAX - 150 + u32::from(index) * 50_000_000 % 77;
            let port = 50_000 + u16::from(index);
            links.push(Link::new([10, 0, 0, index + 1], port, first, game_first));
        }
        let loss = [0, 3, 15][to_usize(seed / 9 % 3)];
        let name = format!("seed {seed}, {} connections, {loss} % lost", links.len());
        let mut net = Net::new(seed, links, loss);
        held += net.rounds(6, &name);
        net.finish(&name);
        let dropped = |e: &Event| matches!(e, Event::Replayed { dropped, .. } if *dropped > 0);
        assert!(!net.rig.saw(dropped), "{name}");
    }
    assert!(held > 350, "{held}: hardly tested");
}

/// Two connections to the same server have their own numbers, which can be close to each
/// other by chance. An acknowledgement of the other one would make the game's TCP stack
/// throw the segment away, until the server sends it again.
#[test]
fn connections_to_the_same_server_keep_their_own_acknowledgements() {
    for seed in 1..=30 {
        let links = vec![
            Link::new(PEER, 50_000, 1000, 5000),
            Link::new(PEER, 50_001, 900_000_000, 1_005_000),
        ];
        let name = format!("seed {seed}");
        let mut net = Net::new(seed, links, 0);
        for link in [0, 1] {
            net.message(link, 500, true);
        }
        net.run_to(300);
        net.rounds(4, &name);
        net.finish(&name);
    }
}

#[test]
fn a_held_segment_that_closes_the_connection_is_sent_too() {
    let mut rig = Rig::new(ProviderId::Tcp7500, &[ModuleId::Api]);
    rig.set(Switch::Api, true);
    let last = Segment {
        flags: DATA | FIN,
        ..segment(true, 1100, 5, 100)
    };
    assert!(rig
        .packet(tcp(7500, segment(true, 1000, 5, 100)))
        .is_empty());
    assert!(rig.packet(tcp(7500, last)).is_empty());
    // One without data is not held. The TCP stack keeps it until the rest is there.
    let bare = Segment {
        flags: FIN | ACK,
        ..segment(true, 1200, 5, 0)
    };
    assert!(rig.passes(tcp(7500, bare)));
    let sent = rig.set(Switch::Api, false);
    let all: Vec<_> = sent.iter().map(numbers).collect();
    assert_eq!(all, [(1000, 5, DATA), (1100, 5, DATA | FIN)]);
}

/// Once the message of one connection is complete, nothing new is held on any.
#[test]
fn a_complete_message_ends_the_hold_for_every_connection() {
    let on = |peer, seq| tcp_on(50_000, peer, 7500, segment(true, seq, 5, 100), 1, &[]);
    let mut rig = Rig::new(ProviderId::Tcp7500, &[ModuleId::Api]);
    rig.set(Switch::Api, true);
    assert!(rig.packet(on(PEER, 1000)).is_empty());
    rig.run_to(50);
    assert!(rig.packet(on(OTHER, 7000)).is_empty());
    rig.run_to(120);
    // 120 ms after the first one here, and 70 ms after the one of the other connection.
    assert!(rig.passes(on(PEER, 1100)));
    assert!(rig.passes(on(OTHER, 7100)));
    assert_eq!(rig.set(Switch::Api, false).len(), 2);
}

/// 75 Damage also holds 3074 upload, from 50 ms before 7500 lets go until 750 ms after
/// the shot. They do not touch each other.
#[test]
fn a_hold_on_3074_does_not_change_the_untick_of_7500() {
    let mut net = Net::new(7, vec![Link::new(PEER, 50_000, 1000, 5000)], 0);
    let mut game = Rig::new(ProviderId::Xbox3074, &[ModuleId::Pve]);
    net.tick(true);
    net.message(0, 9000, true);
    net.run_to(1000);
    game.run_to(1000);
    game.set(Switch::PveOutbound, true);
    for (time, id) in (1000..1750).step_by(50).zip(10_001..) {
        game.run_to(time);
        assert!(!game.passes(udp(PEER, 3074, false, &message(id, 200))));
        if time == 1050 {
            net.run_to(time);
            net.tick(false);
            net.assert_released("3074 is held");
            assert_eq!(net.links[0].readable, 9000);
        }
    }
    game.run_to(1750);
    let sent = game.set(Switch::PveOutbound, false);
    let ids: Vec<u32> = sent.iter().map(|p| be32(&p.raw.data, 28)).collect();
    assert_eq!(ids, (10_001..=10_015).collect::<Vec<u32>>());
}

/// What one way to tick did over all its rounds.
#[derive(Debug, Default)]
struct Outcome {
    rounds: u32,
    /// Rounds in which something was held at the untick.
    held: u32,
    /// Rounds in which the game could read the answer to the click on Lorentz Driver
    /// before the untick.
    early: u32,
    /// Rounds in which the hold was over before the click on Lorentz Driver.
    spent: u32,
    resent: u64,
    longest_timeout: u64,
}

/// Rounds of 75 Damage with their real times: the click on Duality, then the tick
/// `lead` ms before the click on Lorentz Driver at 810 ms, the untick at 2515 ms, and
/// the next round after 3390 ms. The answers to the clicks come 50 to 300 ms later,
/// other messages at any time.
fn rounds_of_75_damage(lead: u64, seed: u64, same: bool, loss: u64, sum: &mut Outcome) {
    const LORENTZ: u64 = 810;
    const UNTICK: u64 = 2515;
    const ROUND: u64 = 3390;
    let count = if same { 1 } else { 3 };
    let links = (0..count).map(|n| {
        let first = 1000 + u32::from(n) * 50_000_000;
        Link::new([10, 0, 0, n + 1], 50_000 + u16::from(n), first, 5000)
    });
    let mut net = Net::new(seed, links.collect(), loss);
    // The same traffic for each lead.
    let mut rng = Rng(seed.wrapping_mul(0xD134_2543_DE82_EF95) | 1);
    for round in 0..6 {
        let name = format!("lead {lead}, seed {seed}, round {round}");
        let from = 100 + round * ROUND;
        // When, how long, and whether it is the answer to the click on Lorentz Driver.
        let mut coming = vec![
            (rng.between(50, 300), rng.between(200, 9000), false),
            (LORENTZ + rng.between(50, 300), rng.between(200, 9000), true),
        ];
        // The rest of the answer to the click on Duality, around both ticks.
        if rng.chance(50) {
            coming.push((rng.between(560, 860), rng.between(50, 3000), false));
        }
        for _ in 0..rng.below(4) {
            coming.push((rng.between(0, ROUND - 1), rng.between(20, 3000), false));
        }
        coming.sort_unstable();
        let mut answer = None;
        let mut steps: Vec<(u64, Option<(u64, bool)>)> = coming
            .iter()
            .map(|(at, length, lorentz)| (*at, Some((*length, *lorentz))))
            .collect();
        steps.extend([(LORENTZ - lead, None), (LORENTZ, None), (UNTICK, None)]);
        steps.sort_by_key(|(at, _)| *at);
        for (at, message) in steps {
            net.run_to(from + at);
            if let Some((length, lorentz)) = message {
                let link = to_usize(rng.below(u64::from(count)));
                net.message(link, length, true);
                if lorentz {
                    answer = Some((link, net.links[link].end()));
                }
            } else if at == LORENTZ - lead {
                net.rig.events.clear();
                net.tick(true);
            } else if at == LORENTZ {
                let captured = |e: &Event| matches!(e, Event::Captured { .. });
                sum.spent += u32::from(net.rig.saw(captured));
            } else {
                let (link, end) = answer.unwrap();
                sum.early += u32::from(net.links[link].readable >= end);
                sum.held += u32::from(net.rig.held() > 0);
                net.tick(false);
                // Nothing that has reached this PC is missing or out of its place.
                net.assert_released(&name);
                assert_eq!(net.rig.held(), 0, "{name}");
                let dropped =
                    |e: &Event| matches!(e, Event::Replayed { dropped, .. } if *dropped > 0);
                assert!(!net.rig.saw(dropped), "{name}");
                sum.rounds += 1;
            }
        }
    }
    sum.resent += net.resent;
    sum.longest_timeout = sum.longest_timeout.max(net.longest_timeout);
    net.finish(&format!("lead {lead}, seed {seed}"));
}

/// Preview 3 ticks 7500 185 ms before the click on Lorentz Driver, and preview 6 35 ms.
/// Run with `--nocapture` for the numbers.
#[test]
fn neither_tick_of_75_damage_loses_or_keeps_back_anything() {
    for same in [true, false] {
        for loss in [0, 3] {
            for lead in [185, 35] {
                let mut sum = Outcome::default();
                for seed in 1..=60 {
                    rounds_of_75_damage(lead, seed, same, loss, &mut sum);
                }
                println!("one connection {same}, {loss} % lost, {lead} ms: {sum:?}");
                assert!(sum.held > 300, "{sum:?}: hardly tested");
            }
        }
    }
}
