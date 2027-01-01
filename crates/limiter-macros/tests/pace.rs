//! Swaps at the pace of the 30K connection.

mod common;

use std::collections::BTreeSet;
use std::net::SocketAddr;

use common::*;
use limiter_macros::*;

/// With the default timing, see `swaps.rs`.
const PAGE_SEEN: u64 = 400;
const FIRST_CLICK: u64 = PAGE_SEEN + 80;
/// 20 ms on the last slot after the click and 35 ms on the next one.
const SHORTEST: u64 = 55;

/// The game and its server: a click on a loadout that is not equipped sends
/// 2400 bytes in two parts, unless `bytes` says otherwise.
#[derive(Clone, Debug)]
struct Link {
    /// From the click to the send.
    delay: u64,
    bytes: [u64; 2],
    /// From the send to the acknowledgement. `None` = never.
    answer: Option<u64>,
    /// Clicks that do nothing, counted from 0.
    deaf: BTreeSet<usize>,
    /// Slots that never send.
    dead: Option<u8>,
    connected: bool,
    /// See [`World::pointer_lag`].
    lag: u64,
}

impl Link {
    fn new() -> Self {
        Self {
            delay: 30,
            bytes: [1400, 1000],
            answer: Some(40),
            deaf: BTreeSet::new(),
            dead: None,
            connected: true,
            lag: 0,
        }
    }

    /// Runs a swap up to `until` ms after the start.
    fn play(&self, profile: SwapProfile, until: u64) -> (SwapMacro, World) {
        self.play_in(World::new(), profile, until)
    }

    fn play_in(&self, world: World, profile: SwapProfile, until: u64) -> (SwapMacro, World) {
        let mut world = world;
        world.pointer_lag = self.lag;
        world.deaf.clone_from(&self.deaf);
        let mut m = SwapMacro::new(profile);
        world.send(&mut m, Event::Focus(true));
        let (mut sent, mut acknowledged) = (0, 0);
        if self.connected {
            upload(&mut world, &mut m, sent, acknowledged);
        }
        world.start(&mut m);
        // Time, bytes sent, bytes acknowledged.
        let mut coming: Vec<(u64, u64, u64)> = Vec::new();
        let (mut read, mut clicks) = (0, 0);
        let (mut mouse, mut equipped) = (0, 0);
        loop {
            for (time, action) in &world.log[read..] {
                match action {
                    Action::MoveMouse(to) => mouse = slot_at(*to),
                    Action::Click(_) | Action::Press(LMB) => {
                        let deaf = self.deaf.contains(&clicks) || self.dead == Some(mouse);
                        clicks += 1;
                        if mouse != equipped && !deaf {
                            equipped = mouse;
                            let at = time + self.delay;
                            coming.push((at, self.bytes[0], 0));
                            coming.push((at + 1, self.bytes[1], 0));
                            if let Some(answer) = self.answer {
                                coming.push((at + answer, 0, self.bytes.iter().sum()));
                            }
                        }
                    }
                    _ => {}
                }
            }
            read = world.log.len();
            coming.sort_unstable();
            let next = coming.first().copied().filter(|n| n.0 <= until);
            let due = m.next_deadline().map(|at| (at - world.t0).as_millis());
            let due = due.map_or(u64::MAX, |due| u64::try_from(due).unwrap());
            let due = due.min(world.next_answer().unwrap_or(u64::MAX));
            match next {
                Some((time, more, acks)) if time <= due => {
                    coming.remove(0);
                    world.now = world.now.max(world.t0 + ms(time));
                    if self.connected {
                        sent += more;
                        acknowledged += acks;
                        upload(&mut world, &mut m, sent, acknowledged);
                    }
                }
                _ if due <= until => world.run_to(&mut m, due.max(world.elapsed())),
                _ => break,
            }
        }
        world.run_to(&mut m, until);
        // On every path the pointer rests before the press.
        let rests = world.rests();
        assert!(rests.iter().take(1).all(|rest| *rest >= 80), "{rests:?}");
        assert!(rests.iter().all(|rest| *rest >= 35), "{rests:?}");
        (m, world)
    }
}

fn upload(world: &mut World, m: &mut dyn Macro, sent: u64, acknowledged: u64) {
    let event = Event::Upload {
        remote: SocketAddr::from(([192, 0, 2, 1], 30_000)),
        local_port: 50_000,
        sent,
        acknowledged,
        open: true,
        at: world.now,
    };
    world.send(m, event);
}

fn clicks(world: &World) -> Vec<u64> {
    world.times(|a| matches!(a, Action::Click(_) | Action::Press(LMB)))
}

fn gaps(world: &World) -> Vec<u64> {
    clicks(world).windows(2).map(|w| w[1] - w[0]).collect()
}

/// Five loadouts, 25 ms apart at least.
fn five(pace: Pace) -> SwapProfile {
    SwapProfile {
        pace,
        click_delay: ms(25),
        end_on: EndOn::Sent {
            count: 5,
            at_most: ms(3000),
        },
        ..profile()
    }
}

fn ended(m: &SwapMacro, reason: EndReason, parts: &[&str]) {
    let status = m.status();
    assert_eq!(status.state, RunState::Ended(reason), "{}", status.text);
    for part in parts {
        assert!(status.text.contains(part), "{}", status.text);
    }
}

#[test]
fn the_next_click_comes_with_the_send() {
    let (m, world) = Link::new().play(five(Pace::Sent), 20_000);
    ended(
        &m,
        EndReason::Completed,
        &[
            "6 clicks, 6 sent, 6 confirmed, 0 missed",
            "Ending loadout confirmed",
        ],
    );
    assert_eq!(world.clicked(), [2, 3, 4, 2, 3, 1]);
    assert_eq!(clicks(&world)[0], FIRST_CLICK);
    // The send comes after 31 ms, before the pointer has rested on the next slot. It was
    // on its way to slot 4 when the last one was sent, so it rests on slot 1 from then.
    let fast = gaps(&world);
    assert_eq!(fast, [SHORTEST, SHORTEST, SHORTEST, SHORTEST, 31 + 35]);
    // A slower send costs nothing more.
    let slow = Link {
        delay: 80,
        ..Link::new()
    };
    let (_, slow) = slow.play(five(Pace::Sent), 20_000);
    assert_eq!(gaps(&slow)[..4], [81; 4]);
    let p = m.progress(world.now);
    assert_eq!((p.clicks, p.sent, p.acknowledged, p.missed), (6, 6, 6, 0));
    assert!(p.paced);
    assert_eq!(p.ending, Some(EndingResult::Confirmed));
    // The ports stay held until the ending loadout is confirmed.
    let confirmed = clicks(&world)[5] + 30 + 40;
    assert_eq!(world.set_times(BLOCK_3074_UL, false), [confirmed + 500]);
    world.assert_clean(&m);
}

