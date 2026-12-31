//! Options of the network modules and macros.

use eframe::egui::{pos2, vec2, Color32, Rect, Ui};
use limiter_model::{
    Chord, DialogueTrigger, FoundKey, GameKey, Gun, GunIcons, HoldSettings, KeyTarget, OffSword,
    PixelTarget, Port, UiCommand, WISHES,
};

use super::{bind_field, Capture, Cx};
use crate::overlay::lock;
use crate::theme::{HINT, WARNING};
use crate::widgets::{section, Card, Unit};

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    let accent = cx.accent;
    let m = &mut cx.settings.modules;

    section(ui, accent, "3074", |card| {
        let s = &mut m.p3074;
        hold_rows(card, &mut s.hold);
        card.row("DL Slow gap", "time between incoming packets")
            .value(&mut s.slow_dl_ms, Unit::Millis, None);
        card.row("UL Slow gap", "time between outgoing packets")
            .value(&mut s.slow_ul_ms, Unit::Millis, None);
        card.note("3074 Alt never buffers, so it can run alongside other macros.");
    });

    section(ui, accent, "27K", |card| hold_rows(card, &mut m.p27k));

    section(ui, accent, "7500", |card| {
        card.row("Auto untick", "turns itself off after").value(
            &mut m.p7500.auto_untick_secs,
            Unit::Secs,
            Some("off"),
        );
        card.row(
            "Release before error",
            "unticks when the server resets the connection",
        )
        .toggle(&mut m.p7500.release_before_error);
        card.row("Smooth release", "when you untick 7500 while aiming")
            .toggle(&mut m.p7500.smooth_release);
        card.note(
            "Smooth release: if you hold the right mouse button as you untick 7500, 3074 UL is \
             blocked first and let go 750 ms later. Without the button, or with 3074 UL blocked \
             already, 7500 unticks as usual.",
        );
    });

    section(ui, accent, "30K", |card| {
        let s = &mut m.p30k;
        card.row("Replay held packets", "on untick")
            .toggle(&mut s.replay);
        card.row("Auto untick", "turns itself off after").value(
            &mut s.auto_untick_secs,
            Unit::Secs,
            Some("off"),
        );
        card.row("Rate limit", "speed let through by 30k Rate Limit")
            .value(&mut s.rate_limit_bps, Unit::Rate, None);
        card.row("Slow delay", "how late 30k Slow makes incoming traffic")
            .value(&mut s.slow_delay_secs, Unit::Secs, None);
    });

    section(ui, accent, "Super 30K", |card| {
        let s = &mut m.super_30k;
        card.row("Stall length", "the first one; later ones are 1 s shorter")
            .value(&mut s.stall_secs, Unit::Secs, None);
        card.row("Auto untick", "turns itself off after").value(
            &mut s.auto_untick_secs,
            Unit::Secs,
            Some("off"),
        );
    });

    section(ui, accent, "RON 30K", |card| {
        let s = &mut m.ron_30k;
        card.row("Trigger size", "packet size it flushes at").value(
            &mut s.trigger_size,
            Unit::None,
            Some("off"),
        );
        card.row("Tolerance", "+/- bytes around the trigger size")
            .value(&mut s.tolerance, Unit::None, Some("exact"));
    });

    section(ui, accent, "Auto Join", |card| {
        let s = &mut m.auto_join;
        card.row("Start size", "starts holding after it, off = right away")
            .value(&mut s.start_size, Unit::None, Some("off"));
        card.row("Start tolerance", "+/- bytes around the start size")
            .value(&mut s.start_tolerance, Unit::None, Some("exact"));
        card.row("End size", "packet size it unticks at").value(
            &mut s.end_size,
            Unit::None,
            Some("off"),
        );
        card.row("End tolerance", "+/- bytes around the end size")
            .value(&mut s.end_tolerance, Unit::None, Some("exact"));
        card.row("Untick delay", "after the end packet").value(
            &mut s.untick_delay_ms,
            Unit::Millis,
            None,
        );
    });

    section(ui, accent, "30K timed block", |card| {
        card.row("Duration", "blocks this long, then releases")
            .value(&mut m.p30k.timed_block_secs, Unit::Secs, None);
    });

    section(ui, accent, "4th Deploy", |card| {
        let s = &mut m.p30k;
        card.row("First block", "")
            .value(&mut s.deploy_first_secs, Unit::Secs, None);
        card.row("Release", "between the two blocks").value(
            &mut s.deploy_release_secs,
            Unit::Secs,
            None,
        );
        card.row("Second block", "then stops on its own").value(
            &mut s.deploy_second_secs,
            Unit::Secs,
            None,
        );
    });

    section(ui, accent, "Load manipulation", |card| {
        let s = &mut m.load_manipulation;
        card.row("Duration", "how long new packets are delayed")
            .value(&mut s.duration_secs, Unit::Secs, None);
        card.row("Auto on every load", "runs without its bind")
            .toggle(&mut s.auto_every_load);
        card.row("Let keepalives through", "lets the instance resync")
            .toggle(&mut s.keepalives);
        card.note("Each packet arrives 6 s late, also when this ends before that.");
    });

    section(ui, accent, "Swap triggers", |card| {
        let s = &mut m.swap_triggers;
        card.row("Hold 3074 UL", "Shot Sync, on release")
            .toggle(&mut s.hold_3074_ul);
        card.row("Hold 27k UL", "Shot Sync, on release")
            .toggle(&mut s.hold_27k_ul);
        card.row("UL hold", "Shot Sync, around the release").value(
            &mut s.ul_hold_ms,
            Unit::Millis,
            None,
        );
        card.row("Longest hold", "Shot Sync turns off if you do not shoot")
            .value(&mut s.max_hold_secs, Unit::Secs, None);
        card.row("Match size", "7500 packet length, any = all")
            .value(&mut s.match_size, Unit::None, Some("any"));
        card.row_if(s.match_size > 0, "Match tolerance", "+/- bytes around it")
            .value(&mut s.match_tolerance, Unit::None, Some("exact"));
        card.row("Cooldown", "Shot Sync, ignore swaps right after one")
            .value(&mut s.cooldown_ms, Unit::Millis, None);
        card.row("Flush delay", "Drip Flush, after each swap, 0 = 2000 ms")
            .value(&mut s.flush_delay_ms, Unit::Millis, None);
        card.row("Time limit", "minutes until either turns itself off")
            .value(&mut s.time_limit_mins, Unit::None, None);
        card.note(
            "Both arm on their bind (Keybinds > Swap triggers) and fire on an item swap. \
             Shot Sync holds 7500 until your next shot; Drip Flush slows 3074 UL and flushes \
             it on each swap.",
        );
    });

    section(ui, accent, "Dialogue skip", |card| {
        let s = &mut m.dialogue_skip;
        card.row("Dialogue skip", "runs by itself on every load")
            .toggle(&mut s.enabled);
        let hint = match s.trigger {
            DialogueTrigger::Packet => "network marker packet",
            DialogueTrigger::Screen => "screen fades to black",
            DialogueTrigger::Either => "whichever comes first",
        };
        card.row("Trigger", hint).segmented(
            &mut s.trigger,
            &[
                ("Packet", DialogueTrigger::Packet),
                ("Screen", DialogueTrigger::Screen),
                ("Either", DialogueTrigger::Either),
            ],
        );
        let by_packet = s.trigger != DialogueTrigger::Screen;
        let by_screen = s.trigger != DialogueTrigger::Packet;
        card.row_if(
            by_packet,
            "Packet size",
            "30K packet that starts the dialogue",
        )
        .value(&mut s.packet_size, Unit::None, Some("not set"));
        card.row_if(by_packet, "Packet tolerance", "+/- bytes around it")
            .value(&mut s.packet_tolerance, Unit::None, Some("exact"));
        card.row("Load delay", "wait after a load starts before watching")
            .value(&mut s.load_delay_ms, Unit::Millis, None);
        card.row_if(
            by_screen,
            "Black level",
            "brightest colour that is still black, of 255",
        )
        .value(&mut s.black_level, Unit::None, None);
        card.row_if(by_screen, "Black readings", "needed in a row")
            .value(&mut s.black_samples, Unit::None, None);
        card.row("Watch window", "after a load starts")
            .value(&mut s.watch_secs, Unit::Secs, None);
        card.row("Trigger delay", "wait before the swap").value(
            &mut s.trigger_delay_ms,
            Unit::Millis,
            None,
        );
        card.row("Auto focus", "bring Destiny to the front")
            .toggle(&mut s.auto_focus);
        card.row("Focus timeout", "gives up if Destiny is not in front")
            .value(&mut s.focus_timeout_secs, Unit::Secs, None);
        card.note(
            "Runs the Skip profile (Swaps > Skip) when a load's dialogue starts. If Load \
             Manipulation holds the load, watching starts when it lets go.",
        );
    });

    section(ui, accent, "GroundSkate", |card| {
        let s = &mut m.ground_skate;
        card.row("Swap to sword", "press the power weapon key first")
            .toggle(&mut s.swap_to_sword);
        card.row("Swap off sword", "change weapon at the end")
            .toggle(&mut s.swap_off_sword);
        card.row_if(s.swap_off_sword, "Swap off to", "").segmented(
            &mut s.swap_off_to,
            &[("Kinetic", OffSword::Kinetic), ("Energy", OffSword::Energy)],
        );
        card.note("Presses jump, light attack, jump and air dive, with your sword out.");
    });

    section(ui, accent, "Wish Wall", |card| {
        let s = &mut m.wish_wall;
        let names = || (1..).zip(WISHES);
        let chosen = names().find(|(number, _)| *number == s.wish);
        let hint = if chosen.is_some() {
            ""
        } else {
            "choose one first"
        };
        card.row("Wish", hint).wide_picker(
            chosen.map_or("Not chosen", |(_, name)| name),
            &mut s.wish,
            names().map(|(number, name)| (name, number)),
        );
        card.row("Sensitivity", "your mouse sensitivity in Destiny, 1 to 100")
            .value(&mut s.sensitivity, Unit::None, Some("not set"));
        card.row("Speed", "110, 100 or 90 ms per shot")
            .segmented(&mut s.speed, &[("1", 1), ("2", 2), ("3", 3)]);
        card.row("Step on plate", "walks onto the plate and back when done")
            .toggle(&mut s.step_on_plate);
        card.note(
            "Start position: equip Divinity, stand behind the middle of the plate with the wall \
             blank, and aim at the top left symbol. Then press the bind and leave the mouse \
             alone. The bind again, Esc or leaving Destiny stops it. It does not step on the \
             plate if you moved the mouse.",
        );
    });

    section(ui, accent, "75 Damage", |card| {
        recognition_row(card, cx);
        card.note(
            "Only for Duality and Lorentz Driver, both in the energy slot. While it runs it uses \
             7500 and 3074 UL, the mouse and your inventory key (Swaps > Timing).",
        );
        card.note(
            "You can start it with any gun equipped: it equips Duality first. Before it clicks a \
             gun or shoots, it waits up to 2 seconds for you to let go of the left mouse button. \
             If a step fails, it starts again from Duality, and it stops after 5 failures in a \
             row. A failed swap to Lorentz Driver still costs one shot, because it only shows \
             when the inventory opens after the shot.",
        );
        card.note(
            "To recognise the guns, Limiter gets six pictures of them from www.bungie.net the \
             first time you look at this or start 75 Damage, and keeps them. No API key is \
             needed or sent.",
        );
        for gun in Gun::ALL {
            gun_row(card, cx, gun);
        }
        card.note(
            "Your own pictures are optional, for a look that is not recognised. Click Capture, \
             equip that gun in the energy slot in Destiny, open the inventory, move the pointer \
             away from the gun, and press F2. Take it again if you change your resolution or the \
             look of the gun.",
        );
    });

    section(ui, accent, "Destiny's keys", |card| {
        let keys = GameKey::GROUND_SKATE.into_iter().chain(GameKey::WISH_WALL);
        for key in keys {
            game_key_row(card, cx, key);
        }
        if let Some(problem) = &cx.snapshot.destiny_keys.problem {
            card.warning(problem);
        }
        card.note(
            "GroundSkate and Wish Wall press these. They are read from Destiny's own settings, so \
             you only need to set one here if it is missing or wrong. Right-click to go back to \
             Destiny's.",
        );
    });

    let m = &mut cx.settings.modules;
    for port in Port::ALL {
        section(
            ui,
            accent,
            &format!("Size filter {}", port.label()),
            |card| {
                let s = m.size_filters.get_mut(port);
                card.row("Size filter", "delays packets in a size range")
                    .toggle(&mut s.on);
                card.row("Smallest size", "bytes")
                    .value(&mut s.min_size, Unit::None, None);
                card.row("Largest size", "bytes, the filter needs one")
                    .value(&mut s.max_size, Unit::None, Some("not set"));
                card.row("Invert", "delay everything outside the range")
                    .toggle(&mut s.invert);
                card.row("Shortest delay", "each packet waits a random time")
                    .value(&mut s.random_min_ms, Unit::Millis, None);
                card.row("Longest delay", "")
                    .value(&mut s.random_max_ms, Unit::Millis, None);
            },
        );
    }
}

