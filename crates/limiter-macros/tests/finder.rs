//! Finding the loadout slots, on a drawn page.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use limiter_macros::*;

const LEFT: Input = Input::Key(0x25);
const ESCAPE: Input = Input::Key(0x1B);
/// Half the reference size, not in the corner of the screen.
const WINDOW: Area = Area {
    x: 100,
    y: 50,
    width: 1280,
    height: 720,
};
const PITCH: i32 = 64;
const SIZE: i32 = 58;

/// Destiny with 12 loadout slots.
#[derive(Clone, Debug)]
struct Destiny {
    slots: usize,
    /// Presses of the loadout key before the page opens. `None` = never.
    page_after: Option<usize>,
    inventory_works: bool,
    /// Whether it comes to the front when asked.
    comes_to_front: bool,
    /// Slots that do not light up.
    dull: Vec<usize>,
    /// How many slots further down the light is.
    off: usize,
    /// From this time on the window is somewhere else.
    moves_at: u64,
    pictures: bool,
    /// The user moves the mouse at these times.
    nudges: Vec<u64>,
}

/// Searches that were already done. All drawn pictures are alike.
static DONE: Mutex<Vec<(SlotSearch, SlotsSeen)>> = Mutex::new(Vec::new());

fn search(work: &SlotSearch) -> SlotsSeen {
    let known = |done: &[(SlotSearch, SlotsSeen)]| {
        let found = done.iter().find(|(other, _)| other == work);
        found.map(|(_, seen)| seen.clone())
    };
    if let Some(seen) = known(&DONE.lock().unwrap()) {
        return seen;
    }
    let seen = work.run();
    DONE.lock().unwrap().push((work.clone(), seen.clone()));
    seen
}

impl Destiny {
    fn new() -> Self {
        Self {
            slots: 12,
            page_after: Some(1),
            inventory_works: true,
            comes_to_front: true,
            dull: Vec::new(),
            off: 0,
            moves_at: u64::MAX,
            pictures: true,
            nudges: Vec::new(),
        }
    }

    fn slot(index: usize) -> Point {
        let index = i32::try_from(index).unwrap();
        Point {
            x: WINDOW.x + 95 + index % 2 * PITCH,
            y: WINDOW.y + 225 + index / 2 * PITCH,
        }
    }

    /// The page is open with the mouse at a point, or it is closed.
    fn draw(&self, time: u64, page: Option<Point>) -> ScreenImage {
        let mut game = WINDOW;
        if time >= self.moves_at {
            game.x += 5;
        }
        let area = ImageArea::Loadouts.area(game).unwrap();
        let count = usize::try_from(area.width * area.height).unwrap();
        let mut gray = vec![if page.is_some() { 30 } else { 60 }; count];
        let mut fill = |x: i32, y: i32, w: i32, h: i32, level: u8| {
            for y in y - area.y..y - area.y + h {
                for x in x - area.x..x - area.x + w {
                    gray[usize::try_from(y * area.width + x).unwrap()] = level;
                }
            }
        };
        if let Some(mouse) = page {
            let lit = (0..self.slots).find(|index| {
                let slot = Self::slot(*index);
                slot.x.abs_diff(mouse.x) < 29 && slot.y.abs_diff(mouse.y) < 29
            });
            let lit = lit.filter(|index| !self.dull.contains(index));
            let title = Self::slot(0);
            fill(title.x - 29, title.y - 70, 90, 16, 240);
            for index in 0..self.slots {
                let Point { x, y } = Self::slot(index);
                let bright = lit.is_some_and(|lit| lit + self.off == index);
                let (x, y) = (x - (SIZE - 1) / 2, y - (SIZE - 1) / 2);
                fill(x, y, SIZE, SIZE, if bright { 230 } else { 80 });
                fill(x + 1, y + 1, SIZE - 2, SIZE - 2, 40);
                fill(x + 14, y + 14, 25, 25, 130);
            }
        }
        let rgb = gray.into_iter().flat_map(|level| [level; 3]).collect();
        ScreenImage::new(area, game, rgb).unwrap()
    }

