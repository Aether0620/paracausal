//! Dialogue Skip, Load Manipulation and pauser.

mod common;

use common::*;
use limiter_macros::*;

fn dialogue(config: DialogueConfig) -> (DialogueSkip, World) {
    // The default profile holds 3074 UL; the Skip profile must not.
    (DialogueSkip::new(config, profile()), World::new())
}

fn by_packet() -> DialogueConfig {
    DialogueConfig {
        trigger_delay: ms(300),
        auto_focus: true,
        ..DialogueConfig::default()
    }
}

fn load_packet(world: &mut World, m: &mut DialogueSkip) {
    world.packet(m, Port::P30K, Direction::Down, 114);
}

#[test]
fn dialogue_packet_trigger_runs_the_swap() {
    let (mut m, mut world) = dialogue(by_packet());
    world.start(&mut m);
    assert_eq!(world.times(|a| *a == Action::FocusGame), [0]);
    world.run_to(&mut m, 100);
    world.send(&mut m, Event::Focus(true));
    world.run_to(&mut m, 1000);
    world.packet(&mut m, Port::P30K, Direction::Down, 115);
    world.packet(&mut m, Port::P30K, Direction::Up, 114);
    world.run_to(&mut m, 2000);
    assert!(world.times(|a| matches!(a, Action::Press(_))).is_empty());
    load_packet(&mut world, &mut m);
    world.run_to(&mut m, 30_000);
    assert_eq!(world.times(|a| matches!(a, Action::Press(_)))[0], 2300);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    assert!(world.modules.is_empty(), "the Skip profile holds no ports");
    assert_eq!(world.clicked().last(), Some(&1));
    world.assert_clean(&m);
}

#[test]
fn dialogue_black_screen_trigger_runs_the_swap() {
    let (mut m, mut world) = dialogue(DialogueConfig {
        trigger: DialogueTrigger::Screen,
        sample_interval: ms(50),
        ..DialogueConfig::default()
    });
    world.screen = Screen::Fixed(WHITE);
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    assert!(world.times(|a| *a == Action::FocusGame).is_empty());
    world.run_to(&mut m, 1020);
    assert!(world.times(|a| matches!(a, Action::Press(_))).is_empty());
    world.screen = Screen::Fixed(BLACK);
    world.run_to(&mut m, 30_000);
    // Black on the readings at 1050 and 1100 ms.
    assert_eq!(world.times(|a| matches!(a, Action::Press(_)))[0], 1100);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    world.assert_clean(&m);
}

