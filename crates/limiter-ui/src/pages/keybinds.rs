//! Hotkeys, in one or more profiles.

use eframe::egui::{pos2, vec2, Rect, Ui};
use limiter_model::{
    BindAction, KeyTarget, KeybindProfile, ModuleId, UiCommand, MAX_KEYBIND_PROFILES,
};

use super::{bind_field, Cx, DAMAGE_75_WARNING};
use crate::icons::Icon;
use crate::search;
use crate::theme::*;
use crate::widgets::{
    accent_button_at, button_at, click_area, fixed_row, header, is_editing, name_field_at, scroll,
    start_name_edit, CARD_RADIUS,
};

const ROW: f32 = 38.0;

#[derive(Default)]
pub struct State {
    /// Profile whose x was clicked once.
    confirm_delete: Option<usize>,
}

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    tabs(ui, cx);
    let card = cx.at(80.0, 98.0, 640.0, 668.0);
    ui.painter().rect_filled(card, CARD_RADIUS, CARD);
    let view = card.shrink2(vec2(0.0, 8.0));
    let accent = cx.accent;
    scroll(ui, accent, "keybinds", view, cx.origin.x + 726.0, |ui| {
        for (title, actions) in BindAction::sections() {
            let (_, head) = ui.allocate_space(vec2(ui.available_width(), 38.0));
            header(
                ui.painter(),
                pos2(head.left() + 14.0, head.top() + 24.0),
                title,
                HINT,
            );
            search::mark_section(ui, title, head);
            for (i, action) in actions.into_iter().enumerate() {
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
                if action == BindAction::Module(ModuleId::Damage75) {
                    warning(ui, DAMAGE_75_WARNING);
                }
                if !ui.is_rect_visible(rect) {
                    search::mark(ui, action.label(), rect);
                    continue;
                }
                let is_timer = matches!(
                    action,
                    BindAction::ArmTimer | BindAction::PauseTimer | BindAction::ResetTimer
                );
                let enabled = !is_timer || cx.settings.overlay.first_input_timer.enabled;
                let hint = if enabled { "" } else { "timer off in Overlay" };
                let mut row = fixed_row(ui, accent, rect, i > 0, action.label(), hint, enabled);
                bind_field(&mut row, cx, KeyTarget::Bind(action), "No keybind");
            }
        }
        ui.add_space(8.0);
    });
}

/// Belongs to the row above it.
fn warning(ui: &mut Ui, text: &str) {
    let width = ui.available_width() - 28.0;
    let painter = ui.painter();
    let galley = painter.layout(text.to_owned(), ui_font(11.0), WARNING, width);
    let size = vec2(ui.available_width(), galley.size().y + 10.0);
    let (_, rect) = ui.allocate_space(size);
    if ui.is_rect_visible(rect) {
        let at = rect.min + vec2(14.0, 0.0);
        ui.painter().galley(at, galley, WARNING);
    }
}

fn tabs(ui: &mut Ui, cx: &mut Cx<'_>) {
    let mut x = 76.0;
    let count = cx.settings.keybinds.profiles.len();
    // Eight tabs must fit in the content width.
    let width = (92.0_f32).min(612.0 / count as f32 - 6.0);
    let mut delete = None;
    search::mark(ui, "Keybind profiles", cx.at(76.0, 62.0, 646.0, 30.0));
    for index in 0..count {
        let rect = cx.at(x, 64.0, width, 26.0);
        x += width + 6.0;
        let id = ui.scope_id().with(("keybind profile", index));
        let edit_id = id.with("name");
        let active = cx.settings.keybinds.active == index;
        if active && is_editing(ui, edit_id) {
            let name = cx.settings.keybinds.profiles[index].name.clone();
            if let Some(name) = name_field_at(ui, edit_id, rect, &name) {
                let name: String = name.trim().chars().take(24).collect();
                if !name.is_empty() {
                    cx.settings.keybinds.profiles[index].name = name;
                }
            }
            continue;
        }
        let confirming = cx.state.keybinds.confirm_delete == Some(index);
        let name = if confirming {
            "Delete?".to_owned()
        } else {
            shorten(&cx.settings.keybinds.profiles[index].name, width)
        };
        let response = if active {
            accent_button_at(ui, id, rect, &name, cx.accent)
        } else {
            button_at(ui, id, rect, &name, true)
        };
        if response.double_clicked() {
            start_name_edit(ui, edit_id, &cx.settings.keybinds.profiles[index].name);
        } else if response.clicked() && !active {
            cx.settings.keybinds.active = index;
            // A capture belongs to the profile it was started in.
            if cx.state.capture.take().is_some() {
                cx.send(UiCommand::CancelCapture);
            }
        }
        if active {
            let close =
                Rect::from_center_size(rect.right_center() - vec2(9.0, 0.0), vec2(16.0, 20.0));
            let can_delete = count > 1;
            let x_response = click_area(ui, id.with("x"), close, can_delete);
            let strength = if x_response.hovered() && can_delete {
                1.0
            } else {
                0.45
            };
            let color = cx.accent.on_main.gamma_multiply(strength);
            Icon::Close.paint(ui.painter(), close.center(), 0.6, color);
            if x_response.clicked() {
                if confirming {
                    delete = Some(index);
                } else {
                    cx.state.keybinds.confirm_delete = Some(index);
                }
            } else if confirming && !response.contains_pointer() && !x_response.contains_pointer() {
                cx.state.keybinds.confirm_delete = None;
            }
        }
        response.on_hover_text("Double-click to rename");
    }
    if let Some(index) = delete {
        let keybinds = &mut cx.settings.keybinds;
        keybinds.profiles.remove(index);
        keybinds.active = index.saturating_sub(1);
        cx.state.keybinds.confirm_delete = None;
    }
    if count < MAX_KEYBIND_PROFILES {
        let rect = cx.at(x, 64.0, 26.0, 26.0);
        let add = button_at(ui, ui.scope_id().with("add profile"), rect, "+", true);
        if add.on_hover_text("New profile").clicked() {
            let keybinds = &mut cx.settings.keybinds;
            keybinds.profiles.push(KeybindProfile {
                name: format!("Profile {}", count + 1),
                ..Default::default()
            });
            keybinds.active = count;
        }
    }
}

/// Cuts a tab name to roughly what fits next to the x.
fn shorten(name: &str, width: f32) -> String {
    let fits = ((width - 26.0) / 6.0).max(1.0) as usize;
    if name.chars().count() <= fits {
        name.to_owned()
    } else {
        name.chars().take(fits).chain(['…']).collect()
    }
}