#[test]
fn the_click_delay_is_the_shortest() {
    let settings = SwapProfile {
        click_delay: ms(60),
        ..five(Pace::Sent)
    };
    let (_, world) = Link::new().play(settings.clone(), 20_000);
    assert_eq!(gaps(&world), [60, 60, 60, 60, 31 + 35]);
    // Held buttons count from the release.
    let settings = SwapProfile {
        click_hold: ms(20),
        ..settings
    };
    let (m, world) = Link::new().play(settings, 20_000);
    assert_eq!(gaps(&world), [80; 5]);
    ended(&m, EndReason::Completed, &["Ending loadout confirmed"]);
    world.assert_clean(&m);
}

#[test]
fn can_wait_for_the_server() {
    let (m, world) = Link::new().play(five(Pace::Applied), 20_000);
    assert_eq!(gaps(&world), [70, 70, 70, 70, 70 + 35]);
    ended(&m, EndReason::Completed, &["6 sent, 6 confirmed"]);
    // Without an answer it goes on after 500 ms, but nothing counts.
    let silent = Link {
        answer: None,
        ..Link::new()
    };
    let (m, world) = silent.play(five(Pace::Applied), 20_000);
    assert_eq!(gaps(&world)[..4], [531; 4]);
    ended(&m, EndReason::TimedOut, &["0 / 5", "did not confirm"]);
    world.assert_clean(&m);
}

#[test]
fn the_fixed_timing_stays() {
    let (m, world) = Link::new().play(five(Pace::Fixed), 20_000);
    let all = gaps(&world);
    // Longer than the 25 ms that were set.
    assert_eq!(all[..4], [SHORTEST; 4]);
    // The usual ending clicks.
    assert_eq!(all[all.len() - 7..], [50, 50, 10, 10, 10, 10, 10]);
    let p = m.progress(world.now);
    assert!(!p.paced);
    assert_eq!((p.missed, p.ending), (0, Some(EndingResult::Unknown)));
    ended(&m, EndReason::Completed, &["5 / 5"]);
    assert!(!m.status().text.contains("missed"));
}

#[test]
fn without_a_connection_it_uses_the_fixed_timing_and_says_so() {
    let offline = Link {
        connected: false,
        ..Link::new()
    };
    let settings = SwapProfile {
        end_on: EndOn::Time { duration: ms(500) },
        ..five(Pace::Sent)
    };
    let (m, world) = offline.play(settings.clone(), 20_000);
    // The time counts from when the page was seen.
    assert_eq!(gaps(&world)[..7], [SHORTEST; 7]);
    // But the ending is no burst.
    assert_eq!(clicks(&world).len(), 8 + 3);
    assert_eq!(gaps(&world)[8..], [180, 180]);
    ended(
        &m,
        EndReason::Completed,
        &["No 30K connection was seen, so it used the fixed timing."],
    );
    // One that has ended does not count.
    let mut world = World::new();
    let mut m = SwapMacro::new(settings);
    for open in [true, false] {
        let event = Event::Upload {
            remote: SocketAddr::from(([192, 0, 2, 1], 30_000)),
            local_port: 1,
            sent: 5000,
            acknowledged: 5000,
            open,
            at: world.now,
        };
        world.send(&mut m, event);
    }
    world.start(&mut m);
    world.run_to(&mut m, 20_000);
    ended(&m, EndReason::Completed, &["No 30K connection"]);
}

#[test]
fn a_missed_click_is_given_up_after_180_ms() {
    let link = Link {
        deaf: [1, 3].into(),
        ..Link::new()
    };
    let (m, world) = link.play(five(Pace::Sent), 20_000);
    // Never three in a row, so it stays fast.
    assert_eq!(gaps(&world), [55, 180, 55, 180, 55, 55, 31 + 35]);
    ended(
        &m,
        EndReason::Completed,
        &["8 clicks, 6 sent, 6 confirmed, 2 missed"],
    );
}

#[test]
fn three_misses_in_a_row_slow_it_down_for_good() {
    let link = Link {
        deaf: [1, 2, 3].into(),
        ..Link::new()
    };
    let (m, world) = link.play(five(Pace::Sent), 20_000);
    assert_eq!(gaps(&world), [55, 180, 180, 180, 130, 130, 130, 130]);
    assert_eq!(m.progress(world.now).missed, 3);
}

#[test]
fn a_late_send_is_not_a_miss_and_not_two() {
    // Longer than it waits: each send comes after the next click.
    let link = Link {
        delay: 200,
        ..Link::new()
    };
    let settings = SwapProfile {
        end_on: EndOn::Time { duration: ms(2000) },
        ..five(Pace::Sent)
    };
    let (m, world) = link.play(settings, 20_000);
    let p = m.progress(world.now);
    assert!(p.sent <= p.clicks, "{p:?}");
    assert!(p.sent + p.missed <= p.clicks + 1, "{p:?}");
    world.assert_clean(&m);
}

#[test]
fn the_ending_is_clicked_until_it_is_sent() {
    // Click 5 is the first on the ending loadout.
    let link = Link {
        deaf: (5..7).collect(),
        ..Link::new()
    };
    let (m, world) = link.play(five(Pace::Sent), 20_000);
    assert_eq!(gaps(&world)[4..], [31 + 35, 180, 180]);
    ended(
        &m,
        EndReason::Completed,
        &[
            "Ending loadout confirmed",
            "8 clicks, 6 sent, 6 confirmed, 0 missed",
        ],
    );
    // A send that comes after the next click still counts, and stops it.
    let slow = Link {
        delay: 190,
        ..Link::new()
    };
    let settings = SwapProfile {
        end_on: EndOn::Time { duration: ms(0) },
        ..five(Pace::Sent)
    };
    let (m, world) = slow.play(settings, 20_000);
    assert_eq!(world.clicked(), [1, 1]);
    assert_eq!(gaps(&world), [180]);
    ended(&m, EndReason::Completed, &["Ending loadout confirmed"]);
}

