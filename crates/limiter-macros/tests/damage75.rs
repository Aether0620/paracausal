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

/// The list of actions, as in `DUALITY` below. `a..b` is the same one every 25 ms.
fn timeline(log: &[(u64, Action)]) -> String {
    let mut all: Vec<(u64, u64, String)> = Vec::new();
    for (time, action) in log {
        let name = match action {
            Action::MoveMouse(to) if *to == SLOT.center() => "mouse slot",
            Action::MoveMouse(to) if *to == BESIDE.center() => "mouse gun",
            Action::MoveMouse(to) if *to == BESIDE_2.center() => "mouse gun 2",
            Action::RequestImage { area, .. } => match area {
                ImageArea::EnergySlot => "look slot",
                ImageArea::EnergyGuns => "look guns",
                _ => panic!("{area:?}"),
            },
            Action::SearchImage { .. } => "search",
            Action::Press(LMB) => "click",
            Action::PressIfUp(LMB) => "shoot",
            Action::Release(LMB) => "left up",
            Action::PressIfUp(RMB) => "right down",
            Action::Release(RMB) => "right up",
            Action::PressIfUp(F1) => "key down",
            Action::Release(F1) => "key up",
            Action::SetModule { module, on } if *module == BLOCK_7500 => {
                ["7500 off", "7500 on"][usize::from(*on)]
            }
            Action::SetModule { module, on } if *module == BLOCK_3074_UL => {
                ["3074 off", "3074 on"][usize::from(*on)]
            }
            Action::Status(text) => text,
            _ => panic!("{action:?}"),
        };
        match all.last_mut() {
            Some((_, last, same)) if same == name && *last + 25 == *time => *last = *time,
            _ => all.push((*time, *time, name.to_owned())),
        }
    }
    let text = all.into_iter().map(|(from, to, name)| {
        if from == to {
            format!("{from} {name}")
        } else {
            format!("{from}..{to} {name}")
        }
    });
    text.collect::<Vec<_>>().join(", ")
}

/// Everything that preview 3 does in five rounds from Duality, which works in the game.
/// Recorded from preview 3 itself. Do not adapt it to the macro.
const DUALITY: &str = "
    0 75 Damage, 0 7500 on,
    0 key down, 30 key up, 30 look slot, 30 search, 30..280 mouse slot, 280 look guns,
    280 search, 290 mouse slot, 290 look guns, 290 search, 290..440 mouse gun,
    475 mouse gun, 475 click, 500 left up, 500..625 mouse gun,
    650 key down, 680 key up, 1130 right down, 2130 3074 on, 2130 shoot,
    2130 75 Damage: shot 1, 2180 7500 off, 2230 left up, 2580 right up,
    2580 key down, 2610 key up, 2610 look slot, 2610 search, 2610..2860 mouse slot,
    2860 look guns, 2860 search, 2870 mouse slot, 2870 look guns, 2870 search,
    2870 mouse gun, 2880 3074 off, 2895..3020 mouse gun, 3055 mouse gun, 3055 click,
    3080 left up, 3080..3655 mouse gun, 3680 look guns, 3680 search, 3680 7500 on,
    3680..3830 mouse gun, 3865 mouse gun, 3865 click, 3890 left up,
    3890..4015 mouse gun,
    4040 key down, 4070 key up, 4520 right down, 5520 3074 on, 5520 shoot,
    5520 75 Damage: shot 2, 5570 7500 off, 5620 left up, 5970 right up,
    5970 key down, 6000 key up, 6000 look slot, 6000 search, 6000..6250 mouse slot,
    6250 look guns, 6250 search, 6260 mouse slot, 6260 look guns, 6260 search,
    6260 mouse gun, 6270 3074 off, 6285..6410 mouse gun, 6445 mouse gun, 6445 click,
    6470 left up, 6470..7045 mouse gun, 7070 look guns, 7070 search, 7070 7500 on,
    7070..7220 mouse gun, 7255 mouse gun, 7255 click, 7280 left up,
    7280..7405 mouse gun,
    7430 key down, 7460 key up, 7910 right down, 8910 3074 on, 8910 shoot,
    8910 75 Damage: shot 3, 8960 7500 off, 9010 left up, 9360 right up,
    9360 key down, 9390 key up, 9390 look slot, 9390 search, 9390..9640 mouse slot,
    9640 look guns, 9640 search, 9650 mouse slot, 9650 look guns, 9650 search,
    9650 mouse gun, 9660 3074 off, 9675..9800 mouse gun, 9835 mouse gun, 9835 click,
    9860 left up, 9860..10435 mouse gun, 10460 look guns, 10460 search, 10460 7500 on,
    10460..10610 mouse gun, 10645 mouse gun, 10645 click, 10670 left up,
    10670..10795 mouse gun,
    10820 key down, 10850 key up, 11300 right down, 12300 3074 on, 12300 shoot,
    12300 75 Damage: shot 4, 12350 7500 off, 12400 left up, 12750 right up,
    12750 key down, 12780 key up, 12780 look slot, 12780 search,
    12780..13030 mouse slot, 13030 look guns, 13030 search, 13040 mouse slot,
    13040 look guns, 13040 search, 13040 mouse gun, 13050 3074 off,
    13065..13190 mouse gun, 13225 mouse gun, 13225 click, 13250 left up,
    13250..13825 mouse gun, 13850 look guns, 13850 search, 13850 7500 on,
    13850..14000 mouse gun, 14035 mouse gun, 14035 click, 14060 left up,
    14060..14185 mouse gun,
    14210 key down, 14240 key up, 14690 right down, 15690 3074 on, 15690 shoot,
    15690 75 Damage: shot 5, 15740 7500 off";

