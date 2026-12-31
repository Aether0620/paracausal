//! Finding the loadout slots, on a drawn page.

mod common;

use common::*;
use limiter_macros::*;

const ESCAPE: Input = Input::Key(0x1B);

fn play(change: impl Fn(&mut World), until: u64) -> (SlotFinder, World) {
    let mut world = World::new();
    change(&mut world);
    let mut m = SlotFinder::new(MenuTiming::default());
    world.send(&mut m, Event::Focus(false));
    world.start(&mut m);
    assert_eq!(world.times(|a| *a == Action::FocusGame), [0]);
    world.send(&mut m, Event::Focus(true));
    world.run_to(&mut m, until);
    (m, world)
}

/// Not even to move it.
fn never_uses_the_mouse(world: &World) {
    let mouse = |a: &Action| {
        matches!(
            a,
            Action::MoveMouse(_)
                | Action::MoveMouseBy { .. }
                | Action::Click(_)
                | Action::Press(Input::Mouse(_))
                | Action::PressIfUp(Input::Mouse(_))
        )
    };
    assert!(world.times(mouse).is_empty());
}

/// It must fail with these texts, save nothing and leave the page closed.
fn fails(change: impl Fn(&mut World), texts: &[&str]) -> World {
    let (mut m, world) = play(change, 60_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
    let failure = m.failure().expect("no failure").to_owned();
    for text in texts {
        assert!(failure.contains(text), "{failure}");
    }
    assert_eq!(m.status().text, failure);
    assert_eq!(m.take_found(), None);
    assert!(!world.menu.is_open(), "the inventory is still open");
    never_uses_the_mouse(&world);
    world.assert_clean(&m);
    world
}

#[test]
fn finds_all_slots_without_touching_the_mouse() {
    for slots in [20, 12, 17] {
        let (mut m, world) = play(|world| world.menu.slots = slots, 60_000);
        let status = m.status();
        assert_eq!(status.state, RunState::Ended(EndReason::Completed));
        assert_eq!(
            status.text,
            format!("Found {slots} loadout slots in 4 columns.")
        );
        assert_eq!(m.failure(), None);
        let found = m.take_found().unwrap();
        assert_eq!(m.take_found(), None);
        assert_eq!((found.width, found.height), (1280, 720));
        assert_eq!(found.points.len(), slots);
        for (slot, at) in (1..).zip(&found.points) {
            let place = Point {
                x: at.x + WINDOW.x,
                y: at.y + WINDOW.y,
            };
            assert_eq!(slot_at(place), slot);
        }
        never_uses_the_mouse(&world);
        assert_eq!(world.times(|a| *a == Action::Press(F1)).len(), 2);
        assert!(!world.menu.is_open());
        let end = world.log.last().unwrap().0;
        assert!(end < 1500, "took {end} ms");
        world.assert_clean(&m);
    }
}

#[test]
fn a_page_that_opens_late_or_slides_is_found() {
    let late = |world: &mut World| {
        world.menu.deaf = 2;
        world.menu.page_delay = 300;
        world.menu.slides = 500;
        world.inventory_opens = Some(1800);
    };
    let (mut m, world) = play(late, 60_000);
    let found = m.take_found().unwrap_or_else(|| panic!("{:?}", m.status()));
    let first = found.points[0].x + WINDOW.x;
    assert!(first.abs_diff(point(1).x) <= 1, "{first}");
    assert_eq!(world.times(|a| *a == Action::Press(LEFT_KEY)).len(), 3);
}

#[test]
fn each_failure_names_its_step() {
    let mut world = World::new();
    let mut m = SlotFinder::new(MenuTiming::default());
    world.send(&mut m, Event::Focus(false));
    world.start(&mut m);
    world.run_to(&mut m, 60_000);
    assert!(m.failure().unwrap().contains("Destiny to the front failed"));
    assert!(world.presses().is_empty());

    let world = fails(
        |world| world.menu.deaf = 99,
        &[
            "The loadout page did not open. The inventory opened",
            "Best match",
        ],
    );
    let end = world.log.last().unwrap().0;
    assert!((5000..7000).contains(&end), "{end}");
    let world = fails(
        |world| world.menu.inventory_works = false,
        &["The inventory was not recognised"],
    );
    // What was never seen is not closed: the key could open it.
    assert_eq!(world.times(|a| *a == Action::Press(F1)).len(), 1);
    // Seen only at the end.
    let late = fails(
        |world| {
            world.menu.deaf = 99;
            world.inventory_opens = Some(6000);
        },
        &["The inventory opened"],
    );
    assert_eq!(late.times(|a| *a == Action::Press(F1)).len(), 2);
    fails(
        |world| world.menu.picture = Picture::Failed,
        &["the screen could not be read"],
    );
}

#[test]
fn escape_stops_it_and_saves_nothing() {
    let (mut m, mut world) = play(|world| world.menu.deaf = 99, 2000);
    assert_eq!(m.status().state, RunState::Running);
    world.tap(&mut m, ESCAPE);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Cancelled));
    assert_eq!(m.status().text, "Search cancelled.");
    assert_eq!((m.take_found(), m.failure()), (None, None));
    world.assert_clean(&m);
    // The game closes the page on Escape, so the key would open it again.
    assert_eq!(world.times(|a| *a == Action::Press(F1)).len(), 1);
}

