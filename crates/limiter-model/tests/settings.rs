use std::collections::HashSet;

use limiter_model::*;
use serde_json::json;

fn edited() -> Settings {
    let mut s = Settings::default();
    s.modules.p30k.auto_untick_secs = 2.5;
    s.modules.dialogue_skip.trigger = DialogueTrigger::Screen;
    s.swaps.profiles[2].swap_count = 25;
    s.swaps.profiles[2].custom_order = vec![13, 14, 13];
    s.swaps.profiles[2].slots[12] = LoadoutSlot {
        enabled: true,
        point: Some(PixelPoint {
            x: -40,
            y: 900,
            color: Rgb(1, 2, 3),
        }),
    };
    s.keybinds.profiles.push(KeybindProfile {
        name: "Raids".into(),
        ..Default::default()
    });
    s.keybinds.active = 1;
    s.set_chord(
        KeyTarget::Bind(BindAction::Module(ModuleId::Dl3074)),
        Chord::new(["Numpad1", "LControl"]),
    );
    s.set_chord(
        KeyTarget::Swap(SwapProfileId::Skip),
        Chord::new(["Numpad0"]),
    );
    s.overlay.net_monitor.x = 0.25;
    s.crosshair.image = Some("C:\\x\\dot.png".into());
    s.general.accent = Rgb(0x41, 0xB2, 0xAC);
    s.general
        .badge_icons
        .0
        .insert(ModuleId::Solo27k, "solo.png".into());
    s
}

#[test]
fn round_trip() {
    for settings in [Settings::default(), edited()] {
        let text = serde_json::to_string_pretty(&settings).unwrap();
        let loaded: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded, settings);
    }
}

#[test]
fn sanitize_keeps_valid_settings() {
    let mut s = edited();
    s.sanitize();
    assert_eq!(s, edited());
}

#[test]
fn empty_or_wrong_document_gives_defaults() {
    for text in ["{}", "null", "[]", "3"] {
        let loaded: Settings = serde_json::from_str(text).unwrap();
        assert_eq!(loaded, Settings::default(), "{text}");
    }
}

#[test]
fn partial_file_keeps_other_defaults() {
    let loaded: Settings = serde_json::from_value(json!({
        "modules": { "ron_30k": { "trigger_size": 900 } },
        "overlay": { "net_monitor": { "enabled": true } },
        "swaps": { "profiles": [{ "swap_count": 7, "slots": [{ "enabled": true }] }] },
    }))
    .unwrap();

    let mut expected = Settings::default();
    expected.modules.ron_30k.trigger_size = 900;
    // The widget keeps its own default position, not a generic one.
    expected.overlay.net_monitor.enabled = true;
    expected.swaps.profiles[0].swap_count = 7;
    expected.swaps.profiles[0].slots[0].enabled = true;
    assert_eq!(loaded, expected);
    assert_eq!(loaded.swaps.profiles.len(), SWAP_PROFILE_COUNT);
    assert_eq!(loaded.swaps.profiles[0].slots.len(), SLOT_COUNT);
}

#[test]
fn unknown_and_unreadable_values_are_ignored() {
    let loaded: Settings = serde_json::from_value(json!({
        "from_the_future": { "a": 1 },
        "modules": {
            "p3074": { "hold": { "buffering": "yes", "auto_resync": false } },
            "dialogue_skip": { "trigger": "telepathy", "watch_secs": 30 },
        },
        "keybinds": { "profiles": [{ "name": "Mine", "binds": {
            "3074_ul": ["Numpad2"],
            "removed_module": ["F1"],
            "30k": 12,
        }}]},
        "general": { "accent": "teal", "badge_icons": { "removed_module": "a.png", "7500": "b.png" } },
    }))
    .unwrap();

    assert!(loaded.modules.p3074.hold.buffering);
    assert!(!loaded.modules.p3074.hold.auto_resync);
    assert_eq!(
        loaded.modules.dialogue_skip.trigger,
        DialogueTrigger::Packet
    );
    assert_eq!(loaded.modules.dialogue_skip.watch_secs, 30.0);
    let binds = &loaded.keybinds.active().binds;
    assert_eq!(binds.iter().count(), 1);
    assert_eq!(loaded.general.accent, Settings::default().general.accent);
    assert_eq!(loaded.general.badge_icons.0.len(), 1);
}

