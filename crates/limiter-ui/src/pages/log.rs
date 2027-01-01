//! What was turned on and off, local statistics and crash logs.

use std::sync::Arc;

use eframe::egui::{pos2, vec2, Align2, Color32, Rect, Ui, UiBuilder};
use limiter_model::{LogCause, LogChange, LogRow, Port, UiCommand};

use super::Cx;
use crate::search;
use crate::theme::*;
use crate::widgets::{
    button_at, bytes, fixed_row, header, scroll, scroll_area, scrollbar, segmented_at, text,
    text_elided, CARD_RADIUS,
};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Tab {
    #[default]
    Log,
    Stats,
    Crashes,
}

#[derive(Default)]
pub struct State {
    pub tab: Tab,
    port: Option<Port>,
    crash: usize,
}

const ROW: f32 = 24.0;

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    let tabs = cx.at(80.0, 64.0, 330.0, 28.0);
    segmented_at(
        ui,
        ui.scope_id().with("log tab"),
        tabs,
        &mut cx.state.log.tab,
        &[
            ("Log", Tab::Log),
            ("Stats", Tab::Stats),
            ("Crashes", Tab::Crashes),
        ],
        true,
        cx.accent,
    );
    match cx.state.log.tab {
        Tab::Log => log(ui, cx),
        Tab::Stats => stats(ui, cx),
        Tab::Crashes => crashes(ui, cx),
    }
}

fn card(ui: &Ui, rect: Rect) {
    ui.painter().rect_filled(rect, CARD_RADIUS, CARD);
}

fn note(ui: &Ui, card: Rect, message: &str) {
    text(
        ui.painter(),
        card.center(),
        Align2::CENTER_CENTER,
        message,
        ui_font(12.0),
        HINT,
    );
}

