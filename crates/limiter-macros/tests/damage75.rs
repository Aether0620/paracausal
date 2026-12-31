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

fn config() -> Damage75Config {
    static CONFIG: OnceLock<Damage75Config> = OnceLock::new();
    let config = CONFIG.get_or_init(|| Damage75Config {
        duality: Some(icon(1)),
        lorentz: Some(icon(2)),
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
    assert_eq!(world.set_times(BLOCK_7500, true), [0, 3680]);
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
fn a_run_from_lorentz_driver_equips_duality_first() {
    let (_, world) = run(Guns::new(true), 1500);
    // Ticked at the start, off for the swap to Duality, and on again.
    assert_eq!(world.set_times(BLOCK_7500, true), [0, 1100]);
    assert_eq!(world.set_times(BLOCK_7500, false), [30]);
    assert_eq!(guns(&world).clicks, [475, 1285]);
}

#[test]
fn the_real_matcher_finds_its_way() {
    let mut scene = Guns::new(true);
    scene.icons = config().duality.zip(config().lorentz).map(Into::into);
    let (m, world) = run(scene, 3000);
    assert_eq!(guns(&world).clicks, [475, 1285], "{:?}", m.status());
    assert_eq!(world.set_times(BLOCK_3074_UL, true).len(), 1);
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
            (0, KEEP_7500, true),
            (0, BLOCK_7500, true),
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
    let (m, world) = run(scene, 10_000);
    assert!(m.status().text.contains("energy slot"));
    // The second press may have closed it, so there is no third.
    assert_eq!(held(&world, F1), [(0, 30), (1530, 1560)]);
    ends_clean(m, world, EndReason::TimedOut);

    for (picture, text) in [
        (Picture::Failed, "could not be read"),
        (Picture::Never, "energy slot"),
    ] {
        let mut scene = Guns::new(false);
        scene.picture = picture;
        let (m, world) = run(scene, 10_000);
        assert!(m.status().text.contains(text), "{}", m.status().text);
        ends_clean(m, world, EndReason::TimedOut);
    }
}

#[test]
fn a_missed_key_press_is_repeated_once() {
    // Also the very first.
    let mut scene = Guns::new(false);
    scene.deaf_presses = vec![0];
    let (m, world) = run(scene, 2100);
    assert_eq!(held(&world, F1)[..2], [(0, 30), (1530, 1560)]);
    assert_eq!(guns(&world).clicks, [1560 + 445]);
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
    let (m, world) = run(scene, 5611);
    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
    assert_eq!(held(&world, F1).len(), 4);
}

#[test]
fn a_missing_second_gun_ends_it() {
    for (lorentz, name) in [(false, "Lorentz Driver"), (true, "Duality")] {
        let mut scene = Guns::new(lorentz);
        scene.hide_beside = true;
        let (m, world) = run(scene, 3290);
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
    // It carries on after 3 s.
    assert_eq!(world.set_times(BLOCK_7500, true), [0, 3500]);
    assert_eq!(guns(&world).clicks.len(), 3);
    assert_eq!(m.status().state, RunState::Running);
}

#[test]
fn a_shot_without_a_swap_is_noticed() {
    let mut scene = Guns::new(false);
    // The click on Lorentz Driver is lost.
    scene.deaf_clicks = 1;
    let (m, world) = run(scene, 6000);
    // The slot is believed after 1 s, and the round starts from Duality.
    // 7500 is ticked once the mouse has rested on the slot.
    assert_eq!(world.set_times(BLOCK_7500, true)[1], 3610 + 250);
    assert_eq!(guns(&world).clicks[1], 3610 + 250 + 10 + 150 + 35);
    assert_eq!(m.status().state, RunState::Running);
}

#[test]
fn it_does_not_start_without_pictures_or_the_game() {
    for (duality, lorentz, text) in [
        (None, Some(icon(2)), "a picture of Duality."),
        (Some(icon(1)), None, "a picture of Lorentz Driver."),
        (None, None, "Duality and one of Lorentz Driver."),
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