/// Whether the guns are recognised. The first time this is on the screen, the app
/// gets the pictures it needs.
fn recognition_row(card: &mut Card<'_>, cx: &mut Cx<'_>) {
    let mut row = card.row("Duality and Lorentz Driver", "");
    let (hint, color) = match &cx.snapshot.gun_icons {
        GunIcons::Ready => (
            "Recognised automatically",
            cx.accent.readable(cx.accent.main),
        ),
        GunIcons::Missing | GunIcons::Loading => ("Getting their pictures from Bungie", HINT),
        GunIcons::Failed(_) => ("Not recognised yet", WARNING),
    };
    row.long_hint(hint, color);
    let seen = row.ui.is_rect_visible(row.rect);
    if cx.snapshot.gun_icons == GunIcons::Missing && seen && !cx.state.gun_icons_wanted {
        cx.state.gun_icons_wanted = true;
        cx.send(UiCommand::LoadGunIcons);
    }
    if let GunIcons::Failed(why) = &cx.snapshot.gun_icons {
        card.warning(why);
    }
}

/// The user's own picture of a gun with its buttons.
fn gun_row(card: &mut Card<'_>, cx: &mut Cx<'_>, gun: Gun) {
    let picture = cx.snapshot.guns.get(&gun);
    let capture = Capture::Pixel(PixelTarget::GunPicture(gun));
    let capturing = cx.state.capture == Some(capture);
    let mut row = card.row_of(56.0, &format!("Own picture of {}", gun.label()));
    let clear = row.button_if("Remove", picture.is_some()).clicked();
    let label = if capturing { "Press F2..." } else { "Capture" };
    let start = row.button(label).clicked();
    if let Some(picture) = picture {
        let (rect, _) = row.place(vec2(44.0, 44.0));
        let texture = lock(&cx.shared.images).gun(row.ui.ctx(), gun, picture);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        row.ui
            .painter()
            .image(texture.id(), rect, uv, Color32::WHITE);
        row.long_hint("used first", HINT);
    } else {
        row.long_hint("optional", HINT);
    }
    if start {
        cx.toggle_capture(capture);
    }
    if clear {
        cx.send(UiCommand::ClearGunPicture(gun));
    }
}

