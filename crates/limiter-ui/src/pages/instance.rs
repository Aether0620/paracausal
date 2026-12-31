//! The instance display on the Home page: what the 30K connection says, and what
//! Bungie says if the user has set up a key.

use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{vec2, Align2, Color32, Ui};
use limiter_model::{
    AppSnapshot, BungieActivity, BungieRun, BungieStatus, DriverState, HistoryState, Port,
    RunPlayer, RunReport, RunTime, UiCommand,
};

use super::{Cx, Page};
use crate::theme::*;
use crate::widgets::{bytes, click_area, clock, section, text, text_elided, Card, ROW_HEIGHT};

/// Where the user gets an API key.
pub const KEY_PAGE: &str = "https://www.bungie.net/developer";

/// Room for the difference between this PC's clock and Bungie's, and between the
/// start of the activity and of its connection.
const TOLERANCE: Duration = Duration::from_secs(60);
/// After this long, an answer that seems to be about the last activity is shown
/// anyway, marked as possibly old.
const LOOKUP: Duration = Duration::from_secs(90);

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
        if snapshot.bungie_key {
            let (place, color) = place(snapshot, Instant::now(), SystemTime::now());
            row.long_hint(&place, color);
            card.row("Server", "").status(server, cx.accent.main);
        } else {
            row.long_hint(&format!("server {server}"), HINT);
        }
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

/// Whether Bungie's answer is about the current instance. It can lag behind the
/// 30K connection, and then still names the activity before.
///
/// It is about this instance if the activity started with the connection or
/// later. An older activity can also be right, such as after a change of server
/// in the middle of it. So it counts as well once Bungie made the answer some
/// time after the connection started. If the connection was there before
/// Limiter, its start is not known, and the answer is believed.
fn is_current(snapshot: &AppSnapshot, now: Instant, time: SystemTime) -> bool {
    let instance = &snapshot.instance;
    let Some(since) = instance.since.filter(|_| !instance.joined_late) else {
        return true;
    };
    let Some(connected) = time.checked_sub(now.saturating_duration_since(since)) else {
        return true;
    };
    let started = match &snapshot.bungie.activity {
        BungieActivity::In { started, .. } => *started,
        BungieActivity::Unknown | BungieActivity::Unavailable | BungieActivity::None => None,
    };
    let updated = snapshot.bungie.updated;
    started.is_some_and(|at| at + TOLERANCE >= connected)
        || updated.is_some_and(|at| at >= connected + TOLERANCE)
}

