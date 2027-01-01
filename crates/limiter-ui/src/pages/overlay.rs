//! Overlay widgets and their look.

use std::sync::atomic::Ordering;

use eframe::egui::Ui;
use limiter_model::{
    BadgePosition, InputLayout, InputsSettings, OverlaySettings, Rgb, UiCommand, WidgetId,
    MAX_LABEL_CHARS, PAD_SENSITIVITY, WIDGET_SCALE,
};

use super::{color_row, own_color_row, Cx};
use crate::overlay::why_hidden;
use crate::theme::{stands_out, HINT, KNOB_OFF};
use crate::widgets::{clock_tenths, section, Card};

/// Slider edges of standard rows: the track runs from x=256 to x=638.
const EDGES: (f32, f32) = (176.0, 76.0);
const SIZES: std::ops::RangeInclusive<f32> = WIDGET_SCALE.0..=WIDGET_SCALE.1;

/// `hint`, or a warning if the highlights cannot be seen on the background.
fn color_hint(highlight: Rgb, background: Rgb, hint: &'static str) -> &'static str {
    if stands_out(highlight, background) {
        hint
    } else {
        "hard to see on this background"
    }
}

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    let accent = cx.accent;
    let hidden = why_hidden(cx.settings, cx.snapshot);
    let app_accent = cx.settings.general.accent;
    let best = cx.snapshot.run_best;
    let commands = &mut *cx.commands;
    let o = &mut cx.settings.overlay;

    section(ui, accent, "Widgets", |card| {
        let mut row = card.row("Overlay", "");
        if let Some(reason) = hidden {
            row.status("hidden now", KNOB_OFF);
            row.long_hint(reason, HINT);
        } else {
            row.status("showing", accent.main);
        }
        card.row("Activity timer", "time in the current activity")
            .toggle(&mut o.activity_timer.enabled);
        card.row("Net monitor", "live 3074 / 27K / 30K rates")
            .toggle(&mut o.net_monitor.enabled);
        card.row("First input timer", "arm it with its bind")
            .toggle(&mut o.first_input_timer.enabled);
        card.row("Run timer", "starts on each new instance")
            .toggle(&mut o.run_timer.enabled);
        if o.run_timer.enabled {
            let mut row = card.row("Personal best", "");
            if row.button_if("Clear", best.is_some()).clicked() {
                commands.push(UiCommand::ClearPersonalBest);
            }
            if row.button("Finish").clicked() {
                commands.push(UiCommand::FinishRun);
            }
            if row.button("Restart").clicked() {
                commands.push(UiCommand::RestartRun);
            }
            let best = best.map_or_else(|| "none yet".to_owned(), clock_tenths);
            row.long_hint(&best, HINT);
        }
        card.row("Inputs", "keys and mouse you use, for clips")
            .toggle(&mut o.key_display.enabled);
        card.row("Now playing", "the track in Spotify")
            .toggle(&mut o.now_playing.enabled);
        card.row("Macro status", "swaps and running macros")
            .toggle(&mut o.macro_status.enabled);
        card.row("Notifications", "short messages from the app")
            .toggle(&mut o.notifications.enabled);
        let editing = cx.shared.is_editing();
        let label = if editing { "Done" } else { "Edit positions" };
        let mut row = card.row("Positions", "drag widgets where you want them");
        if row.button(label).clicked() {
            cx.shared.editing.store(!editing, Ordering::Relaxed);
            row.ui.ctx().request_repaint();
        }
        card.note("A timer that is on also runs while the overlay is hidden.");
    });

    if o.key_display.enabled {
        section(ui, accent, "Inputs", |card| {
            inputs_rows(card, &mut o.inputs, &mut cx.state.label_key);
        });
    }

    if o.now_playing.enabled {
        section(ui, accent, "Now playing", |card| {
            card.row("Cover", "").toggle(&mut o.now_playing_cover);
            card.row("Progress bar", "")
                .toggle(&mut o.now_playing_progress);
            card.row("Hide while paused", "")
                .toggle(&mut o.now_playing_hide_paused);
        });
    }

    section(ui, accent, "Module badges", |card| {
        card.row("Module badges", "").toggle(&mut o.badges.enabled);
        card.row("Position", "set with Edit positions").segmented(
            &mut o.badge_position,
            &[
                ("Default", BadgePosition::Default),
                ("Custom", BadgePosition::Custom),
            ],
        );
        let default_position = o.badge_position == BadgePosition::Default;
        let hint = if default_position {
            "dimmed while off"
        } else {
            "custom position shows active only"
        };
        card.row_if(default_position, "Show inactive modules", hint)
            .toggle(&mut o.show_inactive);
        card.row("Icons", "off = port numbers")
            .toggle(&mut o.badge_icons);
        card.row("Direction arrows", "upload / download")
            .toggle(&mut o.direction_arrows);
        card.row("Active time", "seconds in each badge")
            .toggle(&mut o.active_time);
    });

    section(ui, accent, "Widget look", |card| {
        let chosen = &mut cx.state.look_widget;
        card.row("Widget", "to change").picker(
            chosen.label(),
            chosen,
            WidgetId::ALL.into_iter().map(|w| (w.label(), w)),
        );
        let (highlight, background) = (o.color.unwrap_or(app_accent), o.background_color);
        let widget = o.widget_mut(*chosen);
        let shown = percent(widget.scale);
        card.row("Widget size", "")
            .slider(&mut widget.scale, SIZES, EDGES, &shown);
        let shown = percent(widget.opacity);
        card.row("Widget opacity", "")
            .slider(&mut widget.opacity, 0.1..=1.0, EDGES, &shown);
        let hint = color_hint(
            widget.color.unwrap_or(highlight),
            widget.background_color.unwrap_or(background),
            "only this widget",
        );
        own_color_row(card, "Widget colour", hint, &mut widget.color, highlight);
        own_color_row(
            card,
            "Widget background",
            "only this widget",
            &mut widget.background_color,
            background,
        );
        let default = OverlaySettings::default().widget(*chosen).clone();
        let mut row = card.row("Default look", "position, size, opacity and colours");
        if row.button("Reset").clicked() {
            let enabled = widget.enabled;
            *widget = default;
            widget.enabled = enabled;
        }
    });

    section(ui, accent, "Look", |card| {
        let shown = o.color.unwrap_or(app_accent);
        let hint = color_hint(shown, o.background_color, "texts, icons and times");
        own_color_row(card, "Overlay colour", hint, &mut o.color, app_accent);
        color_row(
            card,
            "Overlay background",
            "behind every widget",
            &mut o.background_color,
            OverlaySettings::default().background_color,
        );
        let shown = percent(o.background_opacity);
        card.row("Background opacity", "").slider(
            &mut o.background_opacity,
            0.0..=1.0,
            EDGES,
            &shown,
        );
        card.row("App icon", "top-left corner")
            .toggle(&mut o.app_icon);
        card.note(
            "Sizes follow the resolution of the game. A colour you choose here or for a widget is \
             used as it is, also for its texts. Until then, icons have the accent colour from \
             General > Appearance and texts are white, or dark on a light background.",
        );
    });

    section(ui, accent, "Visibility", |card| {
        card.row("Always visible", "show while Destiny is not in front")
            .toggle(&mut o.always_visible);
        card.row("Hide from recordings", "screenshots and streams too")
            .toggle(&mut o.hide_from_recordings);
        card.note("The overlay also stays up while Game Pause is on.");
    });
}