#[test]
fn the_ending_gives_up_and_says_why() {
    let dead = Link {
        dead: Some(1),
        ..Link::new()
    };
    let (m, world) = dead.play(five(Pace::Sent), 20_000);
    ended(
        &m,
        EndReason::Completed,
        &["Swap done.", "its send was not recognised"],
    );
    let all = clicks(&world);
    assert_eq!(all.len(), 5 + 3);
    assert_eq!(world.set_times(BLOCK_3074_UL, false), [all[7] + 180 + 500]);
    assert_eq!(m.progress(world.now).ending, Some(EndingResult::NotSent));
    world.assert_clean(&m);

    let silent = Link {
        answer: None,
        ..Link::new()
    };
    let (m, world) = silent.play(five(Pace::Sent), 20_000);
    ended(&m, EndReason::TimedOut, &["the server did not confirm it"]);
    let all = clicks(&world);
    assert_eq!(all.len(), 6);
    let sent = all[5] + 31;
    assert_eq!(world.set_times(BLOCK_3074_UL, false), [sent + 500 + 500]);
    assert_eq!(
        m.progress(world.now).ending,
        Some(EndingResult::NotConfirmed)
    );
    world.assert_clean(&m);
}

#[test]
fn the_last_click_can_already_be_the_ending() {
    // Slot 2 is both the only one to cycle and the ending one.
    let settings = SwapProfile {
        order: SwapOrder::Custom(vec![2]),
        ending_loadout: Some(2),
        end_on: EndOn::Sent {
            count: 1,
            at_most: ms(1000),
        },
        ..five(Pace::Sent)
    };
    let (m, world) = Link::new().play(settings.clone(), 20_000);
    assert_eq!(clicks(&world).len(), 1, "it would not be sent again");
    ended(&m, EndReason::Completed, &["Ending loadout confirmed"]);
    // No ending clicks wanted.
    let none = SwapProfile {
        ending_clicks: 0,
        ..five(Pace::Sent)
    };
    let (m, world) = Link::new().play(none, 20_000);
    assert_eq!(world.clicked(), [2, 3, 4, 2, 3]);
    assert_eq!(m.progress(world.now).ending, None);
}

#[test]
fn a_reserved_ending_counts_once_it_is_confirmed() {
    let settings = SwapProfile {
        end_on: EndOn::Swaps { count: 1 },
        watch_point: Some(Point { x: 1, y: 1 }),
        reserve_ending: true,
        ..five(Pace::Sent)
    };
    let (m, world) = Link::new().play(settings, 20_000);
    assert_eq!(world.clicked(), [1]);
    ended(&m, EndReason::Completed, &["Swaps 1 / 1", "confirmed."]);
}

#[test]
fn the_time_limit_ends_a_run_without_sends() {
    let dead = Link {
        deaf: (0..1000).collect(),
        ..Link::new()
    };
    let (m, world) = dead.play(five(Pace::Sent), 20_000);
    ended(&m, EndReason::TimedOut, &["ran out of time", "0 / 5"]);
    let ending = world.set_times(BLOCK_3074_UL, false)[0];
    // The last click may wait 180 ms, then the ending gives up.
    assert!(ending <= FIRST_CLICK + 3000 + 180 + 540 + 500, "{ending}");
    world.assert_clean(&m);
}

#[test]
fn a_time_limit_while_the_button_is_down_waits_for_the_release() {
    let mut in_a_hold = 0;
    for limit in 1..=200 {
        for (pace, watch_point) in [
            (Pace::Fixed, None),
            (Pace::Fixed, Some(Point { x: 1, y: 1 })),
            (Pace::Sent, None),
        ] {
            let settings = SwapProfile {
                click_hold: ms(20),
                watch_point,
                end_on: EndOn::Sent {
                    count: 100,
                    at_most: ms(limit),
                },
                ..five(pace)
            };
            let mut world = World::new();
            let mut m = SwapMacro::new(settings);
            upload(&mut world, &mut m, 0, 0);
            world.start(&mut m);
            let mut polls = 0;
            while let Some(due) = m.next_deadline() {
                if world.held.contains(&LMB) {
                    // Only the release can happen now.
                    assert!(due > world.now, "{pace:?}, {limit} ms: due all the time");
                }
                let end = PAGE_SEEN + limit;
                let before = world.elapsed();
                world.now = world.now.max(due);
                let actions = m.poll(world.now);
                in_a_hold += u32::from(
                    before < end
                        && world.elapsed() > end
                        && actions.contains(&Action::Release(LMB)),
                );
                world.apply(&mut m, actions);
                polls += 1;
                assert!(polls < 5000, "{pace:?}, {limit} ms: never ends");
            }
            ended(&m, EndReason::TimedOut, &[]);
            world.assert_clean(&m);
        }
    }
    assert!(in_a_hold > 50, "{in_a_hold}: hardly tested");
}

#[test]
fn screen_checks_that_30k_replaces_are_off() {
    let settings = SwapProfile {
        advanced_delay: true,
        equip_confirm: true,
        watch_point: Some(Point { x: 1, y: 1 }),
        ..five(Pace::Sent)
    };
    let (_, world) = Link::new().play(settings, 20_000);
    assert_eq!(gaps(&world), [55, 55, 55, 55, 31 + 35]);
    let samples = world.times(|a| matches!(a, Action::RequestSample { .. }));
    // Only the look for the inventory.
    assert_eq!(samples, [70]);
}

#[test]
fn stopping_anywhere_cleans_up() {
    let link = Link {
        deaf: [2, 6, 7].into(),
        ..Link::new()
    };
    for pace in [Pace::Sent, Pace::Applied] {
        for click_hold in [ms(0), ms(20)] {
            let settings = SwapProfile {
                click_hold,
                close_inventory: true,
                ports: SwapPorts {
                    up_27k: true,
                    down_3074: true,
                    auto_disable_buffering: true,
                    ..SwapPorts::default()
                },
                ..five(pace)
            };
            stop_everywhere(1800, 13, |time| link.play(settings.clone(), time));
        }
    }
}

