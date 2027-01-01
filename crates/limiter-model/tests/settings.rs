use std::collections::{BTreeMap, HashSet};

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
fn the_test_log_is_off_in_old_files_and_remembered_in_new_ones() {
    let mut settings = Settings::default();
    settings.general.test_log = true;
    settings.general.traffic_log = false;
    let mut file = serde_json::to_value(&settings).unwrap();
    let loaded: Settings = serde_json::from_value(file.clone()).unwrap();
    assert!(loaded.general.test_log);
    let general = file["general"].as_object_mut().unwrap();
    general.remove("test_log").unwrap();
    let loaded: Settings = serde_json::from_value(file).unwrap();
    assert!(!loaded.general.test_log && !loaded.general.traffic_log);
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
            "p7500": { "auto_untick_secs": -4, "damage_75_untick_ms": 100 },
            "ron_30k": { "trigger_size": 1e12, "tolerance": -5 },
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
    assert_eq!(m.p7500.damage_75_untick_ms, 700);
    assert_eq!(Settings::default().modules.p7500.damage_75_untick_ms, 1500);
    assert_eq!(m.ron_30k.trigger_size, 65_535);
    assert_eq!(m.ron_30k.tolerance, 0);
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
        .collect();
    let ids: HashSet<String> = targets.iter().map(|t| t.id()).collect();
    assert_eq!(ids.len(), targets.len());
    for target in targets {
        assert_eq!(KeyTarget::from_id(&target.id()), Some(target));
    }
    // Every module can be bound.
    assert_eq!(
        ids.len(),
        ModuleId::ALL.len() + 4 + SwapProfileId::ALL.len() + GameKey::ALL.len()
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

/// The paths of all values in a file, with the values.
fn leaves(value: &serde_json::Value, path: &str, out: &mut BTreeMap<String, serde_json::Value>) {
    match value {
        serde_json::Value::Object(map) if !map.is_empty() => {
            for (key, value) in map {
                leaves(value, &format!("{path}/{key}"), out);
            }
        }
        serde_json::Value::Array(list) if !list.is_empty() => {
            for (n, value) in list.iter().enumerate() {
                leaves(value, &format!("{path}/{n}"), out);
            }
        }
        _ => {
            // The app keeps these as f32, which changes the last digits.
            let number = value.as_f64().filter(|_| value.is_f64());
            let value = number.map_or_else(|| value.clone(), |n| json!((n as f32).to_string()));
            out.insert(path.to_owned(), value);
        }
    }
}

/// A file of preview 5, with binds, badge icons and settings for every module,
/// also for those that were removed since.
#[test]
fn a_file_with_removed_modules_loses_only_what_belongs_to_them() {
    let file: serde_json::Value = serde_json::from_str(include_str!("preview5.json")).unwrap();
    let loaded: Settings = serde_json::from_value(file.clone()).unwrap();
    assert_eq!(loaded.modules.p30k.slow_delay_secs, 4.5);
    assert_eq!(loaded.keybinds.active().name, "Raids");
    // Those of all modules, the crosshair has none, and that of a swap profile.
    assert_eq!(loaded.hotkeys().len(), ModuleId::ALL.len() + 1);

    let (mut old, mut new) = (BTreeMap::new(), BTreeMap::new());
    leaves(&file, "", &mut old);
    leaves(&serde_json::to_value(&loaded).unwrap(), "", &mut new);
    let removed = |path: &str| {
        let settings = [
            "/modules/super_30k/",
            "/modules/swap_triggers/",
            "/modules/p30k/timed_block_secs",
            "/modules/p30k/deploy_",
            "/swaps/quick_swap/",
            "/swaps/quick_open/",
            // Only in Overlay now.
            "/general/run_timer",
            "/general/first_input_timer",
        ];
        let ids = [
            "30k_super",
            "30k_timed",
            "30k_4th_deploy",
            "shot_sync",
            "drip_flush",
            "7500_release_shot",
        ];
        let of_id = path.contains("/binds/") || path.contains("/badge_icons/");
        settings.iter().any(|start| path.starts_with(start))
            // Was never shown, and did nothing.
            || path.ends_with("/extra_delay_ul_ms")
            || of_id && path.split('/').any(|part| ids.contains(&part))
    };
    let gone = old.keys().filter(|path| removed(path)).count();
    assert!(gone > 6 * 3 + 20, "the file has them: {gone}");
    old.retain(|path, _| !removed(path));
    let added = [
        "/general/sidebar_collapsed",
        "/modules/p7500/damage_75_untick_ms",
        "/overlay/now_playing/enabled",
        "/overlay/now_playing/x",
        "/overlay/now_playing/y",
        "/overlay/now_playing/scale",
        "/overlay/now_playing/opacity",
        "/overlay/now_playing/color",
        "/overlay/now_playing/background_color",
        "/overlay/now_playing_cover",
        "/overlay/now_playing_progress",
        "/overlay/now_playing_hide_paused",
        "/overlay/inputs/layout",
        "/overlay/inputs/mouse_pad",
        "/overlay/inputs/wheel",
        "/overlay/inputs/transitions",
        "/overlay/inputs/pad_sensitivity",
        "/overlay/inputs/labels",
    ];
    for path in added {
        assert!(new.remove(path).is_some(), "{path}");
    }
    assert_eq!(new.remove("/general/test_log"), Some(json!(false)));
    assert_eq!(old.remove("/version"), Some(json!(2)));
    assert_eq!(new.remove("/version"), Some(json!(4)));
    // The file has no name for them.
    assert_eq!(new.remove("/general/bungie_lookups"), Some(json!(false)));
    type Values = BTreeMap<String, serde_json::Value>;
    let only = |a: &Values, b: &Values| -> Vec<String> {
        let other = a
            .iter()
            .filter(|(path, value)| b.get(*path) != Some(*value));
        other
            .map(|(path, value)| format!("{path} {value}"))
            .collect()
    };
    assert_eq!((only(&old, &new), only(&new, &old)), (vec![], vec![]));

    // Saved and loaded again, nothing more happens.
    let text = serde_json::to_string(&loaded).unwrap();
    assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), loaded);
}