/// The same from Lorentz Driver.
const LORENTZ: &str = "
    0 75 Damage, 0 7500 on,
    0 key down, 30 key up, 30 look slot, 30 search, 30 7500 off, 30..280 mouse slot,
    280 look guns, 280 search, 290 mouse slot, 290 look guns, 290 search,
    290..440 mouse gun, 475 mouse gun, 475 click, 500 left up, 500..1075 mouse gun,
    1100 look guns, 1100 search, 1100 7500 on, 1100..1250 mouse gun, 1285 mouse gun,
    1285 click, 1310 left up, 1310..1435 mouse gun,
    1460 key down, 1490 key up, 1940 right down, 2940 3074 on, 2940 shoot,
    2940 75 Damage: shot 1, 2990 7500 off, 3040 left up, 3390 right up,
    3390 key down, 3420 key up, 3420 look slot, 3420 search, 3420..3670 mouse slot,
    3670 look guns, 3670 search, 3680 mouse slot, 3680 look guns, 3680 search,
    3680 mouse gun, 3690 3074 off, 3705..3830 mouse gun, 3865 mouse gun, 3865 click,
    3890 left up, 3890..4465 mouse gun, 4490 look guns, 4490 search, 4490 7500 on,
    4490..4640 mouse gun, 4675 mouse gun, 4675 click, 4700 left up,
    4700..4825 mouse gun,
    4850 key down, 4880 key up, 5330 right down, 6330 3074 on, 6330 shoot,
    6330 75 Damage: shot 2, 6380 7500 off, 6430 left up, 6780 right up,
    6780 key down, 6810 key up, 6810 look slot, 6810 search, 6810..7060 mouse slot,
    7060 look guns, 7060 search, 7070 mouse slot, 7070 look guns, 7070 search,
    7070 mouse gun, 7080 3074 off, 7095..7220 mouse gun, 7255 mouse gun, 7255 click,
    7280 left up, 7280..7855 mouse gun, 7880 look guns, 7880 search, 7880 7500 on,
    7880..8030 mouse gun, 8065 mouse gun, 8065 click, 8090 left up,
    8090..8215 mouse gun,
    8240 key down, 8270 key up, 8720 right down, 9720 3074 on, 9720 shoot,
    9720 75 Damage: shot 3, 9770 7500 off, 9820 left up, 10170 right up,
    10170 key down, 10200 key up, 10200 look slot, 10200 search,
    10200..10450 mouse slot, 10450 look guns, 10450 search, 10460 mouse slot,
    10460 look guns, 10460 search, 10460 mouse gun, 10470 3074 off,
    10485..10610 mouse gun, 10645 mouse gun, 10645 click, 10670 left up,
    10670..11245 mouse gun, 11270 look guns, 11270 search, 11270 7500 on,
    11270..11420 mouse gun, 11455 mouse gun, 11455 click, 11480 left up,
    11480..11605 mouse gun,
    11630 key down, 11660 key up, 12110 right down, 13110 3074 on, 13110 shoot,
    13110 75 Damage: shot 4, 13160 7500 off, 13210 left up, 13560 right up,
    13560 key down, 13590 key up, 13590 look slot, 13590 search,
    13590..13840 mouse slot, 13840 look guns, 13840 search, 13850 mouse slot,
    13850 look guns, 13850 search, 13850 mouse gun, 13860 3074 off,
    13875..14000 mouse gun, 14035 mouse gun, 14035 click, 14060 left up,
    14060..14635 mouse gun, 14660 look guns, 14660 search, 14660 7500 on,
    14660..14810 mouse gun, 14845 mouse gun, 14845 click, 14870 left up,
    14870..14995 mouse gun,
    15020 key down, 15050 key up, 15500 right down, 16500 3074 on, 16500 shoot,
    16500 75 Damage: shot 5, 16550 7500 off";

