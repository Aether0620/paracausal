//! Smooth release, GroundSkate and Wish Wall.

mod common;

use common::*;
use limiter_macros::*;

const RMB: Input = Input::Mouse(MouseButton::Right);

// ---- 7500 Smooth release ----

fn smooth(enabled: bool) -> (SmoothRelease, World) {
    let mut world = World::new();
    let mut m = SmoothRelease::new(SmoothReleaseConfig { enabled });
    world.send(&mut m, Event::Focus(true));
    world.user_sets(&mut m, BLOCK_7500, true);
    world.expected.insert(BLOCK_7500, false);
    (m, world)
}

fn untick(m: &mut SmoothRelease, world: &mut World, right_held: bool) {
    let actions = m.untick(right_held, world.now);
    world.apply(m, actions);
}

#[test]
fn smooth_release_holds_uploads_around_the_untick() {
    let (mut m, mut world) = smooth(true);
    untick(&mut m, &mut world, true);
    let switches: Vec<_> = world
        .log
        .iter()
        .filter(|(_, action)| matches!(action, Action::SetModule { .. }))
        .map(|(_, action)| action.clone())
        .collect();
    let set = |module, on| Action::SetModule { module, on };
    assert_eq!(switches, [set(BLOCK_3074_UL, true), set(BLOCK_7500, false)]);
    world.run_to(&mut m, 5000);
    assert_eq!(world.set_times(BLOCK_3074_UL, false), [750]);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    world.assert_clean(&m);
    stop_everywhere(740, 20, |until| {
        let (mut m, mut world) = smooth(true);
        untick(&mut m, &mut world, true);
        world.run_to(&mut m, until);
        (m, world)
    });
}

#[test]
fn smooth_release_only_unticks_when_it_does_not_apply() {
    for (enabled, right_held, blocked) in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        let (mut m, mut world) = smooth(enabled);
        if blocked {
            world.user_sets(&mut m, BLOCK_3074_UL, true);
        }
        untick(&mut m, &mut world, right_held);
        assert!(!world.is_on(BLOCK_7500));
        assert_ne!(m.status().state, RunState::Running);
        world.run_to(&mut m, 5000);
        assert!(world.set_times(BLOCK_3074_UL, true).is_empty());
        assert!(world.set_times(BLOCK_3074_UL, false).is_empty());
        assert_eq!(world.is_on(BLOCK_3074_UL), blocked);
        world.assert_clean(&m);
    }
    // Whatever it knows, an untick is always passed on.
    let mut m = SmoothRelease::new(SmoothReleaseConfig { enabled: true });
    let off = Action::SetModule {
        module: BLOCK_7500,
        on: false,
    };
    assert_eq!(m.untick(true, World::new().now), [off]);
}

#[test]
fn smooth_release_leaves_uploads_to_the_user() {
    // Unblocked, and unblocked and blocked again.
    for last in [false, true] {
        let (mut m, mut world) = smooth(true);
        untick(&mut m, &mut world, true);
        world.run_to(&mut m, 300);
        world.user_sets(&mut m, BLOCK_3074_UL, false);
        if last {
            world.user_sets(&mut m, BLOCK_3074_UL, true);
        }
        world.run_to(&mut m, 5000);
        assert_eq!(world.is_on(BLOCK_3074_UL), last);
        assert!(world.set_times(BLOCK_3074_UL, false).is_empty());
        world.assert_clean(&m);
    }
}

#[test]
fn smooth_release_is_not_triggered_twice() {
    // Ticked and unticked again while uploads are held: the first hold goes on.
    let (mut m, mut world) = smooth(true);
    untick(&mut m, &mut world, true);
    world.run_to(&mut m, 400);
    world.user_sets(&mut m, BLOCK_7500, true);
    untick(&mut m, &mut world, true);
    world.expected.insert(BLOCK_7500, false);
    world.run_to(&mut m, 5000);
    assert_eq!(world.set_times(BLOCK_3074_UL, true), [0]);
    assert_eq!(world.set_times(BLOCK_3074_UL, false), [750]);
    world.assert_clean(&m);

    // Another macro's untick arrives as an event and starts nothing.
    let (mut m, mut world) = smooth(true);
    world.user_sets(&mut m, BLOCK_3074_UL, true);
    world.user_sets(&mut m, BLOCK_7500, false);
    world.user_sets(&mut m, BLOCK_3074_UL, false);
    assert!(world.log.is_empty());
    assert_eq!(m.next_deadline(), None);
}