    fn play(&self, until: u64) -> (SlotFinder, World) {
        let mut world = World::new();
        world.inventory_opens = Some(u64::MAX);
        let mut m = SlotFinder::new(MenuTiming::default());
        world.send(&mut m, Event::Focus(false));
        world.start(&mut m);
        let (mut read, mut inventory, mut presses) = (0, false, 0);
        let mut mouse = ORIGIN;
        let mut nudges = self.nudges.clone();
        loop {
            while read < world.log.len() {
                let (time, action) = world.log[read].clone();
                read += 1;
                let open = inventory && self.page_after.is_some_and(|after| presses >= after);
                match action {
                    Action::FocusGame if self.comes_to_front => {
                        world.send(&mut m, Event::Focus(true));
                    }
                    Action::Press(F1) if self.inventory_works => {
                        inventory = !inventory;
                        presses = 0;
                        world.inventory_opens = Some(if inventory { time + 100 } else { u64::MAX });
                    }
                    Action::Press(LEFT) if inventory => presses += 1,
                    Action::MoveMouse(to) => mouse = to,
                    Action::RequestImage { id, area } => {
                        assert_eq!(area, ImageArea::Loadouts);
                        let event = if self.pictures {
                            let image = Arc::new(self.draw(time, open.then_some(mouse)));
                            Event::Image { id, image }
                        } else {
                            Event::ImageFailed { id }
                        };
                        world.send(&mut m, event);
                    }
                    Action::SearchSlots { id, search: work } => {
                        let seen = search(&work);
                        world.send(&mut m, Event::SlotsSeen { id, seen });
                    }
                    Action::Click(_) | Action::Press(Input::Mouse(_)) => panic!("clicked"),
                    _ => {}
                }
            }
            let due = m.next_deadline().map(|at| (at - world.t0).as_millis());
            let due = due.map_or(u64::MAX, |due| u64::try_from(due).unwrap());
            if let Some(at) = nudges.first().copied().filter(|at| *at <= due.min(until)) {
                nudges.remove(0);
                world.now = world.now.max(world.t0 + ms(at));
                world.send(&mut m, Event::MouseMoved { dx: 3, dy: -1 });
            } else if due <= until {
                // One step, so that its requests are answered at the right time.
                world.now = world.now.max(world.t0 + ms(due));
                let actions = m.poll(world.now);
                world.apply(&mut m, actions);
            } else {
                break;
            }
        }
        world.run_to(&mut m, until);
        (m, world)
    }

    /// It must fail with this text, save nothing and leave the page closed.
    fn fails(&self, text: &str) -> World {
        let (mut m, world) = self.play(120_000);
        assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
        let failure = m.failure().expect("no failure").to_owned();
        assert!(failure.contains(text), "{failure}");
        assert_eq!(m.status().text, failure);
        assert_eq!(m.take_found(), None);
        world.assert_clean(&m);
        let presses = world.times(|a| *a == Action::Press(F1)).len();
        assert_eq!(presses % 2, 0, "the inventory is still open");
        world
    }
}

#[test]
fn finds_all_slots_without_a_click() {
    let (mut m, world) = Destiny::new().play(60_000);
    let status = m.status();
    assert_eq!(
        status.state,
        RunState::Ended(EndReason::Completed),
        "{status:?}"
    );
    assert_eq!(m.failure(), None);
    let found = m.take_found().unwrap();
    assert_eq!(m.take_found(), None);
    assert_eq!((found.width, found.height), (1280, 720));
    assert_eq!(found.points.len(), 12);
    for (index, point) in found.points.iter().enumerate() {
        let real = Destiny::slot(index);
        let off = (point.x + 100).abs_diff(real.x) + (point.y + 50).abs_diff(real.y);
        assert!(off <= 2, "{point:?} is not {real:?}");
    }
    // The mark is on the title.
    let mark = found.open_mark_in(WINDOW).unwrap();
    let title = Destiny::slot(0);
    assert!((title.y - 70..title.y - 54).contains(&mark.y), "{mark:?}");
    // The mouse was on every slot, and the inventory opened and closed.
    assert!(world.times(|a| matches!(a, Action::MoveMouse(_))).len() >= 13);
    assert_eq!(world.times(|a| *a == Action::Press(F1)).len(), 2);
    assert!(status.text.contains("Found 12"), "{}", status.text);
    let end = world.log.last().unwrap().0;
    assert!(end < 6000, "took {end} ms");
    world.assert_clean(&m);
}

#[test]
fn unused_slots_need_not_react() {
    let game = Destiny {
        dull: vec![8, 9, 10, 11],
        ..Destiny::new()
    };
    let (mut m, _) = game.play(60_000);
    assert_eq!(m.take_found().unwrap().points.len(), 12);
    assert!(m.status().text.contains("8 of them"));
    // But most have to, and some in each column.
    let few = Destiny {
        dull: (4..12).collect(),
        ..Destiny::new()
    };
    few.fails("only 4 of 12");
    let right = Destiny {
        slots: 6,
        dull: vec![1, 3, 5],
        ..Destiny::new()
    };
    right.fails("only 3 of 6");
}

#[test]
fn each_failure_names_its_step() {
    let game = Destiny::new;
    let world = Destiny {
        comes_to_front: false,
        ..game()
    }
    .fails("Bringing Destiny to the front failed");
    assert!(world.presses().is_empty());
    let world = Destiny {
        pictures: false,
        ..game()
    }
    .fails("Reading the screen failed");
    assert!(world.presses().is_empty());
    Destiny {
        inventory_works: false,
        ..game()
    }
    .fails("Opening the inventory failed");
    let world = Destiny {
        page_after: None,
        ..game()
    }
    .fails("Finding the slots failed");
    // Three rounds of five.
    assert_eq!(world.times(|a| *a == Action::Press(LEFT)).len(), 15);
    Destiny { off: 2, ..game() }.fails("with the mouse on slot 1, slot 3 lit up");
    Destiny {
        moves_at: 3000,
        ..game()
    }
    .fails("moved or resized");
}

