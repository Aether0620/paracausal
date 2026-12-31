//! Shot Sync, Drip Flush and 7500 Release Shot.

mod common;

use common::*;
use limiter_macros::*;

fn shot_sync(config: ShotSyncConfig) -> (ShotSync, World) {
    let mut world = World::new();
    let mut m = ShotSync::new(config);
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    (m, world)
}

fn both_ports() -> ShotSyncConfig {
    ShotSyncConfig {
        hold_27k_ul: true,
        ..ShotSyncConfig::default()
    }
}

/// Swap at 100 ms, shoot at 300 ms.
fn swap_and_shoot(until: u64) -> (ShotSync, World) {
    let (mut m, mut world) = shot_sync(both_ports());
    world.run_to(&mut m, until.min(100));
    if until >= 100 {
        world.item_swap(&mut m);
        world.run_to(&mut m, until.min(300));
    }
    if until >= 300 {
        world.tap(&mut m, LMB);
        world.run_to(&mut m, until);
    }
    (m, world)
}

#[test]
fn shot_blocks_uploads_and_releases_7500() {
    let (mut m, mut world) = swap_and_shoot(1000);
    assert_eq!(world.set_times(BLOCK_7500, true), [100]);
    assert_eq!(world.set_times(BLOCK_7500, false), [300]);
    for upload in [BLOCK_3074_UL, BLOCK_27K_UL] {
        assert_eq!(world.set_times(upload, true), [300]);
        assert_eq!(world.set_times(upload, false), [450]);
    }
    let order: Vec<_> = world
        .log
        .iter()
        .filter(|(time, a)| *time == 300 && matches!(a, Action::SetModule { .. }))
        .collect();
    // Uploads are blocked before 7500 lets go.
    assert!(matches!(order[2].1, Action::SetModule { module, .. } if module == BLOCK_7500));
    // Still armed, and nothing is held.
    assert_eq!(m.status().state, RunState::Running);
    assert!(world.modules.values().all(|on| !on));
    world.cancel(&mut m);
    world.assert_clean(&m);
}

#[test]
fn shot_sync_cooldown_and_match_size() {
    let config = ShotSyncConfig {
        match_size: SizeMatch::Near {
            size: 400,
            tolerance: 0,
        },
        ..ShotSyncConfig::default()
    };
    let (mut m, mut world) = shot_sync(config);
    world.packet(&mut m, Port::P7500, Direction::Up, 401);
    world.packet(&mut m, Port::P7500, Direction::Down, 400);
    assert!(!world.is_on(BLOCK_7500));
    world.item_swap(&mut m);
    world.tap(&mut m, LMB);
    // 150 ms of upload hold, then the cooldown.
    world.run_to(&mut m, 1649);
    world.item_swap(&mut m);
    assert!(!world.is_on(BLOCK_7500));
    world.run_to(&mut m, 1650);
    world.item_swap(&mut m);
    assert!(world.is_on(BLOCK_7500));
}

#[test]
fn shot_sync_with_no_upload_hold_only_releases() {
    let config = ShotSyncConfig {
        hold_3074_ul: false,
        ..ShotSyncConfig::default()
    };
    let (mut m, mut world) = shot_sync(config);
    world.item_swap(&mut m);
    world.tap(&mut m, LMB);
    assert!(!world.is_on(BLOCK_7500));
    assert_eq!(world.modules.len(), 1);
}

#[test]
fn shot_sync_respects_modules_already_on() {
    let (mut m, mut world) = shot_sync(both_ports());
    world.user_sets(&mut m, BLOCK_3074_UL, true);
    world.item_swap(&mut m);
    world.tap(&mut m, LMB);
    world.run_to(&mut m, 5000);
    assert!(world.is_on(BLOCK_3074_UL));

    // 7500 turned on by the user is not released by a shot.
    world.user_sets(&mut m, BLOCK_7500, true);
    world.item_swap(&mut m);
    world.tap(&mut m, LMB);
    assert!(world.is_on(BLOCK_7500));
    world.cancel(&mut m);
    world.assert_clean(&m);
}

#[test]
fn shot_sync_rearms_when_7500_is_turned_off() {
    let (mut m, mut world) = shot_sync(ShotSyncConfig::default());
    world.item_swap(&mut m);
    world.user_sets(&mut m, BLOCK_7500, false);
    world.tap(&mut m, LMB);
    assert!(!world.is_on(BLOCK_3074_UL));
    assert_eq!(m.status().text, "Shot Sync armed");
}