/// The frame limit and the badge style no longer exist.
#[test]
fn files_from_the_first_version_still_load() {
    let loaded: Settings = serde_json::from_value(json!({
        "modules": {
            "frame_limit": { "fps": 30, "run_ms": 10, "time_limit_mins": 30 },
            "p3074": { "slow_dl_ms": 700 },
        },
        "overlay": { "badge_style": "bar", "badge_icons": true },
        "keybinds": { "active": 0, "profiles": [{ "name": "Mine", "binds": {
            "frame_limit": ["F8"],
            "game_pause": ["F9"],
        }}]},
        "general": { "badge_icons": { "frame_limit": "a.png" }, "traffic_log": false },
    }))
    .unwrap();

    let mut expected = Settings::default();
    expected.modules.p3074.slow_dl_ms = 700;
    expected.overlay.badge_icons = true;
    expected.general.traffic_log = false;
    expected.keybinds.profiles[0].name = "Mine".into();
    let pause = KeyTarget::Bind(BindAction::Module(ModuleId::GamePause));
    expected.set_chord(pause, Chord::new(["F9"]));
    assert_eq!(loaded, expected);
    let saved = serde_json::to_string(&loaded).unwrap();
    assert!(!saved.contains("frame_limit") && !saved.contains("badge_style"));
}

/// As the version before the overlay had its own colours saved it.
#[test]
fn files_without_overlay_colours_keep_the_look() {
    let old: Settings = serde_json::from_value(json!({
        "version": 2,
        "overlay": {
            "badges": { "enabled": true, "x": 0.3, "y": 0.4, "scale": 2.0, "opacity": 0.8 },
            "background_opacity": 0.5,
        },
        "general": { "accent": "#3366CC" },
    }))
    .unwrap();
    assert_eq!(old.overlay.color, None);
    assert_eq!(old.overlay.background_color, Rgb(0x0E, 0x0F, 0x11));
    assert_eq!(old.overlay.background_opacity, 0.5);
    for id in WidgetId::ALL {
        let widget = old.overlay.widget(id);
        assert_eq!((widget.color, widget.background_color), (None, None));
    }
    assert!(!old.general.completed_runs_only);
    // Larger than possible now, so the largest.
    let badges = &old.overlay.badges;
    assert_eq!((badges.x, badges.scale), (0.3, WIDGET_SCALE.1));

    let mut new = old;
    new.overlay.color = Some(Rgb(1, 2, 3));
    new.overlay.badges.background_color = Some(Rgb(4, 5, 6));
    new.general.completed_runs_only = true;
    let text = serde_json::to_string(&new).unwrap();
    assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), new);
    // One that cannot be read is as if it was not there.
    let odd: Settings = serde_json::from_value(json!({ "overlay": {
        "color": "teal", "background_color": 7, "badges": { "color": [] },
    } }))
    .unwrap();
    assert_eq!(odd, Settings::default());
}

fn found_slots() -> FoundSlots {
    FoundSlots {
        version: FoundSlots::VERSION,
        width: 2560,
        height: 1440,
        points: (0..20)
            .map(|n| WindowPoint {
                x: 190 + n % 2 * 128,
                y: 450 + n / 2 * 98,
            })
            .collect(),
    }
}

/// Older versions saved a mark with the slots that showed whether the page is open.
#[test]
fn found_slots_with_the_old_mark_still_load() {
    let mut expected = Settings::default();
    expected.swaps.found_slots = Some(found_slots());
    let captured = PixelPoint {
        x: 137,
        y: 403,
        color: Rgb(1, 2, 3),
    };
    expected.swaps.profiles[0].slots[4].point = Some(captured);
    for mark in [json!(null), json!({ "x": 140, "y": 300 })] {
        let mut file = serde_json::to_value(&expected).unwrap();
        file["swaps"]["found_slots"]["open_mark"] = mark;
        let mut loaded: Settings = serde_json::from_value(file).unwrap();
        loaded.sanitize();
        assert_eq!(loaded, expected);
        assert!(!serde_json::to_string(&loaded)
            .unwrap()
            .contains("open_mark"));
    }
}