/// What to call the current instance, or why it has no name.
fn place(snapshot: &AppSnapshot, now: Instant, time: SystemTime) -> (String, Color32) {
    let bungie = &snapshot.bungie;
    let current = is_current(snapshot, now, time);
    let since = snapshot.instance.since.unwrap_or(now);
    let late = now.saturating_duration_since(since) >= LOOKUP;
    let working = matches!(
        bungie.status,
        BungieStatus::Ready | BungieStatus::Loading | BungieStatus::Waiting
    );
    let hint = match &bungie.activity {
        BungieActivity::In {
            name: Some(name), ..
        } if current => return (name.clone(), VALUE),
        BungieActivity::In {
            name: Some(name), ..
        } if late => return (format!("{name} (may be old)"), VALUE),
        _ if !working => return (format!("no name: {}", bungie.status.label()), HINT),
        BungieActivity::Unavailable => "activity is private or not available",
        BungieActivity::None if current || late => "Bungie shows no activity",
        BungieActivity::Unknown if late => "activity not known",
        _ => "looking up the activity",
    };
    (hint.to_owned(), HINT)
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
    let current = snapshot.game.running
        && bungie.status == BungieStatus::Ready
        && is_current(snapshot, Instant::now(), SystemTime::now());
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
    // In an instance, the "Current instance" row above says it.
    if cx.snapshot.instance.since.is_none() {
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
    let cells = [
        (
            258.0,
            result.to_owned(),
            if good { accent.main } else { SEGMENT },
        ),
        (370.0, run.duration.map_or_else(|| "-".into(), clock), VALUE),
        (448.0, kills_and_deaths(run.kills, run.deaths), VALUE),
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

/// `7 / 5`, with `-` for what is not known.
fn kills_and_deaths(kills: Option<u32>, deaths: Option<u32>) -> String {
    let show = |count: Option<u32>| count.map_or_else(|| "-".to_owned(), |n| n.to_string());
    if kills.is_none() && deaths.is_none() {
        return show(None);
    }
    format!("{} / {}", show(kills), show(deaths))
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
        &kills_and_deaths(player.kills, player.deaths),
        mono(11.5),
        VALUE,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// In an instance for `connected` seconds, with an activity that started
    /// `started` seconds ago, from data that is `age` seconds old.
    fn shown(connected: u32, started: u32, age: u32, change: fn(&mut AppSnapshot)) -> String {
        let time = SystemTime::now();
        let now = Instant::now() + 10_000 * SECOND;
        let mut snapshot = AppSnapshot {
            bungie_key: true,
            ..AppSnapshot::default()
        };
        snapshot.instance.since = Some(now - connected * SECOND);
        snapshot.bungie = std::sync::Arc::new(limiter_model::BungieState {
            status: BungieStatus::Ready,
            activity: BungieActivity::In {
                name: Some("Shooting Range".into()),
                started: Some(time - started * SECOND),
            },
            updated: Some(time - age * SECOND),
            ..Default::default()
        });
        change(&mut snapshot);
        place(&snapshot, now, time).0
    }

    fn activity(snapshot: &mut AppSnapshot, activity: BungieActivity) {
        std::sync::Arc::make_mut(&mut snapshot.bungie).activity = activity;
    }

    #[test]
    fn the_name_of_the_activity_is_shown() {
        assert_eq!(shown(5, 5, 1, |_| {}), "Shooting Range");
        assert_eq!(shown(5, 30, 1, |_| {}), "Shooting Range", "started first");
        assert_eq!(shown(500, 40, 1, |_| {}), "Shooting Range");
        // The connection is older than Limiter.
        let late = |s: &mut AppSnapshot| s.instance.joined_late = true;
        assert_eq!(shown(2, 3000, 1, late), "Shooting Range");
        // Names that were found stay if Bungie stops answering.
        let offline = |s: &mut AppSnapshot| {
            std::sync::Arc::make_mut(&mut s.bungie).status = BungieStatus::Offline;
        };
        assert_eq!(shown(100, 100, 90, offline), "Shooting Range");
        assert_eq!(shown(5, 900, 6, offline), "no name: no answer");
    }

    #[test]
    fn unknown_kills_and_deaths_are_not_shown_as_0() {
        assert_eq!(kills_and_deaths(Some(7), Some(0)), "7 / 0");
        assert_eq!(kills_and_deaths(None, Some(5)), "- / 5");
        assert_eq!(kills_and_deaths(Some(7), None), "7 / -");
        assert_eq!(kills_and_deaths(None, None), "-");
    }

    #[test]
    fn the_last_activity_is_not_taken_for_a_new_instance() {
        let looking = "looking up the activity";
        assert_eq!(shown(5, 900, 1, |_| {}), looking);
        assert_eq!(shown(59, 900, 0, |_| {}), looking);
        // The same activity on another server.
        assert_eq!(shown(70, 900, 5, |_| {}), "Shooting Range");
        // Bungie has nothing newer.
        assert_eq!(shown(89, 900, 80, |_| {}), looking);
        assert_eq!(shown(90, 900, 80, |_| {}), "Shooting Range (may be old)");
        // Its time does not count either.
        let mut snapshot = AppSnapshot::default();
        assert!(is_current(&snapshot, Instant::now(), SystemTime::now()));
        snapshot.instance.since = Some(Instant::now());
        assert!(!is_current(&snapshot, Instant::now(), SystemTime::now()));
    }

    #[test]
    fn without_a_name_it_says_why() {
        let loading = |s: &mut AppSnapshot| {
            let (name, started) = (None, Some(SystemTime::now()));
            activity(s, BungieActivity::In { name, started });
        };
        assert_eq!(shown(5, 5, 1, loading), "looking up the activity");
        let orbit = |s: &mut AppSnapshot| activity(s, BungieActivity::None);
        assert_eq!(shown(5, 5, 1, orbit), "looking up the activity");
        assert_eq!(shown(80, 5, 1, orbit), "Bungie shows no activity");
        assert_eq!(shown(100, 5, 90, orbit), "Bungie shows no activity");
        let hidden = |s: &mut AppSnapshot| activity(s, BungieActivity::Unavailable);
        assert_eq!(
            shown(5, 5, 1, hidden),
            "activity is private or not available"
        );
        let private = |s: &mut AppSnapshot| {
            activity(s, BungieActivity::Unknown);
            std::sync::Arc::make_mut(&mut s.bungie).status = BungieStatus::Private;
        };
        assert_eq!(shown(5, 5, 1, private), "no name: private");
        let unknown = |s: &mut AppSnapshot| activity(s, BungieActivity::Unknown);
        assert_eq!(shown(5, 5, 1, unknown), "looking up the activity");
        assert_eq!(shown(95, 5, 1, unknown), "activity not known");
    }
}
