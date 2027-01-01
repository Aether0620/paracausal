//! Behaviour, appearance, Bungie and backups.

use eframe::egui::Ui;
use limiter_model::{FileTarget, GeneralSettings, ImageFit, ModuleId, UiCommand};

use super::{color_row, file_buttons, Cx};
use crate::overlay::lock;
use crate::theme::{HINT, WARNING};
use crate::widgets::{file_name, section};

/// Where the user gets an API key.
const KEY_PAGE: &str = "https://www.bungie.net/developer";
/// Shown while the lookups are switched on but cannot work.
pub const NO_KEY: &str = "the .env file has no usable BUNGIE_API_KEY";

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    let accent = cx.accent;
    let snapshot = cx.snapshot;
    let g = &mut cx.settings.general;
    let commands = &mut *cx.commands;

    section(ui, accent, "Behaviour", |card| {
        card.row(
            "Background binds",
            "hotkeys work while Destiny is unfocused",
        )
        .toggle(&mut g.background_binds);
    });

    section(ui, accent, "Appearance", |card| {
        let default = GeneralSettings::default();
        let hint = "also on the overlay, unless set there";
        color_row(card, "Accent colour", hint, &mut g.accent, default.accent);
        let hint = if g.background.is_some() {
            "hidden by the image"
        } else {
            "behind the cards of this window"
        };
        color_row(
            card,
            "Background colour",
            hint,
            &mut g.background_color,
            default.background_color,
        );
        let state = image_state(g.background.as_deref(), card.ui, cx.shared);
        let mut row = card.row("Background image", "");
        if file_buttons(
            &mut row,
            commands,
            g.background.is_some(),
            FileTarget::WindowBackground,
        ) {
            g.background = None;
        }
        row.long_hint(&state, HINT);
        card.row_if(g.background.is_some(), "Image fit", "")
            .segmented(
                &mut g.background_fit,
                &[("Layover", ImageFit::Layover), ("Resize", ImageFit::Resize)],
            );

        let sound = g
            .tick_sound
            .as_deref()
            .map_or("none, takes a WAV or MP3 file", file_name)
            .to_owned();
        let mut row = card.row("Tick sound", "");
        if file_buttons(
            &mut row,
            commands,
            g.tick_sound.is_some(),
            FileTarget::TickSound,
        ) {
            g.tick_sound = None;
        }
        row.long_hint(&sound, HINT);
        let has_sound = g.tick_sound.is_some();
        let mut volume = g.volume as f32;
        let shown = format!("{}%", g.volume);
        card.row_if(has_sound, "Volume", "").slider(
            &mut volume,
            0.0..=100.0,
            (176.0, 76.0),
            &shown,
        );
        g.volume = volume.round() as u32;

        let module = &mut cx.state.icon_module;
        let icon = g.badge_icons.0.get(module).cloned();
        let mut row = card.row("Badge icon", "");
        if file_buttons(
            &mut row,
            commands,
            icon.is_some(),
            FileTarget::BadgeIcon(*module),
        ) {
            g.badge_icons.0.remove(module);
        }
        row.picker(
            module.label(),
            module,
            ModuleId::ALL.iter().map(|m| (m.label(), *m)),
        );
        let hint = icon.as_deref().map_or("custom image per module", file_name);
        row.long_hint(hint, HINT);
    });

    section(ui, accent, "Bungie", |card| {
        let mut row = card.row("Bungie lookups", "");
        row.toggle(&mut g.bungie_lookups);
        let on = g.bungie_lookups;
        let no_key = on && !snapshot.bungie_key;
        let (state, color) = match on {
            _ if no_key => (NO_KEY, WARNING),
            true => (snapshot.bungie.status.label(), HINT),
            false => ("activity, fireteam and recent runs on the Home page", HINT),
        };
        row.long_hint(state, color);
        let mut row = card.row_if(on, "Bungie name", "with its number, like Name#1234");
        let name = g.bungie_name.clone();
        let shown = if name.is_empty() { "not set" } else { &name };
        if let Some(name) = row.text_field(200.0, shown, &name) {
            g.bungie_name = name.trim().to_owned();
        }
        if no_key {
            let mut row = card.row("Get a key", "");
            if row.button("Copy link").clicked() {
                row.ui.ctx().copy_text(KEY_PAGE.to_owned());
            }
            row.long_hint(KEY_PAGE, HINT);
            card.warning(
                "Put the line BUNGIE_API_KEY=your key into a file named .env beside \
                 paracausal.exe, and start the app again.",
            );
        }
        card.note(
            "Optional. While this is on, the app asks bungie.net, and only looks things up. While \
             it is off, it looks nothing up. The key comes from the file .env beside \
             paracausal.exe, which is read when the app starts.",
        );
    });

    section(ui, accent, "Backups", |card| {
        let mut row = card.row("Config backup", "a copy of every setting");
        if row.button("Create").clicked() {
            commands.push(UiCommand::CreateBackup);
        }
        if row.button("Folder").clicked() {
            commands.push(UiCommand::OpenBackupsFolder);
        }
        for name in snapshot.backups.iter().take(5) {
            let mut row = card.row(name, "");
            if row.button("Restore").clicked() {
                commands.push(UiCommand::RestoreBackup(name.clone()));
            }
        }
    });
}

fn image_state(path: Option<&str>, ui: &Ui, shared: &crate::overlay::Shared) -> String {
    let Some(path) = path else {
        return "none".to_owned();
    };
    match lock(&shared.images).get(ui.ctx(), path) {
        Ok(_) => "image set".to_owned(),
        Err(error) => error,
    }
}
