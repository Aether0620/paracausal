mod common;

use std::collections::BTreeMap;

use common::*;
use limiter_macros::*;

const F2: Input = Input::Key(0x71);
const SHIFT: Input = Input::Key(0xA0);
const ZERO: Input = Input::Key(0x30);

fn capture(request: CaptureRequest) -> (Capture, World) {
    let mut world = World::new();
    let mut m = Capture::new(request, CaptureConfig::default());
    world.start(&mut m);
    (m, world)
}

/// Starts capturing all slots and clicks the first `count`.
fn capture_slots(count: u8) -> (Capture, World) {
    let (mut m, mut world) = capture(CaptureRequest::AllSlots);
    world.send(&mut m, Event::Focus(true));
    world.down(&mut m, SHIFT);
    world.down(&mut m, ZERO);
    for slot in 1..=count {
        world.input(&mut m, LMB, true, point(slot));
        world.input(&mut m, LMB, false, point(slot));
    }
    (m, world)
}

#[test]
fn captures_one_point() {
    for target in [CaptureTarget::Slot(7), CaptureTarget::WatchPoint] {
        let (mut m, mut world) = capture(CaptureRequest::One(target));
        // The game is still in the background, so this press is not for us.
        world.send(&mut m, Event::Focus(false));
        assert_eq!(
            m.status().state,
            RunState::Ended(EndReason::FocusLost),
            "focus was unknown at the start"
        );
        world.start(&mut m);
        world.input(&mut m, F2, true, point(1));
        world.input(&mut m, F2, false, point(1));
        world.send(&mut m, Event::Focus(true));
        world.tap(&mut m, LMB);
        assert!(m.captured().is_empty());
        world.input(&mut m, F2, true, point(9));
        assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
        assert_eq!(m.take_captured(), [(target, point(9))]);
        world.assert_clean(&m);
    }
}

#[test]
fn captures_all_slots_in_order() {
    let (mut m, mut world) = capture(CaptureRequest::AllSlots);
    world.tap(&mut m, LMB);
    world.tap(&mut m, ZERO);
    assert!(m.captured().is_empty(), "needs Shift+0 first");
    world.cancel(&mut m);

    let (m, world) = capture_slots(20);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    let expected: Vec<_> = (1..=20)
        .map(|slot| (CaptureTarget::Slot(slot), point(slot)))
        .collect();
    assert_eq!(m.captured(), expected);
    world.assert_clean(&m);
}

#[test]
fn capture_stops_and_keeps_finished_points() {
    for count in 0..20 {
        let (mut m, mut world) = capture_slots(count);
        world.cancel(&mut m);
        assert_eq!(m.status().state, RunState::Ended(EndReason::Cancelled));
        world.assert_clean(&m);

        let (mut m, mut world) = capture_slots(count);
        world.send(&mut m, Event::Focus(false));
        assert_eq!(m.status().state, RunState::Ended(EndReason::FocusLost));
        world.assert_clean(&m);

        let (mut m, mut world) = capture_slots(count);
        world.run_to(&mut m, 60_000);
        assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
        assert_eq!(m.captured().len(), usize::from(count));
        world.assert_clean(&m);
    }
}

#[test]
fn capture_rejects_bad_slots() {
    for slot in [0, 21] {
        let (m, _) = capture(CaptureRequest::One(CaptureTarget::Slot(slot)));
        assert_eq!(m.status().state, RunState::Ended(EndReason::NotConfigured));
    }
}

#[test]
fn activity_timer_restarts_per_instance() {
    let mut world = World::new();
    let mut m = ActivityTimer::new();
    world.send(&mut m, Event::NewInstance);
    world.run_to(&mut m, 5000);
    world.send(&mut m, Event::Focus(false));
    assert_eq!(m.elapsed(world.now), ms(5000));
    world.send(&mut m, Event::NewInstance);
    world.run_to(&mut m, 7000);
    world.cancel(&mut m);
    world.run_to(&mut m, 9000);
    assert_eq!(m.elapsed(world.now), ms(2000));
    world.assert_clean(&m);
}

#[test]
fn run_timer_keeps_personal_bests() {
    let mut world = World::new();
    let saved = BTreeMap::from([("Vault".to_owned(), ms(5000))]);
    let mut m = RunTimer::new(true, saved);
    assert_eq!(m.finish(world.now), None);
    let mut time = 0;
    let mut run = |m: &mut RunTimer, activity: &str, length: u64| {
        m.set_activity(activity);
        world.send(m, Event::NewInstance);
        time += length;
        world.run_to(m, time);
        let result = m.finish(world.now).unwrap();
        assert_eq!(result.time, ms(length));
        (result.new_best, result.previous_best)
    };
    assert_eq!(run(&mut m, "Vault", 6000), (false, Some(ms(5000))));
    assert_eq!(run(&mut m, "Vault", 4000), (true, Some(ms(5000))));
    assert_eq!(run(&mut m, "Vault", 4000), (false, Some(ms(4000))));
    assert_eq!(run(&mut m, "Crypt", 9000), (true, None));
    assert_eq!(m.bests()["Vault"], ms(4000));
    assert_eq!(m.bests()["Crypt"], ms(9000));
}

#[test]
fn unfinished_runs_are_not_recorded() {
    let mut world = World::new();
    let mut m = RunTimer::new(false, BTreeMap::new());
    world.send(&mut m, Event::NewInstance);
    assert_eq!(m.status().state, RunState::Idle);
    world.start(&mut m);
    world.run_to(&mut m, 1000);
    world.cancel(&mut m);
    assert_eq!(m.finish(world.now), None);
    assert!(m.bests().is_empty());
    world.assert_clean(&m);
}

#[test]
fn first_input_timer_starts_on_a_fresh_input() {
    let arm = Input::Key(0x60);
    let forward = Input::Key(0x57);
    let mut world = World::new();
    let mut m = FirstInputTimer::new(FirstInputConfig {
        ignored: vec![arm],
        ..FirstInputConfig::default()
    });
    world.down(&mut m, forward);
    world.start(&mut m);
    world.down(&mut m, arm);
    world.run_to(&mut m, 1000);
    // Key repeat and key up are not first inputs.
    world.down(&mut m, forward);
    world.input(&mut m, forward, false, ORIGIN);
    assert_eq!(m.state(), FirstInputState::Armed);
    world.down(&mut m, forward);
    assert_eq!(m.state(), FirstInputState::Running);

    world.run_to(&mut m, 3000);
    m.toggle_pause(world.now);
    world.run_to(&mut m, 4000);
    assert_eq!(m.elapsed(world.now), ms(2000));
    m.toggle_pause(world.now);
    world.run_to(&mut m, 5000);
    world.tap(&mut m, LMB);
    assert_eq!(m.elapsed(world.now), ms(3000));

    world.cancel(&mut m);
    assert_eq!(m.elapsed(world.now), ms(0));
    assert_eq!(m.state(), FirstInputState::Off);
    world.assert_clean(&m);
}

#[test]
fn first_input_timer_ignores_other_windows_and_disarms() {
    let mut world = World::new();
    let mut m = FirstInputTimer::new(FirstInputConfig::default());
    world.start(&mut m);
    world.send(&mut m, Event::Focus(false));
    world.tap(&mut m, LMB);
    assert_eq!(m.state(), FirstInputState::Armed);
    world.run_to(&mut m, 600_000);
    assert_eq!(m.state(), FirstInputState::Off);
    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
    world.assert_clean(&m);
}