/// From before slots were found by themselves and 30K set the pace.
#[test]
fn files_with_the_old_swap_settings_still_load() {
    let old: Settings = serde_json::from_value(json!({
        "version": 2,
        "swaps": {
            "profiles": [{
                "end_on": "sent", "sent_count": 4, "sent_size": 900, "sent_tolerance": 12,
                "click_delay_ms": 40,
            }],
            "skip": { "sent_size": 7 },
        },
    }))
    .unwrap();
    let mut expected = Settings::default();
    let profile = &mut expected.swaps.profiles[0];
    profile.end_on = SwapEnd::Sent;
    profile.sent_count = 4;
    profile.click_delay_ms = 40;
    assert_eq!(old, expected);
    for id in SwapProfileId::ALL {
        assert_eq!(old.swaps.get(id).pace, SwapPace::Sent);
    }
    assert_eq!(old.swaps.found_slots, None);
    let saved = serde_json::to_string(&old).unwrap();
    assert!(!saved.contains("sent_size") && !saved.contains("sent_tolerance"));
}

#[test]
fn found_slots_are_kept_only_if_they_make_sense() {
    let mut good = Settings::default();
    good.swaps.found_slots = Some(found_slots());
    good.swaps.profiles[1].pace = SwapPace::Fixed;
    let text = serde_json::to_string(&good).unwrap();
    assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), good);
    let mut same = good.clone();
    same.sanitize();
    assert_eq!(same, good);

    let point = |x, y| WindowPoint { x, y };
    let bad: [fn(&mut FoundSlots); 10] = [
        |f| f.version = 0,
        |f| f.version = 2,
        |f| f.points.clear(),
        |f| f.points.push(WindowPoint { x: 1, y: 1 }),
        |f| f.points[3].x = -1,
        |f| f.points[3].x = 2560,
        |f| f.points[19].y = 1440,
        |f| f.width = 0,
        |f| f.width = 1_000_000,
        |f| f.height = u32::MAX,
    ];
    for (index, damage) in bad.into_iter().enumerate() {
        let mut found = found_slots();
        damage(&mut found);
        let mut s = good.clone();
        s.swaps.found_slots = Some(found);
        s.sanitize();
        assert_eq!(s.swaps.found_slots, None, "{index}");
        assert_eq!(s.swaps.profiles, good.swaps.profiles, "{index}");
    }
    // The edges are inside.
    let mut edge = found_slots();
    edge.points = vec![point(0, 0), point(2559, 1439)];
    let mut s = good.clone();
    s.swaps.found_slots = Some(edge.clone());
    s.sanitize();
    assert_eq!(s.swaps.found_slots, Some(edge));
    // Unreadable is as if it was not there.
    for value in [json!(3), json!({ "version": 1 }), json!({ "points": "x" })] {
        let file = json!({ "swaps": { "found_slots": value } });
        let loaded: Settings = serde_json::from_value(file).unwrap();
        assert_eq!(loaded, Settings::default());
    }
}

#[test]
fn out_of_range_values_are_clamped() {
    let loaded: Settings = serde_json::from_value(json!({
        "modules": {
            "p7500": { "auto_untick_secs": -4 },
            "ron_30k": { "trigger_size": 1e12, "tolerance": -5 },
            "super_30k": { "stall_secs": 0.2 },
            "auto_join": { "untick_delay_ms": 12.6 },
        },
        "overlay": { "badges": { "x": 7, "scale": 0.0 }, "background_opacity": 3.5 },
        "crosshair": { "size": 0, "opacity": 0 },
        "general": { "volume": 400 },
        "keybinds": { "active": 9, "profiles": [] },
        "swaps": {
            "profiles": vec![json!({ "slots": vec![json!({}); 30], "custom_order": [0, 1, 20, 21] }); 9],
            "skip": { "ending_loadout": 55 },
        },
    }))
    .unwrap();

    let m = &loaded.modules;
    assert_eq!(m.p7500.auto_untick_secs, 0.0);
    assert_eq!(m.ron_30k.trigger_size, 65_535);
    assert_eq!(m.ron_30k.tolerance, 0);
    assert_eq!(m.super_30k.stall_secs, 1.0);
    assert_eq!(m.auto_join.untick_delay_ms, 13);
    assert_eq!(loaded.overlay.badges.x, 1.0);
    assert_eq!(loaded.overlay.badges.scale, WIDGET_SCALE.0);
    assert_eq!(loaded.overlay.background_opacity, 1.0);
    assert_eq!(loaded.crosshair.size, 1);
    assert_eq!(loaded.crosshair.opacity, 0.05);
    assert_eq!(loaded.general.volume, 100);
    assert_eq!(loaded.keybinds.active, 0);
    assert_eq!(loaded.keybinds.profiles.len(), 1);
    assert_eq!(loaded.swaps.profiles.len(), SWAP_PROFILE_COUNT);
    assert_eq!(loaded.swaps.profiles[0].slots.len(), SLOT_COUNT);
    assert_eq!(loaded.swaps.profiles[0].custom_order, [1, 20]);
    assert_eq!(loaded.swaps.skip.ending_loadout, 20);
}

