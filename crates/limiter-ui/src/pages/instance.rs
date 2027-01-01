//! The instance display on the Home page: what the 30K connection says, and what
//! Bungie says if the user has set up a key.

use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{vec2, Align2, Color32, Ui, UiBuilder};
use limiter_model::{
    AppSnapshot, BungieActivity, BungieRun, BungieStatus, DriverState, HistoryState, UiCommand,
};

use super::{general::NO_KEY, run, Cx, Page};
use crate::theme::*;
use crate::widgets::{
    click_area, clock, divider, scroll_area, scrollbar, section, text, text_elided, Card,
    ROW_HEIGHT,
};

/// Runs shown at once. The rest can be scrolled to.
const LIST_ROWS: usize = 7;

/// Room for the difference between this PC's clock and Bungie's, and between the
/// start of the activity and of its connection.
const TOLERANCE: Duration = Duration::from_secs(60);
/// After this long, an answer that seems to be about the last activity is shown
/// anyway, marked as possibly old.
const LOOKUP: Duration = Duration::from_secs(90);

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    section(ui, cx.accent, "Instance", |card| connection(card, cx));
    if cx.snapshot.bungie_on {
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
        if snapshot.bungie_on {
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
    if !snapshot.bungie_on {
        let mut row = card.row("Activity and fireteam", "");
        if row.button("Set up").clicked() {
            cx.state.page = Page::General;
        }
        if cx.settings.general.bungie_lookups && !snapshot.bungie_key {
            row.long_hint(NO_KEY, WARNING);
        } else {
            row.long_hint("needs Bungie lookups, in General", HINT);
        }
    }
}

/// Whether Bungie's answer is about the current instance. It can lag behind the
/// 30K connection, and then still names the activity before.
///
/// It is about this instance if the activity started with the connection or
/// later. An older activity can also be right, such as after a change of server
/// in the middle of it. So it counts as well once Bungie made the answer some
/// time after the connection started. If the connection was there before
/// the app, its start is not known, and the answer is believed.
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
pub fn age(then: SystemTime) -> String {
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

    let only_completed = &mut cx.settings.general.completed_runs_only;
    let before = *only_completed;
    card.row("Recent runs", "")
        .segmented(only_completed, &[("All", false), ("Completed", true)]);
    let only_completed = *only_completed;
    let runs: Vec<&BungieRun> = bungie.shown_runs(only_completed).collect();
    let shown = runs.len();
    if let Some(run) = run_list(card, &runs, only_completed != before, cx.accent) {
        run::open(card.ui.ctx(), cx, run);
    }
    match bungie.history {
        HistoryState::NotLoaded => {
            card.note("Recent runs are looked up when an activity ends, or with Refresh.");
        }
        HistoryState::Loading => card.note("Recent runs are being looked up."),
        HistoryState::Unavailable => card.note("Recent runs are private or not available."),
        HistoryState::Ready if shown == 0 && only_completed => {
            card.note("No completed run among the last ones.");
        }
        HistoryState::Ready if shown == 0 => card.note("No recent runs."),
        HistoryState::Ready => card.note("Click a run for its details."),
    }
}

/// The runs in a list that scrolls by itself. Returns the one that was clicked.
fn run_list(card: &mut Card<'_>, runs: &[&BungieRun], to_top: bool, accent: Accent) -> Option<i64> {
    if runs.is_empty() {
        return None;
    }
    let rect = card.space(runs.len().min(LIST_ROWS) as f32 * ROW_HEIGHT);
    let ui = &mut *card.ui;
    let mut area = scroll_area(ui, "runs");
    if to_top {
        area = area.vertical_scroll_offset(0.0);
    }
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt("runs"));
    let mut clicked = None;
    let output = area.show_rows(&mut child, ROW_HEIGHT, runs.len(), |ui, visible| {
        for index in visible {
            if run_row(ui, runs[index], index > 0, accent) {
                clicked = Some(runs[index].id);
            }
        }
    });
    let (offset, height) = (output.state.clamped_offset().y, output.content_size.y);
    scrollbar(ui, accent, "runs", offset, height, rect, rect.right() - 7.0);
    clicked
}

/// True if it was clicked.
fn run_row(ui: &mut Ui, run: &BungieRun, line: bool, accent: Accent) -> bool {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW_HEIGHT));
    if line {
        divider(ui.painter(), rect, rect.top());
    }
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
    let result = run.result.as_deref();
    let cells = [
        (
            258.0,
            result.unwrap_or("-").to_owned(),
            result_color(result, accent),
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
    let tip = "Result, duration, kills / deaths and start. Click for the details.";
    response.on_hover_text(tip).clicked()
}

/// The accent for a good result.
pub fn result_color(result: Option<&str>, accent: Accent) -> Color32 {
    if matches!(result, Some("Completed" | "Victory")) {
        accent.main
    } else {
        SEGMENT
    }
}

/// `7 / 5`, with `-` for what is not known.
fn kills_and_deaths(kills: Option<u32>, deaths: Option<u32>) -> String {
    let show = |count: Option<u32>| count.map_or_else(|| "-".to_owned(), |n| n.to_string());
    if kills.is_none() && deaths.is_none() {
        return show(None);
    }
    format!("{} / {}", show(kills), show(deaths))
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
            bungie_on: true,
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
        // The connection is older than the app.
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
