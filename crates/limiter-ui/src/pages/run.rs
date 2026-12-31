//! The details of a run, in a panel that can be moved over the Home page.

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, Id, Key, Order, Rect, ScrollArea, Stroke, StrokeKind, Ui,
};
use limiter_model::{
    BungieRun, BungieStatus, RunDetails, RunPlayer, RunReport, RunWeapon, UiCommand,
};

use super::instance::{age, result_color};
use super::{Cx, Page};
use crate::icons::Icon;
use crate::theme::*;
use crate::widgets::{button_at, card, click_area, clock, text, text_elided, Card, CARD_RADIUS};

const WIDTH: f32 = 600.0;
const ROW: f32 = 30.0;
/// About ten players. More can be scrolled to.
const LIST: f32 = 340.0;
const WEAPON_ROW: f32 = 22.0;
/// Right edges of the columns for weapons.
const WEAPON_COLUMNS: [(&str, f32); 2] = [("Kills", 366.0), ("Precision", 446.0)];
/// Right edges of the columns.
const COLUMNS: [(&str, f32); 5] = [
    ("Kills", 366.0),
    ("Deaths", 422.0),
    ("Assists", 478.0),
    ("K/D", 526.0),
    ("Time", 586.0),
];

/// Opens the run, or closes it if it is already open.
pub fn toggle(cx: &mut Cx<'_>, run: i64) {
    let open = (cx.state.open_run != Some(run)).then_some(run);
    cx.state.open_run = open;
    // The user, who comes first.
    cx.state.run_player = Some(0);
    cx.send(UiCommand::OpenRun(open));
}

fn close(cx: &mut Cx<'_>) {
    cx.state.open_run = None;
    cx.send(UiCommand::OpenRun(None));
}

pub fn show(ui: &Ui, cx: &mut Cx<'_>) {
    let Some(id) = cx.state.open_run else {
        return;
    };
    let snapshot = cx.snapshot;
    let run = snapshot.bungie.runs.iter().find(|run| run.id == id);
    let here = snapshot.bungie_key && cx.state.page == Page::Home;
    let Some(run) = run.filter(|_| here) else {
        return close(cx);
    };
    let ctx = ui.ctx();
    let typing = ctx.memory(|m| m.focused().is_some()) || cx.state.capture.is_some();
    if !typing && ctx.input(|i| i.key_pressed(Key::Escape)) {
        return close(cx);
    }
    egui::Area::new(Id::unique("run details"))
        .order(Order::Middle)
        .movable(true)
        .default_pos(cx.at(97.0, 110.0, 0.0, 0.0).min)
        // The title bar stays free.
        .constrain_to(cx.at(8.0, 52.0, 744.0, 740.0))
        .show(ctx, |ui| {
            ui.set_width(WIDTH);
            let mut closed = false;
            let accent = cx.accent;
            let top = ui.cursor().min;
            card(ui, accent, "run", |card| {
                closed = header(card, run, accent);
                match &run.report {
                    RunReport::NotAsked | RunReport::Loading => {
                        card.note(&waiting(snapshot.bungie.status));
                    }
                    RunReport::Failed(why) => failed(card, cx, id, why),
                    RunReport::Ready(details) => table(card, cx, details),
                }
            });
            let rect = Rect::from_min_max(top, pos2(top.x + WIDTH, ui.cursor().top()));
            ui.painter().rect_stroke(
                rect,
                CARD_RADIUS,
                Stroke::new(1.0, DROP_BORDER),
                StrokeKind::Inside,
            );
            if closed {
                close(cx);
            }
        });
}

/// Why there are no players yet.
fn waiting(status: BungieStatus) -> String {
    match status {
        BungieStatus::Ready | BungieStatus::Loading | BungieStatus::Waiting => {
            "The players are being looked up.".to_owned()
        }
        _ => format!("Not looked up yet: {}.", status.help()),
    }
}

