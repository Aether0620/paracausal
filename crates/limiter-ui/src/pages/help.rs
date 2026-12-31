//! What each module does.

use eframe::egui::Ui;
use limiter_model::ModuleGroup;

use super::Cx;
use crate::widgets::section;

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    let accent = cx.accent;
    section(ui, accent, "Basics", |card| {
        card.note(
            "Turn modules on and off on the Home page or with their keybinds. The Modules page \
             has their options. Keybinds only work while Destiny is in front, unless Background \
             binds is on in General.",
        );
        card.note(
            "The eye button at the bottom left shows or hides the overlay. Move its widgets with \
             Overlay > Edit positions.",
        );
        card.note(
            "A loadout swap only clicks once it has seen the loadout page. If the page does not \
             appear within about 3 seconds, nothing is clicked and the ports are released. The \
             Swaps page then says why.",
        );
    });
    for group in ModuleGroup::ALL {
        section(ui, accent, group.label(), |card| {
            for module in group.modules() {
                card.help_row(module.label(), module.info().help);
            }
        });
    }
}