/// From another gun, once it has looked at the slot for a second. It finds both guns
/// and moves from one to the other.
const THIRD: &str = "
    1030 7500 off, 1030..1280 mouse slot, 1280 look guns, 1280 search, 1290 mouse slot,
    1290 look guns, 1290 search, 1290 mouse slot, 1290 look guns, 1290 search,
    1300 mouse slot, 1300 look guns, 1300 search, 1300..1450 mouse gun 2,
    1485 mouse gun 2, 1485 click, 1510 left up, 1510..2085 mouse gun 2, 2110 look guns,
    2110 search, 2110 7500 on, 2110..2260 mouse gun, 2295 mouse gun, 2295 click,
    2320 left up, 2320..2445 mouse gun,
    2470 key down, 2500 key up, 2950 right down, 3950 3074 on, 3950 shoot,
    3950 75 Damage: shot 1, 4000 7500 off, 4050 left up, 4400 right up";

/// Every later round, from the key that opens the inventory. Nothing is looked at.
const LATER: &str = "
    0 key down, 30 key up, 280 mouse slot, 300 3074 off, 305..580 mouse slot,
    590..740 mouse gun, 775 mouse gun, 775 click, 800 left up, 800..1525 mouse gun,
    1550 7500 on, 1550..1700 mouse gun, 1735 mouse gun, 1735 click, 1760 left up,
    1760..1885 mouse gun,
    1910 key down, 1940 key up, 2390 right down, 3390 3074 on, 3390 shoot,
    3390 75 Damage, 3440 7500 off, 3490 left up, 3840 right up";

fn starts() -> [Guns; 3] {
    [Guns::new(false), Guns::new(true), Guns::third()]
}

/// The steps, each with its first and last time.
fn steps(timeline: &str) -> Vec<(u64, u64, String)> {
    let words = timeline.split_whitespace().collect::<Vec<_>>().join(" ");
    let step = |step: &str| {
        let (time, name) = step.split_once(' ').unwrap();
        let (from, to) = time.split_once("..").unwrap_or((time, time));
        (from.parse().unwrap(), to.parse().unwrap(), name.to_owned())
    };
    words.split(", ").map(step).collect()
}

