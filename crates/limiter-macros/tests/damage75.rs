//! 75 Damage in a simulated inventory.

mod common;

use std::sync::OnceLock;

use common::*;
use limiter_macros::*;

const RMB: Input = Input::Mouse(MouseButton::Right);
const KEEP_3074: Module = Module::Buffering(Port::P3074);
const KEEP_7500: Module = Module::Buffering(Port::P7500);

/// An icon of coloured blocks.
fn icon(seed: u32) -> GunIcon {
    let mut rgb = Vec::new();
    for y in 0..96_u32 {
        for x in 0..96_u32 {
            for color in 0..3 {
                let block = (y / 12) * 8 + x / 12;
                let mut mix = (block * 3 + color + seed * 1000).wrapping_mul(2_654_435_761);
                mix = (mix ^ mix >> 15).wrapping_mul(0x85EB_CA6B);
                rgb.push(u8::try_from((mix ^ mix >> 13) & 0xFF).unwrap());
            }
        }
    }
    GunIcon::new(96, 96, &rgb).unwrap()
}

/// A shape on the yellow background that exotic guns share.
fn exotic(shape: u32) -> GunIcon {
    let mut rgb = Vec::new();
    for y in 0..96_u32 {
        for x in 0..96_u32 {
            // Slanted bars at different places and of different widths.
            let (cx, cy) = (20 + shape * 13 % 40, 30 + shape * 29 % 40);
            let gun = match shape % 3 {
                0 => (y + x / 3).abs_diff(cy + 20) < 7 || x.abs_diff(cx) < 6 && y > cy,
                1 => (y + 60).abs_diff(cy + x) < 9 || (x + y).abs_diff(120) < 5,
                _ => (x + 40).abs_diff(cy + y) < 5 || y.abs_diff(cy) < 6 || x.abs_diff(60) < 8,
            };
            let light = 60 + u8::try_from(y).unwrap();
            let gold = [light + 60, light + 30, light / 2];
            rgb.extend(if gun { [35, 38, 45] } else { gold });
        }
    }
    GunIcon::new(96, 96, &rgb).unwrap()
}

fn config() -> Damage75Config {
    static CONFIG: OnceLock<Damage75Config> = OnceLock::new();
    let config = CONFIG.get_or_init(|| Damage75Config {
        // The first look of each is not the one on the screen.
        duality: vec![icon(3), icon(1)],
        lorentz: vec![icon(4), icon(2)],
        ..Damage75Config::default()
    });
    config.clone()
}

/// In front, but not started.
fn ready(guns: Guns) -> (Damage75, World) {
    let mut world = World::new();
    world.guns = Some(guns);
    let mut m = Damage75::new(config());
    world.send(&mut m, Event::Focus(true));
    (m, world)
}

fn run(guns: Guns, until: u64) -> (Damage75, World) {
    let (mut m, mut world) = ready(guns);
    world.start(&mut m);
    world.run_to(&mut m, until);
    (m, world)
}

fn guns(world: &World) -> &Guns {
    world.guns.as_ref().unwrap()
}

fn held(world: &World, input: Input) -> Vec<(u64, u64)> {
    let presses = world.presses().into_iter();
    presses
        .filter(|p| p.0 == input)
        .map(|p| (p.1, p.2))
        .collect()
}

#[test]
fn a_run_from_duality_keeps_every_time() {
    let (mut m, mut world) = run(Guns::new(false), 5630);
    // 250 ms on the slot, two looks, 150 ms on the gun, the click, 150 ms.
    // Then again with Duality first: 600 ms to see that it is equipped.
    let shots = [2130, 5520];
    assert_eq!(guns(&world).clicks, [475, 3055, 3865]);
    assert_eq!(
        held(&world, LMB),
        [
            (475, 500),
            (2130, 2230),
            (3055, 3080),
            (3865, 3890),
            (5520, 5620)
        ]
    );
    assert_eq!(
        held(&world, F1),
        [(0, 30), (650, 680), (2580, 2610), (4040, 4070)]
    );
    assert_eq!(held(&world, RMB)[0], (1130, 2580));
    // Each 35 ms before the click on Lorentz Driver.
    assert_eq!(world.set_times(BLOCK_7500, true), [440, 3830]);
    assert_eq!(world.set_times(BLOCK_7500, false), shots.map(|t| t + 50));
    assert_eq!(world.set_times(BLOCK_3074_UL, true), shots);
    assert_eq!(world.set_times(BLOCK_3074_UL, false), [2880]);
    assert_eq!(m.status().text, "75 Damage: shot 2");

    world.run_to(&mut m, 60_000);
    assert_eq!(m.status().state, RunState::Running);
    let blocks = world.set_times(BLOCK_3074_UL, true);
    // A round takes 3390 ms without the time that looking takes.
    assert!(blocks.windows(2).all(|pair| pair[1] - pair[0] == 3390));
    world.cancel(&mut m);
    world.run_to(&mut m, 61_000);
    world.assert_clean(&m);
}