#[test]
fn dialogue_ignores_a_screen_that_is_black_all_along() {
    let (mut m, mut world) = dialogue(DialogueConfig {
        trigger: DialogueTrigger::Either,
        ..DialogueConfig::default()
    });
    world.screen = Screen::Fixed(BLACK);
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.run_to(&mut m, 30_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
    world.assert_clean(&m);
}

#[test]
fn dialogue_auto_start_waits_for_the_load() {
    let config = DialogueConfig {
        auto: true,
        ..DialogueConfig::default()
    };
    let started = |world: &World| world.times(|a| matches!(a, Action::Press(_)));
    let (mut m, mut world) = dialogue(config.clone());
    world.send(&mut m, Event::Focus(true));
    world.send(&mut m, Event::NewInstance);
    world.run_to(&mut m, 1000);
    // Another load begins, so the wait starts over.
    world.send(&mut m, Event::NewInstance);
    world.run_to(&mut m, 2999);
    load_packet(&mut world, &mut m);
    assert!(started(&world).is_empty());
    world.run_to(&mut m, 3000);
    load_packet(&mut world, &mut m);
    assert_eq!(started(&world), [3000]);

    // Load Manipulation holds the load for longer than that.
    let (mut m, mut world) = dialogue(config);
    world.send(&mut m, Event::Focus(true));
    world.user_sets(&mut m, Module::LoadHold, true);
    world.send(&mut m, Event::NewInstance);
    world.run_to(&mut m, 15_000);
    load_packet(&mut world, &mut m);
    assert!(started(&world).is_empty());
    world.user_sets(&mut m, Module::LoadHold, false);
    world.run_to(&mut m, 34_000);
    load_packet(&mut world, &mut m);
    assert_eq!(started(&world), [34_000]);
    world.cancel(&mut m);
    world.assert_clean(&m);
}

#[test]
fn dialogue_timeouts() {
    let (mut m, mut world) = dialogue(by_packet());
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    world.run_to(&mut m, 19_999);
    assert_eq!(m.status().state, RunState::Running);
    world.run_to(&mut m, 20_000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
    assert!(m.status().text.contains("no 30K load packet within 20 s"));
    world.assert_clean(&m);

    // The game never comes to the front, although the packet arrived.
    let (mut m, mut world) = dialogue(by_packet());
    world.send(&mut m, Event::Focus(false));
    world.start(&mut m);
    load_packet(&mut world, &mut m);
    world.run_to(&mut m, 5000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
    assert!(m.status().text.contains("not in front"));
    assert!(world.times(|a| matches!(a, Action::Press(_))).is_empty());
    world.assert_clean(&m);
}

#[test]
fn dialogue_without_auto_focus_waits_for_the_user() {
    let config = DialogueConfig {
        auto_focus: false,
        ..by_packet()
    };
    let (mut m, mut world) = dialogue(config);
    world.send(&mut m, Event::Focus(false));
    world.start(&mut m);
    load_packet(&mut world, &mut m);
    world.run_to(&mut m, 2000);
    assert!(world.times(|a| *a == Action::FocusGame).is_empty());
    world.send(&mut m, Event::Focus(true));
    world.run_to(&mut m, 30_000);
    assert_eq!(world.times(|a| matches!(a, Action::Press(_)))[0], 2000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    world.assert_clean(&m);
}

#[test]
fn dialogue_auto_starts_on_each_new_instance() {
    let (mut m, mut world) = dialogue(by_packet());
    world.send(&mut m, Event::NewInstance);
    assert_eq!(m.status().state, RunState::Idle);

    let config = DialogueConfig {
        auto: true,
        ..by_packet()
    };
    let (mut m, mut world) = dialogue(config);
    world.send(&mut m, Event::Focus(true));
    for round in 1..=2_u64 {
        world.send(&mut m, Event::NewInstance);
        assert_eq!(m.status().state, RunState::Running);
        // A result left over from the first round must not end the second.
        world.send(&mut m, Event::LoadingEnded);
        assert_eq!(m.status().state, RunState::Running);
        let start = world.elapsed();
        world.run_to(&mut m, start + 2000);
        load_packet(&mut world, &mut m);
        world.run_to(&mut m, round * 30_000);
        assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
        world.assert_clean(&m);
        assert!(m.take_found().is_some());
        world.menu.close();
    }
}

#[test]
fn dialogue_refuses_missing_settings() {
    let config = DialogueConfig {
        load_packet: None,
        ..by_packet()
    };
    let (mut m, mut world) = dialogue(config);
    world.start(&mut m);
    assert_eq!(m.status().state, RunState::Ended(EndReason::NotConfigured));

    let mut m = DialogueSkip::new(by_packet(), SwapProfile::default());
    world.start(&mut m);
    assert_eq!(m.status().state, RunState::Ended(EndReason::NotConfigured));
    assert!(world.times(|a| *a == Action::FocusGame).is_empty());
    world.assert_clean(&m);
}

#[test]
fn dialogue_stopping_anywhere_cleans_up() {
    stop_everywhere(3500, 9, |until| {
        let (mut m, mut world) = dialogue(by_packet());
        world.send(&mut m, Event::Focus(true));
        world.start(&mut m);
        world.run_to(&mut m, until.min(200));
        if until >= 200 {
            load_packet(&mut world, &mut m);
            world.run_to(&mut m, until);
        }
        (m, world)
    });
}

#[test]
fn load_manipulation_can_suspend_the_game_instead() {
    let mut world = World::new();
    let mut m = LoadManipulation::new(LoadConfig {
        method: LoadMethod::SuspendGame,
        let_keepalives_through: true,
        ..LoadConfig::default()
    });
    world.start(&mut m);
    assert!(world.suspended);
    assert_eq!(world.set_times(Module::PassKeepalives, true), [0]);
    world.run_to(&mut m, 60_000);
    assert_eq!(world.times(|a| *a == Action::ResumeGame), [3000]);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    world.assert_clean(&m);
}

#[test]
fn load_manipulation_can_run_on_every_load() {
    for (auto_on_load, runs) in [(false, 0), (true, 2)] {
        let mut world = World::new();
        let mut m = LoadManipulation::new(LoadConfig {
            auto_on_load,
            ..LoadConfig::default()
        });
        for load in 1..=2 {
            world.send(&mut m, Event::LoadingStarted);
            world.send(&mut m, Event::LoadingStarted);
            world.run_to(&mut m, load * 20_000);
        }
        assert_eq!(world.set_times(Module::LoadHold, true).len(), runs);
        world.assert_clean(&m);
    }
}

#[test]
fn load_manipulation_holds_30k_for_the_duration() {
    let mut world = World::new();
    let mut m = LoadManipulation::new(LoadConfig {
        let_keepalives_through: true,
        ..LoadConfig::default()
    });
    world.start(&mut m);
    assert!(!world.suspended);
    assert_eq!(world.set_times(Module::PassKeepalives, true), [0]);
    world.run_to(&mut m, 60_000);
    assert_eq!(world.set_times(Module::LoadHold, false), [3000]);
    world.assert_clean(&m);
}

#[test]
fn load_manipulation_stopping_anywhere_cleans_up() {
    for method in [LoadMethod::SuspendGame, LoadMethod::Hold30K] {
        stop_everywhere(4000, 100, |until| {
            let mut world = World::new();
            let mut m = LoadManipulation::new(LoadConfig {
                method,
                let_keepalives_through: true,
                ..LoadConfig::default()
            });
            world.start(&mut m);
            world.run_to(&mut m, until);
            (m, world)
        });
    }
}

fn resumes(world: &World) -> Vec<u64> {
    world.times(|a| *a == Action::ResumeGame)
}

fn set_pauser(m: &mut Throttle, world: &mut World, on: bool) {
    let actions = m.set_pauser(on, world.now);
    world.apply(m, actions);
}

/// Polls every simulated second whether or not a deadline is due.
fn poll_for_hours(m: &mut Throttle, world: &mut World, hours: u64) {
    for _ in 0..hours * 3600 {
        world.now += ms(1000);
        let actions = m.poll(world.now);
        world.apply(m, actions);
    }
}

#[test]
fn pauser_freezes_until_turned_off() {
    let mut world = World::new();
    let mut m = Throttle::new();
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    assert_eq!(m.next_deadline(), None);
    poll_for_hours(&mut m, &mut world, 3);
    world.send(&mut m, Event::Focus(false));
    poll_for_hours(&mut m, &mut world, 3);
    world.send(&mut m, Event::Focus(true));
    world.send(&mut m, Event::Focus(false));
    assert!(m.pauser() && world.suspended);
    assert!(resumes(&world).is_empty());
    assert_eq!(m.next_deadline(), None);
    assert_eq!(m.status().state, RunState::Running);

    set_pauser(&mut m, &mut world, false);
    assert_eq!(world.times(|a| *a == Action::SuspendGame), [0]);
    assert_eq!(resumes(&world).len(), 1);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    world.assert_clean(&m);
}

#[test]
fn cancel_ends_the_pauser_with_one_resume() {
    let mut world = World::new();
    let mut m = Throttle::new();
    world.start(&mut m);
    poll_for_hours(&mut m, &mut world, 1);
    world.cancel(&mut m);
    world.cancel(&mut m);
    assert_eq!(resumes(&world).len(), 1);
    assert!(!m.pauser());
    assert_eq!(m.status().state, RunState::Ended(EndReason::Cancelled));
    world.assert_clean(&m);
}

#[test]
fn switching_the_pauser_twice_does_nothing_more() {
    let mut world = World::new();
    let mut m = Throttle::new();
    set_pauser(&mut m, &mut world, false);
    assert!(world.log.is_empty());
    set_pauser(&mut m, &mut world, true);
    set_pauser(&mut m, &mut world, true);
    assert_eq!(world.times(|a| *a == Action::SuspendGame).len(), 1);
    set_pauser(&mut m, &mut world, false);
    set_pauser(&mut m, &mut world, false);
    assert_eq!(resumes(&world).len(), 1);
    // And again.
    set_pauser(&mut m, &mut world, true);
    assert!(world.suspended);
    set_pauser(&mut m, &mut world, false);
    world.assert_clean(&m);
}
#[test]
fn pauser_can_start_while_the_game_is_in_the_background() {
    let mut world = World::new();
    let mut m = Throttle::new();
    world.send(&mut m, Event::Focus(false));
    world.start(&mut m);
    world.send(&mut m, Event::Focus(false));
    assert!(world.suspended);
    world.cancel(&mut m);
    world.assert_clean(&m);
}