#[test]
fn stopping_anywhere_cleans_up() {
    let (_, world) = play(|_| {}, 60_000);
    let closing = world.times(|a| *a == Action::Press(F1))[1];
    stop_everywhere(closing - 1, 17, |time| play(|_| {}, time));
}

type Stop = fn(&mut World, &mut SlotFinder);
const STOPS: [Stop; 3] = [
    |world, m| world.send(m, Event::Focus(false)),
    |world, m| world.cancel(m),
    |world, m| world.tap(m, ESCAPE),
];

#[test]
fn what_was_found_is_kept_if_it_stops_while_closing() {
    for stop in STOPS {
        for slots in [20, 0] {
            let (_, world) = play(|world| world.menu.slots = slots, 60_000);
            let closing = world.times(|a| *a == Action::Press(F1))[1];
            for time in [closing, closing + 69] {
                let (mut m, mut world) = play(|world| world.menu.slots = slots, time);
                assert_eq!(m.status().state, RunState::Running);
                stop(&mut world, &mut m);
                world.assert_clean(&m);
                let found = m.take_found().map(|found| found.points.len());
                if slots > 0 {
                    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
                    assert_eq!(found, Some(slots));
                } else {
                    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
                    assert!(m.failure().is_some() && found.is_none());
                }
            }
        }
    }
}

#[test]
fn it_says_that_the_inventory_may_still_be_open() {
    // Escape closes it in the game.
    for (stop, open) in STOPS.into_iter().zip([true, true, false]) {
        for (time, opened) in [(100, false), (700, true)] {
            let (mut m, mut world) = play(|world| world.menu.deaf = 99, time);
            stop(&mut world, &mut m);
            let text = m.status().text;
            assert_eq!(text.contains("may still be open"), open && opened, "{text}");
        }
    }
}

