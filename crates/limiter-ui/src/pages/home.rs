//! Status, live rates and a button for every module.

use std::time::{Duration, Instant};

use eframe::egui::{vec2, Align2, Rect, Ui};
use limiter_model::{
    Chord, DriverState, KeyTarget, ModuleGroup, ModuleId, ModuleKind, Port, UiCommand,
};

use super::{instance, swap_profile_name, Cx};
use crate::icons::{direction_arrows, Icon};
use crate::theme::*;
use crate::widgets::{bytes, click_area, clock, section, text, text_elided, Card};

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    let snapshot = cx.snapshot;
    let accent = cx.accent;

    section(ui, accent, "Status", |card| {
        let (label, dot, hint) = match &snapshot.driver {
            DriverState::Running => ("running", accent.main, "captures the game's traffic"),
            DriverState::Stopped => ("stopped", DOT_OFF, "nothing is captured"),
            DriverState::Failed(reason) => ("failed", WARNING, reason.as_str()),
        };
        let mut row = card.row("Packet driver", "");
        row.status(label, dot);
        row.long_hint(hint, HINT);

        let mut row = card.row("Administrator", "");
        if snapshot.admin {
            row.status("yes", accent.main);
        } else {
            if row.button("Restart").clicked() {
                cx.commands.push(UiCommand::RestartAsAdmin);
            }
            row.long_hint("needed by the packet driver", WARNING);
        }

        let mut row = card.row("Destiny 2", "");
        match (snapshot.game.running, snapshot.game.focused) {
            (true, true) => row.status("in front", accent.main),
            (true, false) => row.status("in background", KNOB_OFF),
            (false, _) => row.status("not running", DOT_OFF),
        }

        if let Some(swap) = snapshot.swap {
            let mut row = card.row("Swapping", &swap_profile_name(swap.profile));
            if row.button("Stop").clicked() {
                cx.commands.push(UiCommand::StopSwap);
            }
            let done = swap
                .total
                .map_or_else(|| swap.done.to_string(), |t| format!("{} / {t}", swap.done));
            row.status(&done, accent.main);
        }
    });

    section(ui, accent, "Live traffic", |card| rates(card, cx));
    instance::show(ui, cx);

    for group in ModuleGroup::ALL {
        section(ui, accent, group.label(), |card| {
            tiles(card, cx, &group.modules().collect::<Vec<_>>());
        });
    }

    // The tiles show whole seconds.
    if snapshot.modules.values().any(|m| m.is_active()) {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}

fn rates(card: &mut Card<'_>, cx: &Cx<'_>) {
    let rect = card.space(66.0);
    let width = rect.width() / Port::ALL.len() as f32;
    let painter = card.ui.painter();
    for (i, port) in Port::ALL.into_iter().enumerate() {
        let left = rect.min + vec2(width * i as f32 + 14.0, 0.0);
        let rate = cx.snapshot.rate(port);
        text(
            painter,
            left + vec2(0.0, 33.0),
            Align2::LEFT_CENTER,
            port.label(),
            semibold(13.0),
            TEXT,
        );
        for (icon, value, y) in [
            (Icon::ArrowDown, rate.download, 23.0),
            (Icon::ArrowUp, rate.upload, 43.0),
        ] {
            let on = value > 0.0;
            let color = if on { cx.accent.main } else { DOT_OFF };
            icon.paint(painter, left + vec2(48.0, y), 0.8, color);
            text(
                painter,
                left + vec2(58.0, y),
                Align2::LEFT_CENTER,
                &format!("{}/s", bytes(f64::from(value))),
                mono(11.5),
                if on { VALUE } else { HINT },
            );
        }
    }
}

fn tiles(card: &mut Card<'_>, cx: &mut Cx<'_>, modules: &[ModuleId]) {
    const COLUMNS: usize = 3;
    const HEIGHT: f32 = 44.0;
    const GAP: f32 = 8.0;
    let rows = modules.len().div_ceil(COLUMNS) as f32;
    let area = card
        .space(rows * (HEIGHT + GAP) - GAP + 24.0)
        .shrink2(vec2(12.0, 12.0));
    let width = (area.width() - GAP * (COLUMNS - 1) as f32) / COLUMNS as f32;
    let now = Instant::now();
    for (i, &module) in modules.iter().enumerate() {
        let (column, row) = ((i % COLUMNS) as f32, (i / COLUMNS) as f32);
        let rect = Rect::from_min_size(
            area.min + vec2(column * (width + GAP), row * (HEIGHT + GAP)),
            vec2(width, HEIGHT),
        );
        let info = module.info();
        let state = cx.snapshot.module(module);
        let on = state.is_active();
        let ui = &*card.ui;
        let response = click_area(ui, ui.scope_id().with(module), rect, true);
        let painter = ui.painter();
        let fill = match (on, response.hovered()) {
            (true, _) => FIELD,
            (false, true) => TILE,
            (false, false) => SLOT_OFF,
        };
        painter.rect_filled(rect, 8.0, fill);
        let middle = rect.left_center();
        let one_shot = info.kind == ModuleKind::OneShot;
        if one_shot {
            Icon::Play.paint(painter, middle + vec2(16.0, 0.0), 0.65, ICON);
        } else {
            let dot = if on { cx.accent.main } else { DOT_OFF };
            painter.circle_filled(middle + vec2(16.0, 0.0), 3.0, dot);
        }
        let label = text(
            painter,
            middle + vec2(29.0, -8.0),
            Align2::LEFT_CENTER,
            info.label,
            ui_font(12.5),
            if on { TEXT } else { VALUE },
        );
        for (n, arrow) in direction_arrows(info.direction).iter().enumerate() {
            let x = label.right() + 9.0 + 9.0 * n as f32;
            let color = if on { cx.accent.main } else { DOT_OFF };
            arrow.paint(
                painter,
                eframe::egui::pos2(x, label.center().y + 0.5),
                0.7,
                color,
            );
        }
        let target = KeyTarget::Bind(limiter_model::BindAction::Module(module));
        let bind = cx.settings.chord(target).map(Chord::display);
        text_elided(
            painter,
            middle + vec2(29.0, 9.0),
            width - 80.0,
            bind.as_deref().unwrap_or("No keybind"),
            mono(10.5),
            HINT,
        );
        if let Some(since) = state.active_since {
            text(
                painter,
                rect.right_center() + vec2(-12.0, -8.0),
                Align2::RIGHT_CENTER,
                &clock(now.saturating_duration_since(since)),
                mono(11.5),
                cx.accent.main,
            );
            if state.held_packets > 0 {
                text(
                    painter,
                    rect.right_center() + vec2(-12.0, 9.0),
                    Align2::RIGHT_CENTER,
                    &format!("{} held", state.held_packets),
                    mono(10.5),
                    HINT,
                );
            }
        }
        if response.on_hover_text(info.help).clicked() {
            cx.activate(module);
        }
    }
}