/// True if the user closes the panel.
fn header(card: &mut Card<'_>, run: &BungieRun, accent: Accent) -> bool {
    let rect = card.space(66.0);
    let ui = &*card.ui;
    let painter = ui.painter();
    let left = rect.left() + 14.0;
    let name = run.name.as_deref().unwrap_or("Loading");
    text_elided(
        painter,
        pos2(left, rect.top() + 23.0),
        WIDTH - 70.0,
        name,
        semibold(15.0),
        TEXT,
    );
    let y = rect.top() + 46.0;
    let result = run.result.as_deref();
    let end = text(
        painter,
        pos2(left, y),
        Align2::LEFT_CENTER,
        result.unwrap_or("Result not known"),
        ui_font(12.0),
        result_color(result, accent),
    )
    .right();
    let mut more = vec![format!("lasted {}", or_dash(run.duration.map(clock)))];
    if let Some(started) = run.started {
        more.push(format!("started {} ago", age(started)));
    }
    if let RunReport::Ready(details) = &run.report {
        more.push(match details.players.len() {
            1 => "1 player".to_owned(),
            n => format!("{n} players"),
        });
        match details.from_start {
            Some(true) => more.push("from the beginning".to_owned()),
            Some(false) => more.push("from a checkpoint".to_owned()),
            None => {}
        }
    }
    text_elided(
        painter,
        pos2(end + 12.0, y),
        rect.right() - end - 26.0,
        &more.join("  \u{b7}  "),
        ui_font(11.5),
        SEGMENT,
    );
    let button = Rect::from_center_size(rect.right_top() + vec2(-22.0, 22.0), vec2(28.0, 28.0));
    let response = click_area(ui, ui.scope_id().with("close run"), button, true);
    let color = if response.hovered() { TEXT } else { SEGMENT };
    Icon::Close.paint(painter, button.center(), 0.9, color);
    response.on_hover_text("Close (Esc)").clicked()
}

fn failed(card: &mut Card<'_>, cx: &mut Cx<'_>, id: i64, why: &str) {
    card.warning(why);
    let rect = card.space(46.0);
    let button = Rect::from_min_size(rect.min + vec2(14.0, 8.0), vec2(84.0, 30.0));
    let ui = &*card.ui;
    if button_at(ui, ui.scope_id().with("retry"), button, "Try again", true).clicked() {
        cx.send(UiCommand::OpenRun(Some(id)));
    }
}

fn table(card: &mut Card<'_>, cx: &mut Cx<'_>, details: &RunDetails) {
    let players = &details.players;
    let head = card.space(26.0);
    let painter = card.ui.painter();
    let label = |x: f32, anchor, name: &str| {
        let at = pos2(head.left() + x, head.center().y);
        text(painter, at, anchor, name, ui_font(10.5), HINT);
    };
    label(14.0, Align2::LEFT_CENTER, "Player");
    for (name, right) in COLUMNS {
        label(right, Align2::RIGHT_CENTER, name);
    }
    // In a run that nobody completed, it says nothing about a player.
    let done = players.iter().any(|p| p.completed == Some(true));
    let accent = cx.accent;
    let status = cx.snapshot.bungie.status;
    ScrollArea::vertical()
        .id_salt("run players")
        .max_height(LIST)
        .show(card.ui, |ui| {
            for (i, player) in players.iter().enumerate() {
                let open = cx.state.run_player == Some(i);
                let left_early = done && player.completed == Some(false);
                if player_row(ui, i, player, open, left_early, accent) {
                    let open = (!open).then_some(i);
                    cx.state.run_player = open;
                    cx.send(UiCommand::OpenPlayer(open));
                }
                if open {
                    more_row(ui, player);
                    weapon_rows(ui, &player.weapons, status);
                }
            }
        });
    if players.len() > 1 {
        let rect = card.space(ROW);
        let painter = card.ui.painter();
        let at = rect.left_center() + vec2(14.0, 0.0);
        text(
            painter,
            at,
            Align2::LEFT_CENTER,
            "Team",
            ui_font(12.0),
            HINT,
        );
        let sum = |of: fn(&RunPlayer) -> Option<u32>| {
            let all: Option<Vec<u32>> = players.iter().map(of).collect();
            all.map(|all| all.iter().fold(0, |a: u32, b| a.saturating_add(*b)))
        };
        let (kills, deaths) = (sum(|p| p.kills), sum(|p| p.deaths));
        let cells = [
            number(kills),
            number(deaths),
            number(sum(|p| p.assists)),
            ratio(kills, deaths),
        ];
        cells_at(ui_of(card), rect, &cells, SEGMENT);
    }
    card.note("Click a player for more. A dash is something Bungie does not say.");
}

fn ui_of<'a>(card: &'a Card<'_>) -> &'a Ui {
    card.ui
}

fn cells_at(ui: &Ui, rect: Rect, cells: &[String], color: Color32) {
    for (cell, (_, right)) in cells.iter().zip(COLUMNS) {
        let at = pos2(rect.left() + right, rect.center().y);
        text(
            ui.painter(),
            at,
            Align2::RIGHT_CENTER,
            cell,
            mono(11.5),
            color,
        );
    }
}