// ---- GroundSkate ----

const JUMP: Input = Input::Key(0x20);
const ATTACK: Input = Input::Key(0x43);
const DIVE: Input = Input::Key(0x58);
const KINETIC: Input = Input::Key(0x31);
const ENERGY: Input = Input::Key(0x32);
const POWER: Input = Input::Key(0x33);
const ESCAPE: Input = Input::Key(0x1B);

fn keys() -> GameKeys {
    GameKeys {
        jump: Some(JUMP),
        light_attack: Some(ATTACK),
        air_dive: Some(DIVE),
        kinetic: Some(KINETIC),
        energy: Some(ENERGY),
        power: Some(POWER),
        ..GameKeys::default()
    }
}

fn skate(config: GroundSkateConfig, until: u64) -> (GroundSkate, World) {
    let mut world = World::new();
    let mut m = GroundSkate::new(config);
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.run_to(&mut m, until);
    (m, world)
}

#[test]
fn ground_skate_presses_the_keys_in_time() {
    let plain = GroundSkateConfig {
        keys: keys(),
        ..GroundSkateConfig::default()
    };
    let (m, world) = skate(plain, 5000);
    let taps = |list: &[(Input, u64)]| -> Vec<_> {
        list.iter()
            .map(|(key, time)| (*key, *time, *time + 35))
            .collect()
    };
    let middle = [(JUMP, 0), (ATTACK, 10), (JUMP, 110), (DIVE, 120)];
    assert_eq!(world.presses(), taps(&middle));
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    world.assert_clean(&m);
    // Never touches a port.
    assert!(world.modules.is_empty());
    // Stopped with two keys down: both come up at once.
    for time in [20, 130] {
        for lose_focus in [false, true] {
            let (mut m, mut world) = skate(plain, time);
            assert_eq!(world.held.len(), 2, "{time} ms");
            if lose_focus {
                world.send(&mut m, Event::Focus(false));
            } else {
                world.cancel(&mut m);
            }
            world.assert_clean(&m);
        }
    }

    for (kinetic, last) in [(true, KINETIC), (false, ENERGY)] {
        let all = GroundSkateConfig {
            swap_to_sword: true,
            swap_off_sword: true,
            swap_off_to_kinetic: kinetic,
            ..plain
        };
        let (_, world) = skate(all, 5000);
        let mut expected = vec![(POWER, 0)];
        expected.extend(middle.map(|(key, time)| (key, time + 600)));
        expected.push((last, 730));
        assert_eq!(world.presses(), taps(&expected));
        stop_everywhere(770, 5, |until| skate(all, until));
    }
}

#[test]
fn ground_skate_needs_keys_and_the_game() {
    let mut config = GroundSkateConfig {
        keys: GameKeys {
            energy: None,
            ..keys()
        },
        swap_off_sword: true,
        ..GroundSkateConfig::default()
    };
    // Only the keys it presses.
    assert_eq!(skate(config, 0).0.status().state, RunState::Running);
    config.swap_off_to_kinetic = false;
    let (m, world) = skate(config, 0);
    assert_eq!(m.status().state, RunState::Ended(EndReason::NotConfigured));
    assert!(m.status().text.contains("energy weapon"));
    assert!(world.presses().is_empty());

    config.keys = keys();
    for focus in [None, Some(false)] {
        let mut world = World::new();
        let mut m = GroundSkate::new(config);
        if let Some(focus) = focus {
            world.send(&mut m, Event::Focus(focus));
        }
        world.start(&mut m);
        assert_eq!(m.status().state, RunState::Ended(EndReason::FocusLost));
        assert!(world.presses().is_empty());
    }

    // A second start changes nothing.
    let (mut m, mut world) = skate(config, 50);
    let before = world.log.len();
    world.start(&mut m);
    assert_eq!(world.log.len(), before);
}

// ---- Wish Wall ----

const RELOAD: Input = Input::Key(0x52);
const FORWARD: Input = Input::Key(0x57);
const BACK: Input = Input::Key(0x53);

fn wish(config: WishWallConfig, until: u64) -> (WishWall, World) {
    let mut world = World::new();
    let mut m = WishWall::new(config);
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.run_to(&mut m, until);
    (m, world)
}

fn wish_config(wish: Wish) -> WishWallConfig {
    WishWallConfig {
        wish: Some(wish),
        sensitivity: Some(6.0),
        ..WishWallConfig::default()
    }
}