#[test]
fn random_links_settings_and_stops_always_clean_up() {
    for seed in 1..=40u64 {
        let mut rng = Rng::new(seed);
        let pace = [Pace::Sent, Pace::Applied, Pace::Fixed][rng.below(3) as usize];
        let end_on = if rng.chance(70) {
            EndOn::Sent {
                count: rng.between(1, 5) as u32,
                at_most: ms(rng.between(400, 1500)),
            }
        } else {
            EndOn::Time {
                duration: ms(rng.between(100, 700)),
            }
        };
        let settings = SwapProfile {
            pace,
            end_on,
            click_delay: ms(rng.between(15, 80)),
            click_hold: ms(rng.between(0, 15)),
            close_inventory: rng.chance(50),
            ports: SwapPorts {
                up_3074: rng.chance(50),
                up_27k: rng.chance(50),
                down_3074: rng.chance(50),
                down_27k: rng.chance(50),
                auto_disable_buffering: rng.chance(50),
                ..SwapPorts::default()
            },
            ..profile()
        };
        let mut deaf = BTreeSet::new();
        for _ in 0..rng.below(3) {
            deaf.insert(rng.below(8) as usize);
        }
        let link = Link {
            delay: rng.between(0, 60),
            answer: if rng.chance(75) {
                Some(rng.between(0, 100))
            } else {
                None
            },
            deaf,
            dead: if rng.chance(25) {
                Some(rng.between(1, 6) as u8)
            } else {
                None
            },
            connected: rng.chance(80),
            bytes: [1400, 1000],
            lag: rng.below(34),
        };
        let label = format!("seed {seed}: {pace:?}, {end_on:?}, {link:?}");
        if rng.chance(50) {
            // The whole run ends by itself and leaves nothing behind.
            let (m, world) = link.play(settings, 8000);
            assert!(
                matches!(m.status().state, RunState::Ended(_)),
                "{label}: {:?}",
                m.status()
            );
            world.assert_clean(&m);
        } else {
            // Stopped somewhere in the middle, by cancelling or losing focus.
            let until = rng.between(0, 2000);
            let (mut m, mut world) = link.play(settings, until);
            let running = m.status().state == RunState::Running;
            let reason = if rng.chance(50) {
                world.cancel(&mut m);
                EndReason::Cancelled
            } else {
                world.send(&mut m, Event::Focus(false));
                EndReason::FocusLost
            };
            if running {
                assert_eq!(m.status().state, RunState::Ended(reason), "{label}");
            }
            world.assert_clean(&m);
            let count = world.log.len();
            world.run_to(&mut m, world.elapsed() + 10_000);
            assert!(m.cancel(world.now).is_empty(), "{label}");
            assert_eq!(world.log.len(), count, "{label}: acted after stopping");
        }
    }
}

#[test]
fn a_second_run_starts_fresh() {
    let mut world = World::new();
    let mut m = SwapMacro::new(five(Pace::Sent));
    upload(&mut world, &mut m, 0, 0);
    for run in 1..=2 {
        let start = world.elapsed();
        world.menu.close();
        world.start(&mut m);
        world.run_to(&mut m, start + FIRST_CLICK);
        upload(&mut world, &mut m, run * 2400, 0);
        let p = m.progress(world.now);
        assert_eq!((p.sent, p.acknowledged, p.missed), (1, 0, 0));
        // Finishes later, so that its bytes are not taken for the last send.
        world.run_to(&mut m, start + 30_000);
        world.assert_clean(&m);
        // Still in use.
        upload(&mut world, &mut m, run * 2400, 0);
    }
}

/// The game takes each click where the pointer was a frame ago.
#[test]
fn a_game_that_sees_the_pointer_late_takes_every_click() {
    for lag in [0, 11, 33] {
        for pace in [Pace::Sent, Pace::Applied, Pace::Fixed] {
            for hold in [0, 20] {
                for delay in [5, 30, 90] {
                    let link = Link {
                        lag,
                        delay,
                        ..Link::new()
                    };
                    let settings = SwapProfile {
                        click_hold: ms(hold),
                        ..five(pace)
                    };
                    let (m, world) = link.play(settings, 20_000);
                    ended(&m, EndReason::Completed, &["5 / 5"]);
                    let taken: Vec<u8> = world.taken.iter().map(|at| slot_at(*at)).collect();
                    assert_eq!(taken, world.clicked(), "{lag} ms, {pace:?}, {delay} ms");
                }
            }
        }
    }
}

#[test]
fn a_send_before_the_first_press_is_not_the_macros() {
    let mut world = World::new();
    let mut m = SwapMacro::new(five(Pace::Sent));
    world.send(&mut m, Event::Focus(true));
    upload(&mut world, &mut m, 0, 0);
    world.start(&mut m);
    world.run_to(&mut m, FIRST_CLICK - 1);
    assert_eq!(world.times(|a| matches!(a, Action::MoveMouse(_))), [400]);
    upload(&mut world, &mut m, 2400, 0);
    assert_eq!(m.progress(world.now).sent, 0);
    world.run_to(&mut m, FIRST_CLICK + 179);
    // Waiting for its own send, since the press and not since the move.
    assert_eq!(clicks(&world), [FIRST_CLICK]);
    world.run_to(&mut m, FIRST_CLICK + 180);
    assert_eq!(clicks(&world), [FIRST_CLICK, FIRST_CLICK + 180]);
    assert_eq!(m.progress(world.now).missed, 1);
}

/// The time is up while the pointer still rests on the first slot. The ending loadout
/// is the first one clicked then, so it rests as long.
#[test]
fn an_ending_that_is_the_first_click_rests_longer() {
    for limit in (0..80).step_by(3) {
        let settings = SwapProfile {
            end_on: EndOn::Time {
                duration: ms(limit),
            },
            ..five(Pace::Sent)
        };
        let (m, world) = Link::new().play(settings, 20_000);
        ended(&m, EndReason::Completed, &["Ending loadout confirmed"]);
        assert_eq!(world.clicked(), [1], "{limit} ms");
        assert!(world.rests()[0] >= 80, "{limit} ms: {:?}", world.rests());
    }
}

/// The profile of the user whose page closed: 20 swaps counted on the screen at the
/// pace of 30K, with the last one kept for the ending loadout.
#[test]
fn twenty_counted_swaps_and_a_reserved_ending() {
    for lag in [0, 11, 33] {
        for delay in [5, 30, 90] {
            for latency in [0, 25, 60] {
                let link = Link {
                    lag,
                    delay,
                    ..Link::new()
                };
                let mut settings = SwapProfile {
                    pace: Pace::Sent,
                    end_on: EndOn::Swaps { count: 20 },
                    watch_point: Some(Point { x: 1, y: 1 }),
                    click_delay: ms(25),
                    advanced_delay: true,
                    reserve_ending: true,
                    close_inventory: true,
                    ..profile()
                };
                for (number, slot) in (1..).zip(&mut settings.slots) {
                    slot.enabled = [13, 14, 17, 18].contains(&number);
                }
                let mut world = World::new();
                world.screen = Screen::PerSwap;
                world.latency = latency;
                let (m, world) = link.play_in(world, settings, 30_000);
                let name = format!("{lag} ms, send {delay} ms, screen {latency} ms");
                ended(&m, EndReason::Completed, &["20 / 20", "confirmed"]);
                let slots = world.clicked();
                let regular = slots.iter().take_while(|slot| **slot != 1).count();
                let (regular, ending) = slots.split_at(regular);
                assert_eq!(ending, [1], "{name}");
                // One more if the screen shows the 19th swap only after the next click.
                assert!((19..=20).contains(&regular.len()), "{name}: {slots:?}");
                let order = [13, 14, 17, 18].iter().cycle();
                assert!(regular.iter().eq(order.take(regular.len())), "{slots:?}");
                let taken: Vec<u8> = world.taken.iter().map(|at| slot_at(*at)).collect();
                assert_eq!(taken, slots, "{name}");
                assert!(gaps(&world).iter().all(|gap| *gap >= SHORTEST), "{name}");
                world.assert_clean(&m);
            }
        }
    }
}