fn game_key_row(card: &mut Card<'_>, cx: &mut Cx<'_>, key: GameKey) {
    let found = cx.snapshot.destiny_keys.keys.get(&key);
    let own = !cx.settings.game_key(key).is_empty();
    // What Wish Wall presses if Destiny has nothing.
    let fallback = match key {
        GameKey::Shoot => Some("MouseLeft"),
        GameKey::Reload => Some("R"),
        GameKey::Forward => Some("W"),
        GameKey::Back => Some("S"),
        _ => None,
    };
    let display = |name: &str| Chord::new([name]).display();
    let (shown, hint, color) = match (found, fallback) {
        (Some(FoundKey::Key(name)), _) => (display(name), "from Destiny".to_owned(), HINT),
        (Some(FoundKey::Unusable(name)), _) => (
            "Set a key".to_owned(),
            format!("Destiny has \"{name}\", which cannot be pressed for you"),
            WARNING,
        ),
        (None, Some(name)) => (
            display(name),
            "not found in Destiny, this is the usual key".to_owned(),
            HINT,
        ),
        (None, None) => (
            "Not set".to_owned(),
            "not found in Destiny".to_owned(),
            WARNING,
        ),
    };
    let mut row = card.row(key.label(), "");
    bind_field(&mut row, cx, KeyTarget::Game(key), &shown);
    if own {
        row.long_hint("set by you", HINT);
    } else {
        row.long_hint(&hint, color);
    }
}

fn hold_rows(card: &mut Card<'_>, hold: &mut HoldSettings) {
    card.row("Buffering", "hold blocked packets, replay on untick")
        .toggle(&mut hold.buffering);
    card.row("Auto resync", "").toggle(&mut hold.auto_resync);
}