/// Before version 4, a name was all that the lookups at Bungie needed here.
#[test]
fn old_settings_with_a_bungie_name_start_with_the_lookups_on() {
    let load = |file: serde_json::Value| serde_json::from_value::<Settings>(file).unwrap();
    for version in [None, Some(2), Some(3)] {
        for (general, on) in [
            (json!({ "bungie_name": "Me#0042" }), true),
            (json!({ "bungie_name": "" }), false),
            (json!({ "bungie_name": "  " }), false),
            (json!({ "bungie_name": 5 }), false),
            (json!({}), false),
            (json!(null), false),
        ] {
            let mut file = json!({ "general": general });
            if let Some(version) = version {
                file["version"] = version.into();
            }
            let mut loaded = load(file.clone());
            assert_eq!(loaded.general.bungie_lookups, on, "{file}");

            // Turned off, it stays off.
            loaded.general.bungie_lookups = false;
            let saved = serde_json::to_value(&loaded).unwrap();
            assert!(!load(saved).general.bungie_lookups, "{file}");
        }
    }
    assert!(!Settings::default().general.bungie_lookups);
    // From version 4 on, the name decides nothing.
    let new = load(json!({ "version": 4, "general": { "bungie_name": "Me#0042" } }));
    assert!(!new.general.bungie_lookups);
}

/// A timer had a switch in General and one in Overlay, and both had to be on.
#[test]
fn an_old_timer_stays_on_only_if_both_of_its_switches_were_on() {
    let load = |file: &serde_json::Value| -> Settings {
        // As text, which is what the app reads.
        serde_json::from_str(&file.to_string()).unwrap()
    };
    let old: serde_json::Value = serde_json::from_str(include_str!("preview5.json")).unwrap();
    let states = [None, Some(false), Some(true)];
    for timer in ["run_timer", "first_input_timer"] {
        for version in [None, Some(2)] {
            for (general, overlay) in states.iter().flat_map(|g| states.map(|o| (*g, o))) {
                let mut file = old.clone();
                let mut expected = load(&old);
                let set = |object: &mut serde_json::Value, name: &str, on: Option<bool>| {
                    let object = object.as_object_mut().unwrap();
                    object.remove(name);
                    if let Some(on) = on {
                        object.insert(name.into(), on.into());
                    }
                };
                if version.is_none() {
                    file.as_object_mut().unwrap().remove("version");
                }
                set(&mut file["general"], timer, general);
                set(&mut file["overlay"][timer], "enabled", overlay);
                file["overlay"][timer]["x"] = json!(0.25);
                let id = match timer {
                    "run_timer" => WidgetId::RunTimer,
                    _ => WidgetId::FirstInputTimer,
                };
                let widget = expected.overlay.widget_mut(id);
                widget.enabled = (general, overlay) == (Some(true), Some(true));
                widget.x = 0.25;
                let loaded = load(&file);
                assert_eq!(
                    loaded, expected,
                    "{timer} {version:?} {general:?} {overlay:?}"
                );

                // Saved by this version, nothing is changed again.
                let mut again = loaded.clone();
                again.sanitize();
                for _ in 0..2 {
                    assert_eq!(again, expected);
                    again = load(&serde_json::to_value(&again).unwrap());
                }
            }
        }
    }
}

#[test]
fn a_timer_turned_on_in_this_version_stays_on() {
    let mut s = Settings::default();
    s.overlay.run_timer.enabled = true;
    s.overlay.first_input_timer.enabled = true;
    let expected = s.clone();
    s.sanitize();
    for _ in 0..3 {
        assert_eq!(s, expected);
        s = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    }
    // Unusual old files.
    for file in [
        json!({ "general": { "run_timer": true } }),
        json!({ "general": { "run_timer": false }, "overlay": { "run_timer": 1 } }),
        json!({ "general": 1, "overlay": { "run_timer": { "enabled": true } } }),
        json!({ "version": "3", "overlay": { "run_timer": { "enabled": true } } }),
    ] {
        let loaded: Settings = serde_json::from_value(file).unwrap();
        assert_eq!(loaded, Settings::default());
    }
}

