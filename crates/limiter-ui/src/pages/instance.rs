//! The instance display on the Home page: what the 30K connection says, and what
//! Bungie says if the user has set up a key.

use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{vec2, Align2, Ui};
use limiter_model::{
    BungieActivity, BungieRun, BungieStatus, DriverState, HistoryState, Port, RunPlayer, RunReport,
    RunTime, UiCommand,
};

use super::{Cx, Page};
use crate::theme::*;
use crate::widgets::{bytes, click_area, clock, section, text, text_elided, Card, ROW_HEIGHT};

/// Where the user gets an API key.
pub const KEY_PAGE: &str = "https://www.bungie.net/developer";

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    section(ui, cx.accent, "Instance", |card| connection(card, cx));
    if cx.snapshot.bungie_key {
        section(ui, cx.accent, "Bungie", |card| bungie(card, cx));
    }
    let running = cx.snapshot.instance.since.is_some() || cx.snapshot.game.running;
    if running {
        // Clocks with whole seconds.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}

fn connection(card: &mut Card<'_>, cx: &mut Cx<'_>) {
    let snapshot = cx.snapshot;
    let instance = &snapshot.instance;
    let mut row = card.row("Current instance", "");
    if instance.since.is_some() {
        row.status("in an instance", cx.accent.main);
        let server = instance.server.as_deref().unwrap_or("");
        row.long_hint(&format!("server {server}"), HINT);
    } else {
        row.status("not in one", DOT_OFF);
        if snapshot.driver != DriverState::Running {
            row.long_hint("cannot be seen without the packet driver", HINT);
        }
    }
    if let Some((time, source)) = activity_time(cx) {
        let mut row = card.row("Time", "");
        row.status(&clock(time), cx.accent.main);
        row.long_hint(source, HINT);
    }
    if instance.since.is_some() {
        let rate = snapshot.rate(Port::P30k);
        let speed = |value: f32| format!("{}/s", bytes(f64::from(value)));
        let shown = format!("{} down, {} up", speed(rate.download), speed(rate.upload));
        let moving = rate.download > 0.0 || rate.upload > 0.0;
        let dot = if moving { cx.accent.main } else { DOT_OFF };
        card.row("30K speed", "").status(&shown, dot);
    }
    let mut row = card.row("Run timer", "");
    if snapshot.recent_runs.is_empty() {
        let hint = if cx.settings.general.run_timer {
            "no runs yet since Limiter started"
        } else {
            "turned off in General > Timers"
        };
        row.long_hint(hint, HINT);
    } else {
        let hint = "newest first, * = not ended with Finish";
        row.status(&run_times(&snapshot.recent_runs), DOT_OFF);
        row.long_hint(hint, HINT);
    }
    if !snapshot.bungie_key {
        let mut row = card.row("Activity and fireteam", "");
        if row.button("Set up").clicked() {
            cx.state.page = Page::General;
        }
        row.long_hint(&format!("needs a free key from {}", &KEY_PAGE[12..]), HINT);
    }
}

fn run_times(runs: &[RunTime]) -> String {
    let show = |run: &RunTime| {
        let mark = if run.finished { "" } else { "*" };
        format!("{}{mark}", clock(run.time))
    };
    runs.iter().map(show).collect::<Vec<_>>().join("  ")
}

/// How long the current activity has been going, and who says so.
fn activity_time(cx: &Cx<'_>) -> Option<(Duration, &'static str)> {
    let snapshot = cx.snapshot;
    let bungie = &snapshot.bungie;
    let started = match &bungie.activity {
        BungieActivity::In { started, .. } => *started,
        BungieActivity::Unknown | BungieActivity::Unavailable | BungieActivity::None => None,
    };
    let current = snapshot.game.running && bungie.status == BungieStatus::Ready;
    if let Some(started) = started.filter(|_| current) {
        // The clock of this PC can be a little behind.
        let time = SystemTime::now().duration_since(started);
        return Some((
            time.unwrap_or_default(),
            "start of the activity, from Bungie",
        ));
    }
    let since = snapshot.instance.since?;
    let source = if snapshot.instance.joined_late {
        "since the 30K connection was first seen, it is older"
    } else {
        "since the 30K connection started"
    };
    let now = Instant::now();
    Some((now.saturating_duration_since(since), source))
}

/// `12 s`, `5 min`, `3 h` or `2 d`.
fn age(then: SystemTime) -> String {
    let time = SystemTime::now().duration_since(then).unwrap_or_default();
    match time.as_secs() {
        s @ 0..=59 => format!("{s} s"),
        s @ 60..=3599 => format!("{} min", s / 60),
        s @ 3600..=86_399 => format!("{} h", s / 3600),
        s => format!("{} d", s / 86_400),
    }
}

fn bungie(card: &mut Card<'_>, cx: &mut Cx<'_>) {
    let bungie = &cx.snapshot.bungie;
    let mut row = card.row("Connection", "");
    if row.button("Refresh").clicked() {
        cx.commands.push(UiCommand::RefreshBungie);
    }
    let dot = match bungie.status {
        BungieStatus::Ready => cx.accent.main,
        BungieStatus::Waiting | BungieStatus::Loading => KNOB_OFF,
        _ => WARNING,
    };
    row.status(bungie.status.label(), dot);
    let old = bungie.updated.map(|at| format!("data {} old", age(at)));
    let help = bungie.status.help();
    let hint = match old {
        Some(old) if help.is_empty() => old,
        Some(old) => format!("{help}, {old}"),
        None => help.to_owned(),
    };
    row.long_hint(&hint, HINT);

    let running = cx.snapshot.game.running;
    let mut row = card.row("Activity", "");
    match &bungie.activity {
        BungieActivity::In { name, .. } => match name {
            Some(name) => row.long_hint(name, VALUE),
            None => row.long_hint("loading", HINT),
        },
        BungieActivity::None => row.long_hint("in orbit or not in an activity", HINT),
        BungieActivity::Unavailable => row.long_hint("private or not available", HINT),
        BungieActivity::Unknown if running => row.long_hint("not known", HINT),
        BungieActivity::Unknown => row.long_hint("shown while Destiny runs", HINT),
    }
    let mut row = card.row("Fireteam", "");
    match &bungie.fireteam {
        Some(names) => row.long_hint(&names.join(", "), VALUE),
        None if running => row.long_hint("not available", HINT),
        None => row.long_hint("shown while Destiny runs", HINT),
    }

    for run in &bungie.runs {
        let open = cx.state.open_run == Some(run.id);
        if run_row(card, run, cx.accent) {
            cx.state.open_run = (!open).then_some(run.id);
        }
        if open {
            match &run.report {
                RunReport::Players(players) => players.iter().for_each(|p| player_row(card, p)),
                RunReport::Loading => card.note("The players are being looked up."),
                RunReport::Unavailable => card.note("Bungie has no report for this run."),
            }
        }
    }
    match bungie.history {
        HistoryState::NotLoaded => {
            card.note("Recent runs are looked up when an activity ends, or with Refresh.");
        }
        HistoryState::Loading => card.note("Recent runs are being looked up."),
        HistoryState::Unavailable => card.note("Recent runs are private or not available."),
        HistoryState::Ready if bungie.runs.is_empty() => card.note("No recent runs."),
        HistoryState::Ready => card.note("Click a run to see its players."),
    }
}

/// True if it was clicked.
fn run_row(card: &mut Card<'_>, run: &BungieRun, accent: Accent) -> bool {
    let rect = card.space(ROW_HEIGHT);
    let ui = &*card.ui;
    let response = click_area(ui, ui.scope_id().with(("run", run.id)), rect, true);
    if response.hovered() {
        ui.painter().rect_filled(rect.shrink(4.0), 7.0, TILE);
    }
    let painter = ui.painter();
    let middle = rect.left_center();
    text_elided(
        painter,
        middle + vec2(14.0, 0.0),
        230.0,
        run.name.as_deref().unwrap_or("loading"),
        ui_font(12.5),
        TEXT,
    );
    let result = run.result.as_deref().unwrap_or("-");
    let good = ["Completed", "Victory"].contains(&result);
    let kills = match (run.kills, run.deaths) {
        (Some(kills), Some(deaths)) => format!("{kills} / {deaths}"),
        _ => "-".to_owned(),
    };
    let cells = [
        (
            258.0,
            result.to_owned(),
            if good { accent.main } else { SEGMENT },
        ),
        (370.0, run.duration.map_or_else(|| "-".into(), clock), VALUE),
        (448.0, kills, VALUE),
    ];
    for (x, cell, color) in cells {
        let at = middle + vec2(x, 0.0);
        text(painter, at, Align2::LEFT_CENTER, &cell, mono(11.5), color);
    }
    if let Some(started) = run.started {
        text(
            painter,
            rect.right_center() - vec2(14.0, 0.0),
            Align2::RIGHT_CENTER,
            &format!("{} ago", age(started)),
            ui_font(11.0),
            HINT,
        );
    }
    let tip = "Result, duration, kills / deaths and start. Click for the players.";
    response.on_hover_text(tip).clicked()
}

fn player_row(card: &mut Card<'_>, player: &RunPlayer) {
    let rect = card.space(24.0);
    let painter = card.ui.painter();
    let middle = rect.left_center();
    let name = middle + vec2(28.0, 0.0);
    text_elided(painter, name, 216.0, &player.name, ui_font(11.5), VALUE);
    let class = middle + vec2(258.0, 0.0);
    text_elided(painter, class, 100.0, &player.class, ui_font(11.0), HINT);
    text(
        painter,
        middle + vec2(448.0, 0.0),
        Align2::LEFT_CENTER,
        &format!("{} / {}", player.kills, player.deaths),
        mono(11.5),
        VALUE,
    );
}