fn inputs_rows(card: &mut Card<'_>, s: &mut InputsSettings, chosen: &mut &'static str) {
    card.row("Layout", "").picker(
        s.layout.label(),
        &mut s.layout,
        InputLayout::ALL.into_iter().map(|l| (l.label(), l)),
    );
    let layout = s.layout.data();
    if layout.is_some_and(|layout| layout.mouse.is_some()) {
        card.row("Mouse pad", "shows the movement")
            .toggle(&mut s.mouse_pad);
        card.row("Wheel", "").toggle(&mut s.wheel);
        if s.mouse_pad {
            let shown = format!("x{:.1}", s.pad_sensitivity);
            let range = PAD_SENSITIVITY.0..=PAD_SENSITIVITY.1;
            card.row("Pad sensitivity", "")
                .slider(&mut s.pad_sensitivity, range, EDGES, &shown);
        }
        card.note(
            "The mouse pad redraws the overlay while the mouse moves, so it costs more than the \
             other widgets.",
        );
    }
    card.row("Transitions", "short fades")
        .toggle(&mut s.transitions);

    // The pressed keys can be any, so all keys are offered for them.
    let all = layout.or_else(|| InputLayout::Full.data());
    let keys = all.into_iter().flat_map(|layout| {
        let buttons = layout.mouse.iter().flat_map(|m| &m.buttons);
        layout.keys.iter().chain(buttons).map(|k| (k.key, k.key))
    });
    card.row("Key to rename", "own label")
        .picker(chosen, chosen, keys);
    let own = s.labels.0.get(*chosen).cloned().unwrap_or_default();
    let shown = if own.is_empty() { "as usual" } else { &own };
    let mut row = card.row("Its label", "empty = as usual");
    if let Some(label) = row.text_field(120.0, shown, &own) {
        let label: String = label.trim().chars().take(MAX_LABEL_CHARS).collect();
        if label.is_empty() {
            s.labels.0.remove(*chosen);
        } else {
            s.labels.0.insert((*chosen).to_owned(), label);
        }
    }
}

fn percent(value: f32) -> String {
    format!("{:.0}%", value * 100.0)
}