/// The steps from each opening of the inventory on, with times from there on. The
/// number of the shot is left out.
fn rounds(timeline: &str) -> Vec<Vec<(u64, u64, String)>> {
    let mut rounds: Vec<Vec<_>> = Vec::new();
    let (mut start, mut keys) = (0, 0);
    for (from, to, name) in steps(timeline) {
        if name == "key down" {
            keys += 1;
            if keys % 2 == 1 {
                start = from;
                rounds.push(Vec::new());
            }
        }
        if let Some(round) = rounds.last_mut() {
            let name = name.split(": shot").next().unwrap().to_owned();
            round.push((from - start, to - start, name));
        }
    }
    rounds
}

/// From the tick of 7500 until the right button comes up.
fn from_tick(round: &[(u64, u64, String)]) -> Vec<(u64, u64, String)> {
    let tick = round.iter().position(|step| step.2 == "7500 on").unwrap();
    let start = round[tick].0;
    let rest = round[tick..].iter();
    rest.map(|(from, to, name)| (from - start, to - start, name.clone()))
        .collect()
}

#[test]
fn the_first_round_is_as_pinned() {
    for (scene, expected) in starts().into_iter().zip([DUALITY, LORENTZ, THIRD]) {
        let (_, world) = run(scene, 5000);
        let (actual, expected) = (steps(&timeline(&world.log)), steps(expected));
        let end = |steps: &[(u64, u64, String)]| {
            steps.iter().position(|step| step.2 == "right up").unwrap()
        };
        let first = actual.iter().position(|step| *step == expected[0]).unwrap();
        assert_eq!(actual[first..=end(&actual)], expected[..=end(&expected)]);
    }
}

#[test]
fn later_rounds_look_at_nothing_and_keep_the_times_of_preview_3() {
    let preview = rounds(DUALITY);
    let later = steps(LATER);
    for scene in starts() {
        let third = scene.equipped == Weapon::Third;
        // Long enough for five rounds and a bit.
        let (m, world) = run(scene, 24_000);
        assert_eq!(m.status().state, RunState::Running);
        let all = rounds(&timeline(&world.log));
        for round in &all[1..5] {
            assert_eq!(from_tick(round), from_tick(&preview[1]));
            if third {
                // It does not know how long the inventory takes to open.
                assert_eq!(*round, all[1]);
            } else {
                assert_eq!(*round, later);
            }
        }
        let time = if third { 3840 + 350 } else { 3840 };
        let shots = world.set_times(BLOCK_3074_UL, true);
        assert!(shots.windows(2).all(|pair| pair[1] - pair[0] == time));
        assert_only_the_first_round_looks(&world);
        assert_guns_take_turns(&world);
    }
}

fn assert_only_the_first_round_looks(world: &World) {
    let first = world.set_times(BLOCK_3074_UL, true)[0];
    let looks = world.times(|action| {
        matches!(
            action,
            Action::RequestImage { .. } | Action::SearchImage { .. }
        )
    });
    assert!(looks.iter().all(|time| *time < first), "{looks:?}");
}

/// After the first round every click finds the gun that it is meant for.
fn assert_guns_take_turns(world: &World) {
    let targets = &guns(world).targets;
    let first = targets
        .iter()
        .position(|target| target.0 == Weapon::Lorentz);
    let later = targets[first.unwrap() + 1..].as_chunks::<2>().0;
    assert!(later.len() > 2, "{targets:?}");
    let round = [
        (Weapon::Duality, Weapon::Lorentz, false),
        (Weapon::Lorentz, Weapon::Duality, true),
    ];
    for pair in later {
        assert_eq!(*pair, round, "{targets:?}");
    }
}