#[test]
fn a_file_of_the_first_version_keeps_the_users_values() {
    let load = |file: serde_json::Value| serde_json::from_value::<Settings>(file).unwrap();
    let old = load(json!({ "modules": { "p30k": {
        "replay": false, "timed_block_secs": 10.0, "infinite_hold_secs": 10.0,
    } } }));
    let mut expected = Settings::default();
    expected.modules.p30k.replay = false;
    assert_eq!(old, expected);
    for damaged in [json!({ "modules": 3 }), json!({ "version": "x" })] {
        assert_eq!(load(damaged), Settings::default());
    }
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
    s.overlay.first_input_timer.enabled = true;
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
        "now_playing",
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

#[test]
fn the_new_widgets_have_their_defaults_in_old_files() {
    let file = include_str!("preview5.json");
    for loaded in [
        serde_json::from_str::<Settings>(file).unwrap(),
        Settings::default(),
    ] {
        let o = &loaded.overlay;
        let now_playing = &o.now_playing;
        assert_eq!(
            (now_playing.enabled, now_playing.x, now_playing.y),
            (false, 0.01, 0.8)
        );
        assert!(o.now_playing_cover && o.now_playing_progress && !o.now_playing_hide_paused);
        let inputs = &o.inputs;
        assert_eq!(inputs.layout, InputLayout::Keys);
        assert!(inputs.mouse_pad && inputs.wheel && inputs.transitions);
        assert_eq!(inputs.pad_sensitivity, 1.0);
        assert!(inputs.labels.0.is_empty());
    }
}

#[test]
fn settings_of_the_new_widgets_are_limited_and_saved() {
    let load = |inputs: serde_json::Value| {
        let file = json!({ "overlay": { "inputs": inputs } });
        serde_json::from_value::<Settings>(file)
            .unwrap()
            .overlay
            .inputs
    };
    let low = load(json!({ "pad_sensitivity": -3, "layout": "wasd_mouse" }));
    assert_eq!(low.pad_sensitivity, PAD_SENSITIVITY.0);
    assert_eq!(low.layout, InputLayout::WasdMouse);
    let high = load(json!({ "pad_sensitivity": 1e9, "layout": "nonsense", "wheel": false }));
    assert_eq!(high.pad_sensitivity, PAD_SENSITIVITY.1);
    assert_eq!((high.layout, high.wheel), (InputLayout::Keys, false));

    let mut labels = serde_json::Map::new();
    labels.insert("W".into(), json!("ÄÄÄÄÄÄÄÄÄÄÄÄ"));
    labels.insert("A".into(), json!(3));
    labels.insert("S".into(), json!("  "));
    labels.insert("D".into(), json!("Right"));
    let kept = load(json!({ "labels": labels })).labels.0;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept["W"].chars().count(), MAX_LABEL_CHARS);
    assert_eq!(kept["D"], "Right");
    let many: serde_json::Map<_, _> = (0..500).map(|n| (format!("Vk{n}"), json!("x"))).collect();
    assert_eq!(load(json!({ "labels": many })).labels.0.len(), MAX_LABELS);

    let mut s = Settings::default();
    s.overlay.inputs.layout = InputLayout::Full;
    s.overlay.inputs.labels.0.insert("W".into(), "Go".into());
    s.overlay.now_playing.enabled = true;
    s.overlay.now_playing_hide_paused = true;
    let text = serde_json::to_string(&s).unwrap();
    assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), s);
}

/// Preview 6 saved the same version, without anything about the two widgets.
#[test]
fn the_key_display_of_an_older_file_keeps_its_place_size_and_colours() {
    let file = json!({ "version": 3, "overlay": { "key_display": {
        "enabled": true, "x": 0.25, "y": 0.75, "scale": 1.5, "opacity": 0.5,
        "color": "#112233", "background_color": "#445566",
    } } });
    let loaded: Settings = serde_json::from_value(file).unwrap();
    let keys = loaded.overlay.widget(WidgetId::KeyDisplay);
    assert!(keys.enabled);
    assert_eq!(
        (keys.x, keys.y, keys.scale, keys.opacity),
        (0.25, 0.75, 1.5, 0.5)
    );
    assert_eq!(keys.color, Some(Rgb(0x11, 0x22, 0x33)));
    assert_eq!(keys.background_color, Some(Rgb(0x44, 0x55, 0x66)));
    assert_eq!(loaded.overlay.inputs, InputsSettings::default());
    assert_eq!(WidgetId::KeyDisplay.label(), "Inputs");
}

#[test]
fn own_key_labels_are_not_in_debug_output() {
    let mut s = Settings::default();
    s.overlay
        .inputs
        .labels
        .0
        .insert("Quote".into(), "Secret".into());
    let text = format!("{s:?}");
    assert!(!text.contains("Quote") && !text.contains("Secret"));
}