#[test]
fn shot_sync_time_limits() {
    let (mut m, mut world) = shot_sync(ShotSyncConfig::default());
    world.item_swap(&mut m);
    world.run_to(&mut m, 40_000);
    assert_eq!(world.set_times(BLOCK_7500, false), [30_000]);
    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
    world.assert_clean(&m);

    let (mut m, mut world) = shot_sync(ShotSyncConfig {
        max_active: ms(1000),
        ..ShotSyncConfig::default()
    });
    world.run_to(&mut m, 900);
    world.item_swap(&mut m);
    world.run_to(&mut m, 1000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
    world.assert_clean(&m);
}

#[test]
fn shot_sync_stopping_anywhere_cleans_up() {
    stop_everywhere(600, 5, swap_and_shoot);
}

fn release_shot(until: u64) -> (ReleaseShot, World) {
    let mut world = World::new();
    let mut m = ReleaseShot::new(ReleaseShotConfig::default());
    world.send(&mut m, Event::Focus(true));
    world.user_sets(&mut m, BLOCK_7500, true);
    world.start(&mut m);
    world.run_to(&mut m, until);
    if !world.is_on(BLOCK_7500) {
        // It is meant to stay off from there on.
        world.expected.insert(BLOCK_7500, false);
    }
    (m, world)
}

#[test]
fn release_shot_fires_as_7500_releases() {
    let (m, world) = release_shot(5000);
    assert_eq!(world.set_times(BLOCK_3074_UL, true), [0]);
    assert_eq!(world.times(|a| *a == Action::Press(LMB)), [5]);
    assert_eq!(world.set_times(BLOCK_7500, false), [10]);
    assert_eq!(world.times(|a| *a == Action::Release(LMB)), [510]);
    assert_eq!(world.set_times(BLOCK_3074_UL, false), [510]);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Completed));
    world.assert_clean(&m);
    stop_everywhere(520, 1, release_shot);
}

#[test]
fn release_shot_needs_7500_and_the_game() {
    let mut world = World::new();
    let mut m = ReleaseShot::new(ReleaseShotConfig::default());
    world.start(&mut m);
    assert_eq!(m.status().state, RunState::Ended(EndReason::NotConfigured));
    world.user_sets(&mut m, BLOCK_7500, true);
    world.send(&mut m, Event::Focus(false));
    world.start(&mut m);
    assert_eq!(m.status().state, RunState::Ended(EndReason::FocusLost));
    world.assert_clean(&m);

    // An upload block the user has on stays on.
    world.send(&mut m, Event::Focus(true));
    world.user_sets(&mut m, BLOCK_3074_UL, true);
    world.start(&mut m);
    world.run_to(&mut m, 5000);
    assert!(world.is_on(BLOCK_3074_UL) && !world.is_on(BLOCK_7500));
}

fn drip(config: DripFlushConfig) -> (DripFlush, World) {
    let mut world = World::new();
    let mut m = DripFlush::new(config);
    world.send(&mut m, Event::Focus(true));
    world.start(&mut m);
    (m, world)
}

fn flushes(world: &World) -> Vec<u64> {
    world.times(|a| {
        *a == Action::FlushPort {
            port: Port::P3074,
            direction: Direction::Up,
        }
    })
}

#[test]
fn drip_flush_flushes_after_each_swap() {
    let (mut m, mut world) = drip(DripFlushConfig {
        flush_delay: ms(500),
        ..DripFlushConfig::default()
    });
    assert!(world.is_on(SLOW_3074_UL));
    for time in [100, 1000, 1700] {
        world.run_to(&mut m, time);
        world.item_swap(&mut m);
    }
    world.run_to(&mut m, 10_000);
    // The cooldown is only for Shot Sync.
    assert_eq!(flushes(&world), [600, 1500, 2200]);
    assert!(world.is_on(SLOW_3074_UL));
    world.cancel(&mut m);
    world.assert_clean(&m);
}

#[test]
fn drip_flush_zero_delay_means_two_seconds() {
    let (mut m, mut world) = drip(DripFlushConfig {
        flush_delay: ms(0),
        ..DripFlushConfig::default()
    });
    world.item_swap(&mut m);
    // The next swap comes before the first flush; both still flush.
    world.run_to(&mut m, 1600);
    world.item_swap(&mut m);
    world.run_to(&mut m, 10_000);
    assert_eq!(flushes(&world), [2000, 3600]);
}

#[test]
fn drip_flush_respects_the_users_slow_module() {
    let mut world = World::new();
    let mut m = DripFlush::new(DripFlushConfig::default());
    world.user_sets(&mut m, SLOW_3074_UL, true);
    world.start(&mut m);
    world.cancel(&mut m);
    assert!(world.is_on(SLOW_3074_UL));
    world.assert_clean(&m);

    let (mut m, mut world) = drip(DripFlushConfig::default());
    world.item_swap(&mut m);
    world.user_sets(&mut m, SLOW_3074_UL, false);
    assert_eq!(m.status().state, RunState::Ended(EndReason::Cancelled));
    world.run_to(&mut m, 5000);
    assert!(flushes(&world).is_empty());
    world.assert_clean(&m);
}

#[test]
fn drip_flush_time_limit_and_stops_clean_up() {
    let (mut m, mut world) = drip(DripFlushConfig {
        max_active: ms(300),
        ..DripFlushConfig::default()
    });
    world.item_swap(&mut m);
    world.run_to(&mut m, 1000);
    assert_eq!(m.status().state, RunState::Ended(EndReason::TimedOut));
    assert!(flushes(&world).is_empty());
    world.assert_clean(&m);

    stop_everywhere(1000, 10, |until| {
        let (mut m, mut world) = drip(DripFlushConfig::default());
        world.item_swap(&mut m);
        world.run_to(&mut m, until);
        (m, world)
    });
}