/// What the first round had to wait for, the later ones wait for as well.
#[test]
fn later_rounds_wait_for_a_slow_game() {
    for (start, mut scene) in starts().into_iter().enumerate() {
        scene.opening = 700;
        // Starting with Duality, the first round cannot see how long this takes.
        scene.equipping = if start == 0 { 700 } else { 900 };
        let (mut m, mut world) = ready(scene);
        world.latency = 45;
        world.start(&mut m);
        world.run_to(&mut m, 30_000);
        assert_only_the_first_round_looks(&world);
        assert_guns_take_turns(&world);
        let shots = world.set_times(BLOCK_3074_UL, true);
        let round = shots[1] - shots[0];
        // 7500 is only ticked once Duality is equipped.
        let clicks = &guns(&world).clicks;
        let wait = guns(&world).equipping;
        for tick in &world.set_times(BLOCK_7500, true)[1..] {
            let click = clicks.iter().rfind(|click| *click < tick).unwrap();
            assert!(click + 25 + wait <= *tick, "{click} {tick}");
        }
        assert!((3840..3390 + 1000 + 500 + 500).contains(&round), "{round}");
        assert!(shots.windows(2).all(|pair| pair[1] - pair[0] == round));
    }
}

/// Answers that take very long do not make later rounds wait for ever.
#[test]
fn slow_answers_have_a_limit() {
    for scene in starts() {
        let (mut m, mut world) = ready(scene);
        world.latency = 220;
        world.start(&mut m);
        world.run_to(&mut m, 30_000);
        assert_guns_take_turns(&world);
        let shots = world.set_times(BLOCK_3074_UL, true);
        assert!(shots[1] - shots[0] <= 3390 + 1000 + 500 + 500);
    }
}

/// Nobody looks, so a lost click changes no time, and nothing is said about it.
#[test]
fn a_lost_click_in_a_later_round_changes_nothing() {
    let (_, usual) = run(Guns::new(false), 20_000);
    let mut scene = Guns::new(false);
    scene.lost_clicks = (1..99).collect();
    let (m, world) = run(scene, 20_000);
    assert_eq!(timeline(&world.log), timeline(&usual.log));
    assert_eq!(m.status().state, RunState::Running);
}

/// Buttons that the user holds do not change anything, as in preview 3.
#[test]
fn the_users_left_button_changes_nothing() {
    let (mut m, mut world) = ready(Guns::new(false));
    world.input(&mut m, LMB, true, ORIGIN);
    world.start(&mut m);
    world.run_to(&mut m, 15_750);
    let (_, without) = run(Guns::new(false), 15_750);
    assert_eq!(timeline(&world.log), timeline(&without.log));
}

/// Another untick moves the shot and what follows it, and nothing else.
#[test]
fn the_untick_only_changes_the_time_to_aim() {
    let play = |untick| {
        let mut world = World::new();
        world.guns = Some(Guns::new(false));
        let mut m = Damage75::new(Damage75Config {
            untick_after: ms(untick),
            ..config()
        });
        world.send(&mut m, Event::Focus(true));
        world.start(&mut m);
        world.run_to(&mut m, 20_000);
        world.log
    };
    let usual = play(1500);
    for untick in [700, 1100, 3000] {
        let other = play(untick);
        let mut shots = 0;
        for ((at, action), (usual_at, usual)) in other.iter().zip(&usual).take(250) {
            // The hold on 3074 upload is switched on just before it.
            let shooting = matches!(action, Action::SetModule { module, on: true } if *module == BLOCK_3074_UL);
            if shooting {
                shots += 1;
            }
            assert_eq!(
                timeline(&[(0, action.clone())]),
                timeline(&[(0, usual.clone())])
            );
            assert_eq!(*at + 1500 * shots, usual_at + untick * shots, "{untick}");
        }
        assert!(shots > 2);
    }
}