/// 20 counted swaps with the last one for the ending loadout.
fn twenty() -> SwapProfile {
    SwapProfile {
        end_on: EndOn::Swaps { count: 20 },
        watch_point: Some(Point { x: 1, y: 1 }),
        reserve_ending: true,
        ..five(Pace::Sent)
    }
}

/// The user's game sends less than a loadout was thought to be.
fn small() -> Link {
    Link {
        bytes: [500, 340],
        ..Link::new()
    }
}

fn watched(latency: u64) -> World {
    let mut world = World::new();
    world.screen = Screen::PerSwap;
    world.latency = latency;
    world
}

#[test]
fn a_counted_swap_is_not_missed_whatever_30k_says() {
    for pace in [Pace::Sent, Pace::Applied] {
        // A screen that is slower than the 180 ms after which a click is missed.
        for (latency, longest) in [(0, 60), (25, 60), (100, 120), (250, 180)] {
            let settings = SwapProfile { pace, ..twenty() };
            let (m, world) = small().play_in(watched(latency), settings, 60_000);
            let name = format!("{pace:?}, {latency} ms: {}", m.status().text);
            ended(
                &m,
                EndReason::Completed,
                &[
                    "Swap done. Swaps 20 / 20",
                    " 0 sent, 0 confirmed, 0 missed",
                    "Ending loadout seen at the watch point.",
                ],
            );
            let p = m.progress(world.now);
            assert_eq!((p.confirmed, p.sent, p.missed), (20, 0, 0), "{name}");
            // On the slow screen the 19th swap only shows after one more click, and that
            // of the ending only after the second click on it.
            let times = if latency > 180 { (20, 2) } else { (19, 1) };
            let slots = world.clicked();
            let ending = slots.iter().filter(|slot| **slot == 1).count();
            assert_eq!((slots.len() - ending, ending), times, "{name}");
            // Without waiting for a send, but not faster than ever.
            let gaps = gaps(&world);
            let fast = |gap: &u64| (SHORTEST..=longest).contains(gap);
            assert!(gaps[1..18].iter().all(fast), "{name}: {gaps:?}");
            if latency > 180 {
                // An old answer is not one for the click after it.
                assert!(gaps[1..18].iter().all(|gap| *gap == 180), "{gaps:?}");
            }
            world.assert_clean(&m);
        }
    }
}

#[test]
fn a_real_miss_still_counts() {
    // Clicks 3, 4 and 5 do nothing, so neither the screen nor 30K shows a swap.
    let link = Link {
        deaf: [3, 4, 5].into(),
        ..small()
    };
    let (m, world) = link.play_in(watched(0), twenty(), 60_000);
    ended(
        &m,
        EndReason::Completed,
        &["20 / 20", " 3 missed.", "seen at the watch point"],
    );
    let gaps = gaps(&world);
    assert_eq!(gaps[..7], [55, 55, 55, 180, 180, 180, 130]);
}

/// The send for the last swap comes after the click on the ending loadout, which the game
/// does not take. It is not taken for that.
#[test]
fn a_late_send_does_not_confirm_the_ending() {
    let link = Link {
        delay: 90,
        deaf: (19..30).collect(),
        ..Link::new()
    };
    let (m, world) = link.play_in(watched(0), twenty(), 60_000);
    let p = m.progress(world.now);
    assert_eq!((p.sent, p.confirmed), (19, 19));
    assert_eq!(world.clicked()[19..], [1, 1, 1]);
    assert_eq!(p.ending, Some(EndingResult::NotSent), "{}", m.status().text);
}

const CANNOT_TELL: &str = "Swap ended. Limiter could not tell whether the loadouts changed.";

/// The watch point was looked at, and showed nothing.
#[test]
fn a_run_without_any_swap_is_no_success() {
    let nothing = Link {
        deaf: (0..1000).collect(),
        ..Link::new()
    };
    for latency in [0, 25] {
        let (m, _) = nothing.play_in(watched(latency), twenty(), 60_000);
        ended(&m, EndReason::TimedOut, &["ran out of time", "0 / 20"]);
    }
    // Advanced delay looks at it as well, with the fixed timing.
    let settings = SwapProfile {
        advanced_delay: true,
        watch_point: Some(Point { x: 1, y: 1 }),
        end_on: EndOn::Time { duration: ms(500) },
        ..five(Pace::Fixed)
    };
    let (m, world) = nothing.play_in(watched(0), settings.clone(), 20_000);
    ended(
        &m,
        EndReason::TimedOut,
        &["Swap ended, but no swap was seen."],
    );
    world.assert_clean(&m);
    let (m, _) = small().play_in(watched(0), settings, 20_000);
    ended(&m, EndReason::Completed, &["Swap done."]);
}

