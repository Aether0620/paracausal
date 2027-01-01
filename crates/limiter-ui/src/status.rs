//! What the app needs to work, as chips on the title bar.

use eframe::egui::{
    pos2, vec2, Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui,
};
use limiter_model::{AppSnapshot, DriverState};

use crate::icons::Icon;
use crate::theme::*;
use crate::widgets::click_area;

const HEIGHT: f32 = 20.0;
const GAP: f32 = 6.0;
const NO_ADMIN: &str = "Limiter does not run as administrator, so nothing can be captured. \
                        Close it and start it again, and choose Yes when Windows asks.";

const PAUSED: &str =
    "Traffic handling is paused, so nothing can be blocked. Turn that off on the Log \
                      page.";

struct Chip {
    label: String,
    dot: Color32,
    /// Something is wrong.
    bad: bool,
    tip: String,
}

fn chips(snapshot: &AppSnapshot, accent: Accent) -> [Chip; 3] {
    let chip = |label: &str, dot, bad, tip: &str| Chip {
        label: label.to_owned(),
        dot,
        bad,
        tip: tip.to_owned(),
    };
    let on = accent.main;
    [
        match &snapshot.driver {
            _ if snapshot.traffic_paused => chip("Traffic paused", WARNING, true, PAUSED),
            DriverState::Running => chip(
                "Driver",
                on,
                false,
                "The packet driver captures the game's traffic.",
            ),
            DriverState::Stopped => chip(
                "Driver off",
                KNOB_OFF,
                false,
                "The packet driver is stopped. Nothing is captured.",
            ),
            DriverState::Failed(reason) => {
                let tip = format!("The packet driver failed: {reason}");
                chip("Driver failed", WARNING, true, &tip)
            }
        },
        if snapshot.admin {
            chip("Admin", on, false, "Limiter runs as administrator.")
        } else {
            chip("No admin", WARNING, true, NO_ADMIN)
        },
        match (snapshot.game.running, snapshot.game.focused) {
            (true, true) => chip("Destiny", on, false, "Destiny 2 is in front."),
            (true, false) => chip(
                "Destiny",
                KNOB_OFF,
                false,
                "Destiny 2 runs in the background.",
            ),
            (false, _) => chip("Destiny off", KNOB_OFF, false, "Destiny 2 is not running."),
        },
    ]
}

/// What keeps the app from working, in full. Empty if nothing does.
pub fn problems(snapshot: &AppSnapshot) -> Vec<String> {
    let mut problems = Vec::new();
    if !snapshot.admin {
        problems.push(NO_ADMIN.to_owned());
    }
    if snapshot.traffic_paused {
        problems.push(PAUSED.to_owned());
    }
    if let DriverState::Failed(reason) = &snapshot.driver {
        problems.push(format!("The packet driver failed: {reason}"));
    }
    problems
}

/// Paints a chip that ends at `right`. Returns its rect. `extra` is room at its
/// right end.
fn paint(ui: &Ui, chip: &Chip, right: f32, y: f32, extra: f32) -> Rect {
    let color = if chip.bad { WARNING } else { VALUE };
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(chip.label.clone(), ui_font(11.0), color);
    let width = 18.0 + galley.size().x + 9.0 + extra;
    let rect = Rect::from_min_size(pos2(right - width, y - HEIGHT / 2.0), vec2(width, HEIGHT));
    let radius = CornerRadius::same(10);
    // Filled, since the user can choose what is behind the title bar.
    painter.rect_filled(rect, radius, CARD);
    let border = if chip.bad { WARNING } else { DIVIDER };
    painter.rect_stroke(rect, radius, Stroke::new(1.0, border), StrokeKind::Inside);
    painter.circle_filled(rect.left_center() + vec2(10.0, 0.0), 3.0, chip.dot);
    let at = Align2::LEFT_CENTER.anchor_size(rect.left_center() + vec2(18.0, 0.0), galley.size());
    painter.galley(at.min, galley, color);
    rect
}

/// Shows the chips, the last one ending at `right`. True if the user wants to
/// stop the swap.
pub fn show(ui: &Ui, snapshot: &AppSnapshot, accent: Accent, mut right: f32, y: f32) -> bool {
    for (i, chip) in chips(snapshot, accent).iter().enumerate().rev() {
        let rect = paint(ui, chip, right, y, 0.0);
        // Only looks at the pointer, so that the window can be dragged by it.
        let id = ui.scope_id().with(("status", i));
        ui.interact(rect, id, Sense::hover())
            .on_hover_text(&chip.tip);
        right = rect.left() - GAP;
    }
    let Some(swap) = snapshot.swap else {
        return false;
    };
    let done = swap
        .total
        .map_or_else(|| swap.done.to_string(), |t| format!("{}/{t}", swap.done));
    let name = crate::pages::swap_profile_name(swap.profile);
    let chip = Chip {
        label: format!("Swap {done}"),
        dot: accent.main,
        bad: false,
        tip: format!("{name} is running."),
    };
    let rect = paint(ui, &chip, right, y, 13.0);
    let stop = rect.with_min_x(rect.right() - 22.0);
    ui.interact(rect, ui.scope_id().with("swap"), Sense::hover())
        .on_hover_text(&chip.tip);
    let response = click_area(ui, ui.scope_id().with("stop swap"), stop, true);
    let color = if response.hovered() { TEXT } else { SEGMENT };
    Icon::Close.paint(ui.painter(), stop.center() - vec2(1.0, 0.0), 0.6, color);
    response.on_hover_text("Stop the swap").clicked()
}