/// Where the mouse is after each move, with the time.
fn aims(world: &World) -> Vec<(u64, i32, i32)> {
    let (mut x, mut y) = (0, 0);
    let mut all = Vec::new();
    for (time, action) in &world.log {
        if let Action::MoveMouseBy { dx, dy } = action {
            (x, y) = (x + dx, y + dy);
            all.push((*time, x, y));
        }
    }
    all
}

#[test]
fn every_wish_has_its_shots() {
    let shots = [
        124, 68, 66, 214, 165, 141, 152, 150, 24, 64, 147, 108, 166, 102,
    ];
    for (wish_, shots) in Wish::ALL.into_iter().zip(shots) {
        let (m, world) = wish(wish_config(wish_), 60_000);
        assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
        let presses = world.presses();
        let fired = presses.iter().filter(|p| p.0 == LMB).count();
        assert_eq!(fired, shots, "{wish_:?}");
        let held = |p: &&(Input, u64, u64)| p.0 == LMB && p.2 - p.1 == 35;
        assert_eq!(presses.iter().filter(held).count(), shots, "{wish_:?}");
        // Shuro Chi reloads once on the way.
        let reloads: Vec<_> = presses.iter().filter(|p| p.0 == RELOAD).collect();
        let expected = if wish_ == Wish::ShuroChi { 2 } else { 1 };
        assert_eq!(reloads.len(), expected, "{wish_:?}");
        assert!(reloads.iter().all(|p| p.2 - p.1 == 35));
        world.assert_clean(&m);
        assert!(world.modules.is_empty());
    }
}

#[test]
fn a_wish_is_aimed_and_timed_like_the_original() {
    // Glittering Key starts 3, 8, 13, 18, 20, 1, 6, 5.
    let base = [
        (515, 0),
        (515, 250),
        (515, 480),
        (515, 720),
        (1005, 720),
        (0, 0),
        (0, 220),
        (1005, 20),
    ];
    for (speed, cycle, recoil) in [
        (WishSpeed::Slow, 110, [0, 4, 8, 12, 16, 20, 24, 28]),
        (WishSpeed::Normal, 100, [0, 4, 8, 12, 15, 18, 21, 24]),
        (WishSpeed::Fast, 90, [0, 3, 6, 9, 12, 15, 18, 20]),
    ] {
        let config = WishWallConfig {
            speed,
            ..wish_config(Wish::GlitteringKey)
        };
        let (_, world) = wish(config, 5000);
        let expected: Vec<_> = (0..)
            .zip(base.iter().zip(recoil))
            .map(|(i, ((x, y), recoil))| {
                // Not before the button is up after the last shot.
                let held = if i > 0 { 35 } else { 0 };
                (150 + i * cycle + held, *x, y + recoil)
            })
            .collect();
        assert_eq!(aims(&world)[..8], expected);
        let shots: Vec<_> = world.presses()[..8].iter().map(|p| p.1).collect();
        assert_eq!(shots, (1..=8).map(|i| 150 + i * cycle).collect::<Vec<_>>());
    }
}

/// Every shot of every wish: the button and the reload key are never down together,
/// the mouse stays still meanwhile, and the shots come when and where they always did.
#[test]
fn the_aim_and_the_reload_wait_for_the_button() {
    for (speed, cycle, before) in [
        (WishSpeed::Slow, 110, 0xBFBB_0CBD_4898_F2AA),
        (WishSpeed::Normal, 100, 0x442A_956D_67EC_D3E0),
        (WishSpeed::Fast, 90, 0x8A99_F1D4_37D4_8F8A),
    ] {
        // Of the time and place of each shot.
        let mut hash = 0_u64;
        for wish_ in Wish::ALL {
            let name = format!("{wish_:?}, {speed:?}");
            let config = WishWallConfig {
                speed,
                ..wish_config(wish_)
            };
            let (_, world) = wish(config, 60_000);
            let (mut x, mut y, mut moved) = (0, 0, 0);
            let (mut down, mut up, mut shot, mut reloaded) = (false, 0, None, None);
            for (time, action) in &world.log {
                match *action {
                    Action::MoveMouseBy { dx, dy } => {
                        assert!(!down, "{name}: moved at {time} ms");
                        (x, y, moved) = (x + dx, y + dy, *time);
                    }
                    Action::PressIfUp(RELOAD) => {
                        assert!(!down, "{name}: reload at {time} ms");
                        assert!(*time >= up, "{name}");
                    }
                    Action::Release(RELOAD) => reloaded = Some(*time),
                    Action::PressIfUp(LMB) => {
                        // Shuro Chi's second part comes later by the longer reload.
                        let later = if reloaded.is_some() { 40 } else { 0 };
                        for part in [i64::try_from(time - later).unwrap(), x.into(), y.into()] {
                            hash = (hash ^ part as u64).wrapping_mul(0x0100_0000_01B3);
                        }
                        // The first one, and the first after a reload, rest longer.
                        let first = shot.is_none_or(|shot| Some(shot) < reloaded);
                        let rest = if first { cycle } else { cycle - 35 };
                        assert!(time - moved >= rest, "{name}: {} ms", time - moved);
                        if let (Some(shot), false) = (shot, first) {
                            // More than one cycle only after a skipped symbol.
                            assert_eq!((time - shot) % cycle, 0, "{name} at {time} ms");
                        }
                        (down, shot) = (true, Some(*time));
                    }
                    Action::Release(LMB) => (down, up) = (false, *time),
                    _ => {}
                }
            }
        }
        assert_eq!(hash, before, "{speed:?}");
    }
}