#[test]
fn sanitize_repairs_edited_values() {
    let mut s = Settings::default();
    s.general.volume = 101;
    s.keybinds.active = 4;
    s.overlay.badges.y = f32::NAN;
    s.sanitize();
    assert_eq!(s.general.volume, 100);
    assert_eq!(s.keybinds.active, 0);
    assert!((0.0..=1.0).contains(&s.overlay.badges.y));
}

#[test]
fn ids_are_unique_and_reversible() {
    let targets: Vec<KeyTarget> = BindAction::sections()
        .into_iter()
        .flat_map(|(_, actions)| actions)
        .map(KeyTarget::Bind)
        .chain(SwapProfileId::ALL.map(KeyTarget::Swap))
        .chain(GameKey::ALL.map(KeyTarget::Game))
        .chain((0..SLOT_COUNT as u8).map(KeyTarget::QuickSwap))
        .collect();
    let ids: HashSet<String> = targets.iter().map(|t| t.id()).collect();
    assert_eq!(ids.len(), targets.len());
    for target in targets {
        assert_eq!(KeyTarget::from_id(&target.id()), Some(target));
    }
    // Every module can be bound.
    assert_eq!(
        ids.len(),
        ModuleId::ALL.len() + 4 + SwapProfileId::ALL.len() + GameKey::ALL.len() + SLOT_COUNT
    );
}

#[test]
fn chords_display_modifiers_first() {
    assert_eq!(Chord::new(["Numpad1"]).display(), "Num 1");
    assert_eq!(Chord::new(["A", "LControl", "A"]).display(), "Ctrl + A");
    assert_eq!(Chord::new(["Slash"]).display(), "/");
    assert_eq!(Chord::default().display(), "");
}

#[test]
fn game_keys_are_single_keys_and_never_hotkeys() {
    let target = KeyTarget::Game(GameKey::Inventory);
    let mut s: Settings = serde_json::from_value(json!({
        "swaps": { "inventory_key": [], "loadout_key": ["Up", "Down"] },
    }))
    .unwrap();
    assert_eq!(s, Settings::default());
    assert_eq!(s.chord(target), Some(&Chord::new(["F1"])));
    s.set_chord(target, Chord::new(["I"]));
    s.set_chord(target, Chord::new(["LControl", "I"]));
    assert_eq!(s.chord(target), Some(&Chord::new(["I"])));
    s.set_chord(target, Chord::default());
    assert_eq!(s.chord(target), Some(&Chord::new(["F1"])));
    assert!(s.hotkeys().is_empty());
}

#[test]
fn destinys_other_keys_can_be_overridden_and_reset() {
    let mut s = Settings::default();
    for key in GameKey::GROUND_SKATE.into_iter().chain(GameKey::WISH_WALL) {
        let target = KeyTarget::Game(key);
        assert_eq!(s.chord(target), None);
        s.set_chord(target, Chord::new(["LControl", "I"]));
        assert_eq!(s.chord(target), None, "one key only");
        s.set_chord(target, Chord::new(["I"]));
        assert_eq!(s.chord(target), Some(&Chord::new(["I"])));
        assert!(s.hotkeys().is_empty());
        s.sanitize();
        assert_eq!(s.chord(target), Some(&Chord::new(["I"])));
        s.set_chord(target, Chord::default());
        assert_eq!(s, Settings::default());
    }
    let s: Settings = serde_json::from_value(json!({
        "modules": { "destiny_keys": { "jump": ["A", "B"], "reload": ["C"], "back": 3 } },
    }))
    .unwrap();
    assert_eq!(s.chord(KeyTarget::Game(GameKey::Jump)), None);
    let reload = KeyTarget::Game(GameKey::Reload);
    assert_eq!(s.chord(reload), Some(&Chord::new(["C"])));
}