/// Without the watch point there is only 30K, which does not recognise every send.
#[test]
fn a_run_that_nobody_watched_cannot_tell() {
    let timed = |pace| SwapProfile {
        end_on: EndOn::Time { duration: ms(500) },
        ..five(pace)
    };
    // The watch point is not looked at with this end condition.
    let unused = SwapProfile {
        advanced_delay: true,
        watch_point: Some(Point { x: 1, y: 1 }),
        ..timed(Pace::Sent)
    };
    for settings in [timed(Pace::Sent), timed(Pace::Applied), unused] {
        let (m, world) = small().play_in(watched(0), settings.clone(), 20_000);
        ended(&m, EndReason::Completed, &[CANNOT_TELL, " 0 sent,"]);
        world.assert_clean(&m);
        // One that is recognised does tell.
        let (m, _) = Link::new().play_in(watched(0), settings, 20_000);
        ended(&m, EndReason::Completed, &["Swap done."]);
    }
    // Only the ending loadout, which may be on already: no change is no error.
    let one = SwapProfile {
        end_on: EndOn::Swaps { count: 1 },
        ..twenty()
    };
    let mut still = watched(0);
    still.screen = Screen::Fixed(WHITE);
    let (m, world) = small().play_in(still, one.clone(), 20_000);
    ended(
        &m,
        EndReason::Completed,
        &[CANNOT_TELL, "0 / 1", " 0 sent,"],
    );
    assert_eq!(world.clicked(), [1, 1, 1]);
    let (m, world) = small().play_in(watched(0), one, 20_000);
    ended(&m, EndReason::Completed, &["Swap done. Swaps 1 / 1"]);
    assert_eq!(world.clicked(), [1]);
    // The time limit is still one.
    let (m, _) = small().play(five(Pace::Sent), 20_000);
    ended(&m, EndReason::TimedOut, &["Swap ran out of time.", "0 / 5"]);
    // The fixed timing says nothing about it, as always.
    let (m, _) = small().play(timed(Pace::Fixed), 20_000);
    ended(&m, EndReason::Completed, &["Swap done."]);
}

#[test]
fn the_result_says_what_each_click_sent() {
    let bytes = |m: &SwapMacro| {
        let text = m.status().text;
        text.split_once("30K per click: ").map(|t| t.1.to_owned())
    };
    let all = Some("840 / 840 / 840 bytes.".to_owned());
    let (m, _) = small().play_in(watched(0), twenty(), 60_000);
    assert_eq!(bytes(&m), all, "{}", m.status().text);
    // Also with the fixed timing. The 8 clicks on the ending count as one.
    let (m, _) = small().play(five(Pace::Fixed), 20_000);
    assert_eq!(bytes(&m), all, "{}", m.status().text);

    // By hand: 310, 840 and 2600 bytes, and some more too late.
    let mut world = World::new();
    let settings = SwapProfile {
        end_on: EndOn::Time { duration: ms(500) },
        ending_loadout: None,
        ..five(Pace::Sent)
    };
    let mut m = SwapMacro::new(settings);
    upload(&mut world, &mut m, 0, 0);
    world.start(&mut m);
    let mut total = 0;
    for (time, more) in [
        (450, 5000),
        (490, 840),
        (700, 310),
        (870, 1300),
        (895, 1300),
    ] {
        world.run_to(&mut m, time);
        total += more;
        upload(&mut world, &mut m, total, 0);
    }
    world.run_to(&mut m, 1395);
    total += 7000;
    upload(&mut world, &mut m, total, 0);
    world.run_to(&mut m, 20_000);
    assert_eq!(clicks(&world), [480, 660, 840]);
    assert_eq!(bytes(&m), Some("310 / 840 / 2600 bytes.".to_owned()));

    // Not without a connection.
    let offline = Link {
        connected: false,
        ..small()
    };
    let (m, _) = offline.play(five(Pace::Sent), 20_000);
    assert_eq!(bytes(&m), None);
}

/// The last counted swap was already on the ending loadout. The ending click sends
/// nothing then, and the late send of the click before it is the one to wait for.
#[test]
fn a_late_send_of_a_counted_swap_is_that_of_the_same_ending() {
    let settings = SwapProfile {
        order: SwapOrder::Custom(vec![2, 1]),
        end_on: EndOn::Swaps { count: 2 },
        reserve_ending: false,
        watch_point: Some(Point { x: 1, y: 1 }),
        ..five(Pace::Sent)
    };
    let link = Link {
        delay: 90,
        ..Link::new()
    };
    let mut world = World::new();
    world.screen = Screen::PerSwap;
    let (m, world) = link.play_in(world, settings, 20_000);
    ended(&m, EndReason::Completed, &["Ending loadout confirmed"]);
    let slots = world.clicked();
    assert_eq!(slots[..2], [2, 1]);
    assert!(slots[2..].iter().all(|slot| *slot == 1), "{slots:?}");
    world.assert_clean(&m);
}

/// A swap shows only after the click on the ending loadout that came next. That click
/// was the last one, so the ending is on already and must not count as another swap.
#[test]
fn an_ending_that_was_on_already_is_not_counted_twice() {
    let settings = SwapProfile {
        order: SwapOrder::Custom(vec![2, 1]),
        end_on: EndOn::Swaps { count: 3 },
        reserve_ending: true,
        watch_point: Some(Point { x: 1, y: 1 }),
        ..five(Pace::Sent)
    };
    let mut world = World::new();
    world.screen = Screen::PerSwap;
    world.latency = 50;
    let (m, world) = Link::new().play_in(world, settings, 20_000);
    assert_eq!(world.clicked(), [2, 1]);
    ended(
        &m,
        EndReason::Completed,
        &["2 / 3", "Ending loadout confirmed"],
    );
}

/// The profile of the user who heard a burst after the last swap: sends that are not
/// recognised, 3074 download held, and 8 ending clicks for the fixed timing.
fn burst(click_hold: u64) -> SwapProfile {
    SwapProfile {
        click_hold: ms(click_hold),
        ending_clicks: 8,
        close_inventory: true,
        ports: SwapPorts {
            up_3074: false,
            down_3074: true,
            ..SwapPorts::default()
        },
        ..twenty()
    }
}

/// When the clicks on the ending loadout came, and when the inventory key went down to
/// close.
fn ending_of(world: &World) -> (Vec<u64>, u64) {
    let slots = world.clicked();
    let first = slots.iter().position(|slot| *slot == 1).unwrap();
    let closed = *world.times(|a| *a == Action::Press(F1)).last().unwrap();
    (clicks(world)[first..].to_vec(), closed)
}