#[test]
fn the_untick_can_be_set() {
    assert_eq!(Damage75Config::default().untick_after, ms(1500));
    // Beyond the limits, the limit counts.
    for (set, untick) in [
        (0, 700),
        (700, 700),
        (1300, 1300),
        (1500, 1500),
        (3000, 3000),
        (90_000, 3000),
    ] {
        let mut world = World::new();
        world.guns = Some(Guns::new(false));
        let mut m = Damage75::new(Damage75Config {
            untick_after: ms(set),
            ..config()
        });
        world.send(&mut m, Event::Focus(true));
        world.start(&mut m);
        world.run_to(&mut m, 4000);
        let closed = held(&world, F1)[1].1;
        assert_eq!(closed, 680);
        assert_eq!(
            world.set_times(BLOCK_7500, false)[0],
            closed + untick,
            "{set}"
        );
        let shot = closed + untick - 50;
        assert_eq!(held(&world, LMB)[1], (shot, shot + 100), "{set}");
        assert_eq!(world.set_times(BLOCK_3074_UL, true)[0], shot, "{set}");
        // The menu takes as long to close as always.
        assert_eq!(held(&world, RMB)[0].0, closed + 450, "{set}");
        world.cancel(&mut m);
        ends_clean(m, world, EndReason::Cancelled);
    }
}

#[test]
fn a_run_from_lorentz_driver_equips_duality_first() {
    let (_, world) = run(Guns::new(true), 1500);
    // Not before Duality is equipped and the mouse is on Lorentz Driver.
    assert_eq!(world.set_times(BLOCK_7500, true), [1250]);
    assert!(world.set_times(BLOCK_7500, false).is_empty());
    assert_eq!(guns(&world).clicks, [475, 1285]);
}

#[test]
fn the_real_matcher_finds_its_way() {
    let mut scene = Guns::new(true);
    scene.icons = Some([icon(1), icon(2), icon(5)]);
    let (m, world) = run(scene, 3000);
    assert_eq!(guns(&world).clicks, [475, 1285], "{:?}", m.status());
    assert_eq!(world.set_times(BLOCK_3074_UL, true).len(), 1);
}

#[test]
fn another_exotic_gun_in_the_slot_is_swapped_for_duality_first() {
    // All three have the same background.
    let mut world = World::new();
    let mut scene = Guns::third();
    scene.icons = Some([exotic(0), exotic(1), exotic(2)]);
    world.guns = Some(scene);
    let mut m = Damage75::new(Damage75Config {
        duality: vec![exotic(0)],
        lorentz: vec![exotic(1)],
        ..Damage75Config::default()
    });
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.run_to(&mut m, 12_000);
    let status = m.status();
    assert_eq!(status.state, RunState::Running, "{}", status.text);
    assert!(status.text.contains("shot 3"), "{}", status.text);
    // Duality was equipped, which the slot showed, before 7500 was held.
    let first_shot = world.set_times(BLOCK_3074_UL, true)[0];
    let first_tick = world.set_times(BLOCK_7500, true)[0];
    assert_eq!(first_tick, guns(&world).clicks[1] - 35);
    assert_eq!(world.set_times(BLOCK_7500, false)[0], first_shot + 50);
    assert!((3500..4500).contains(&first_shot), "{first_shot}");
    // One click for Duality, then as always.
    assert_eq!(held(&world, F1)[0], (0, 30));
    assert!(held(&world, F1)[1].0 > guns(&world).clicks[1]);
    world.cancel(&mut m);
    ends_clean(m, world, EndReason::Cancelled);

    // The same if Duality has to be clicked twice, or the key was missed.
    for change in [
        (|guns: &mut Guns| guns.deaf_clicks = 1) as fn(&mut Guns),
        |guns| guns.deaf_presses = vec![0],
        |guns| guns.open = true,
    ] {
        let mut scene = Guns::third();
        change(&mut scene);
        let (m, world) = run(scene, 12_000);
        assert!(m.status().text.contains("shot"), "{}", m.status().text);
        assert!(!m.status().text.contains("try"), "{}", m.status().text);
        assert_eq!(guns(&world).beside[1].0, Weapon::Third);
    }
}

#[test]
fn it_waits_for_the_users_left_button() {
    let hold = |m: &mut Damage75, world: &mut World, down| {
        world.guns.as_mut().unwrap().user_holds = down;
        world.input(m, LMB, down, ORIGIN);
    };
    // Held from before the click until 900 ms after it.
    let (mut m, mut world) = run(Guns::new(false), 300);
    hold(&mut m, &mut world, true);
    world.run_to(&mut m, 1400);
    assert!(guns(&world).clicks.is_empty());
    hold(&mut m, &mut world, false);
    world.run_to(&mut m, 5000);
    assert_eq!(guns(&world).clicks[0], 1435);
    assert!(!m.status().text.contains("try"));

    // Held for good.
    let (mut m, mut world) = run(Guns::new(false), 300);
    hold(&mut m, &mut world, true);
    world.run_to(&mut m, 3000);
    let text = m.status().text;
    assert!(
        text.contains("try 2 of 5") && text.contains("left mouse button"),
        "{text}"
    );
    world.run_to(&mut m, 30_000);
    assert!(guns(&world).clicks.is_empty());
    assert!(m.status().text.contains("5 failures in a row"));
    ends_clean(m, world, EndReason::TimedOut);
}