#[test]
fn a_page_that_opens_late_is_found() {
    let game = Destiny {
        page_after: Some(8),
        ..Destiny::new()
    };
    let (mut m, _) = game.play(60_000);
    assert!(m.take_found().is_some(), "{:?}", m.status());
}

#[test]
fn a_moved_mouse_repeats_the_check() {
    let bumped = Destiny {
        nudges: (0..12).map(|n| 2000 + n * 150).collect(),
        ..Destiny::new()
    };
    let (mut m, _) = bumped.play(60_000);
    assert!(m.take_found().is_some(), "{:?}", m.status());
    let restless = Destiny {
        nudges: (0..600).map(|n| n * 50).collect(),
        ..Destiny::new()
    };
    restless.fails("the mouse was moved");
}

#[test]
fn escape_stops_it_and_saves_nothing() {
    let (mut m, mut world) = Destiny::new().play(3000);
    assert_eq!(m.status().state, RunState::Running);
    world.tap(&mut m, ESCAPE);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Cancelled));
    assert_eq!((m.take_found(), m.failure()), (None, None));
    world.assert_clean(&m);
    // The game closes the page on Escape, so the key would open it again.
    assert_eq!(world.times(|a| *a == Action::Press(F1)).len(), 1);
}

#[test]
fn stopping_anywhere_cleans_up() {
    stop_everywhere(4500, 71, |time| Destiny::new().play(time));
}

#[test]
fn can_search_again() {
    let (mut m, mut world) = Destiny::new().play(60_000);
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
}

fn found() -> FoundSlots {
    FoundSlots {
        version: FoundSlots::VERSION,
        width: 1280,
        height: 720,
        points: (1..=8).map(|n| Point { x: n, y: 10 * n }).collect(),
        open_mark: Some(Point { x: 5, y: 6 }),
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

fn random_game(rng: &mut Rng) -> Destiny {
    let slots = [6usize, 8, 10, 12][rng.below(4) as usize];
    let max_dull = slots * 40 / 100;
    let count = rng.between(0, max_dull as u64) as usize;
    let mut dull = Vec::new();
    while dull.len() < count {
        let index = 4 + rng.below((slots - 4) as u64) as usize;
        if !dull.contains(&index) {
            dull.push(index);
        }
    }
    dull.sort_unstable();
    let mut nudges: Vec<u64> = (0..rng.below(4)).map(|_| rng.between(100, 3000)).collect();
    nudges.sort_unstable();
    Destiny {
        slots,
        page_after: Some(rng.between(1, 8) as usize),
        nudges,
        ..Destiny::new()
    }
}

#[test]
fn random_destinies_either_find_the_slots_or_fail_cleanly() {
    for seed in 1..=3u64 {
        let mut rng = Rng::new(seed);
        if seed % 3 != 0 {
            let game = random_game(&mut rng);
            let label = format!("seed {seed}: {game:?}");
            let expected = game.slots;
            let (mut m, world) = game.play(60_000);
            let status = m.status();
            assert_eq!(
                status.state,
                RunState::Ended(EndReason::Completed),
                "{label}: {status:?}"
            );
            assert_eq!(m.failure(), None, "{label}");
            let found = m.take_found().expect("no slots");
            assert_eq!((found.width, found.height), (1280, 720), "{label}");
            assert_eq!(found.points.len(), expected, "{label}");
            for (index, point) in found.points.iter().enumerate() {
                let real = Destiny::slot(index);
                let off = (point.x + 100).abs_diff(real.x) + (point.y + 50).abs_diff(real.y);
                assert!(off <= 2, "{label}: {point:?} is not {real:?}");
            }
            assert!(found.open_mark.is_some(), "{label}");
            assert_eq!(world.times(|a| *a == Action::Press(F1)).len() % 2, 0);
            world.assert_clean(&m);
        } else {
            let mut game = random_game(&mut rng);
            let (text, expect_slots) = if seed == 3 {
                game.moves_at = rng.between(2500, 3500);
                ("moved or resized", None)
            } else {
                game.dull = (2..game.slots).collect();
                ("only", Some(game.slots))
            };
            let label = format!("seed {seed}: {game:?}");
            let (mut m, world) = game.play(120_000);
            assert_eq!(
                m.status().state,
                RunState::Ended(EndReason::TimedOut),
                "{label}: {:?}",
                m.status()
            );
            let failure = m.failure().expect("no failure").to_owned();
            assert!(failure.contains(text), "{label}: {failure}");
            assert_eq!(m.status().text, failure, "{label}");
            assert_eq!(m.take_found(), None, "{label}");
            if let Some(slots) = expect_slots {
                assert!(
                    failure.contains(&format!("of {slots}")),
                    "{label}: {failure}"
                );
            }
            assert_eq!(world.times(|a| *a == Action::Press(F1)).len() % 2, 0);
            world.assert_clean(&m);
        }
    }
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
    let mark = found.open_mark_in(game(-3000, 1280, 720));
    assert_eq!(mark, Some(Point { x: -2995, y: 6 }));
    let other = game(0, 1280, 721);
    assert!(!found.fits(other) && found.open_mark_in(other).is_none());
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