#[test]
fn old_defaults_become_the_new_ones_and_own_values_stay() {
    let load = |file: serde_json::Value| serde_json::from_value::<Settings>(file).unwrap();
    // As the first version saved it.
    let old = load(json!({ "modules": { "p30k": {
        "replay": false,
        "timed_block_secs": 10.0,
        "infinite_hold_secs": 10.0,
        "infinite_release_secs": 2.0,
        "deploy_first_secs": 10.0,
        "deploy_release_secs": 1.0,
        "deploy_second_secs": 10.0,
    } } }));
    let mut expected = Settings::default();
    expected.modules.p30k.replay = false;
    assert_eq!(old, expected);
    let p = &old.modules.p30k;
    assert_eq!(p.timed_block_secs, 13.0);
    let deploy = |p: &Settings30k| {
        (
            p.deploy_first_secs,
            p.deploy_release_secs,
            p.deploy_second_secs,
        )
    };
    assert_eq!(deploy(p), (11.0, 3.0, 7.0));
    assert!(!serde_json::to_string(&old).unwrap().contains("infinite_"));

    let own = load(json!({ "modules": { "p30k": {
        "timed_block_secs": 8.5, "deploy_first_secs": 10, "deploy_release_secs": 2,
    } } }));
    assert_eq!(own.modules.p30k.timed_block_secs, 8.5);
    assert_eq!(deploy(&own.modules.p30k), (11.0, 2.0, 7.0));

    // Chosen in this version, so it stays, also after saving and loading.
    let mut new = Settings::default();
    new.modules.p30k.timed_block_secs = 10.0;
    new.sanitize();
    assert_eq!(new.modules.p30k.timed_block_secs, 10.0);
    let new = load(serde_json::to_value(&new).unwrap());
    assert_eq!(new.modules.p30k.timed_block_secs, 10.0);
    for damaged in [json!({ "modules": 3 }), json!({ "version": "x" })] {
        assert_eq!(load(damaged), Settings::default());
    }
}

#[test]
fn quick_swap_binds_need_their_switch() {
    let mut s = Settings::default();
    let target = KeyTarget::QuickSwap(4);
    s.set_chord(target, Chord::new(["F5"]));
    assert!(s.hotkeys().is_empty());
    s.swaps.quick_swap.slots[4].enabled = true;
    assert_eq!(s.hotkeys(), [(target, Chord::new(["F5"]))]);
    // Out of range is ignored.
    s.set_chord(KeyTarget::QuickSwap(20), Chord::new(["F6"]));
    assert_eq!(s.hotkeys().len(), 1);
}

#[test]
fn size_filter_ranges_are_never_reversed() {
    let s: Settings = serde_json::from_value(json!({ "modules": { "size_filters": {
        "p27k": { "min_size": 500, "max_size": 100, "random_min_ms": 900 },
        "p30k": { "min_size": 500 },
    } } }))
    .unwrap();
    let filter = s.modules.size_filters.get(Port::P27k);
    assert_eq!((filter.min_size, filter.max_size), (500, 500));
    assert_eq!((filter.random_min_ms, filter.random_max_ms), (900, 900));
    // 0 means "not set up", so it stays.
    assert_eq!(s.modules.size_filters.get(Port::P30k).max_size, 0);
}

#[test]
fn hotkeys_skip_timer_binds_while_the_timer_is_off() {
    let mut s = Settings::default();
    s.set_chord(KeyTarget::Bind(BindAction::ArmTimer), Chord::new(["F5"]));
    s.set_chord(
        KeyTarget::Swap(SwapProfileId::Numbered(0)),
        Chord::new(["F6"]),
    );
    assert_eq!(s.hotkeys().len(), 1);
    s.general.first_input_timer = true;
    assert_eq!(s.hotkeys().len(), 2);
}