#[test]
fn a_shot_ends_with_the_macro() {
    // The first shot comes at 250 ms, and the reload 35 ms after the last one.
    let last = 150 + 131 * 100;
    let shots = [250, 270, 284, last, last + 20, last + 34].map(|time| (time, LMB));
    let reload = [last + 35, last + 69].map(|time| (time, RELOAD));
    for (time, input) in shots.into_iter().chain(reload) {
        for stop in 0..3 {
            let (mut m, mut world) = wish(wish_config(Wish::Failsafe), time);
            assert_eq!(world.held, [input].into(), "{time} ms");
            match stop {
                0 => world.cancel(&mut m),
                1 => world.send(&mut m, Event::Focus(false)),
                _ => world.down(&mut m, ESCAPE),
            }
            world.assert_clean(&m);
        }
    }
    let (_, world) = wish(wish_config(Wish::Failsafe), 285);
    assert!(world.held.is_empty());
}

#[test]
fn rests_do_not_shoot_and_make_the_offset_odd() {
    // Failsafe: 14, 7, 8, 9, 12, 13, then four rests, then 14.
    let config = WishWallConfig {
        speed: WishSpeed::Slow,
        ..wish_config(Wish::Failsafe)
    };
    let (_, world) = wish(config, 3000);
    let rest: Vec<_> = aims(&world)[6..9].iter().map(|a| (a.1, a.2)).collect();
    // The first rest makes 24 a 23, and the next ones do not move the mouse.
    assert_eq!(rest, [(515, 334), (515, 333), (770, 480 + 23)]);
    assert_eq!(aims(&world)[8].0, 150 + 10 * 110);
    let shots: Vec<_> = world.presses().iter().map(|p| p.1).collect();
    assert_eq!(shots[5..7], [150 + 6 * 110, 150 + 11 * 110]);
}

#[test]
fn rounding_errors_do_not_add_up() {
    for sensitivity in [1.0, 6.5, 7.0, 13.0, 100.0] {
        let config = |sensitivity| WishWallConfig {
            sensitivity: Some(sensitivity),
            ..wish_config(Wish::PetrasRun)
        };
        // Without rounding, and without the moves that rounding leaves out.
        let last = |world: &World| aims(world).last().copied().unwrap();
        let (_, exact) = wish(config(6.0), 60_000);
        let (_, world) = wish(config(sensitivity), 60_000);
        let ((_, x, y), (_, ex, ey)) = (last(&world), last(&exact));
        let scaled = |units: i32| (f64::from(units) * 6.0 / sensitivity).round() as i32;
        assert_eq!((x, y), (scaled(ex), scaled(ey)), "{sensitivity}");
    }
}

#[test]
fn shuro_chi_reloads_between_its_parts() {
    let (_, world) = wish(wish_config(Wish::ShuroChi), 60_000);
    let presses = world.presses();
    let reload = presses.iter().position(|p| p.0 == RELOAD).unwrap();
    assert_eq!(reload, 180);
    // Once the button is up.
    let start = 150 + 180 * 100 + 35;
    assert_eq!(presses[reload], (RELOAD, start, start + 35));
    // The next aim comes 2.1 s after that, and its shot 100 ms later.
    assert_eq!(presses[reload + 1].1, start + 35 + 2100 + 100);
}