fn log(ui: &mut Ui, cx: &mut Cx<'_>) {
    let accent = cx.accent;
    card(ui, cx.at(80.0, 104.0, 634.0, 120.0));
    let row = cx.at(80.0, 104.0, 634.0, 40.0);
    fixed_row(
        ui,
        accent,
        row,
        false,
        "Change log",
        "what was turned on and off, and by what",
        true,
    )
    .toggle(&mut cx.settings.general.traffic_log);
    let mut row = fixed_row(
        ui,
        accent,
        row.translate(vec2(0.0, 40.0)),
        true,
        "Test log",
        "writes what the app does to a file. Saved only on this PC",
        true,
    );
    row.toggle(&mut cx.settings.general.test_log);
    if row.button("Folder").clicked() {
        cx.commands.push(UiCommand::OpenTestLogsFolder);
    }
    let mut paused = cx.snapshot.traffic_paused;
    fixed_row(
        ui,
        accent,
        cx.at(80.0, 184.0, 634.0, 40.0),
        true,
        "Pause traffic handling",
        "to see whether the game runs better. Nothing can be blocked",
        true,
    )
    .toggle(&mut paused);
    if paused != cx.snapshot.traffic_paused {
        cx.send(UiCommand::PauseTraffic(paused));
    }

    search::mark(ui, "Log filter", cx.at(78.0, 234.0, 638.0, 32.0));
    segmented_at(
        ui,
        ui.scope_id().with("log port"),
        cx.at(80.0, 236.0, 360.0, 28.0),
        &mut cx.state.log.port,
        &[
            ("All", None),
            ("3074", Some(Port::P3074)),
            ("27K", Some(Port::P27k)),
            ("30K", Some(Port::P30k)),
            ("7500", Some(Port::P7500)),
        ],
        true,
        accent,
    );
    let clear = cx.at(630.0, 236.0, 84.0, 28.0);
    if button_at(ui, ui.scope_id().with("clear log"), clear, "Clear", true).clicked() {
        cx.send(UiCommand::ClearLog);
    }
    let table = cx.at(80.0, 276.0, 634.0, 495.0);
    card(ui, table);
    const COLUMNS: [(&str, f32); 5] = [
        ("Time", 14.0),
        ("Port", 130.0),
        ("Module", 200.0),
        ("Change", 390.0),
        ("Caused by", 480.0),
    ];
    for (title, x) in COLUMNS {
        header(ui.painter(), table.min + vec2(x, 19.0), title, HINT);
    }
    let state = &cx.state.log;
    // Newest first.
    let shown: Vec<&Arc<LogRow>> = cx
        .snapshot
        .log
        .iter()
        .rev()
        .filter(|r| state.port.is_none() || state.port == r.port)
        .collect();
    if shown.is_empty() {
        let message = if cx.settings.general.traffic_log {
            "Nothing yet."
        } else {
            "The change log is off."
        };
        note(ui, table, message);
        return;
    }
    let view = Rect::from_min_max(table.min + vec2(0.0, 36.0), table.max - vec2(0.0, 8.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(view).id_salt("log rows"));
    let output =
        scroll_area(ui, "log rows").show_rows(&mut child, ROW, shown.len(), |ui, range| {
            for row in &shown[range] {
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
                log_row(ui, rect, row, COLUMNS.map(|(_, x)| x), accent);
            }
        });
    scrollbar(
        ui,
        accent,
        "log rows",
        output.state.clamped_offset().y,
        output.content_size.y,
        view,
        cx.origin.x + 720.0,
    );
}

fn log_row(ui: &Ui, rect: Rect, row: &LogRow, columns: [f32; 5], accent: Accent) {
    let painter = ui.painter();
    let y = rect.center().y;
    let cell = |column: usize, label: &str, color: Color32| {
        text(
            painter,
            pos2(rect.left() + columns[column], y),
            Align2::LEFT_CENTER,
            label,
            mono(11.5),
            color,
        );
    };
    cell(0, &row.time, HINT);
    cell(1, row.port.map_or("-", Port::label), VALUE);
    cell(2, &row.name, TEXT);
    let color = match row.change {
        LogChange::On | LogChange::Used | LogChange::Opened => accent.main,
        LogChange::Off | LogChange::Closed => SEGMENT,
    };
    cell(3, row.change.label(), color);
    let color = match row.cause {
        LogCause::Automatic | LogCause::Window(_) => VALUE,
        LogCause::WriteError => WARNING,
        LogCause::Key | LogCause::Ui | LogCause::Macro => HINT,
    };
    cell(4, row.cause.label(), color);
}

fn stats(ui: &Ui, cx: &mut Cx<'_>) {
    let reset = cx.at(630.0, 64.0, 84.0, 28.0);
    if button_at(ui, ui.scope_id().with("reset stats"), reset, "Reset", true).clicked() {
        cx.send(UiCommand::ResetStats);
    }
    search::mark(ui, "Reset stats", reset.expand(4.0));
    let painter = ui.painter();
    for (i, port) in Port::ALL.into_iter().enumerate() {
        let area = cx.at(80.0, 126.0 + 132.0 * i as f32, 634.0, 98.0);
        let color = cx.accent.readable(HINT);
        header(painter, area.min + vec2(2.0, -10.5), port.label(), color);
        card(ui, area);
        let s = cx.snapshot.port_stats(port);
        let cells = [
            ("Downloaded", bytes(s.download_bytes as f64)),
            ("Uploaded", bytes(s.upload_bytes as f64)),
            ("Peak speed", format!("{}/s", bytes(f64::from(s.peak)))),
            ("Packets", s.packets.to_string()),
            ("Held", s.held.to_string()),
            ("Dropped", s.dropped.to_string()),
        ];
        for (n, (label, value)) in cells.into_iter().enumerate() {
            let left = area.min + vec2(14.0 + 206.0 * (n % 3) as f32, 28.0 + 42.0 * (n / 3) as f32);
            let cell = Rect::from_min_size(left - vec2(8.0, 14.0), vec2(200.0, 28.0));
            search::mark(ui, label, cell);
            text(
                painter,
                left,
                Align2::LEFT_CENTER,
                label,
                ui_font(12.0),
                HINT,
            );
            text(
                painter,
                left + vec2(84.0, 0.0),
                Align2::LEFT_CENTER,
                &value,
                mono(12.5),
                TEXT,
            );
        }
    }
    text(
        painter,
        cx.origin + vec2(82.0, 648.0),
        Align2::LEFT_CENTER,
        "Counted on this PC since the app started or the last reset. Nothing is uploaded.",
        ui_font(11.0),
        cx.accent.readable(HINT),
    );
}

fn crashes(ui: &mut Ui, cx: &mut Cx<'_>) {
    let accent = cx.accent;
    let logs = cx.snapshot.crash_logs.clone();
    let list = cx.at(80.0, 104.0, 200.0, 667.0);
    let view = cx.at(292.0, 104.0, 422.0, 667.0);
    search::mark(ui, "Crash logs", list.union(view));
    if logs.is_empty() {
        let area = list.union(view);
        card(ui, area);
        note(ui, area, "No crashes recorded.");
        return;
    }
    card(ui, list);
    card(ui, view);
    let selected = &mut cx.state.log.crash;
    *selected = (*selected).min(logs.len() - 1);
    scroll(
        ui,
        accent,
        "crash list",
        list.shrink(8.0),
        list.right() - 5.0,
        |ui| {
            for (i, log) in logs.iter().enumerate() {
                let (rect, response) = ui.allocate_exact_size(
                    vec2(ui.available_width(), 32.0),
                    eframe::egui::Sense::click(),
                );
                let active = i == *selected;
                if active || response.hovered() {
                    ui.painter().rect_filled(rect, 7.0, FIELD);
                }
                text_elided(
                    ui.painter(),
                    rect.left_center() + vec2(10.0, 0.0),
                    rect.width() - 20.0,
                    &log.name,
                    ui_font(11.5),
                    if active { accent.main } else { VALUE },
                );
                if response.clicked() {
                    *selected = i;
                }
            }
        },
    );
    let log = &logs[*selected];
    scroll(
        ui,
        accent,
        &format!("crash {}", log.name),
        view.shrink(14.0),
        view.right() - 6.0,
        |ui| {
            let mut content = log.text.as_str();
            // A read-only text field, so that parts can be copied.
            ui.add(
                eframe::egui::TextEdit::multiline(&mut content)
                    .font(mono(11.0))
                    .text_color(VALUE)
                    .frame(eframe::egui::Frame::NONE)
                    .desired_width(f32::INFINITY),
            );
        },
    );
}