#[test]
fn it_waits_for_the_users_left_button_before_the_shot() {
    // Held while it aims, until 870 ms after the shot was due.
    let (mut m, mut world) = run(Guns::new(false), 1500);
    world.input(&mut m, LMB, true, ORIGIN);
    world.run_to(&mut m, 3000);
    assert_eq!(held(&world, LMB), [(475, 500)]);
    assert!(world.set_times(BLOCK_3074_UL, true).is_empty());
    world.input(&mut m, LMB, false, ORIGIN);
    world.run_to(&mut m, 5000);
    assert_eq!(held(&world, LMB)[1], (3035, 3135));
    assert_eq!(world.set_times(BLOCK_3074_UL, true), [3035]);
    assert_eq!(world.set_times(BLOCK_7500, false)[0], 3085);
    assert!(!m.status().text.contains("try"));

    // Held for good. Nothing stays blocked or pressed.
    let (mut m, mut world) = run(Guns::new(false), 1500);
    world.input(&mut m, LMB, true, ORIGIN);
    world.run_to(&mut m, 4130);
    let text = m.status().text;
    assert!(
        text.contains("try 2 of 5") && text.contains("the shot was not possible"),
        "{text}"
    );
    assert_eq!(held(&world, RMB), [(1130, 4130)]);
    assert_eq!(world.set_times(BLOCK_7500, false), [4130]);
    world.input(&mut m, LMB, false, ORIGIN);
    world.run_to(&mut m, 12_000);
    assert!(m.status().text.contains("shot"), "{}", m.status().text);
    world.cancel(&mut m);
    ends_clean(m, world, EndReason::Cancelled);

    // Stopped while it waits.
    for time in (1500..4500).step_by(50) {
        for lose_focus in [false, true] {
            let (mut m, mut world) = run(Guns::new(false), 1500);
            world.input(&mut m, LMB, true, ORIGIN);
            world.run_to(&mut m, time);
            let reason = if lose_focus {
                world.send(&mut m, Event::Focus(false));
                EndReason::FocusLost
            } else {
                world.cancel(&mut m);
                EndReason::Cancelled
            };
            ends_clean(m, world, reason);
        }
    }
}

#[test]
fn a_lost_swap_starts_again_from_duality() {
    // The click on Lorentz Driver is lost in the third round, in the first 4, and
    // always.
    for (lost, shots, ends) in [
        (vec![4], 0, false),
        ((0..4).collect(), 0, false),
        ((0..99).collect::<Vec<_>>(), 5, true),
    ] {
        let mut scene = Guns::new(false);
        let count = lost.len();
        scene.lost_clicks = lost;
        let (mut m, mut world) = run(scene, 40_000);
        let status = m.status();
        if ends {
            assert_eq!(world.set_times(BLOCK_3074_UL, true).len(), shots);
            assert!(
                status.text.contains("5 failures in a row"),
                "{}",
                status.text
            );
            assert!(
                status.text.contains("Lorentz Driver was not equipped"),
                "{}",
                status.text
            );
        } else {
            assert_eq!(status.state, RunState::Running, "{count}: {}", status.text);
            let tries = |a: &Action| matches!(a, Action::Status(text) if text.contains("try"));
            assert_eq!(world.times(tries).len(), count);
            world.cancel(&mut m);
        }
        // Both ports are free at each new try, and nothing is pressed.
        let mut on = std::collections::BTreeSet::new();
        let mut down = std::collections::BTreeSet::new();
        for (_, action) in &world.log {
            match action {
                Action::SetModule { module, on: true } if matches!(module, Module::Block(..)) => {
                    on.insert(*module);
                }
                Action::SetModule { module, on: false } => {
                    on.remove(module);
                }
                Action::Press(input) | Action::PressIfUp(input) => {
                    down.insert(*input);
                }
                Action::Release(input) => {
                    down.remove(input);
                }
                Action::Status(text) if text.contains("try") => {
                    assert!(on.is_empty() && down.is_empty(), "{on:?} {down:?}");
                }
                _ => {}
            }
        }
        let reason = if ends {
            EndReason::TimedOut
        } else {
            EndReason::Cancelled
        };
        ends_clean(m, world, reason);
    }
}

#[test]
fn a_success_resets_the_count() {
    // Every other round fails, far more than five times.
    let mut scene = Guns::new(false);
    // A failed round has one click, the next one as well, and later ones two.
    scene.lost_clicks = (0..20).map(|round| round * 3).collect();
    let (m, world) = run(scene, 90_000);
    assert_eq!(m.status().state, RunState::Running, "{}", m.status().text);
    let tries = |a: &Action| matches!(a, Action::Status(text) if text.contains("try"));
    assert!(world.times(tries).len() > 6);
}

/// Stops it, and checks what has to be true after every end.
fn ends_clean(mut m: Damage75, mut world: World, reason: EndReason) {
    let time = world.elapsed();
    assert_eq!(m.status().state, RunState::Ended(reason), "at {time}");
    assert!(!world.is_on(BLOCK_7500), "7500 at {time}");
    for button in [LMB, RMB] {
        assert!(!world.held.contains(&button), "{button:?} at {time}");
    }
    let before = world.log.len();
    world.run_to(&mut m, time + 10_000);
    // Only the inventory key comes up later.
    assert!(world.log.len() <= before + 1);
    world.assert_clean(&m);
    if reason != EndReason::FocusLost {
        assert!(!guns(&world).open, "inventory at {time}");
    }
    assert!(m.cancel(world.now).is_empty());
}

