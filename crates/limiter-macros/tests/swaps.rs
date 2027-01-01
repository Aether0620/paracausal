mod common;

use common::*;
use limiter_macros::*;

const LEFT: Input = LEFT_KEY;

/// 70 ms for the inventory key, 100 ms wait, 70 ms for the loadout key and 150 ms
/// wait with the default timing. It looks every 15 ms, counted from 70 ms.
const PAGE_SEEN: u64 = 400;
/// The pointer goes to the first slot then, and rests there for 80 ms.
const FIRST_CLICK: u64 = PAGE_SEEN + 80;

fn counted(count: u32) -> SwapProfile {
    SwapProfile {
        end_on: EndOn::Swaps { count },
        watch_point: Some(Point { x: 1, y: 1 }),
        ..profile()
    }
}

fn run(profile: SwapProfile, screen: Screen, until: u64) -> (SwapMacro, World) {
    let mut world = World::new();
    world.screen = screen;
    let mut m = SwapMacro::new(profile);
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.run_to(&mut m, until);
    (m, world)
}

#[test]
fn timed_run_from_menu_to_release() {
    let settings = SwapProfile {
        pace: Pace::Fixed,
        close_inventory: true,
        ports: SwapPorts {
            down_3074: true,
            auto_disable_buffering: true,
            down_extra_delay: ms(200),
            ..SwapPorts::default()
        },
        ..profile()
    };
    let (m, world) = run(settings, Screen::Silent, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    world.assert_clean(&m);

    assert_eq!(world.times(|a| *a == Action::Press(LEFT)), [170]);
    assert_eq!(world.times(|a| *a == Action::Release(LEFT)), [240]);
    let clicks = world.times(|a| matches!(a, Action::Click(_)));
    assert_eq!(clicks[0], FIRST_CLICK);
    assert_eq!(clicks[1], FIRST_CLICK + 60);
    let slots = world.clicked();
    assert_eq!(slots[..5], [2, 3, 4, 2, 3]);
    // 1920 ms at one click per 60 ms, then the ending clicks.
    assert_eq!(slots.len(), 32 + 8);
    assert_eq!(slots[32..], [1; 8]);
    let ending: Vec<u64> = clicks[32..].windows(2).map(|w| w[1] - w[0]).collect();
    assert_eq!(clicks[32], PAGE_SEEN + 2000 + 200);
    assert_eq!(ending, [50, 50, 10, 10, 10, 10, 10]);

    // Inventory key opens at the start and closes at the end.
    let inventory = world.times(|a| *a == Action::Release(F1));
    assert_eq!(inventory.len(), 2);
    let closed = inventory[1];
    assert_eq!(world.set_times(BLOCK_3074_UL, true), [0]);
    assert_eq!(world.set_times(BLOCK_3074_UL, false), [closed + 500]);
    assert_eq!(world.set_times(BLOCK_3074_DL, false), [closed + 700]);
    let buffering = Module::Buffering(Port::P3074);
    assert_eq!(world.set_times(buffering, false), [0]);
    assert_eq!(world.set_times(buffering, true), [closed + 700]);
}

#[test]
fn counts_swaps_at_the_watch_point() {
    let settings = SwapProfile {
        pace: Pace::Fixed,
        ..counted(5)
    };
    let (m, world) = run(settings, Screen::PerSwap, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    let progress = m.progress(world.now);
    assert_eq!((progress.confirmed, progress.target), (5, Some(5)));
    assert_eq!(world.clicked(), [2, 3, 4, 2, 3, 1, 1, 1, 1, 1, 1, 1, 1]);
    assert!(world
        .log
        .iter()
        .any(|(_, a)| matches!(a, Action::Status(t) if t.starts_with("Swaps 3 / 5"))));
    world.assert_clean(&m);
}

#[test]
fn swap_counter_can_be_hidden() {
    let settings = SwapProfile {
        swap_counter: false,
        ..counted(5)
    };
    let (_, world) = run(settings, Screen::PerSwap, 20_000);
    assert!(!world
        .log
        .iter()
        .any(|(_, a)| matches!(a, Action::Status(t) if t.starts_with("Swaps"))));
}

#[test]
fn reserved_ending_is_the_last_counted_swap() {
    let mut settings = counted(4);
    settings.reserve_ending = true;
    settings.order = SwapOrder::Custom(vec![2, 3, 1]);
    let (m, world) = run(settings, Screen::PerSwap, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    // Slot 1 is skipped as the last regular swap, so ending on it is a new swap.
    assert_eq!(world.clicked(), [2, 3, 2, 1]);
    world.assert_clean(&m);

    let mut single = counted(1);
    single.reserve_ending = true;
    let (m, world) = run(single, Screen::PerSwap, 20_000);
    assert_eq!(world.clicked(), [1]);
    world.assert_clean(&m);
}

#[test]
fn counting_gives_up_after_the_safety_time() {
    for screen in [Screen::Silent, Screen::Fixed(WHITE)] {
        for reserve_ending in [false, true] {
            // 200 ms after the last regular click. Then 7 more in 150 ms, or 2 in 360 ms.
            for (pace, ending, time) in [(Pace::Fixed, 8, 150), (Pace::Sent, 3, 360)] {
                let settings = SwapProfile {
                    reserve_ending,
                    pace,
                    ..counted(4)
                };
                let (m, world) = run(settings, screen, 20_000);
                assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
                let clicks = world.times(|a| matches!(a, Action::Click(_)));
                // 4 x 500 ms, then the ending clicks.
                assert_eq!(clicks.last(), Some(&(PAGE_SEEN + 2000 + 200 + time)));
                let last = world.clicked().into_iter().rev();
                assert_eq!(last.take_while(|slot| *slot == 1).count(), ending);
                world.assert_clean(&m);
            }
        }
    }
}

#[test]
fn packets_on_7500_are_not_sent_loadouts() {
    let settings = SwapProfile {
        end_on: EndOn::Sent {
            count: 3,
            at_most: ms(2000),
        },
        ..profile()
    };
    let (mut m, mut world) = run(settings, Screen::Silent, FIRST_CLICK + 100);
    for _ in 0..3 {
        world.item_swap(&mut m);
    }
    assert_eq!(m.progress(world.now).sent, 0);
    world.run_to(&mut m, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
    world.assert_clean(&m);
}

#[test]
fn advanced_delay_waits_for_the_swap_to_register() {
    let settings = SwapProfile {
        advanced_delay: true,
        ..counted(3)
    };
    let gaps = |screen| {
        let (_, world) = run(settings.clone(), screen, 20_000);
        let clicks = world.times(|a| matches!(a, Action::Click(_)));
        clicks[2] - clicks[1]
    };
    assert_eq!(gaps(Screen::PerSwap), 60);
    assert_eq!(gaps(Screen::Fixed(WHITE)), 110);
}

#[test]
fn a_fade_counts_once_per_click() {
    let (mut m, mut world) = run(counted(5), Screen::Silent, FIRST_CLICK + 20);
    let ids: Vec<u64> = world
        .log
        .iter()
        .filter_map(|(_, a)| match a {
            Action::RequestSample { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    let clicks = m.progress(world.now).clicks;
    assert!(ids.len() > 4);
    for (id, level) in ids.iter().zip([0, 50, 100, 150, 200]) {
        let color = Rgb {
            r: level,
            g: level,
            b: level,
        };
        world.send(&mut m, Event::PixelSample { id: *id, color });
        // An old answer is ignored.
        world.send(
            &mut m,
            Event::PixelSample {
                id: *id,
                color: BLACK,
            },
        );
    }
    assert_eq!(m.progress(world.now).confirmed, clicks);
}

/// Runs with a screen that shows the slots.
fn confirmed(settings: SwapProfile, flash_after: Option<u32>, until: u64) -> (SwapMacro, World) {
    let mut world = World::new();
    world.screen = Screen::PerSwap;
    world.flash_after = flash_after;
    let mut m = SwapMacro::new(settings);
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.run_to(&mut m, until);
    (m, world)
}

fn first_move_to(world: &World, slot: u8) -> u64 {
    world.times(|a| matches!(a, Action::MoveMouse(to) if slot_at(*to) == slot))[0]
}

fn both_confirms() -> SwapProfile {
    SwapProfile {
        hover_confirm: true,
        equip_confirm: true,
        close_inventory: true,
        ..counted(4)
    }
}

#[test]
fn hover_confirm_clicks_once_the_border_is_white() {
    let settings = SwapProfile {
        pace: Pace::Fixed,
        equip_confirm: false,
        ..both_confirms()
    };
    let (m, world) = confirmed(settings.clone(), Some(1), 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    assert_eq!(world.clicked(), [2, 3, 4, 2, 1, 1, 1, 1, 1, 1, 1, 1]);
    let moves = world.times(|a| matches!(a, Action::MoveMouse(_)));
    let clicks = world.times(|a| matches!(a, Action::Click(_)));
    assert_eq!(moves[0], PAGE_SEEN);
    // The border is white 1 ms later, but the pointer has to rest.
    assert_eq!(clicks[0], FIRST_CLICK);
    // 60 ms from click to click, then the look at the border and 35 ms.
    assert_eq!(clicks[1], clicks[0] + 20 + 35);
    world.assert_clean(&m);

    // No answer: it moves after 60 ms anyway, and rests there.
    let (m, world) = confirmed(settings, None, 20_000);
    let clicks = world.times(|a| matches!(a, Action::Click(_)));
    assert_eq!(clicks[0], FIRST_CLICK + 60);
    assert_eq!(world.clicked()[..2], [2, 3]);
    world.assert_clean(&m);
}

#[test]
fn equip_confirm_clicks_again_until_the_flash() {
    let settings = SwapProfile {
        hover_confirm: false,
        end_on: EndOn::Time { duration: ms(1000) },
        ending_loadout: None,
        ..both_confirms()
    };
    let gaps = |flash_after| {
        let (m, world) = confirmed(settings.clone(), flash_after, 20_000);
        world.assert_clean(&m);
        let clicks = world.times(|a| matches!(a, Action::Click(_)));
        let on_first = world
            .clicked()
            .iter()
            .take_while(|slot| **slot == 2)
            .count();
        // The move to the next slot.
        let left = first_move_to(&world, 3);
        (on_first, left - clicks[0])
    };
    // The third click, after 120 ms, is the one that flashes. The pointer stays for 20 ms.
    assert_eq!(gaps(Some(3)), (3, 140));
    // It gives up after 300 ms, with the slot flashing never or already.
    assert_eq!(gaps(Some(99)).1, 300);
    assert_eq!(gaps(None).1, 300);
}

#[test]
fn clicks_can_be_held() {
    let settings = SwapProfile {
        pace: Pace::Fixed,
        click_hold: ms(20),
        ..counted(3)
    };
    let (m, world) = run(settings, Screen::PerSwap, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    let down = world.times(|a| *a == Action::Press(LMB));
    let up = world.times(|a| *a == Action::Release(LMB));
    assert_eq!(down.len(), 3 + 8);
    assert!(down.iter().zip(&up).all(|(down, up)| up - down == 20));
    assert!(world.times(|a| matches!(a, Action::Click(_))).is_empty());
    world.assert_clean(&m);
}

#[test]
fn stopping_anywhere_with_confirms_cleans_up() {
    for flash_after in [None, Some(3)] {
        for click_hold in [ms(0), ms(20)] {
            let settings = SwapProfile {
                click_hold,
                ..both_confirms()
            };
            stop_everywhere(1500, 3, |until| {
                confirmed(settings.clone(), flash_after, until)
            });
        }
    }
}

/// A swap that waits longer in the menu, up to 2 s for the inventory and 500 ms after
/// that, and holds no ports.
fn patient() -> SwapProfile {
    SwapProfile {
        pace: Pace::Fixed,
        close_inventory: true,
        menu: MenuTiming {
            inventory_watch: Some(ms(2000)),
            inventory_settle: ms(500),
            loadout_settle: ms(200),
            ..MenuTiming::default()
        },
        ..profile()
    }
    .without_ports()
}

/// Runs it on a screen where the inventory opens after some time.
fn patiently(opens: Option<u64>, until: u64) -> (SwapMacro, World) {
    with_menu(patient(), |w| w.inventory_opens = opens, until)
}

#[test]
fn the_waits_in_the_menu_can_be_set() {
    // It looks every 6 ms, for up to 2 s. The 500 ms come on top either way.
    for (opens, seen) in [
        (Some(0), 70),
        (Some(301), 304),
        (Some(9999), 2070),
        (None, 2070),
    ] {
        let (m, world) = patiently(opens, 20_000);
        assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
        assert_eq!(world.times(|a| *a == Action::Press(LEFT)), [seen + 500]);
        let clicks = world.times(|a| matches!(a, Action::Click(_)));
        let first = clicks[0];
        // 70 ms for the key, 200 ms wait, the next look, and 80 ms on the slot.
        assert!((850..870).contains(&(first - seen)), "{first}, {seen}");
        assert_eq!(
            world.times(|a| *a == Action::Press(F1)),
            [0, *clicks.last().unwrap()]
        );
        assert!(world.modules.is_empty());
        world.assert_clean(&m);
        stop_everywhere(first + 300, 11, |until| patiently(opens, until));
    }
}

#[test]
fn answers_it_did_not_ask_for_are_ignored() {
    let (mut m, mut world) = patiently(None, 100);
    let requests = world.times(|a| matches!(a, Action::RequestSample { .. }));
    // One at a time: it waits for the answer.
    assert_eq!(requests, [70]);
    for id in [0, 99] {
        world.send(&mut m, Event::BorderSample { id, white: 10 });
    }
    world.run_to(&mut m, 1900);
    assert!(world.times(|a| *a == Action::Press(LEFT)).is_empty());
    world.cancel(&mut m);
    world.assert_clean(&m);
}

#[test]
fn every_chosen_port_is_held_until_the_end() {
    let (m, world) = with_menu(all_ports(), |_| {}, 20_000);
    let block_27k_dl = Module::Block(Port::P27K, Direction::Down);
    for upload in [BLOCK_3074_UL, BLOCK_27K_UL] {
        assert_eq!(world.set_times(upload, true), [0], "{upload:?}");
        let free = world.set_times(upload, false);
        assert_eq!(free, world.set_times(BLOCK_3074_UL, false));
    }
    let uploads_free = world.set_times(BLOCK_3074_UL, false)[0];
    for download in [BLOCK_3074_DL, block_27k_dl] {
        assert_eq!(world.set_times(download, true), [0], "{download:?}");
        assert_eq!(world.set_times(download, false), [uploads_free + 200]);
    }
    world.assert_clean(&m);
}

/// Every port held, so that each has to be released again.
fn all_ports() -> SwapProfile {
    SwapProfile {
        ports: SwapPorts {
            up_3074: true,
            up_27k: true,
            down_3074: true,
            down_27k: true,
            auto_disable_buffering: true,
            down_extra_delay: ms(200),
            ..SwapPorts::default()
        },
        ..profile()
    }
}

fn with_menu(profile: SwapProfile, change: impl Fn(&mut World), until: u64) -> (SwapMacro, World) {
    let mut world = World::new();
    change(&mut world);
    let mut m = SwapMacro::new(profile);
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.run_to(&mut m, until);
    (m, world)
}

/// The game is slow: it opens the page late, or misses the first loadout key. A
/// second press closes a page that is open or about to open.
#[test]
fn a_slow_page_and_a_missed_key_both_work() {
    for deaf in 0..=1 {
        for page_delay in [0, 120, 300, 500, 600, 700, 800, 900, 1000] {
            // The inventory is seen at once, late, or not at all.
            for opens in [Some(0), Some(400), Some(99_999)] {
                let change = |world: &mut World| {
                    world.menu.deaf = deaf;
                    world.menu.page_delay = page_delay;
                    world.inventory_opens = opens;
                };
                let (m, world) = with_menu(all_ports(), change, 20_000);
                let name = format!("{deaf} missed, page after {page_delay} ms, {opens:?}");
                let status = m.status();
                assert_eq!(
                    status.state,
                    RunState::Ended(EndReason::Completed),
                    "{name}: {}",
                    status.text
                );
                let presses = world.times(|a| *a == Action::Press(LEFT));
                // One too many would close it again.
                assert_eq!(presses.len(), deaf + 1, "{name}");
                let clicks = world.times(|a| matches!(a, Action::MoveMouse(_)));
                let last = presses[deaf];
                // As soon as it is seen, but not before the wait is over, which is longer
                // after a repeated press.
                let wait = if deaf == 0 { 150 } else { 400 };
                let open = (last + page_delay).max(last + 70 + wait);
                assert!(
                    (open..=open + 80).contains(&clicks[0]),
                    "{name}: {}, {open}",
                    clicks[0]
                );
                world.assert_clean(&m);
            }
        }
    }
}

#[test]
fn a_page_that_does_not_open_is_never_clicked() {
    type Change = fn(&mut World);
    let cases: [(Change, usize, &[&str]); 6] = [
        (
            |w| w.menu.deaf = 99,
            2,
            &["The inventory opened", "pressed 3 times"],
        ),
        // It opened later than expected, which only shows at the end.
        (
            |w| {
                w.menu.deaf = 99;
                w.inventory_opens = Some(3000);
            },
            2,
            &["The inventory opened"],
        ),
        // Nothing was seen. Another press could open it.
        (
            |w| w.menu.inventory_works = false,
            1,
            &["inventory was not recognised and may still be open"],
        ),
        (
            |w| w.menu.picture = Picture::Failed,
            2,
            &["screen could not be read"],
        ),
        (
            |w| w.menu.picture = Picture::Never,
            2,
            &["screen could not be read"],
        ),
        (|w| w.menu.trembles = true, 2, &["did not keep still"]),
    ];
    for (change, inventory, texts) in cases {
        for (profile, patient) in [(all_ports(), false), (patient(), true)] {
            let (m, world) = with_menu(profile, change, 20_000);
            let status = m.status();
            assert_eq!(status.state, RunState::Ended(EndReason::TimedOut));
            let click = |a: &Action| matches!(a, Action::MoveMouse(_) | Action::Click(_));
            assert!(world.times(click).is_empty(), "{}", status.text);
            assert!(status.text.contains("before the first click"));
            for text in texts {
                assert!(status.text.contains(text), "{}", status.text);
            }
            let presses = world.times(|a| *a == Action::Press(F1));
            assert_eq!(presses.len(), inventory, "{}", status.text);
            assert!(!world.menu.is_open(), "{}", status.text);
            let end = world.log.last().unwrap().0;
            // Two seconds more to see the inventory and 400 ms more for it to settle.
            let limit = if patient { 7600 } else { 5700 };
            assert!(end <= limit, "{end} ms: {}", status.text);
            // The ports are free as soon as it gives up.
            if !patient {
                let free = world.set_times(BLOCK_3074_UL, false);
                assert!((4970..=5570).contains(&free[0]), "{free:?}");
                assert_eq!(world.set_times(BLOCK_3074_DL, false), free);
            }
            world.assert_clean(&m);
        }
        stop_everywhere(5700, 37, |until| with_menu(all_ports(), change, until));
    }
}

/// The page opened while the answer to the newest picture was still on its way.
#[test]
fn the_key_is_not_pressed_again_while_a_picture_is_awaited() {
    let mut world = World::new();
    world.menu.page_delay = 1200;
    let mut m = SwapMacro::new(all_ports());
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.run_to(&mut m, 1200);
    world.menu.picture = Picture::Never;
    world.run_to(&mut m, 2500);
    assert_eq!(world.times(|a| *a == Action::Press(LEFT)), [170]);
    world.cancel(&mut m);
    world.assert_clean(&m);
}

/// Without a point by hand, it clicks what it found and offers it to be saved.
#[test]
fn slots_are_found_during_the_swap() {
    let mut settings = profile();
    for slot in &mut settings.slots {
        slot.point = None;
    }
    let (mut m, world) = with_menu(settings.clone(), |_| {}, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    assert_eq!(world.clicked()[..3], [2, 3, 4]);
    let found = m.take_found().unwrap();
    assert_eq!(m.take_found(), None);
    assert!(found.fits(WINDOW));
    assert_eq!(found.points.len(), 20);
    // The next time they are known, and there is nothing new. Wrong points by hand
    // do not matter either.
    settings.found = Some(found.clone());
    for slot in &mut settings.slots {
        slot.point = Some(Point { x: 700, y: 700 });
    }
    let (mut m, world) = with_menu(settings.clone(), |_| {}, 20_000);
    assert_eq!(world.clicked()[..3], [2, 3, 4]);
    assert_eq!(m.take_found(), None);
    // They are for another window or place: found again.
    let mut moved = found.clone();
    for point in &mut moved.points {
        point.x += 40;
    }
    let other = FoundSlots {
        width: 1281,
        ..found.clone()
    };
    for old in [moved, other] {
        settings.found = Some(old);
        let (mut m, world) = with_menu(settings.clone(), |_| {}, 20_000);
        assert_eq!(world.clicked()[..3], [2, 3, 4]);
        assert_eq!(m.take_found(), Some(found.clone()));
    }
}

#[test]
fn a_page_that_slides_in_is_clicked_where_it_stops() {
    let change = |world: &mut World| world.menu.slides = 400;
    let (m, world) = with_menu(profile(), change, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    // This panics if one is not on a slot.
    assert_eq!(world.clicked()[..3], [2, 3, 4]);
    assert!(world.times(|a| matches!(a, Action::MoveMouse(_)))[0] >= 170 + 380);
}

#[test]
fn a_loadout_that_is_not_there_is_not_guessed() {
    let mut settings = all_ports();
    settings.order = SwapOrder::Custom(vec![2, 15]);
    let (m, world) = with_menu(settings.clone(), |w| w.menu.slots = 12, 20_000);
    let status = m.status();
    assert_eq!(status.state, RunState::Ended(EndReason::TimedOut));
    assert!(status
        .text
        .contains("Loadout 15 is not there: the page shows 12 slots"));
    assert!(world.clicked().is_empty() && !world.menu.is_open());
    world.assert_clean(&m);
    // Too few to tell them apart: the points by hand count.
    settings.order = SwapOrder::Custom(vec![2, 3]);
    for slot in &mut settings.slots[5..] {
        slot.point = None;
    }
    let (m, world) = with_menu(settings, |w| w.menu.slots = 5, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    assert_eq!(world.clicked()[..3], [2, 3, 2]);
}

#[test]
fn inventory_points_and_colours_match_the_original() {
    let points = SampleArea::inventory_points(1920, 1080);
    assert_eq!(points[0], Point { x: 192, y: 1042 });
    assert_eq!(points[9], Point { x: 806, y: 1060 });
    assert!(SampleArea::inventory_points(i32::MAX, i32::MIN)[9].x > 0);
    let grey = |r, g, b| Rgb { r, g, b }.is_inventory_grey();
    assert!(grey(34, 34, 34) && grey(92, 68, 80));
    assert!(!grey(33, 33, 33) && !grey(93, 93, 93) && !grey(92, 67, 80));
}

#[test]
fn default_slots_match_the_original() {
    let slot = |width, height, number: usize| {
        let points = default_slot_points(width, height).unwrap();
        (points[number - 1].x, points[number - 1].y)
    };
    assert_eq!(slot(1920, 1080, 1), (140, 340));
    assert_eq!(slot(1920, 1080, 12), (240, 830));
    assert_eq!(slot(2560, 1440, 4), (320, 570));
    assert_eq!(slot(2560, 1080, 1), (460, 340));
    // 21:9 at 1440p: a centred 2560 pixels wide area, scaled by 4/3.
    assert_eq!(slot(3440, 1440, 1), (440 + 187, 453));
    // 16:10 scales with the width.
    assert_eq!(slot(2560, 1600, 1), (187, 600));
    assert_eq!(default_slot_points(0, 1080), None);
    assert!(default_slot_points(i32::MAX, i32::MAX).is_some());
}

#[test]
fn slot_points_scale_with_the_screen() {
    let center = Point { x: 500, y: 600 };
    let border = SampleArea::SlotBorder(center);
    let reach = |height| {
        let points = border.points(height);
        points.iter().map(|p| p.x - center.x).max().unwrap()
    };
    assert_eq!((reach(1080), reach(2160)), (48, 96));
    assert!(border.points(1080).iter().all(|p| {
        let half = (p.x - center.x).abs().max((p.y - center.y).abs());
        (28..=48).contains(&half)
    }));
    let inside = SampleArea::SlotCenter(center).points(1080);
    assert_eq!(inside.len(), 49);
    assert!(inside.contains(&center));
    for height in [i32::MIN, 0, i32::MAX] {
        assert!(border.points(height).len() < 10_000_000);
    }
}

#[test]
fn stopping_anywhere_cleans_up() {
    let mut settings = counted(6);
    settings.close_inventory = true;
    settings.reserve_ending = true;
    settings.ports = SwapPorts {
        up_27k: true,
        down_3074: true,
        down_27k: true,
        auto_disable_buffering: true,
        down_extra_delay: ms(200),
        ..SwapPorts::default()
    };
    stop_everywhere(2200, 7, |until| {
        run(settings.clone(), Screen::PerSwap, until)
    });
}

#[test]
fn leaves_ports_it_did_not_change_alone() {
    let mut world = World::new();
    let mut m = SwapMacro::new(profile());
    world.user_sets(&mut m, BLOCK_3074_UL, true);
    world.start(&mut m);
    world.run_to(&mut m, 20_000);
    assert!(world.set_times(BLOCK_3074_UL, false).is_empty());
    world.assert_clean(&m);

    // The user takes the port over in the middle of a run.
    let (mut m, mut world) = run(profile(), Screen::Silent, 1000);
    assert_eq!(m.status().state, RunState::Running);
    world.user_sets(&mut m, BLOCK_3074_UL, false);
    world.user_sets(&mut m, BLOCK_3074_UL, true);
    world.cancel(&mut m);
    world.assert_clean(&m);
    assert!(world.is_on(BLOCK_3074_UL));
}

#[test]
fn refuses_bad_settings_and_background_starts() {
    let mut nothing = profile();
    nothing.slots = [LoadoutSlot::default(); SLOT_COUNT];
    let mut out_of_range = profile();
    out_of_range.order = SwapOrder::Custom(vec![2, 21]);
    let mut zero = profile();
    zero.order = SwapOrder::Custom(vec![0]);
    let mut no_watch = counted(3);
    no_watch.watch_point = None;
    let mut only_ending = counted(3);
    only_ending.reserve_ending = true;
    only_ending.order = SwapOrder::Custom(vec![1]);
    for bad in [nothing, out_of_range, zero, no_watch, only_ending] {
        let (m, world) = run(bad, Screen::Silent, 100);
        assert_eq!(m.status().state, RunState::Ended(EndReason::NotConfigured));
        assert!(matches!(world.log[..], [(0, Action::Status(_))]));
        world.assert_clean(&m);
    }

    let mut world = World::new();
    let mut m = SwapMacro::new(profile());
    world.send(&mut m, Event::Focus(false));
    world.start(&mut m);
    assert_eq!(m.status().state, RunState::Ended(EndReason::FocusLost));
    world.assert_clean(&m);
}

#[test]
fn zero_and_huge_durations_are_safe() {
    let mut settings = profile();
    settings.click_delay = ms(0);
    settings.end_on = EndOn::Time { duration: ms(50) };
    let (m, world) = run(settings.clone(), Screen::Silent, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    world.assert_clean(&m);

    settings.menu.inventory_settle = std::time::Duration::MAX;
    let (mut m, mut world) = run(settings, Screen::Silent, 100);
    assert!(m.next_deadline().unwrap() <= world.now + MAX_WAIT);
    world.cancel(&mut m);
    world.assert_clean(&m);
}

#[test]
fn can_run_again() {
    let (mut m, mut world) = run(counted(5), Screen::PerSwap, 20_000);
    assert!(m.set_profile(counted(2)));
    world.menu.close();
    world.start(&mut m);
    assert!(!m.set_profile(counted(3)));
    assert_eq!(m.progress(world.now).clicks, 0);
    world.run_to(&mut m, 40_000);
    assert_eq!(m.progress(world.now).confirmed, 2);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    world.assert_clean(&m);
}

/// Presses of the loadout key.
fn loadout_presses(world: &World) -> Vec<u64> {
    world.times(|a| *a == Action::Press(LEFT))
}

/// It gave up: nothing was clicked, and the ports are free. Whether the inventory
/// key was pressed again to close it.
fn gave_up(m: &SwapMacro, world: &World, closed: bool, name: &str) {
    let text = m.status().text;
    let state = m.status().state;
    assert_eq!(state, RunState::Ended(EndReason::TimedOut), "{name}");
    let click = |a: &Action| {
        matches!(a, Action::MoveMouse(_) | Action::Click(_)) || *a == Action::Press(LMB)
    };
    assert!(world.times(click).is_empty(), "{name}");
    let inventory = world.times(|a| *a == Action::Press(F1)).len();
    assert_eq!(inventory, 1 + usize::from(closed), "{name}: {text}");
    world.assert_clean(m);
}

/// It never opens.
#[test]
fn the_loadout_key_is_pressed_three_times_at_least_1300_ms_apart() {
    for latency in [0, 10, 40, 60, 90] {
        for opens in [Some(0), None] {
            let change = |world: &mut World| {
                world.menu.deaf = 99;
                world.latency = latency;
                world.inventory_opens = opens;
            };
            let (m, world) = with_menu(all_ports(), change, 20_000);
            let name = format!("{latency} ms, {opens:?}");
            gave_up(&m, &world, opens.is_some(), &name);
            let presses = loadout_presses(&world);
            assert_eq!(presses.len(), 3, "{name}: {presses:?}");
            for pair in presses.windows(2) {
                // It waits for the picture that is on its way, and for a new one.
                let latest = 1300 + 15 + 4 * latency;
                let gap = pair[1] - pair[0];
                assert!((1300..=latest).contains(&gap), "{name}: {gap}");
            }
            // At least a second is left for the page.
            let gave_up = world.set_times(BLOCK_3074_UL, false)[0];
            assert!(gave_up - presses[2] >= 1000, "{name}");
        }
    }
}

#[test]
fn an_open_page_is_not_closed_by_the_second_press() {
    let change = |world: &mut World| {
        world.latency = 30;
        world.menu.page_delay = 1295;
    };
    let (m, world) = with_menu(profile(), change, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    assert_eq!(loadout_presses(&world).len(), 1);
}

/// The answer that would allow a third press comes too late.
fn late_answer(m: &mut SwapMacro, world: &mut World, run: fn(&mut World, &mut SwapMacro, u64)) {
    run(world, m, 2780);
    world.latency = 1300;
    run(world, m, 2800);
    world.latency = 0;
    run(world, m, 20_000);
}

#[test]
fn every_press_leaves_a_second_for_the_page() {
    let (mut m, mut world) = with_menu(all_ports(), |w| w.menu.deaf = 99, 0);
    late_answer(&mut m, &mut world, |world, m, time| world.run_to(m, time));
    let free = world.set_times(BLOCK_3074_UL, false)[0];
    let presses = loadout_presses(&world);
    assert_eq!(presses.len(), 2, "{presses:?}, {free}");
    // It went on looking after that answer.
    let pictures = world.times(|a| matches!(a, Action::RequestImage { .. }));
    assert!(*pictures.last().unwrap() > free - 20);
    gave_up(&m, &world, true, "late answer");
}

/// Polling only at the deadlines does the same at the same times as polling all the
/// time, and a deadline is never one that has passed.
#[test]
fn the_deadlines_while_opening_are_right() {
    let often = |world: &mut World, m: &mut SwapMacro, until| {
        for time in world.elapsed()..=until {
            world.run_to(m, time);
            let actions = m.poll(world.now);
            world.apply(m, actions);
            assert!(m.next_deadline().is_none_or(|due| due > world.now));
        }
    };
    let log = |world: &World| {
        let short = |(time, action): &(u64, Action)| match action {
            Action::SearchSlots { id, .. } => (*time, format!("search {id}")),
            other => (*time, format!("{other:?}")),
        };
        world.log.iter().map(short).collect::<Vec<_>>()
    };
    let deaf = |world: &mut World| world.menu.deaf = 99;
    for latency in [0, 40] {
        let change = |world: &mut World| {
            deaf(world);
            world.latency = latency;
        };
        let (_, seldom) = with_menu(all_ports(), change, 6000);
        let (mut m, mut world) = with_menu(all_ports(), change, 0);
        often(&mut world, &mut m, 6000);
        assert_eq!(log(&world), log(&seldom), "{latency} ms");
    }
    let (mut m, mut seldom) = with_menu(all_ports(), deaf, 0);
    late_answer(&mut m, &mut seldom, |world, m, time| world.run_to(m, time));
    let (mut m, mut world) = with_menu(all_ports(), deaf, 0);
    late_answer(&mut m, &mut world, often);
    assert_eq!(log(&world), log(&seldom));
}

/// The page comes up at about the time of the second press, or later. If that closes
/// it, the third press opens it again.
#[test]
fn a_page_that_opens_around_the_second_press() {
    for latency in [0, 30, 60] {
        for page_delay in (1200..=1700).step_by(5) {
            for ignores in [false, true] {
                let change = |world: &mut World| {
                    world.latency = latency;
                    world.menu.page_delay = page_delay;
                    world.menu.ignores_while_opening = ignores;
                };
                let (m, world) = with_menu(all_ports(), change, 20_000);
                let name = format!("page after {page_delay} ms, {latency} ms, {ignores}");
                let presses = loadout_presses(&world);
                if page_delay <= 1300 {
                    assert_eq!(presses.len(), 1, "{name}");
                }
                assert!(presses.len() <= 3, "{name}");
                // The game starts anew at every press. With slow answers, the third
                // one leaves less time than such a page needs.
                if !ignores && latency == 60 && page_delay > 1500 {
                    assert_eq!(presses.len(), 3, "{name}");
                    gave_up(&m, &world, true, &name);
                    continue;
                }
                let state = m.status().state;
                assert_eq!(state, RunState::Ended(EndReason::Completed), "{name}");
                assert_eq!(world.clicked()[..3], [2, 3, 4], "{name}");
                world.assert_clean(&m);
            }
        }
    }
}

/// The second press closes a page that had just opened, and it still shows for a
/// moment. The simulated game panics at a click on it.
#[test]
fn a_page_that_is_closing_is_not_clicked() {
    let mut known = profile();
    let (mut m, _) = with_menu(known.clone(), |_| {}, 20_000);
    known.found = m.take_found();
    assert!(known.found.is_some());
    let mut closed = 0;
    for settings in [profile(), known] {
        for latency in [15, 30, 60] {
            for fades in [50, 140] {
                for page_delay in (1300..=1400).step_by(5) {
                    let change = |world: &mut World| {
                        world.latency = latency;
                        world.menu.page_delay = page_delay;
                        world.menu.fades = fades;
                    };
                    let (m, world) = with_menu(settings.clone(), change, 20_000);
                    let name = format!("{page_delay} ms, {latency} ms, fades {fades}");
                    let state = m.status().state;
                    assert_eq!(state, RunState::Ended(EndReason::Completed), "{name}");
                    closed += usize::from(loadout_presses(&world).len() == 3);
                }
            }
        }
    }
    assert!(closed > 20, "hardly ever closed: {closed}");
}

/// After the second press, there is still time for a page as slow as this.
#[test]
fn a_slow_page_after_the_second_press_is_found() {
    for page_delay in [1000, 1150, 1290] {
        let change = |world: &mut World| {
            world.menu.deaf = 1;
            world.menu.page_delay = page_delay;
        };
        let (m, world) = with_menu(all_ports(), change, 20_000);
        assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
        assert_eq!(loadout_presses(&world).len(), 2);
        world.assert_clean(&m);
    }
}

/// The pictures and the search take their time, as they do in the app.
#[test]
fn slow_answers_do_not_matter() {
    for latency in [5, 30, 80, 200] {
        for (page_delay, slides) in [(0, 0), (500, 0), (100, 400)] {
            let change = |world: &mut World| {
                world.latency = latency;
                world.menu.page_delay = page_delay;
                world.menu.slides = slides;
            };
            let (m, world) = with_menu(all_ports(), change, 20_000);
            let name = format!("{latency} ms, {page_delay}, {slides}");
            let status = m.status();
            assert_eq!(
                status.state,
                RunState::Ended(EndReason::Completed),
                "{name}: {}",
                status.text
            );
            assert_eq!(loadout_presses(&world).len(), 1, "{name}");
            // This panics if one is not on a slot.
            assert_eq!(world.clicked()[..3], [2, 3, 4], "{name}");
            world.assert_clean(&m);
        }
    }
    // Stopped with an answer on its way.
    let change = |world: &mut World| {
        world.latency = 40;
        world.menu.deaf = 1;
    };
    stop_everywhere(2200, 23, |until| with_menu(all_ports(), change, until));
}

/// Before it gives up, it looks for the inventory once more, for up to 150 ms.
#[test]
fn the_inventory_is_looked_for_again_before_giving_up() {
    for (opens, latency, seen) in [
        // Seen only by the last look.
        (Some(2900), 20, true),
        (Some(2900), 140, true),
        // The answer is too late.
        (Some(2900), 160, false),
        // It is open, but nothing says so. The key is not pressed on a guess.
        (Some(99_999), 20, false),
        (None, 0, false),
    ] {
        let change = |world: &mut World| {
            world.menu.deaf = 99;
            world.inventory_opens = opens;
            world.latency = latency;
        };
        let (m, world) = with_menu(all_ports(), change, 20_000);
        let name = format!("{opens:?}, {latency} ms");
        gave_up(&m, &world, seen, &name);
        assert_eq!(world.menu.is_open(), !seen, "{name}");
        let text = m.status().text;
        let unsure = text.contains("may still be open");
        assert_eq!(unsure, !seen, "{name}: {text}");
        let looks = world.times(|a| {
            let area = SampleArea::Inventory;
            matches!(a, Action::RequestSample { area: of, .. } if *of == area)
        });
        let last = *looks.last().unwrap();
        let free = world.set_times(BLOCK_3074_UL, false)[0];
        // The last look comes when the time for the page is over: 600 ms for the
        // inventory after its key, 100 ms more, and 4800 ms.
        assert_eq!(last, 70 + 600 + 100 + 4800, "{name}");
        // An answer ends it, also if it is no.
        let wait = opens.map_or(150, |_| latency.min(150));
        assert_eq!(free, last + wait, "{name}");
        assert_eq!(looks.iter().filter(|at| **at > 670).count(), 1, "{name}");
        stop_everywhere(5800, 41, |until| with_menu(all_ports(), change, until));
    }
}

/// The app answers a search that failed as it does a picture that failed.
#[test]
fn a_failed_search_is_tried_again() {
    for latency in [0, 40] {
        let change = |world: &mut World| {
            world.failed_searches = 1;
            world.latency = latency;
        };
        let (m, world) = with_menu(all_ports(), change, 20_000);
        assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
        assert_eq!(loadout_presses(&world).len(), 1);
        world.assert_clean(&m);

        // All of them.
        let change = |world: &mut World| {
            world.failed_searches = usize::MAX;
            world.latency = latency;
        };
        let (m, world) = with_menu(all_ports(), change, 20_000);
        gave_up(&m, &world, true, "every search fails");
        assert!(loadout_presses(&world).is_empty());
        assert!(m.status().text.contains("could not be read"));
    }
}

/// The page is proof enough that something has to be closed.
#[test]
fn a_page_without_a_recognised_inventory_is_closed() {
    for opens in [Some(99_999), None] {
        let change = |world: &mut World| {
            world.menu.trembles = true;
            world.inventory_opens = opens;
        };
        let (m, world) = with_menu(all_ports(), change, 20_000);
        gave_up(&m, &world, true, &format!("{opens:?}"));
        assert!(!world.menu.is_open());
        assert!(m.status().text.contains("did not keep still"));
    }
}

/// An answer for a run that was stopped says nothing about the next one.
#[test]
fn late_answers_of_a_stopped_run_are_ignored() {
    // Stopped while a picture of the open page was on its way, or its search.
    for stop in (550..850).step_by(25) {
        let change = |world: &mut World| world.latency = 150;
        let (mut m, mut world) = with_menu(all_ports(), change, stop);
        assert_eq!(m.status().state, RunState::Running);
        assert!(world.menu.page_is_open(stop));
        world.cancel(&mut m);
        world.menu.close();
        world.menu.inventory_works = false;
        world.log.clear();
        world.start(&mut m);
        world.run_to(&mut m, 20_000);
        gave_up(&m, &world, false, &format!("stopped at {stop} ms"));
    }
}

/// Too few slots to tell apart, so the points by hand count, if there are any.
#[test]
fn points_by_hand_are_only_used_where_the_page_is() {
    let few = |world: &mut World| world.menu.slots = 5;
    let without = |slot: usize| {
        let mut settings = all_ports();
        for unused in &mut settings.slots[5..] {
            unused.point = None;
        }
        settings.slots[slot - 1].point = None;
        settings
    };
    // One that is needed was not captured. The last is the ending loadout.
    for slot in [3, 1] {
        let (mut m, world) = with_menu(without(slot), few, 20_000);
        gave_up(&m, &world, true, &format!("without {slot}"));
        let text = m.status().text;
        let part = format!("loadout {slot} was not captured by hand");
        assert!(text.contains(&part), "{text}");
        assert!(!world.menu.is_open());
        assert_eq!(m.take_found(), None);
    }
    // One that is not needed does not matter, and points are not slots to save.
    let (mut m, world) = with_menu(without(5), few, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    assert_eq!(world.clicked()[..3], [2, 3, 4]);
    assert_eq!(m.take_found(), None);
    world.assert_clean(&m);

    // Captured somewhere else, or not at all.
    let mut elsewhere = without(5);
    for slot in &mut elsewhere.slots {
        slot.point = slot.point.map(|p| Point {
            x: p.x + 75,
            y: p.y + 125,
        });
    }
    let mut nothing = without(5);
    for slot in &mut nothing.slots {
        slot.point = None;
    }
    for settings in [elsewhere, nothing] {
        let (m, world) = with_menu(settings, few, 20_000);
        gave_up(&m, &world, true, "no useful points");
    }
}

/// With this wait after the loadout key, and with or without the slots from before.
fn settled(settle: u64, known: bool) -> SwapProfile {
    let mut settings = all_ports();
    settings.menu.loadout_settle = ms(settle);
    if known {
        let (mut m, _) = with_menu(profile(), |_| {}, 20_000);
        settings.found = m.take_found();
        assert!(settings.found.is_some());
    }
    settings
}

/// The second press closes an open page that was not recognised until then, which
/// goes on showing for a while. The simulated game panics at a click on it.
#[test]
fn a_page_closed_by_a_repeated_press_is_never_clicked() {
    for known in [false, true] {
        for settle in [0, 100, 150] {
            let settings = settled(settle, known);
            for latency in [0, 15, 30, 60] {
                // Up to 70 ms for the key and 400 ms more.
                for fades in (0..=350).step_by(10).chain([470]) {
                    let change = |world: &mut World| {
                        world.latency = latency;
                        world.menu.page_delay = 1000;
                        world.menu.slots = 0;
                        world.menu.fades = fades;
                    };
                    let name = format!("{known}, {settle}, {latency} ms, fades {fades}");
                    let (mut m, mut world) = with_menu(settings.clone(), change, 1300);
                    while loadout_presses(&world).len() < 2 {
                        let next = world.elapsed() + 1;
                        assert!(next < 3000, "{name}: no second press");
                        world.run_to(&mut m, next);
                    }
                    world.menu.slots = 20;
                    world.run_to(&mut m, 20_000);
                    // The third one opens it again.
                    let presses = loadout_presses(&world);
                    assert_eq!(presses.len(), 3, "{name}");
                    let state = m.status().state;
                    assert_eq!(state, RunState::Ended(EndReason::Completed), "{name}");
                    let first = world.times(|a| matches!(a, Action::MoveMouse(_)))[0];
                    assert!(first >= presses[2] + 1000, "{name}");
                    world.assert_clean(&m);
                }
            }
        }
    }
}

/// The longer wait is only for a repeated press.
#[test]
fn the_wait_after_the_first_press_is_the_one_that_was_set() {
    // The first click with answers after 0, 15, 30 and 60 ms.
    for (known, settle, page_delay, clicks) in [
        (false, 0, 0, [250, 340, 385, 520]),
        (false, 150, 0, [400, 430, 460, 520]),
        (false, 150, 600, [835, 925, 985, 1195]),
        (true, 0, 0, [250, 295, 310, 385]),
        (true, 150, 0, [400, 430, 460, 520]),
        (true, 150, 600, [775, 835, 910, 1060]),
    ] {
        let settings = settled(settle, known);
        for (latency, click) in [0, 15, 30, 60].into_iter().zip(clicks) {
            let change = |world: &mut World| {
                world.latency = latency;
                world.menu.page_delay = page_delay;
            };
            let (_, world) = with_menu(settings.clone(), change, 20_000);
            let first = world.times(|a| matches!(a, Action::MoveMouse(_)))[0];
            let name = format!("{known}, {settle}, {page_delay}, {latency} ms");
            assert_eq!(first, click, "{name}");
        }
    }
    // After a repeated one, 70 ms for the key and 400 ms, or longer if that was set.
    for (settle, wait) in [(0, 400), (150, 400), (600, 600)] {
        let change = |world: &mut World| world.menu.deaf = 1;
        let (_, world) = with_menu(settled(settle, true), change, 20_000);
        let first = world.times(|a| matches!(a, Action::MoveMouse(_)))[0];
        let since = first - loadout_presses(&world)[1];
        assert!((70 + wait..=70 + wait + 15).contains(&since), "{since}");
    }
}

/// The time for the page is over at 4970 ms, but it is open, and only the wait is not
/// over yet.
#[test]
fn a_long_wait_does_not_fail_an_open_page() {
    for latency in [0, 60] {
        for (deaf, settle) in [(0, 5000), (2, 2500)] {
            let change = |world: &mut World| {
                world.latency = latency;
                world.menu.deaf = deaf;
            };
            let (m, world) = with_menu(settled(settle, false), change, 20_000);
            let state = m.status().state;
            assert_eq!(state, RunState::Ended(EndReason::Completed), "{latency}");
            let first = world.times(|a| matches!(a, Action::MoveMouse(_)))[0];
            assert!(first >= loadout_presses(&world)[deaf] + 70 + settle);
            world.assert_clean(&m);

            // Not for ever if it does not keep still. Slow answers could miss that.
            if latency > 0 {
                continue;
            }
            let trembles = |world: &mut World| {
                change(world);
                world.menu.trembles = true;
            };
            let (m, world) = with_menu(settled(settle, false), trembles, 20_000);
            gave_up(&m, &world, true, "trembles");
            let free = world.set_times(BLOCK_3074_UL, false)[0];
            let waited = loadout_presses(&world)[deaf] + 70 + settle;
            assert!((waited..=waited + 300).contains(&free), "{free}");
        }
    }
    let never = |world: &mut World| world.menu.deaf = 99;
    let (m, world) = with_menu(settled(5000, false), never, 20_000);
    gave_up(&m, &world, true, "never opens");
    assert_eq!(world.set_times(BLOCK_3074_UL, false), [4970]);
}

/// Settings for every way to click without 30K, each with the screen it needs and
/// whether that shows the slots.
fn click_paths() -> Vec<(&'static str, SwapProfile, Option<u32>)> {
    let base = || SwapProfile {
        close_inventory: true,
        ..counted(5)
    };
    let hold = ms(20);
    vec![
        ("plain", base(), None),
        (
            "fixed",
            SwapProfile {
                pace: Pace::Fixed,
                ..base()
            },
            None,
        ),
        (
            "fixed, held, reserved",
            SwapProfile {
                pace: Pace::Fixed,
                click_hold: hold,
                reserve_ending: true,
                ..base()
            },
            None,
        ),
        (
            "fast",
            SwapProfile {
                click_delay: ms(0),
                ..base()
            },
            None,
        ),
        (
            "held",
            SwapProfile {
                click_hold: hold,
                ..base()
            },
            None,
        ),
        (
            "reserved",
            SwapProfile {
                reserve_ending: true,
                ..base()
            },
            None,
        ),
        (
            "advanced",
            SwapProfile {
                advanced_delay: true,
                ..base()
            },
            None,
        ),
        (
            "hover",
            SwapProfile {
                hover_confirm: true,
                ..base()
            },
            Some(1),
        ),
        (
            "hover, no answer",
            SwapProfile {
                hover_confirm: true,
                ..base()
            },
            None,
        ),
        (
            "hover, reserved",
            SwapProfile {
                hover_confirm: true,
                reserve_ending: true,
                ..base()
            },
            Some(1),
        ),
        (
            "equip",
            SwapProfile {
                equip_confirm: true,
                ..base()
            },
            Some(2),
        ),
        (
            "both, held",
            SwapProfile {
                click_hold: hold,
                ..both_confirms()
            },
            Some(1),
        ),
        (
            "one slot",
            SwapProfile {
                order: SwapOrder::Custom(vec![2]),
                ending_loadout: Some(2),
                ..profile()
            },
            None,
        ),
        (
            "only the ending",
            SwapProfile {
                end_on: EndOn::Time { duration: ms(0) },
                ending_loadout: Some(7),
                ..patient()
            },
            None,
        ),
    ]
}

/// Runs one of [`click_paths`] in a game that sees the pointer late.
fn late(settings: &SwapProfile, flash: Option<u32>, lag: u64, until: u64) -> (SwapMacro, World) {
    let change = |world: &mut World| {
        world.screen = Screen::PerSwap;
        world.flash_after = flash;
        world.pointer_lag = lag;
    };
    with_menu(settings.clone(), change, until)
}

/// The user's game closed the page at the first click: it took the click where the
/// pointer was a frame ago, in the middle of the screen.
#[test]
fn every_click_lands_where_the_pointer_rests() {
    for lag in [0, 11, 33] {
        for (name, settings, flash) in click_paths() {
            let name = format!("{name}, {lag} ms");
            let (m, world) = late(&settings, flash, lag, 20_000);
            let status = m.status();
            let done = RunState::Ended(EndReason::Completed);
            assert_eq!(status.state, done, "{name}: {}", status.text);
            let taken: Vec<u8> = world.taken.iter().map(|at| slot_at(*at)).collect();
            assert!(!taken.is_empty(), "{name}");
            assert_eq!(taken, world.clicked(), "{name}");
            let rests = world.rests();
            assert!(rests[0] >= 80, "{name}: {rests:?}");
            assert!(rests.iter().all(|rest| *rest >= 35), "{name}: {rests:?}");
            world.assert_clean(&m);
        }
    }
}

#[test]
fn the_swap_in_dialogue_skip_rests_as_well() {
    let mut world = World::new();
    world.pointer_lag = 33;
    let mut m = DialogueSkip::new(DialogueConfig::default(), profile());
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.packet(&mut m, Port::P30K, Direction::Down, 114);
    world.run_to(&mut m, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    let rests = world.rests();
    assert_eq!(rests[0], 80);
    assert!(rests.iter().all(|rest| *rest >= 35), "{rests:?}");
    let taken: Vec<u8> = world.taken.iter().map(|at| slot_at(*at)).collect();
    assert_eq!(taken, world.clicked());
}

/// 20 ms on the last slot and 35 ms on the next one are part of the wait between two
/// clicks, unless that is shorter.
#[test]
fn the_rest_overlaps_the_click_delay() {
    for (delay, gap) in [(0, 55), (25, 55), (55, 55), (56, 56), (60, 60), (130, 130)] {
        let settings = SwapProfile {
            click_delay: ms(delay),
            ..profile()
        };
        let (_, world) = with_menu(settings, |_| {}, 20_000);
        let clicks = world.times(|a| matches!(a, Action::Click(_)));
        assert_eq!(clicks[0], FIRST_CLICK);
        assert!(
            clicks[..5].windows(2).all(|w| w[1] - w[0] == gap),
            "{delay}"
        );
        assert_eq!(first_move_to(&world, 3), clicks[0] + 20);
    }
}

#[test]
fn a_stop_or_a_limit_while_it_rests_clicks_nothing() {
    // The first press would be at 480 ms, and the next at 540 ms.
    for time in (PAGE_SEEN..FIRST_CLICK).chain(FIRST_CLICK + 1..540) {
        for lose_focus in [false, true] {
            let (mut m, mut world) = with_menu(all_ports(), |_| {}, time);
            let clicks = world.clicked().len();
            assert_eq!(clicks, usize::from(time > FIRST_CLICK));
            if lose_focus {
                world.send(&mut m, Event::Focus(false));
            } else {
                world.cancel(&mut m);
            }
            world.run_to(&mut m, 5000);
            assert_eq!(world.clicked().len(), clicks, "{time}");
            world.assert_clean(&m);
        }
    }
    // The time runs out. One more loadout only comes as the ending.
    for limit in 0..=140 {
        for (ending_loadout, pace, ending) in [
            (None, Pace::Fixed, 0),
            (Some(1), Pace::Fixed, 8),
            (None, Pace::Sent, 0),
            (Some(1), Pace::Sent, 3),
        ] {
            let settings = SwapProfile {
                pace,
                end_on: EndOn::Time {
                    duration: ms(limit),
                },
                ending_loadout,
                ..all_ports()
            };
            let (m, world) = with_menu(settings, |w| w.pointer_lag = 33, 20_000);
            assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
            let regular: &[u8] = match limit {
                0..=80 => &[],
                81..=140 => &[2],
                _ => unreachable!(),
            };
            let slots = world.clicked();
            assert_eq!(slots[..regular.len()], *regular, "{limit} ms");
            assert_eq!(slots[regular.len()..], vec![1; ending], "{limit} ms");
            assert!(world.rests().iter().all(|rest| *rest >= 35));
            world.assert_clean(&m);
        }
    }
    // The last swap shows while the pointer is already on the next slot.
    for hover_confirm in [false, true] {
        for count in 1..=5 {
            let settings = SwapProfile {
                ending_loadout: None,
                hover_confirm,
                ..counted(count)
            };
            let (m, world) = late(&settings, Some(1), 11, 20_000);
            assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
            assert_eq!(world.clicked().len(), usize::try_from(count).unwrap());
        }
    }
}

/// Polling only at the deadlines does the same as polling all the time, and no deadline
/// stays due.
#[test]
fn the_deadlines_while_clicking_are_right() {
    // Without the readings: they pause while the button is held, unless something polls.
    let log = |world: &World| {
        let input = |action: &Action| {
            matches!(
                action,
                Action::MoveMouse(_)
                    | Action::Click(_)
                    | Action::Press(_)
                    | Action::Release(_)
                    | Action::SetModule { .. }
            )
        };
        let all = world.log.iter().filter(|(_, action)| input(action));
        all.map(|(time, action)| (*time, format!("{action:?}")))
            .collect::<Vec<_>>()
    };
    for (name, settings, flash) in click_paths() {
        let (_, seldom) = late(&settings, flash, 11, 4000);
        let (mut m, mut often) = late(&settings, flash, 11, 0);
        for time in 1..=4000 {
            often.run_to(&mut m, time);
            let actions = m.poll(often.now);
            often.apply(&mut m, actions);
            let due = m.next_deadline();
            assert!(due.is_none_or(|due| due > often.now), "{name} at {time}");
        }
        assert_eq!(log(&often), log(&seldom), "{name}");
    }
}

/// The user bumps the mouse between the ending clicks: it goes back.
#[test]
fn every_press_puts_the_pointer_on_the_slot_again() {
    let (_, world) = with_menu(profile(), |_| {}, 20_000);
    for pair in world.log.windows(2) {
        if matches!(pair[1].1, Action::Click(_)) {
            assert!(matches!(pair[0].1, Action::MoveMouse(_)), "{pair:?}");
        }
    }
}

/// Only the result: in a game that sees the pointer late, the page stays open.
#[test]
fn a_swap_works_when_the_game_sees_the_pointer_late() {
    for lag in [11, 33] {
        let (m, world) = with_menu(
            counted(5),
            |w| {
                w.screen = Screen::PerSwap;
                w.pointer_lag = lag;
            },
            20_000,
        );
        assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
        assert_eq!(m.progress(world.now).confirmed, 5);
        world.assert_clean(&m);
    }
}

/// The swap before the ending shows while hover confirm is busy with the slot after it.
#[test]
fn the_ending_replaces_the_slot_it_hovers_over() {
    let settings = SwapProfile {
        hover_confirm: true,
        reserve_ending: true,
        ..counted(2)
    };
    let change = |world: &mut World| {
        world.screen = Screen::PerSwap;
        world.latency = 75;
    };
    let (m, world) = with_menu(settings, change, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    // The ending can be clicked again before its late answer.
    let slots = world.clicked();
    assert_eq!(slots[..2], [2, 1]);
    assert!(slots[2..].iter().all(|slot| *slot == 1), "{slots:?}");
    assert!(world.rests().iter().all(|rest| *rest >= 35));
}

/// The swap before the last two shows while hover confirm is busy with the ending
/// loadout. That one must not come right before the ending, which would change nothing
/// then.
#[test]
fn hover_confirm_chooses_the_slot_again() {
    for latency in [0, 25, 50, 75, 100] {
        let settings = SwapProfile {
            hover_confirm: true,
            reserve_ending: true,
            order: SwapOrder::Custom(vec![2, 1, 3, 4]),
            ..counted(3)
        };
        let change = |world: &mut World| {
            world.screen = Screen::PerSwap;
            world.latency = latency;
        };
        let (m, world) = with_menu(settings, change, 20_000);
        let text = m.status().text;
        let done = RunState::Ended(EndReason::Completed);
        assert_eq!(m.status().state, done, "{latency} ms: {text}");
        // Nothing is skipped or done twice but the ending loadout.
        assert_eq!(world.clicked()[..3], [2, 3, 1], "{latency} ms");
        assert!(world.rests().iter().all(|rest| *rest >= 35));
        world.assert_clean(&m);
    }
}