#[test]
fn a_run_from_duality_keeps_every_time() {
    let (mut m, mut world) = run(Guns::new(false), 6080);
    // 250 ms on the slot, two looks, 150 ms on the gun, the click, 150 ms.
    // Then again with Duality first: 250 ms to open, 300 ms on the slot, and 750 ms
    // until it is equipped.
    let shots = [2130, 5970];
    assert_eq!(guns(&world).clicks, [475, 3355, 4315]);
    assert_eq!(
        held(&world, LMB),
        [
            (475, 500),
            (2130, 2230),
            (3355, 3380),
            (4315, 4340),
            (5970, 6070)
        ]
    );
    assert_eq!(
        held(&world, F1),
        [(0, 30), (650, 680), (2580, 2610), (4490, 4520)]
    );
    assert_eq!(held(&world, RMB)[0], (1130, 2580));
    assert_eq!(world.set_times(BLOCK_7500, true), [0, 4130]);
    assert_eq!(world.set_times(BLOCK_7500, false), shots.map(|t| t + 50));
    assert_eq!(world.set_times(BLOCK_3074_UL, true), shots);
    assert_eq!(world.set_times(BLOCK_3074_UL, false), [2880]);
    assert_eq!(m.status().text, "75 Damage: shot 2");

    world.run_to(&mut m, 60_000);
    assert_eq!(m.status().state, RunState::Running);
    let blocks = world.set_times(BLOCK_3074_UL, true);
    assert!(blocks.windows(2).all(|pair| pair[1] - pair[0] == 3840));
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
    // Ticked at the start, off for the swap to Duality, and on again.
    assert_eq!(world.set_times(BLOCK_7500, true), [0, 1100]);
    assert_eq!(world.set_times(BLOCK_7500, false), [30]);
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
    for (first, start) in [(false, 0), (true, 1), (false, 2)] {
        for time in (0..8000).step_by(10) {
            // Uploads are the user's own in the second run.
            let begin = || {
                let (mut m, mut world) = ready(starts().into_iter().nth(start).unwrap());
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
fn a_7500_that_the_user_ticked_is_unticked_as_well() {
    for time in [200, 5000] {
        let (mut m, mut world) = ready(Guns::new(false));
        world.user_sets(&mut m, BLOCK_7500, true);
        world.start(&mut m);
        world.run_to(&mut m, time);
        world.cancel(&mut m);
        assert!(!world.is_on(BLOCK_7500), "{time}");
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

/// The user has another gun equipped. Exotic guns share their background.
#[test]
fn another_gun_in_the_slot_is_replaced() {
    let play = |missing: Option<Weapon>| {
        let mut scene = Guns::third();
        scene.icons = Some([exotic(0), exotic(1), exotic(2)]);
        scene.beside.retain(|(gun, _)| Some(*gun) != missing);
        let (_, mut world) = ready(scene);
        world.latency = 100;
        let mut m = Damage75::new(Damage75Config {
            duality: vec![exotic(0)],
            lorentz: vec![exotic(1)],
            ..Damage75Config::default()
        });
        world.send(&mut m, Event::Focus(true));
        world.start(&mut m);
        world.run_to(&mut m, 18_000);
        (m, world)
    };
    let (_, world) = play(None);
    let first = [
        (Weapon::Duality, Weapon::Third, false),
        (Weapon::Lorentz, Weapon::Duality, true),
    ];
    assert_eq!(guns(&world).targets[..2], first);
    assert_guns_take_turns(&world);

    for (missing, wanted) in [
        (Weapon::Duality, "Equip Duality or Lorentz Driver first"),
        (Weapon::Lorentz, "Lorentz Driver not found"),
    ] {
        let (m, world) = play(Some(missing));
        let text = m.status().text;
        assert!(text.contains(wanted), "{text}");
        assert!(guns(&world).clicks.is_empty());
        assert!(!guns(&world).open);
        ends_clean(m, world, EndReason::TimedOut);
    }
}

/// It does not take a gun in the slot for one beside it.
#[test]
fn an_inventory_that_opens_late_is_no_other_gun() {
    for lorentz in [false, true] {
        let mut scene = Guns::new(lorentz);
        scene.opening = 1150;
        let (_, world) = run(scene, 20_000);
        assert_eq!(held(&world, F1)[0].0, 0);
        let first = guns(&world).targets[0].0;
        assert_eq!(first == Weapon::Duality, lorentz);
        assert_guns_take_turns(&world);
    }
}

#[test]
fn no_gun_in_the_slot_ends_it() {
    let mut scene = Guns::new(false);
    scene.hide_slot = true;
    let (m, world) = run(scene, 10_000);
    assert!(m.status().text.contains("energy slot"));
    // The second press may have closed it, so there is no third.
    assert_eq!(held(&world, F1), [(0, 30), (2280, 2310)]);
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
fn a_missed_first_key_press_is_repeated_once() {
    let mut scene = Guns::new(false);
    scene.deaf_presses = vec![0];
    let (mut m, mut world) = run(scene, 2850);
    assert_eq!(held(&world, F1)[..2], [(0, 30), (2280, 2310)]);
    assert_eq!(guns(&world).clicks, [2310 + 445]);
    // A gun was seen, so it is known to be open and closed at the end.
    world.cancel(&mut m);
    ends_clean(m, world, EndReason::Cancelled);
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
    // It carries on after 3 s, and says so.
    let told = |a: &Action| matches!(a, Action::Status(text) if text.contains("Going on"));
    assert_eq!(world.times(told), [3500]);
    assert_eq!(world.set_times(BLOCK_7500, true), [0, 3500]);
    assert_eq!(guns(&world).clicks.len(), 3);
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

/// With answers on their way, from both guns and with lost clicks.
#[test]
fn stopping_with_an_answer_on_its_way_cleans_up() {
    for scene in [|| Guns::new(false), || Guns::new(true), Guns::third] {
        for lost in [vec![], vec![0, 1, 2]] {
            for time in (0..8000).step_by(35) {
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

/// It ends by itself at every step that can fail, with answers that take their time.
#[test]
fn every_fault_releases_everything_and_is_told() {
    let hide_slot = |guns: &mut Guns| guns.hide_slot = true;
    let hide_beside = |guns: &mut Guns| guns.hide_beside = true;
    let failed = |guns: &mut Guns| guns.picture = Picture::Failed;
    let never = |guns: &mut Guns| guns.picture = Picture::Never;
    for (fault, text) in [
        (
            hide_slot as fn(&mut Guns),
            "Equip Duality or Lorentz Driver first",
        ),
        (hide_beside, "on this character"),
        (failed, "could not be read"),
        (never, "Equip Duality or Lorentz Driver first"),
    ] {
        for lorentz in [false, true] {
            for latency in [0, 45] {
                // From the start. Later rounds do not look, so they go on.
                for from in [0, 2300, 5700] {
                    let (mut m, mut world) = ready(Guns::new(lorentz));
                    world.latency = latency;
                    world.start(&mut m);
                    world.run_to(&mut m, from);
                    fault(world.guns.as_mut().unwrap());
                    world.run_to(&mut m, from + 9000);
                    let status = m.status();
                    if from > 0 {
                        assert_eq!(status.state, RunState::Running);
                        world.cancel(&mut m);
                        ends_clean(m, world, EndReason::Cancelled);
                        continue;
                    }
                    assert!(
                        status.text.contains("75 Damage stopped: "),
                        "{}",
                        status.text
                    );
                    // Duality shows beside a Lorentz Driver that it does not know.
                    let unknown =
                        lorentz && text.starts_with("Equip") && status.text.contains("not found");
                    let text = if unknown {
                        "Lorentz Driver not found"
                    } else {
                        text
                    };
                    assert!(status.text.contains(text), "{}", status.text);
                    assert_eq!(status.state, RunState::Ended(EndReason::TimedOut));
                    assert!(!world.is_on(BLOCK_7500) && !world.is_on(BLOCK_3074_UL));
                    world.assert_clean(&m);
                }
            }
        }
    }
}