#[test]
fn stopping_anywhere_cleans_up() {
    for first in [false, true] {
        for time in (0..7000).step_by(10) {
            // Uploads are the user's own in the second run.
            let begin = || {
                let (mut m, mut world) = ready(Guns::new(first));
                for module in [KEEP_3074, KEEP_7500] {
                    world.user_sets(&mut m, module, false);
                }
                if first {
                    world.user_sets(&mut m, BLOCK_3074_UL, true);
                }
                world.start(&mut m);
                world.run_to(&mut m, time);
                (m, world)
            };
            let (mut m, mut world) = begin();
            world.cancel(&mut m);
            assert_eq!(world.is_on(BLOCK_3074_UL), first);
            ends_clean(m, world, EndReason::Cancelled);

            let (mut m, mut world) = begin();
            let before = world.presses().len();
            world.send(&mut m, Event::Focus(false));
            assert_eq!(world.presses().len(), before, "pressed at {time}");
            assert!(world.held.is_empty());
            ends_clean(m, world, EndReason::FocusLost);
        }
    }
}

#[test]
fn stopping_between_tries_cleans_up() {
    let lost = |guns: &mut Guns| guns.lost_clicks = (0..99).collect();
    let held = |guns: &mut Guns| guns.user_holds = true;
    let closed = |guns: &mut Guns| guns.deaf_presses = vec![0, 1];
    for change in [lost as fn(&mut Guns), held, closed] {
        for third in [false, true] {
            for time in (0..9000).step_by(30) {
                for lose_focus in [false, true] {
                    let mut scene = if third {
                        Guns::third()
                    } else {
                        Guns::new(false)
                    };
                    change(&mut scene);
                    let holds = scene.user_holds;
                    let (mut m, mut world) = ready(scene);
                    world.start(&mut m);
                    if holds {
                        world.input(&mut m, LMB, true, ORIGIN);
                    }
                    world.run_to(&mut m, time);
                    let reason = if lose_focus {
                        world.send(&mut m, Event::Focus(false));
                        EndReason::FocusLost
                    } else {
                        world.cancel(&mut m);
                        EndReason::Cancelled
                    };
                    assert_eq!(m.status().state, RunState::Ended(reason), "at {time}");
                    assert!(!world.is_on(BLOCK_7500));
                    world.run_to(&mut m, time + 10_000);
                    world.assert_clean(&m);
                }
            }
        }
    }
}