#[test]
fn the_ending_is_no_burst_of_clicks() {
    for hold in [0, 20] {
        // One click, as its swap shows.
        for latency in [0, 25, 100, 170] {
            let (m, world) = small().play_in(watched(latency), burst(hold), 60_000);
            let name = format!("{hold} ms, {latency} ms: {}", m.status().text);
            ended(&m, EndReason::Completed, &["20 / 20", "seen at the watch"]);
            assert_eq!(m.progress(world.now).ending, Some(EndingResult::Seen));
            let (ending, closed) = ending_of(&world);
            assert_eq!(ending.len(), 1, "{name}");
            assert_eq!(closed, ending[0] + hold + 180, "{name}");
            world.assert_clean(&m);
        }
        // It was on already, or the game does not take the clicks.
        let link = Link {
            deaf: (19..60).collect(),
            ..small()
        };
        let (m, world) = link.play_in(watched(0), burst(hold), 60_000);
        ended(
            &m,
            EndReason::Completed,
            &["Swap done. Swaps 19 / 20", "its send was not recognised"],
        );
        let (ending, closed) = ending_of(&world);
        let first = ending[0];
        let step = hold + 180;
        assert_eq!(ending, [first, first + step, first + 2 * step]);
        assert_eq!(closed, first + 3 * step);
        world.assert_clean(&m);
        // The first click is lost, and the second one is taken.
        let link = Link {
            deaf: [19].into(),
            ..small()
        };
        let (m, world) = link.play_in(watched(0), burst(hold), 60_000);
        ended(&m, EndReason::Completed, &["20 / 20", "seen at the watch"]);
        assert_eq!(ending_of(&world).0.len(), 2);
    }
    let played = |until| small().play_in(watched(25), burst(20), until);
    let end = played(60_000).1.times(|_| true).last().copied().unwrap();
    stop_everywhere(end, 17, played);
}

/// Answers each look at the watch point by hand, with the time it is asked for.
fn by_hand(settings: SwapProfile, color: impl Fn(u64, &[u64]) -> Rgb) -> (SwapMacro, World) {
    let mut world = World::new();
    let mut m = SwapMacro::new(settings);
    world.send(&mut m, Event::Focus(true));
    upload(&mut world, &mut m, 0, 0);
    world.start(&mut m);
    let mut read = 0;
    while let Some(due) = m.next_deadline() {
        world.now = world.now.max(due);
        let actions = m.poll(world.now);
        world.apply(&mut m, actions);
        while let Some((time, action)) = world.log.get(read).cloned() {
            read += 1;
            if let Action::RequestSample {
                id,
                area: SampleArea::Pixel(_),
            } = action
            {
                let color = color(time, &clicks(&world));
                world.send(&mut m, Event::PixelSample { id, color });
            }
        }
    }
    (m, world)
}

fn gray(level: u64) -> Rgb {
    let level = u8::try_from(level).unwrap();
    Rgb {
        r: level,
        g: level,
        b: level,
    }
}

/// The icon of the last regular swap is still fading when the ending is clicked, which
/// the game does not take.
#[test]
fn a_fading_icon_is_not_the_ending() {
    let settings = SwapProfile {
        end_on: EndOn::Swaps { count: 2 },
        ..twenty()
    };
    let (m, world) = by_hand(settings, |time, clicks| {
        let since = clicks.first().map_or(0, |first| time - first);
        gray(since.min(120) * 2)
    });
    assert_eq!(world.clicked(), [2, 1, 1, 1]);
    ended(&m, EndReason::Completed, &["1 / 2", "not recognised"]);
}

/// One more regular click was made when the swap before it showed, and its own swap shows
/// after the click on the ending loadout, which the game does not take.
#[test]
fn a_late_regular_swap_is_not_the_ending() {
    let settings = SwapProfile {
        end_on: EndOn::Swaps { count: 3 },
        ..twenty()
    };
    // Each of the first 3 clicks shows 190 ms later, and the 4th too if it is taken.
    for taken in [false, true] {
        let (m, world) = by_hand(settings.clone(), |time, clicks| {
            let shown = clicks.iter().take(if taken { 4 } else { 3 });
            let shown = shown.filter(|at| time >= **at + 190).count();
            gray(40 * u64::try_from(shown).unwrap())
        });
        let slots = world.clicked();
        assert_eq!(slots[..4], [2, 3, 4, 1], "{slots:?}");
        let ending = m.progress(world.now).ending;
        if taken {
            assert_eq!(ending, Some(EndingResult::Seen));
            assert_eq!(slots.len(), 5, "{slots:?}");
        } else {
            assert_eq!(ending, Some(EndingResult::NotSent));
            assert_eq!(slots.len(), 6, "{slots:?}");
        }
        // The third one took the place of the ending.
        ended(&m, EndReason::Completed, &["3 / 3"]);
        world.assert_clean(&m);
    }
}

/// The numbers for the test log are those that the result text is made from.
#[test]
fn the_bytes_per_click_agree_with_the_result() {
    let agree = |m: &SwapMacro| {
        let mut all = m.bytes_per_click();
        let text = m.status().text;
        all.sort_unstable();
        let (least, middle, most) = (all[0], all[all.len() / 2], all[all.len() - 1]);
        let wanted = format!("30K per click: {least} / {middle} / {most} bytes.");
        assert!(text.contains(&wanted), "{wanted} {text}");
    };
    // The third click is lost, and so are two of the three on the ending.
    let link = Link {
        deaf: [2, 20, 21].into(),
        ..small()
    };
    let (m, _) = link.play_in(watched(0), twenty(), 60_000);
    agree(&m);
    let mut wanted = vec![840; 21];
    wanted[2] = 0;
    assert_eq!(m.bytes_per_click(), wanted, "{}", m.status().text);
    let (m, _) = small().play(five(Pace::Fixed), 20_000);
    agree(&m);

    // In the order of the clicks, and unchanged by what comes after the end.
    let settings = SwapProfile {
        end_on: EndOn::Time { duration: ms(300) },
        ending_loadout: None,
        ..five(Pace::Sent).without_ports()
    };
    let mut world = World::new();
    let mut m = SwapMacro::new(settings);
    upload(&mut world, &mut m, 0, 0);
    world.start(&mut m);
    world.run_to(&mut m, 470);
    assert!(m.bytes_per_click().is_empty());
    let mut total = 0;
    for (time, more) in [(490, 900), (670, 300), (690, 100)] {
        world.run_to(&mut m, time);
        total += more;
        upload(&mut world, &mut m, total, 0);
    }
    assert_eq!(m.bytes_per_click(), [900, 400]);
    while m.status().state == RunState::Running {
        let next = world.elapsed() + 1;
        world.run_to(&mut m, next);
    }
    assert_eq!(world.clicked(), [2, 3]);
    agree(&m);
    upload(&mut world, &mut m, total + 5000, 0);
    assert_eq!(m.bytes_per_click(), [900, 400]);
    agree(&m);
    // A start that is refused has none.
    world.send(&mut m, Event::Focus(false));
    world.start(&mut m);
    assert_eq!(m.status().state, RunState::Ended(EndReason::FocusLost));
    assert!(m.bytes_per_click().is_empty());

    let offline = Link {
        connected: false,
        ..small()
    };
    let (m, _) = offline.play(five(Pace::Sent), 20_000);
    assert!(m.bytes_per_click().is_empty());
}

