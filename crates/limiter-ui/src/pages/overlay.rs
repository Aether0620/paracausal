//! Overlay widgets and their look.

use std::sync::atomic::Ordering;

use eframe::egui::Ui;
use limiter_model::{BadgePosition, OverlaySettings, WidgetId};

use super::Cx;
use crate::overlay::{overlay_viewport, why_hidden};
use crate::theme::{HINT, KNOB_OFF};
use crate::widgets::{color_popup, section};

/// Slider edges of standard rows: the track runs from x=256 to x=638.
const EDGES: (f32, f32) = (176.0, 76.0);

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    let accent = cx.accent;
    let hidden = why_hidden(cx.settings, cx.snapshot);
    let general = &mut cx.settings.general;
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
        let hint = if general.first_input_timer {
            "starts on your first input"
        } else {
            "timer is off in General"
        };
        card.row("First input timer", hint)
            .toggle(&mut o.first_input_timer.enabled);
        let hint = if general.run_timer {
            "with your personal best"
        } else {
            "timer is off in General"
        };
        card.row("Run timer", hint).toggle(&mut o.run_timer.enabled);
        card.row("Key display", "keys you press, for clips")
            .toggle(&mut o.key_display.enabled);
        card.row("Macro status", "swaps and running macros")
            .toggle(&mut o.macro_status.enabled);
        card.row("Notifications", "short messages from the app")
            .toggle(&mut o.notifications.enabled);
        let editing = cx.shared.is_editing();
        let label = if editing { "Done" } else { "Edit positions" };
        let mut row = card.row("Positions", "drag widgets where you want them");
        if row.button(label).clicked() {
            cx.shared.editing.store(!editing, Ordering::Relaxed);
            row.ui.ctx().request_repaint_of(overlay_viewport());
        }
    });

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
        let shown = percent(o.badges.scale);
        card.row("Size", "")
            .slider(&mut o.badges.scale, 0.5..=2.0, EDGES, &shown);
    });

    section(ui, accent, "Widget look", |card| {
        let chosen = &mut cx.state.look_widget;
        card.row("Widget", "to resize or fade").picker(
            chosen.label(),
            chosen,
            WidgetId::ALL.into_iter().map(|w| (w.label(), w)),
        );
        let widget = o.widget_mut(*chosen);
        let shown = percent(widget.scale);
        card.row("Widget size", "")
            .slider(&mut widget.scale, 0.5..=2.0, EDGES, &shown);
        let shown = percent(widget.opacity);
        card.row("Widget opacity", "")
            .slider(&mut widget.opacity, 0.1..=1.0, EDGES, &shown);
        let default = OverlaySettings::default().widget(*chosen).clone();
        let mut row = card.row("Default look", "position, size and opacity");
        if row.button("Reset").clicked() {
            let enabled = widget.enabled;
            *widget = default;
            widget.enabled = enabled;
        }
    });

    section(ui, accent, "Look", |card| {
        let shown = percent(o.background_opacity);
        card.row("Background opacity", "").slider(
            &mut o.background_opacity,
            0.0..=1.0,
            EDGES,
            &shown,
        );
        card.row("App icon", "top-left corner")
            .toggle(&mut o.app_icon);
        let mut row = card.row("Accent colour", "also tints the app");
        let hex = general.accent.to_string();
        if let Some(text) = row.text_field(84.0, &hex, &hex) {
            if let Some(accent) = limiter_model::Rgb::parse(&text) {
                general.accent = accent;
            }
        }
        let pick = row.button("Pick");
        color_popup(&pick, &mut general.accent);
    });

    section(ui, accent, "Visibility", |card| {
        card.row("Always visible", "show while Destiny is not in front")
            .toggle(&mut o.always_visible);
        card.row("Hide from recordings", "screenshots and streams too")
            .toggle(&mut o.hide_from_recordings);
        card.note("The overlay also stays up while Game Pause is on.");
    });
}

fn percent(value: f32) -> String {
    format!("{:.0}%", value * 100.0)
}