#[test]
fn what_is_held_is_kept_for_sending() {
    let (mut m, mut world) = ready(Guns::new(false));
    for module in [KEEP_3074, KEEP_7500] {
        world.user_sets(&mut m, module, false);
    }
    world.start(&mut m);
    world.run_to(&mut m, 3000);
    let order: Vec<_> = world
        .log
        .iter()
        .filter_map(|(time, action)| match action {
            Action::SetModule { module, on } => Some((*time, *module, *on)),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        [
            (440, KEEP_7500, true),
            (440, BLOCK_7500, true),
            (2130, KEEP_3074, true),
            (2130, BLOCK_3074_UL, true),
            (2180, BLOCK_7500, false),
            (2880, BLOCK_3074_UL, false),
            (2880, KEEP_3074, false),
        ]
    );
}

#[test]
fn uploads_the_user_blocked_stay_blocked() {
    let (mut m, mut world) = ready(Guns::new(false));
    world.user_sets(&mut m, BLOCK_3074_UL, true);
    world.start(&mut m);
    world.run_to(&mut m, 5000);
    assert!(world.set_times(BLOCK_3074_UL, false).is_empty());
    assert_eq!(world.set_times(BLOCK_7500, false), [2180]);
    assert!(world.is_on(BLOCK_3074_UL));

    // The user takes over in the middle of a hold.
    let (mut m, mut world) = run(Guns::new(false), 2300);
    world.user_sets(&mut m, BLOCK_3074_UL, false);
    world.user_sets(&mut m, BLOCK_3074_UL, true);
    world.run_to(&mut m, 5000);
    assert!(world.is_on(BLOCK_3074_UL));
    world.cancel(&mut m);
    assert!(world.is_on(BLOCK_3074_UL));
}

#[test]
fn no_gun_in_the_slot_ends_it() {
    let mut scene = Guns::new(false);
    scene.hide_slot = true;
    let (m, world) = run(scene, 30_000);
    assert!(m.status().text.contains("energy slot"));
    // Twice for each try. The second press may have closed it, so there is no third.
    let times: Vec<u64> = held(&world, F1).iter().map(|press| press.0).collect();
    assert_eq!(times, (0..10).map(|n| n * 2180).collect::<Vec<_>>());
    ends_clean(m, world, EndReason::TimedOut);

    for (picture, text) in [
        (Picture::Failed, "could not be read"),
        (Picture::Never, "energy slot"),
    ] {
        let mut scene = Guns::new(false);
        scene.picture = picture;
        let (m, world) = run(scene, 30_000);
        assert!(m.status().text.contains(text), "{}", m.status().text);
        ends_clean(m, world, EndReason::TimedOut);
    }
}

#[test]
fn a_missed_key_press_is_repeated_once() {
    // Also the very first.
    let mut scene = Guns::new(false);
    scene.deaf_presses = vec![0];
    // Another gun may be equipped, so it looks beside the slot before that.
    let (m, world) = run(scene, 2700);
    assert_eq!(held(&world, F1)[..2], [(0, 30), (2180, 2210)]);
    assert_eq!(guns(&world).clicks, [2210 + 445]);
    // A gun was seen, so it is known to be open and closed at the end.
    let (mut m, mut world) = (m, world);
    world.cancel(&mut m);
    ends_clean(m, world, EndReason::Cancelled);

    let mut scene = Guns::new(false);
    // The third press opens the inventory after the first shot.
    scene.deaf_presses = vec![2];
    let (m, world) = run(scene, 5000);
    assert_eq!(held(&world, F1)[2..4], [(2580, 2610), (4110, 4140)]);
    assert_eq!(m.status().state, RunState::Running);

    let mut scene = Guns::new(false);
    scene.deaf_presses = vec![2, 3];
    let (m, world) = run(scene, 7140);
    let text = m.status().text;
    assert!(
        text.contains("try 2 of 5") && text.contains("energy slot"),
        "{text}"
    );
    assert_eq!(held(&world, F1).len(), 5);
    // And then it works.
    let (m, _) = {
        let (mut m, mut world) = (m, world);
        world.run_to(&mut m, 12_000);
        (m, world)
    };
    assert!(m.status().text.contains("shot"), "{}", m.status().text);
}

#[test]
fn a_missing_second_gun_ends_it() {
    for (lorentz, name) in [(false, "Lorentz Driver"), (true, "Duality")] {
        let mut scene = Guns::new(lorentz);
        scene.hide_beside = true;
        let (mut m, mut world) = run(scene, 3290);
        let text = m.status().text;
        assert!(text.contains("try 2 of 5"), "{text}");
        assert!(
            text.contains(&format!("best match {name} with 0 %")),
            "{text}"
        );
        world.run_to(&mut m, 20_000);
        assert!(m.status().text.contains(&format!("{name} not found")));
        assert!(guns(&world).clicks.is_empty());
        ends_clean(m, world, EndReason::TimedOut);
    }
}

#[test]
fn a_click_that_does_nothing_is_repeated_once() {
    let mut scene = Guns::new(true);
    scene.deaf_clicks = 1;
    let (m, world) = run(scene, 5000);
    // Up at 500, so again from 1500 on.
    let clicks = &guns(&world).clicks;
    assert_eq!(clicks[..2], [475, 1535]);
    assert_eq!(m.status().state, RunState::Running);

    let mut scene = Guns::new(true);
    scene.deaf_clicks = 2;
    let (m, world) = run(scene, 5000);
    // It starts again after 3 s, and Duality is equipped by the third click.
    let tries = |a: &Action| matches!(a, Action::Status(text) if text.contains("try 2 of 5"));
    assert_eq!(world.times(tries), [3500]);
    assert_eq!(world.set_times(BLOCK_7500, true), [4720]);
    assert_eq!(guns(&world).clicks.len(), 4);
    assert_eq!(m.status().state, RunState::Running);
}

#[test]
fn a_shot_without_a_swap_is_noticed() {
    let mut scene = Guns::new(false);
    // The click on Lorentz Driver is lost.
    scene.deaf_clicks = 1;
    let (m, world) = run(scene, 6000);
    // The slot is believed after 1 s, and it starts again from Duality.
    // 7500 is ticked once the mouse has rested on the slot and on Lorentz Driver.
    let tries = |a: &Action| matches!(a, Action::Status(text) if text.contains("try 2 of 5"));
    assert_eq!(world.times(tries), [3610]);
    assert_eq!(world.set_times(BLOCK_7500, true)[1], 3610 + 250 + 10 + 150);
    assert_eq!(guns(&world).clicks[1], 3610 + 250 + 10 + 150 + 35);
    assert_eq!(m.status().state, RunState::Running);
}

#[test]
fn it_does_not_start_without_pictures_or_the_game() {
    for (duality, lorentz, text) in [
        (vec![], vec![icon(2)], "a picture of Duality."),
        (vec![icon(1)], vec![], "a picture of Lorentz Driver."),
        (vec![], vec![], "Duality and one of Lorentz Driver."),
    ] {
        let mut world = World::new();
        let mut m = Damage75::new(Damage75Config {
            duality,
            lorentz,
            ..Damage75Config::default()
        });
        world.send(&mut m, Event::Focus(true));
        world.start(&mut m);
        assert_eq!(m.status().state, RunState::Ended(EndReason::NotConfigured));
        assert!(m.status().text.contains(text), "{}", m.status().text);
        assert_eq!(world.log.len(), 1);
        world.assert_clean(&m);
    }
    let mut world = World::new();
    let mut m = Damage75::new(config());
    world.start(&mut m);
    assert_eq!(m.status().state, RunState::Ended(EndReason::FocusLost));
    assert!(world.modules.is_empty());
}

#[test]
fn the_hotkey_starts_and_stops_it() {
    let (mut m, mut world) = ready(Guns::new(false));
    let press = |m: &mut Damage75, world: &mut World, down| {
        let actions = m.hotkey(down, world.now);
        world.apply(m, actions);
    };
    press(&mut m, &mut world, true);
    assert_eq!(m.next_deadline(), None);
    world.run_to(&mut m, 300);
    assert!(world.presses().is_empty());
    press(&mut m, &mut world, false);
    assert_eq!(held(&world, F1), [(300, 300)]);
    // Too early to be meant as a stop.
    world.run_to(&mut m, 499);
    press(&mut m, &mut world, true);
    press(&mut m, &mut world, false);
    assert_eq!(m.status().state, RunState::Running);
    world.run_to(&mut m, 1700);
    press(&mut m, &mut world, true);
    ends_clean(m, world, EndReason::Cancelled);
}

#[test]
fn the_closing_key_comes_up_at_once_if_needed() {
    // Cancelled again, or Destiny loses focus, in the 30 ms after the end.
    for lose_focus in [false, true] {
        let (mut m, mut world) = run(Guns::new(false), 200);
        world.cancel(&mut m);
        assert!(world.held.contains(&F1));
        assert!(!m.configure(config()));
        if lose_focus {
            world.send(&mut m, Event::Focus(false));
        } else {
            world.cancel(&mut m);
        }
        world.assert_clean(&m);
        assert!(m.configure(config()));
    }
}

/// Every click on Lorentz Driver comes with Duality equipped and 7500 held, and
/// every click on Duality with 7500 free.
fn clicks_are_in_order(world: &World, name: &str) {
    for (n, (target, equipped, blocked)) in guns(world).targets.iter().enumerate() {
        match target {
            Weapon::Lorentz => assert_eq!(
                (*equipped, *blocked),
                (Weapon::Duality, true),
                "click {n}, {name}"
            ),
            Weapon::Duality => {
                assert_ne!(*equipped, Weapon::Duality, "click {n}, {name}");
                assert!(!blocked, "click {n}, {name}");
            }
            Weapon::Third => panic!("click {n} on another gun, {name}"),
        }
    }
}

/// Every try that the user is told about.
fn tries(world: &World) -> Vec<String> {
    let text = |(_, action): &(u64, Action)| match action {
        Action::Status(text) if text.contains("try") => Some(text.clone()),
        _ => None,
    };
    world.log.iter().filter_map(text).collect()
}

const STARTS: [fn() -> Guns; 3] = [|| Guns::new(false), || Guns::new(true), Guns::third];

/// From each gun, with every one of the first clicks lost in turn, and with answers
/// that take their time.
#[test]
fn every_start_gets_back_to_duality_after_a_failure() {
    for (start, scene) in STARTS.into_iter().enumerate() {
        for latency in [0, 25, 60] {
            for lost in 0..6 {
                let mut scene = scene();
                // Twice, since a click on Duality is repeated once.
                scene.lost_clicks = vec![lost, lost + 1];
                let (mut m, mut world) = ready(scene);
                world.latency = latency;
                world.start(&mut m);
                world.run_to(&mut m, 40_000);
                let name = format!("start {start}, {latency} ms, lost {lost}");
                let status = m.status();
                assert_eq!(status.state, RunState::Running, "{name}: {}", status.text);
                assert!(status.text.contains("shot"), "{name}: {}", status.text);
                assert!(!tries(&world).is_empty(), "{name}");
                clicks_are_in_order(&world, &name);
                world.cancel(&mut m);
                ends_clean(m, world, EndReason::Cancelled);
            }
        }
    }
}

/// Four failures are allowed again after each success, and the fifth is the last.
#[test]
fn the_count_starts_over_after_a_success() {
    let mut scene = Guns::new(false);
    // A failed round is one click on Lorentz Driver. After a good one, there is one
    // more on Duality.
    scene.lost_clicks = (0..4).chain(6..10).chain(12..99).collect();
    let (m, world) = run(scene, 90_000);
    let tries: Vec<_> = tries(&world)
        .iter()
        .map(|text| text.split_once("try ").unwrap().1[..1].to_owned())
        .collect();
    assert_eq!(tries.concat(), "234523452345");
    // Two good rounds and 13 failed ones.
    assert_eq!(world.set_times(BLOCK_3074_UL, true).len(), 15);
    assert!(m.status().text.contains("5 failures in a row"));
    clicks_are_in_order(&world, "4 failures, twice");
    ends_clean(m, world, EndReason::TimedOut);
}

/// The user holds the left button until `up` ms, from `down` on.
fn hold_left(scene: Guns, down: u64, up: u64, until: u64) -> (Damage75, World) {
    let (mut m, mut world) = run(scene, down);
    world.guns.as_mut().unwrap().user_holds = true;
    world.input(&mut m, LMB, true, ORIGIN);
    world.run_to(&mut m, up);
    world.guns.as_mut().unwrap().user_holds = false;
    world.input(&mut m, LMB, false, ORIGIN);
    world.run_to(&mut m, until);
    (m, world)
}

#[test]
fn the_left_button_can_come_up_just_before_the_limit() {
    // Before the click on Lorentz Driver, which is due at 475 ms.
    let (m, world) = hold_left(Guns::new(false), 300, 2474, 4000);
    assert_eq!(guns(&world).clicks[0], 2474 + 35);
    assert!(tries(&world).is_empty(), "{:?}", m.status());
    let (_, world) = hold_left(Guns::new(false), 300, 2476, 4000);
    assert!(tries(&world)[0].contains("try 2 of 5. the left mouse button"));

    // Before the shot, which is due at 2130 ms.
    let (m, world) = hold_left(Guns::new(false), 1500, 4129, 4500);
    assert_eq!(world.set_times(BLOCK_3074_UL, true), [4129 + 35]);
    assert_eq!(world.set_times(BLOCK_7500, false), [4129 + 35 + 50]);
    assert!(tries(&world).is_empty(), "{:?}", m.status());
    let (_, world) = hold_left(Guns::new(false), 1500, 4131, 4500);
    assert!(world.set_times(BLOCK_3074_UL, true).is_empty());
    assert!(tries(&world)[0].contains("the shot was not possible"));
}

#[test]
fn it_waits_for_the_left_button_before_it_equips_duality() {
    for scene in [STARTS[1], STARTS[2]] {
        // When the first click is due, without the button.
        let (_, world) = run(scene(), 3000);
        let due = guns(&world).clicks[0];
        let (m, world) = hold_left(scene(), due - 100, due + 1999, due + 9000);
        assert_eq!(guns(&world).clicks[0], due + 1999 + 35);
        assert_eq!(guns(&world).targets[0].0, Weapon::Duality);
        assert!(tries(&world).is_empty(), "{:?}", m.status());
        assert!(m.status().text.contains("shot"));
        clicks_are_in_order(&world, "held");

        // For good: no click, no shot, and 7500 is free after the end.
        let (mut m, mut world) = run(scene(), due - 100);
        world.guns.as_mut().unwrap().user_holds = true;
        world.input(&mut m, LMB, true, ORIGIN);
        world.run_to(&mut m, 40_000);
        assert!(guns(&world).clicks.is_empty());
        assert!(world.set_times(BLOCK_3074_UL, true).is_empty());
        assert_eq!(tries(&world).len(), 4);
        assert!(m.status().text.contains("the left mouse button was held"));
        ends_clean(m, world, EndReason::TimedOut);
    }
}

/// Pressed again before the game has noticed that it came up: it waits again.
#[test]
fn a_short_release_of_the_left_button_is_not_enough() {
    for (down, up) in [(300, 1000), (1500, 3000)] {
        let (mut m, mut world) = hold_left(Guns::new(false), down, up, up + 20);
        world.guns.as_mut().unwrap().user_holds = true;
        world.input(&mut m, LMB, true, ORIGIN);
        world.run_to(&mut m, up + 1000);
        let later = |world: &World| held(world, LMB).iter().filter(|p| p.0 > up).count();
        assert_eq!(later(&world), 0);
        world.guns.as_mut().unwrap().user_holds = false;
        world.input(&mut m, LMB, false, ORIGIN);
        world.run_to(&mut m, up + 1100);
        assert_eq!(later(&world), 1);
        assert!(tries(&world).is_empty());
    }
}

/// With answers on their way, from every gun and also between two tries.
#[test]
fn stopping_with_an_answer_on_its_way_cleans_up() {
    for scene in STARTS {
        for lost in [vec![], vec![0, 1, 2]] {
            for time in (0..7000).step_by(35) {
                for lose_focus in [false, true] {
                    let mut scene = scene();
                    scene.lost_clicks.clone_from(&lost);
                    let (mut m, mut world) = ready(scene);
                    world.latency = 45;
                    world.start(&mut m);
                    world.run_to(&mut m, time);
                    assert_eq!(m.status().state, RunState::Running);
                    let reason = if lose_focus {
                        world.send(&mut m, Event::Focus(false));
                        EndReason::FocusLost
                    } else {
                        world.cancel(&mut m);
                        EndReason::Cancelled
                    };
                    ends_clean(m, world, reason);
                }
            }
        }
    }
}

/// Every time 7500 was held: how long after the tick the click on Lorentz Driver, the
/// shot and the untick came. Nothing may be looked at in between.
fn holds(world: &World, name: &str) -> Vec<[Option<u64>; 3]> {
    let mut all: Vec<[Option<u64>; 3]> = Vec::new();
    let mut since = None;
    for (time, action) in &world.log {
        if let Action::SetModule { module, on } = action {
            if *module == BLOCK_7500 && *on {
                since = Some(*time);
                all.push([None; 3]);
            }
        }
        let (Some(tick), Some(hold)) = (since, all.last_mut()) else {
            continue;
        };
        let after = Some(time - tick);
        match action {
            Action::RequestImage { .. }
            | Action::SearchImage { .. }
            | Action::RequestSample { .. } => panic!("looked at {time} with 7500 held, {name}"),
            Action::Press(LMB) => {
                assert_eq!(hold[0], None, "two clicks, {name}");
                hold[0] = after;
            }
            Action::PressIfUp(LMB) => hold[1] = after,
            Action::SetModule { module, .. } if *module == BLOCK_7500 && since != Some(*time) => {
                hold[2] = after;
                since = None;
            }
            _ => {}
        }
    }
    all
}

/// 35 ms to the click, 1690 ms to the shot and 50 ms more.
const WHOLE: [Option<u64>; 3] = [Some(35), Some(1690), Some(1740)];

#[test]
fn nothing_is_looked_at_while_7500_is_held() {
    for (start, scene) in STARTS.into_iter().enumerate() {
        for latency in [0, 25, 60] {
            for lost in [vec![], vec![0], vec![1], vec![2, 3]] {
                let mut scene = scene();
                scene.lost_clicks.clone_from(&lost);
                let (mut m, mut world) = ready(scene);
                world.latency = latency;
                world.start(&mut m);
                world.run_to(&mut m, 30_000);
                let name = format!("start {start}, {latency} ms, lost {lost:?}");
                let mut holds = holds(&world, &name);
                // The last one may not be over.
                holds.pop();
                assert!(holds.len() > 3, "{name}");
                assert!(holds.iter().all(|h| *h == WHOLE), "{name}: {holds:?}");
                clicks_are_in_order(&world, &name);
            }
        }
    }
}

/// Another gun takes the place where Duality was, so the slot has to show that
/// Duality is equipped.
#[test]
fn the_slot_is_looked_at_before_the_tick() {
    let (_, world) = run(Guns::third(), 6000);
    let tick = world.set_times(BLOCK_7500, true)[0];
    let looks = world.times(|a| {
        let area = ImageArea::EnergySlot;
        matches!(a, Action::RequestImage { area: of, .. } if *of == area)
    });
    let equipped = guns(&world).clicks[0];
    assert!(looks.iter().any(|at| (equipped..tick).contains(at)));
    assert_eq!(holds(&world, "third")[0], WHOLE);
}

#[test]
fn it_does_not_hold_7500_while_the_user_holds_the_left_button() {
    // Before the click was due.
    let (_, world) = hold_left(Guns::new(false), 300, 1400, 4000);
    assert_eq!(world.set_times(BLOCK_7500, true), [1400]);
    assert_eq!(holds(&world, "before"), [WHOLE]);

    // Between the tick at 440 ms and the click.
    for down in [440, 441, 474] {
        let (m, world) = hold_left(Guns::new(false), down, 1000, 4000);
        assert_eq!(world.set_times(BLOCK_7500, true), [440, 1000], "{down}");
        assert_eq!(world.set_times(BLOCK_7500, false), [down, 2740], "{down}");
        assert_eq!(guns(&world).clicks[0], 1035, "{down}");
        assert_eq!(holds(&world, "between")[1], WHOLE);
        assert!(tries(&world).is_empty(), "{:?}", m.status());
    }

    // For good: every try fails without it.
    let (mut m, mut world) = run(Guns::new(false), 450);
    world.guns.as_mut().unwrap().user_holds = true;
    world.input(&mut m, LMB, true, ORIGIN);
    assert!(!world.is_on(BLOCK_7500));
    world.run_to(&mut m, 2474);
    assert!(tries(&world).is_empty());
    world.run_to(&mut m, 2475);
    assert_eq!(tries(&world).len(), 1);
    world.run_to(&mut m, 30_000);
    assert_eq!(world.set_times(BLOCK_7500, true), [440]);
    ends_clean(m, world, EndReason::TimedOut);
}

#[test]
fn a_7500_that_the_user_ticked_is_free_for_the_checks() {
    // Before the start, and while the mouse rests on the slot or on Lorentz Driver.
    for (time, free) in [(0, Some(0)), (100, None), (350, None)] {
        let (mut m, mut world) = ready(Guns::new(false));
        if time > 0 {
            world.start(&mut m);
            world.run_to(&mut m, time);
        }
        world.user_sets(&mut m, BLOCK_7500, true);
        world.expected.insert(BLOCK_7500, false);
        world.start(&mut m);
        world.run_to(&mut m, 2500);
        let off = world.set_times(BLOCK_7500, false);
        // Ticked in the middle of a check, it is the user's own until the shot.
        assert_eq!(off.first().copied(), free.or(Some(2180)), "{time}");
        assert_eq!(off.last(), Some(&2180), "{time}");
        assert_eq!(guns(&world).clicks, [475]);
        world.cancel(&mut m);
        ends_clean(m, world, EndReason::Cancelled);
    }
    // Another gun is in the slot: the swap to Duality needs it free.
    let (mut m, mut world) = run(Guns::new(true), 10);
    world.user_sets(&mut m, BLOCK_7500, true);
    world.expected.insert(BLOCK_7500, false);
    world.run_to(&mut m, 3000);
    assert_eq!(world.set_times(BLOCK_7500, false), [30, 2990]);
    assert_eq!(holds(&world, "ticked by the user"), [WHOLE]);
}

#[test]
fn stopping_between_the_tick_and_the_click_lets_go() {
    for time in 435..=480 {
        for lose_focus in [false, true] {
            let (mut m, mut world) = run(Guns::new(false), time);
            assert_eq!(world.is_on(BLOCK_7500), time >= 440);
            let reason = if lose_focus {
                world.send(&mut m, Event::Focus(false));
                EndReason::FocusLost
            } else {
                world.cancel(&mut m);
                EndReason::Cancelled
            };
            ends_clean(m, world, reason);
        }
    }
}