fn offline() -> Link {
    Link {
        connected: false,
        ..Link::new()
    }
}

/// The same profile as in `the_ending_is_no_burst_of_clicks`, but no 30K connection was
/// there when the clicking began. The regular clicks have the fixed timing.
#[test]
fn without_a_connection_the_ending_is_no_burst_either() {
    for (hold, advanced_delay) in [(0, false), (0, true), (20, false), (20, true)] {
        let settings = SwapProfile {
            advanced_delay,
            ..burst(hold)
        };
        let no_connection = "No 30K connection was seen";
        for latency in [0, 25, 100, 170] {
            let (m, world) = offline().play_in(watched(latency), settings.clone(), 60_000);
            let name = format!("{hold} ms, {latency} ms: {}", m.status().text);
            let parts = [
                "Swap done. Swaps 20 / 20",
                "seen at the watch",
                no_connection,
            ];
            ended(&m, EndReason::Completed, &parts);
            let p = m.progress(world.now);
            assert_eq!(
                (p.ending, p.missed),
                (Some(EndingResult::Seen), 0),
                "{name}"
            );
            assert!(!p.paced);
            let (ending, closed) = ending_of(&world);
            assert_eq!(ending.len(), 1, "{name}");
            assert_eq!(closed, ending[0] + hold + 180, "{name}");
            world.assert_clean(&m);
        }
        // It was on already, or the game does not take the clicks.
        let link = Link {
            deaf: (19..60).collect(),
            ..offline()
        };
        let (m, world) = link.play_in(watched(0), settings.clone(), 60_000);
        let parts = ["Swaps 19 / 20", "but no swap was seen.", no_connection];
        ended(&m, EndReason::Completed, &parts);
        let p = m.progress(world.now);
        assert_eq!((p.ending, p.missed), (Some(EndingResult::Unknown), 0));
        let (ending, closed) = ending_of(&world);
        let step = hold + 180;
        assert_eq!(ending, [0, 1, 2].map(|n| ending[0] + n * step));
        assert_eq!(closed, ending[0] + 3 * step);
        world.assert_clean(&m);
        // The first click is lost, and the second one is taken.
        let link = Link {
            deaf: [19].into(),
            ..offline()
        };
        let (m, world) = link.play_in(watched(0), settings, 60_000);
        ended(&m, EndReason::Completed, &["20 / 20", "seen at the watch"]);
        assert_eq!(ending_of(&world).0.len(), 2);
    }
    let played = |until| offline().play_in(watched(25), burst(20), until);
    let end = played(60_000).1.times(|_| true).last().copied().unwrap();
    stop_everywhere(end, 17, played);
}

/// Without a watch point nothing can end it sooner, and 0 clicks stay none.
#[test]
fn without_a_connection_an_ending_after_a_time_has_three_clicks() {
    for (ending_clicks, expected) in [(8, 3), (1, 3), (0, 0)] {
        let settings = SwapProfile {
            end_on: EndOn::Time { duration: ms(500) },
            ending_clicks,
            ..five(Pace::Sent)
        };
        let (m, world) = offline().play(settings, 20_000);
        ended(&m, EndReason::Completed, &["No 30K connection was seen"]);
        assert!(!m.status().text.contains("Ending loadout"));
        assert_eq!(m.progress(world.now).missed, 0);
        let from = PAGE_SEEN + 500 + 200;
        let ending: Vec<u64> = clicks(&world)
            .into_iter()
            .filter(|at| *at >= from)
            .collect();
        let wanted: Vec<u64> = (0..expected).map(|n| from + n * 180).collect();
        assert_eq!(ending, wanted);
        world.assert_clean(&m);
    }
}

/// A connection that only shows up after the first click does not change the ending, and
/// a missing acknowledgement on it is no error.
#[test]
fn a_connection_that_comes_later_does_not_judge_the_ending() {
    let settings = SwapProfile {
        end_on: EndOn::Time { duration: ms(500) },
        ..five(Pace::Sent)
    };
    let mut world = World::new();
    let mut m = SwapMacro::new(settings);
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.run_to(&mut m, FIRST_CLICK + 1);
    let (mut sent, mut seen) = (0, 1);
    while m.status().state == RunState::Running {
        let next = world.elapsed() + 1;
        world.run_to(&mut m, next);
        if clicks(&world).len() > seen {
            seen = clicks(&world).len();
            sent += 2400;
        }
        upload(&mut world, &mut m, sent, 0);
    }
    assert!(m.progress(world.now).sent > 3);
    let ending = world.clicked().iter().filter(|slot| **slot == 1).count();
    assert_eq!(ending, 3);
    ended(&m, EndReason::Completed, &["No 30K connection was seen"]);
    world.assert_clean(&m);
}

/// The user chose the fixed timing: the ending has the chosen number of clicks and its own
/// waits, with and without a connection.
#[test]
fn the_fixed_timing_keeps_its_ending_clicks() {
    const WAITS: [u64; 8] = [200, 50, 50, 10, 10, 10, 10, 10];
    for link in [Link::new(), offline()] {
        for ending_clicks in [0, 1, 5, 8] {
            let settings = SwapProfile {
                end_on: EndOn::Time { duration: ms(500) },
                ending_clicks,
                ..five(Pace::Fixed)
            };
            let (m, world) = link.play(settings, 20_000);
            let mut at = PAGE_SEEN + 500;
            let ending = clicks(&world).into_iter().filter(|time| *time > at);
            let ending: Vec<u64> = ending.collect();
            let count = usize::try_from(ending_clicks).unwrap();
            let wanted = WAITS.iter().take(count).map(|wait| {
                at += wait;
                at
            });
            assert_eq!(ending, wanted.collect::<Vec<_>>());
            ended(&m, EndReason::Completed, &["Swap done."]);
            world.assert_clean(&m);
        }
        // A reserved one is clicked at the rate of the others until it shows.
        let link = Link {
            deaf: (19..29).collect(),
            ..link
        };
        let settings = SwapProfile {
            pace: Pace::Fixed,
            ..burst(0)
        };
        let (m, world) = link.play_in(watched(0), settings, 60_000);
        ended(&m, EndReason::Completed, &["Swap done. Swaps 20 / 20"]);
        let (ending, _) = ending_of(&world);
        assert_eq!(ending.len(), 11);
        assert!(ending.windows(2).all(|pair| pair[1] - pair[0] == 25));
    }
}