#[test]
fn old_swap_fields_and_a_damaged_found_slots_keep_unrelated_settings() {
    let mut file = json!({
        "version": 2,
        "swaps": {
            "profiles": [{
                "end_on": "sent", "sent_count": 3, "sent_size": 900,
                "sent_tolerance": 12, "click_delay_ms": 33,
            }],
            "skip": { "sent_size": 7, "sent_tolerance": 7 },
            "found_slots": {
                "version": 1, "width": 2560, "height": 1440,
                "points": [{ "x": -5, "y": 10 }],
            },
        },
        "modules": { "ron_30k": { "trigger_size": 900 } },
        "general": { "volume": 55 },
        "overlay": { "net_monitor": { "x": 0.25 } },
        "keybinds": { "profiles": [{ "name": "Mine" }] },
    });
    let loaded: Settings = serde_json::from_value(file.clone()).unwrap();
    assert_eq!(loaded.swaps.found_slots, None);
    let profile = &loaded.swaps.profiles[0];
    assert_eq!(
        (profile.end_on, profile.sent_count, profile.click_delay_ms),
        (SwapEnd::Sent, 3, 33)
    );
    assert_eq!(loaded.modules.ron_30k.trigger_size, 900);
    assert_eq!(loaded.general.volume, 55);
    assert_eq!(loaded.overlay.net_monitor.x, 0.25);
    assert_eq!(loaded.keybinds.profiles[0].name, "Mine");
    let saved = serde_json::to_string(&loaded).unwrap();
    assert!(!saved.contains("sent_size") && !saved.contains("sent_tolerance"));
    assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), loaded);
    let mut sanitized = loaded.clone();
    sanitized.sanitize();
    assert_eq!(sanitized, loaded, "loading then sanitizing changes nothing");

    // With good found slots the old fields are still dropped and the rest kept.
    file["swaps"]["found_slots"] = serde_json::to_value(found_slots()).unwrap();
    let kept: Settings = serde_json::from_value(file).unwrap();
    assert_eq!(kept.swaps.found_slots, Some(found_slots()));
    assert_eq!(kept.modules.ron_30k.trigger_size, 900);
    assert_eq!(kept.general.volume, 55);
    assert_eq!(kept.overlay.net_monitor.x, 0.25);
    let saved = serde_json::to_string(&kept).unwrap();
    assert!(!saved.contains("sent_size") && !saved.contains("sent_tolerance"));
    let mut sanitized = kept.clone();
    sanitized.sanitize();
    assert_eq!(sanitized, kept);
}

#[test]
fn only_found_slots_that_fit_the_rules_are_kept() {
    fn point(x: i32, y: i32) -> WindowPoint {
        WindowPoint { x, y }
    }
    let smallest = FoundSlots {
        version: FoundSlots::VERSION,
        width: 200,
        height: 200,
        points: vec![point(0, 0), point(199, 199)],
    };
    let largest = FoundSlots {
        version: FoundSlots::VERSION,
        width: 16_384,
        height: 16_384,
        points: (0..20).map(|n| point(16_383 - n, n * 800)).collect(),
    };
    for found in [smallest.clone(), largest.clone()] {
        let mut s = Settings::default();
        s.swaps.found_slots = Some(found.clone());
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(
            serde_json::from_str::<Settings>(&text)
                .unwrap()
                .swaps
                .found_slots,
            Some(found.clone())
        );
        let mut loaded: Settings = serde_json::from_str(&text).unwrap();
        loaded.sanitize();
        assert_eq!(loaded.swaps.found_slots, Some(found));
    }

    type Damage = (&'static str, fn(&mut FoundSlots));
    let bad: Vec<Damage> = vec![
        ("version 0", |f| f.version = 0),
        ("version 2", |f| f.version = 2),
        ("version max", |f| f.version = u32::MAX),
        ("width too small", |f| f.width = 199),
        ("width too large", |f| f.width = 16_385),
        ("height too small", |f| f.height = 199),
        ("height too large", |f| f.height = 16_385),
        ("width zero", |f| f.width = 0),
        ("height max", |f| f.height = u32::MAX),
        ("no points", |f| f.points.clear()),
        ("too many points", |f| f.points = vec![point(1, 1); 21]),
        ("x below zero", |f| f.points[1].x = -1),
        ("y below zero", |f| f.points[1].y = -1),
        ("x min", |f| f.points[1].x = i32::MIN),
        ("y max", |f| f.points[1].y = i32::MAX),
    ];
    for (name, damage) in bad {
        let mut found = smallest.clone();
        damage(&mut found);
        let mut s = Settings::default();
        s.swaps.found_slots = Some(found.clone());
        let text = serde_json::to_string(&s).unwrap();
        let loaded: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.swaps.found_slots, None, "{name}");
        let mut sanitized = s;
        sanitized.sanitize();
        assert_eq!(sanitized.swaps.found_slots, None, "{name}");
    }
    // The edge pixels are inside.
    let mut edge = largest;
    edge.points = vec![point(0, 0), point(16_383, 16_383)];
    let mut s = Settings::default();
    s.swaps.found_slots = Some(edge.clone());
    s.sanitize();
    assert_eq!(s.swaps.found_slots, Some(edge));
}

