//! AutoHotkey scripts.

use eframe::egui::Ui;
use limiter_model::{FileTarget, UiCommand};

use super::Cx;
use crate::theme::DOT_OFF;
use crate::widgets::section;

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    let accent = cx.accent;
    let scripts = &cx.snapshot.scripts;
    let commands = &mut *cx.commands;

    section(ui, accent, "Ahk folder", |card| {
        let mut row = card.row("Scripts", "put .ahk files here to list them below");
        if row.button("Reload").clicked() {
            commands.push(UiCommand::ReloadScripts);
        }
        if row.button("Folder").clicked() {
            commands.push(UiCommand::OpenScriptsFolder);
        }
        if row.button("Add").clicked() {
            commands.push(UiCommand::PickFile(FileTarget::Script));
        }
    });

    section(ui, accent, "AHK scripts", |card| {
        if scripts.is_empty() {
            card.note("No scripts in the Ahk folder yet.");
        }
        for script in scripts {
            let mut row = card.row(&script.name, "");
            let label = if script.running { "Stop" } else { "Start" };
            if row.button(label).clicked() {
                let name = script.name.clone();
                commands.push(if script.running {
                    UiCommand::StopScript(name)
                } else {
                    UiCommand::RunScript(name)
                });
            }
            if script.running {
                row.status("running", accent.main);
            } else {
                row.status("stopped", DOT_OFF);
            }
        }
    });
}
