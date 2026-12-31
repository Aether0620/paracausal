//! Timers, behaviour, appearance, Bungie, scripts and backups.

use eframe::egui::Ui;
use limiter_model::{
    FileTarget, GeneralSettings, ImageFit, ModuleId, Rgb, Secret, TimerAction, TimerId, UiCommand,
};

use super::{file_buttons, instance::KEY_PAGE, Cx, Page};
use crate::overlay::lock;
use crate::widgets::{color_popup, file_name, section, Card};

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    let accent = cx.accent;
    let snapshot = cx.snapshot;
    let g = &mut cx.settings.general;
    let commands = &mut *cx.commands;

    section(ui, accent, "Timers", |card| {
        card.row("First input timer", "Arm / Pause / Reset binds")
            .toggle(&mut g.first_input_timer);
        card.row("Run timer", "starts on each new instance")
            .toggle(&mut g.run_timer);
        if g.run_timer {
            let mut row = card.row("Personal best", "");
            if row
                .button_if("Clear", snapshot.run_best.is_some())
                .clicked()
            {
                commands.push(UiCommand::ClearPersonalBest);
            }
            if row.button("Finish").clicked() {
                commands.push(UiCommand::Timer {
                    timer: TimerId::Run,
                    action: TimerAction::Finish,
                });
            }
            if row.button("Restart").clicked() {
                commands.push(UiCommand::Timer {
                    timer: TimerId::Run,
                    action: TimerAction::Reset,
                });
            }
            let best = snapshot
                .run_best
                .map_or_else(|| "none yet".to_owned(), crate::widgets::clock_tenths);
            row.long_hint(&best, crate::theme::HINT);
        }
        card.note("Show or hide them and move them on the Overlay page.");
    });

    section(ui, accent, "Behaviour", |card| {
        card.row(
            "Background binds",
            "hotkeys work while Destiny is unfocused",
        )
        .toggle(&mut g.background_binds);
    });

    section(ui, accent, "Appearance", |card| {
        let default = GeneralSettings::default();
        let hint = "buttons, switches and the overlay";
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
        row.long_hint(&state, crate::theme::HINT);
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
        row.long_hint(&sound, crate::theme::HINT);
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
        row.long_hint(hint, crate::theme::HINT);
    });

    section(ui, accent, "Bungie", |card| {
        let mut row = card.row("API key", "");
        if row.button_if("Remove", snapshot.bungie_key).clicked() {
            commands.push(UiCommand::SetBungieKey(None));
        }
        let shown = if snapshot.bungie_key {
            "saved"
        } else {
            "paste it here"
        };
        if let Some(key) = row.secret_field(200.0, shown) {
            if !key.trim().is_empty() {
                commands.push(UiCommand::SetBungieKey(Some(Secret::new(key))));
            }
        }
        let status = snapshot.bungie.status;
        if snapshot.bungie_key {
            row.long_hint(status.label(), crate::theme::HINT);
        }
        let mut row = card.row("Bungie name", "with its number, like Name#1234");
        let name = g.bungie_name.clone();
        let shown = if name.is_empty() { "not set" } else { &name };
        if let Some(name) = row.text_field(200.0, shown, &name) {
            g.bungie_name = name.trim().to_owned();
        }
        let mut row = card.row("Get a key", "");
        if row.button("Copy link").clicked() {
            row.ui.ctx().copy_text(KEY_PAGE.to_owned());
        }
        row.long_hint(KEY_PAGE, crate::theme::HINT);
        card.note(
            "Optional, for the activity, fireteam and recent runs on the Home page. Limiter then \
             asks bungie.net, and only looks things up. Without a key it makes no requests. The \
             key is stored encrypted for your Windows account, not in the settings or backups.",
        );
    });

    section(ui, accent, "Scripts", |card| {
        let mut row = card.row("AHK scripts", "start and stop scripts in the Ahk folder");
        if row.button("Manage").clicked() {
            cx.state.page = Page::Scripts;
        }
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

/// A colour with a hex field, a picker and a way back to the default.
fn color_row(card: &mut Card<'_>, label: &str, hint: &str, color: &mut Rgb, default: Rgb) {
    let mut row = card.row(label, hint);
    if row.button_if("Reset", *color != default).clicked() {
        *color = default;
    }
    let pick = row.button("Pick");
    color_popup(&pick, color);
    let hex = color.to_string();
    if let Some(text) = row.text_field(84.0, &hex, &hex) {
        if let Some(new) = Rgb::parse(&text) {
            *color = new;
        }
    }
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