/// True if it was clicked.
fn player_row(
    ui: &mut Ui,
    index: usize,
    player: &RunPlayer,
    open: bool,
    left_early: bool,
    accent: Accent,
) -> bool {
    let (_, rect) = ui.allocate_space(vec2(WIDTH, ROW));
    let response = click_area(ui, ui.scope_id().with(("player", index)), rect, true);
    if open || response.hovered() {
        let fill = rect.shrink2(vec2(6.0, 1.0));
        ui.painter().rect_filled(fill, 7.0, TILE);
    }
    let (name, value) = if left_early {
        (HINT, HINT)
    } else if open {
        (accent.main, VALUE)
    } else {
        (TEXT, VALUE)
    };
    let at = rect.left_center() + vec2(14.0, 0.0);
    let name = text_elided(ui.painter(), at, 160.0, &player.name, ui_font(12.5), name);
    let class = match (left_early, player.class.as_str()) {
        (false, class) => class.to_owned(),
        (true, "") => "left early".to_owned(),
        (true, class) => format!("{class}, left early"),
    };
    let from = name.right() + 10.0;
    let room = rect.left() + 320.0 - from;
    text_elided(
        ui.painter(),
        pos2(from, at.y),
        room,
        &class,
        ui_font(11.0),
        HINT,
    );
    let cells = [
        number(player.kills),
        number(player.deaths),
        number(player.assists),
        ratio(player.kills, player.deaths),
        or_dash(player.time_played.map(clock)),
    ];
    cells_at(ui, rect, &cells, value);
    response.clicked()
}

fn more_row(ui: &mut Ui, player: &RunPlayer) {
    let (_, rect) = ui.allocate_space(vec2(WIDTH, 28.0));
    let mut x = rect.left() + 14.0;
    for (label, count) in [
        ("Precision", player.precision_kills),
        ("Grenade", player.grenade_kills),
        ("Melee", player.melee_kills),
        ("Super", player.super_kills),
    ] {
        let at = pos2(x, rect.center().y - 2.0);
        let left = Align2::LEFT_CENTER;
        let end = text(ui.painter(), at, left, label, ui_font(11.0), HINT).right();
        let at = pos2(end + 7.0, at.y);
        let end = text(ui.painter(), at, left, &number(count), mono(11.5), VALUE);
        x = end.right() + 24.0;
    }
}

/// All of them. The list of players scrolls.
fn weapon_rows(ui: &mut Ui, weapons: &[RunWeapon], status: BungieStatus) {
    let left = Align2::LEFT_CENTER;
    let right = Align2::RIGHT_CENTER;
    let head = ui.allocate_space(vec2(WIDTH, WEAPON_ROW)).1;
    let place = |rect: Rect, x: f32| pos2(rect.left() + x, rect.center().y);
    let painter = ui.painter().clone();
    if weapons.is_empty() {
        let note = "No weapons in the report.";
        text(&painter, place(head, 14.0), left, note, ui_font(11.0), HINT);
        return;
    }
    text(
        &painter,
        place(head, 14.0),
        left,
        "Weapon",
        ui_font(10.5),
        HINT,
    );
    for (label, x) in WEAPON_COLUMNS {
        text(&painter, place(head, x), right, label, ui_font(10.5), HINT);
    }
    // Known names stay as they are when Bungie has a problem.
    let waits = !matches!(status, BungieStatus::Ready | BungieStatus::Loading);
    if waits && weapons.iter().any(|weapon| weapon.name.is_none()) {
        let at = place(head, 460.0);
        text_elided(&painter, at, 126.0, status.help(), ui_font(10.5), HINT);
    }
    for weapon in weapons {
        let rect = ui.allocate_space(vec2(WIDTH, WEAPON_ROW)).1;
        let (name, color) = match &weapon.name {
            Some(name) => (name.as_str(), VALUE),
            None => ("Looking up", HINT),
        };
        text_elided(
            &painter,
            place(rect, 14.0),
            290.0,
            name,
            ui_font(11.5),
            color,
        );
        let counts = [weapon.kills, weapon.precision_kills];
        for (count, (_, x)) in counts.into_iter().zip(WEAPON_COLUMNS) {
            text(
                &painter,
                place(rect, x),
                right,
                &number(count),
                mono(11.5),
                VALUE,
            );
        }
    }
    ui.allocate_space(vec2(WIDTH, 6.0));
}

fn or_dash(value: Option<String>) -> String {
    value.unwrap_or_else(|| "-".to_owned())
}

fn number(value: Option<u32>) -> String {
    or_dash(value.map(|n| n.to_string()))
}

/// Kills for each death. Without a death, all of them.
fn ratio(kills: Option<u32>, deaths: Option<u32>) -> String {
    let ratio = kills
        .zip(deaths)
        .map(|(k, d)| f64::from(k) / f64::from(d.max(1)));
    or_dash(ratio.map(|r| format!("{r:.2}")))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn what_is_not_known_is_a_dash_and_never_0() {
        assert_eq!(number(None), "-");
        assert_eq!(number(Some(0)), "0");
        assert_eq!(or_dash(None::<Duration>.map(clock)), "-");
        assert_eq!(ratio(Some(7), Some(2)), "3.50");
        assert_eq!(ratio(Some(7), Some(0)), "7.00");
        assert_eq!(ratio(Some(7), None), "-");
        assert_eq!(ratio(None, Some(2)), "-");
    }
}