#[test]
fn stepping_on_needs_a_still_mouse() {
    let mut config = wish_config(Wish::Failsafe);
    config.step_on = true;
    // The entries, the last hold, the reload, the last aim and the wait.
    let entries = 131;
    let done = 150 + entries * 100 + 35 + 35 + 100 + 500;
    for (moved, steps) in [(20, true), (21, false)] {
        let (mut m, mut world) = wish(config, 100);
        // Before the first shot it does not count.
        world.send(&mut m, Event::MouseMoved { dx: 500, dy: 500 });
        world.run_to(&mut m, 1000);
        world.send(&mut m, Event::MouseMoved { dx: -20, dy: moved });
        world.run_to(&mut m, 60_000);
        let walk: Vec<_> = world
            .presses()
            .into_iter()
            .filter(|p| p.0 == FORWARD || p.0 == BACK)
            .collect();
        let expected = [
            (FORWARD, done, done + 400),
            (BACK, done + 1000, done + 1450),
        ];
        assert_eq!(walk, if steps { &expected[..] } else { &[] });
        assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
        world.assert_clean(&m);
    }
    config.step_on = false;
    let (_, world) = wish(config, 60_000);
    assert!(world.presses().iter().all(|p| p.0 != FORWARD));
}

#[test]
fn wish_wall_uses_destinys_keys() {
    let mut config = wish_config(Wish::Failsafe);
    config.step_on = true;
    config.keys = GameKeys {
        shoot: Some(RMB),
        reload: Some(JUMP),
        forward: Some(KINETIC),
        back: Some(ENERGY),
        ..GameKeys::default()
    };
    let (_, world) = wish(config, 60_000);
    let used: std::collections::BTreeSet<_> = world.presses().iter().map(|p| p.0).collect();
    assert_eq!(used, [RMB, JUMP, KINETIC, ENERGY].into());
}

#[test]
fn wish_wall_refuses_to_start_unprepared() {
    let good = wish_config(Wish::Riven);
    let bad = [
        WishWallConfig { wish: None, ..good },
        WishWallConfig {
            sensitivity: None,
            ..good
        },
        WishWallConfig {
            sensitivity: Some(0.9),
            ..good
        },
        WishWallConfig {
            sensitivity: Some(100.5),
            ..good
        },
        WishWallConfig {
            sensitivity: Some(f64::NAN),
            ..good
        },
    ];
    for config in bad {
        let (m, world) = wish(config, 1000);
        assert_eq!(m.status().state, RunState::Ended(EndReason::NotConfigured));
        assert_eq!(world.log.len(), 1);
    }
    let mut world = World::new();
    let mut m = WishWall::new(good);
    world.start(&mut m);
    assert_eq!(m.status().state, RunState::Ended(EndReason::FocusLost));
}

#[test]
fn wish_wall_stops_on_escape_its_key_and_lost_focus() {
    let press = |m: &mut WishWall, world: &mut World, down| {
        let actions = m.hotkey(down, world.now);
        world.apply(m, actions);
    };
    let begin = || {
        let mut world = World::new();
        let mut m = WishWall::new(wish_config(Wish::Riven));
        world.send(&mut m, Event::Focus(true));
        press(&mut m, &mut world, true);
        (m, world)
    };
    let (mut m, mut world) = begin();
    // Waits for the key, however long that takes, and 150 ms more.
    assert_eq!(m.next_deadline(), None);
    world.run_to(&mut m, 400);
    press(&mut m, &mut world, false);
    // Too early to be meant as a stop.
    world.run_to(&mut m, 499);
    press(&mut m, &mut world, true);
    press(&mut m, &mut world, false);
    assert_eq!(m.status().state, RunState::Running);
    world.run_to(&mut m, 2000);
    assert_eq!(aims(&world)[0].0, 550);
    press(&mut m, &mut world, true);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Cancelled));
    world.assert_clean(&m);
    // Coming up again does not start anything.
    press(&mut m, &mut world, false);
    assert_eq!(m.next_deadline(), None);

    let (mut m, mut world) = begin();
    press(&mut m, &mut world, false);
    world.run_to(&mut m, 2000);
    world.tap(&mut m, ESCAPE);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Cancelled));
    world.assert_clean(&m);

    let mut config = wish_config(Wish::Failsafe);
    config.step_on = true;
    // The reload, the end and the steps are after 13 s.
    stop_everywhere(15_440, 35, |until| wish(config, until));
}