#[test]
fn can_search_again() {
    let (mut m, mut world) = play(|_| {}, 60_000);
    let keys = MenuTiming {
        inventory_key: Input::Key(0x49),
        ..MenuTiming::default()
    };
    assert!(m.set_menu(keys));
    world.start(&mut m);
    assert!(!m.set_menu(keys));
    assert_eq!(m.take_found(), None, "the old result is gone");
    world.cancel(&mut m);
    world.assert_clean(&m);
    // And with the right keys it finds them again.
    assert!(m.set_menu(MenuTiming::default()));
    world.start(&mut m);
    world.run_to(&mut m, 120_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    assert_eq!(m.take_found().map(|found| found.points.len()), Some(20));
    assert!(!world.menu.is_open());
    world.assert_clean(&m);
}

fn found() -> FoundSlots {
    FoundSlots {
        version: FoundSlots::VERSION,
        width: 1280,
        height: 720,
        points: (1..=8).map(|n| Point { x: n, y: 10 * n }).collect(),
    }
}

#[test]
fn captured_points_come_first_then_found_then_defaults() {
    let mut captured = [None; SLOT_COUNT];
    let own = Point { x: -5, y: 900 };
    captured[1] = Some(own);
    captured[19] = Some(own);
    let found = found();
    let points = slot_points(&captured, Some(&found), Some(WINDOW));
    assert_eq!(points[0], Some(Point { x: 101, y: 60 }));
    assert_eq!(points[1], Some(own));
    assert_eq!(points[7], Some(Point { x: 108, y: 130 }));
    // Not there, so no default either.
    assert_eq!(points[8..19], [None; 11]);
    assert_eq!(points[19], Some(own));

    let defaults = slot_points(&captured, None, Some(WINDOW));
    let table = default_slot_points(1280, 720).unwrap();
    assert_eq!(defaults[0].unwrap().x, table[0].x + 100);
    assert!(defaults[11].is_some() && defaults[12].is_none());
    assert_eq!(slot_points(&captured, Some(&found), None), captured);
}

#[test]
fn found_points_are_for_one_window_size() {
    let game = |x, width, height| Area {
        x,
        y: 0,
        width,
        height,
    };
    let found = found();
    assert!(found.fits(game(0, 1280, 720)) && found.fits(game(-3000, 1280, 720)));
    let other = game(0, 1280, 721);
    assert!(!found.fits(other));
    let none = [None; SLOT_COUNT];
    assert_eq!(
        slot_points(&none, Some(&found), Some(other)),
        slot_points(&none, None, Some(other))
    );
    let old = FoundSlots {
        version: 0,
        ..found.clone()
    };
    assert!(!old.fits(game(0, 1280, 720)));
    let empty = FoundSlots {
        points: Vec::new(),
        ..found
    };
    assert!(!empty.fits(game(0, 1280, 720)));
}

#[test]
fn it_presses_the_loadout_key_every_1300_ms_at_most() {
    for latency in [0, 40] {
        let world = fails(
            |world| {
                world.menu.deaf = 99;
                world.latency = latency;
            },
            &[],
        );
        let presses = world.times(|a| *a == Action::Press(LEFT_KEY));
        // Fewer with slow answers: it always waits for the newest picture.
        assert_eq!(presses.len(), if latency == 0 { 4 } else { 3 });
        assert!(presses.windows(2).all(|p| p[1] - p[0] >= 1300));
    }
}

/// The inventory is open, but is never recognised.
#[test]
fn an_inventory_that_was_not_recognised_is_left_alone() {
    for opens in [Some(99_999), None] {
        let change = |world: &mut World| {
            world.menu.deaf = 99;
            world.inventory_opens = opens;
        };
        let (m, world) = play(change, 60_000);
        assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
        assert!(m.failure().unwrap().contains("may still be open"));
        assert_eq!(world.times(|a| *a == Action::Press(F1)).len(), 1);
        assert!(world.menu.is_open());
        never_uses_the_mouse(&world);
        world.assert_clean(&m);
    }
}

#[test]
fn stopping_with_an_answer_on_its_way_cleans_up() {
    // The page opens at the third press, or never.
    for deaf in [2, 99] {
        let change = |world: &mut World| {
            world.menu.deaf = deaf;
            world.latency = 45;
        };
        let (_, world) = play(change, 60_000);
        let closing = world.times(|a| *a == Action::Press(F1))[1];
        stop_everywhere(closing - 1, 53, |time| {
            let (m, world) = play(change, time);
            never_uses_the_mouse(&world);
            (m, world)
        });
    }
}

#[test]
fn a_result_is_kept_until_the_next_start() {
    let (mut m, mut world) = play(|_| {}, 60_000);
    // Nothing is running any more, so there is nothing to stop.
    for stop in STOPS {
        stop(&mut world, &mut m);
    }
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    assert_eq!(m.take_found().map(|found| found.points.len()), Some(20));
}