#[test]
fn overlay_widget_values_are_clamped_for_every_widget() {
    let names = [
        "badges",
        "activity_timer",
        "run_timer",
        "first_input_timer",
        "net_monitor",
        "key_display",
        "macro_status",
        "notifications",
    ];
    let extremes = [
        (-5.0, 9.0, 0.0, -3.0),
        (5.0, -9.0, 1e30, 9.0),
        (-1e30, 1e30, -1e30, 1e30),
    ];
    for (name, id) in names.into_iter().zip(WidgetId::ALL) {
        for (x, y, scale, opacity) in extremes {
            let mut widgets = serde_json::Map::new();
            widgets.insert(
                name.into(),
                json!({ "x": x, "y": y, "scale": scale, "opacity": opacity }),
            );
            let loaded: Settings = serde_json::from_value(json!({ "overlay": widgets })).unwrap();
            let w = loaded.overlay.widget(id);
            assert!((0.0..=1.0).contains(&w.x), "{name}: x {}", w.x);
            assert!((0.0..=1.0).contains(&w.y), "{name}: y {}", w.y);
            assert!(
                (WIDGET_SCALE.0..=WIDGET_SCALE.1).contains(&w.scale),
                "{name}: scale {}",
                w.scale
            );
            assert!(
                (0.1..=1.0).contains(&w.opacity),
                "{name}: opacity {}",
                w.opacity
            );
        }
        // Not-a-number and infinities cannot be saved, and sanitize must fix them.
        let mut s = Settings::default();
        let w = s.overlay.widget_mut(id);
        w.x = f32::NAN;
        w.y = f32::INFINITY;
        w.scale = f32::NEG_INFINITY;
        w.opacity = f32::NAN;
        s.sanitize();
        let w = s.overlay.widget(id);
        assert!(w.x.is_finite() && (0.0..=1.0).contains(&w.x), "{name}");
        assert!(w.y.is_finite() && (0.0..=1.0).contains(&w.y), "{name}");
        assert!(
            w.scale.is_finite() && (WIDGET_SCALE.0..=WIDGET_SCALE.1).contains(&w.scale),
            "{name}"
        );
        assert!(
            w.opacity.is_finite() && (0.1..=1.0).contains(&w.opacity),
            "{name}"
        );
    }

    // Values at the edges stay as they are, also after saving and loading.
    for (x, y, scale, opacity) in [
        (0.0, 0.0, WIDGET_SCALE.0, 0.1),
        (1.0, 1.0, WIDGET_SCALE.1, 1.0),
    ] {
        let mut s = Settings::default();
        for id in WidgetId::ALL {
            let w = s.overlay.widget_mut(id);
            w.x = x;
            w.y = y;
            w.scale = scale;
            w.opacity = opacity;
        }
        let text = serde_json::to_string(&s).unwrap();
        let loaded: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded, s);
        let mut sanitized = s.clone();
        sanitized.sanitize();
        assert_eq!(sanitized, s);
    }
}
