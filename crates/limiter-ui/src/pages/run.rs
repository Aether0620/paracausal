//! The details of a run, in a window of their own.
//!
//! A deferred viewport, like the overlay: it is drawn when something in it
//! changes, and neither waits for the main window nor makes it draw.

use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{
    pos2, vec2, Align2, Context, CursorIcon, Key, Pos2, Rect, ResizeDirection, Sense, Stroke,
    StrokeKind, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};
use limiter_model::{
    AppSnapshot, BungieRun, BungieStatus, RunDetails, RunPlayer, RunReport, RunWeapon, ScreenRect,
    UiCommand, WindowReason,
};

use super::instance::{age, result_color};
use super::Cx;
use crate::icons::Icon;
use crate::overlay::{lock, Shared};
use crate::theme::*;
use crate::widgets::{
    button_at, click_area, clock, header, scroll, text, text_elided, text_wrapped, CARD_RADIUS,
};
use crate::window::Place;

const SIZE: Vec2 = vec2(640.0, 640.0);
/// Everything in the table still has room.
const MIN_SIZE: Vec2 = vec2(520.0, 360.0);
const TITLE_HEIGHT: f32 = 40.0;
/// Left and right of the contents.
const MARGIN: f32 = 20.0;
const ROW: f32 = 34.0;
/// Smallest size of a weapon. They get wider to fill the line.
const CELL: Vec2 = vec2(136.0, 54.0);
const GAP: f32 = 8.0;
/// Right edges of the columns, from the right.
const COLUMNS: [(&str, f32); 4] = [
    ("Kills", 186.0),
    ("Deaths", 126.0),
    ("Assists", 66.0),
    ("K/D", 12.0),
];
/// Left edge of the class, from the right.
const CLASS: f32 = 316.0;

pub fn run_viewport() -> ViewportId {
    ViewportId::from_hash_of("limiter run")
}

/// What is open in the window, and where it was last. Positions are in pixels,
/// since points differ between monitors.
#[derive(Default)]
pub struct RunWindow {
    pub open: Option<i64>,
    /// The player with more details.
    pub player: Option<usize>,
    /// Position and size, in points, that the window was made with. They stay
    /// the same while it is open, or it would jump back.
    start: Option<(Pos2, Vec2)>,
    /// Where it belongs, until its first frame has checked that.
    wanted: Option<Pos2>,
    /// Position and size when it was drawn last.
    last: Option<(Pos2, Vec2)>,
    /// Escape belongs to a capture in the main window.
    capturing: bool,
}

impl RunWindow {
    /// Whether the main window has to run to open or close it.
    pub fn is_outdated(&self) -> bool {
        self.open.is_some() != self.start.is_some()
    }
}

/// Opens the run in the window, or brings the window to the front if it is
/// there already. Only for a click of the user, since it takes the focus.
pub fn open(ctx: &Context, cx: &mut Cx<'_>, run: i64) {
    let mut window = lock(&cx.shared.run);
    if window.start.is_some() {
        let id = run_viewport();
        ctx.send_viewport_cmd_to(id, ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(id, ViewportCommand::Focus);
    }
    if window.open == Some(run) {
        return;
    }
    window.open = Some(run);
    // The user, who comes first.
    window.player = Some(0);
    cx.commands.push(UiCommand::OpenRun(Some(run)));
}

fn close(ctx: &Context, shared: &Shared) {
    if lock(&shared.run).open.take().is_some() {
        shared.backend.send(UiCommand::OpenRun(None));
        // It goes once the main window no longer asks for it.
        ctx.request_repaint_of(ViewportId::ROOT);
    }
}

fn find(snapshot: &AppSnapshot, id: i64) -> Option<&BungieRun> {
    let run = snapshot.bungie.runs.iter().find(|run| run.id == id);
    run.filter(|_| snapshot.bungie_key)
}

/// Opens, keeps or closes the window. Call on every frame of the main window.
pub fn show(ctx: &Context, shared: &Arc<Shared>, snapshot: &AppSnapshot, capturing: bool) {
    let open = lock(&shared.run).open;
    let Some(run) = open.and_then(|id| find(snapshot, id)) else {
        let reason = match open {
            Some(_) => WindowReason::NothingToShow,
            None => WindowReason::User,
        };
        shared.run_window.close(&*shared.backend, reason);
        close(ctx, shared);
        lock(&shared.run).start = None;
        return;
    };
    let name = run.name.as_deref().unwrap_or("Run");
    let mut window = lock(&shared.run);
    window.capturing = capturing;
    let start = window.start.unwrap_or_else(|| {
        let points = ctx.pixels_per_point();
        let main = ctx.input(|i| i.viewport().outer_rect).map(|r| r * points);
        let size = window.last.map_or(SIZE, |(_, size)| size.max(MIN_SIZE));
        let last = window.last.map(|(at, _)| at);
        let at = place(last, main, size * points, &shared.backend.screens());
        window.wanted = Some(at);
        (at / points, size)
    });
    window.start = Some(start);
    drop(window);
    let builder = ViewportBuilder::default()
        .with_title(format!("{name} - {}", crate::APP_NAME))
        .with_position(start.0)
        .with_inner_size(start.1)
        .with_min_inner_size(MIN_SIZE)
        .with_resizable(true)
        .with_maximize_button(false)
        .with_decorations(false)
        .with_transparent(true);
    let window = &shared.run_window;
    let builder = window.open(ctx, run_viewport(), builder, WindowReason::User);
    let state = shared.clone();
    ctx.show_viewport_deferred(run_viewport(), builder, move |ui, _| {
        let began = Instant::now();
        draw(ui, &state);
        state.run_frames.count(ui.ctx(), began);
    });
}

/// Where to open the window, in pixels: where it was, or else beside the main
/// window. Always so that its title bar can be reached.
fn place(last: Option<Pos2>, main: Option<Rect>, size: Vec2, screens: &[ScreenRect]) -> Pos2 {
    let screens: Vec<Rect> = screens
        .iter()
        .map(|s| {
            let min = pos2(s.x as f32, s.y as f32);
            Rect::from_min_size(min, vec2(s.width as f32, s.height as f32))
        })
        .collect();
    let can_be_reached = |at: Pos2| {
        let title = Rect::from_min_size(at, vec2(size.x, TITLE_HEIGHT));
        screens.iter().any(|screen| {
            let seen = screen.intersect(title);
            seen.width() >= 100.0 && seen.height() >= 20.0
        })
    };
    if let Some(at) = last.filter(|at| screens.is_empty() || can_be_reached(*at)) {
        return at;
    }
    let main = main.unwrap_or(Rect::from_min_size(pos2(100.0, 100.0), Vec2::ZERO));
    let beside = [
        pos2(main.right() + 12.0, main.top()),
        pos2(main.left() - 12.0 - size.x, main.top()),
    ];
    let fits = |at: &Pos2| {
        let window = Rect::from_min_size(*at, size);
        screens.iter().any(|screen| screen.contains_rect(window))
    };
    if let Some(at) = beside.into_iter().find(fits) {
        return at;
    }
    // Over the main window, on the screen that it is on.
    let over = main.min + vec2(48.0, 48.0);
    let distance = |screen: &Rect| screen.distance_sq_to_pos(main.center());
    let nearest = screens
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)));
    nearest.map_or(over, |screen| {
        let most = (screen.max - size).max(screen.min);
        over.clamp(screen.min, most)
    })
}

fn draw(ui: &mut Ui, shared: &Shared) {
    let ctx = ui.ctx().clone();
    let window = ui.max_rect();
    remember_place(&ctx, shared, window.size());
    shared
        .run_window
        .paint(&ctx, &*shared.backend, false, false, Place::Builder);
    let (open, capturing) = {
        let window = lock(&shared.run);
        (window.open, window.capturing)
    };
    let escape = !capturing && ctx.input(|i| i.key_pressed(Key::Escape));
    let leaves = escape || ctx.input(|i| i.viewport().close_requested());
    let snapshot = shared.backend.snapshot();
    let run = open.and_then(|id| find(&snapshot, id));
    let Some(run) = run.filter(|_| !leaves) else {
        return close(&ctx, shared);
    };
    let accent = Accent::new(shared.settings().general.accent);
    ui.painter().rect(
        window,
        CARD_RADIUS,
        BG,
        Stroke::new(1.0, DROP_BORDER),
        StrokeKind::Inside,
    );
    if title_bar(ui, window, run, accent) {
        return close(&ctx, shared);
    }
    let body = Rect::from_min_max(
        pos2(window.left() + MARGIN, window.top() + TITLE_HEIGHT),
        window.max - vec2(MARGIN, 10.0),
    );
    let top = summary(ui, body, run, accent, shared);
    let body = body.with_min_y(top + 18.0);
    match &run.report {
        RunReport::NotAsked | RunReport::Loading => {
            let note = waiting(snapshot.bungie.status);
            let (painter, font) = (ui.painter(), ui_font(12.5));
            text_wrapped(painter, body.min, body.width(), &note, font, SEGMENT);
        }
        RunReport::Failed(why) => failed(ui, body, run.id, why, shared),
        RunReport::Ready(details) => {
            players(ui, body, details, snapshot.bungie.status, accent, shared);
        }
    }
    resize_edges(ui, window);
}

/// Keeps the position for the next time. In its first frame the window is moved
/// if it is not where it should be, as happens if its monitor has another
/// scaling than that of the main window.
fn remember_place(ctx: &Context, shared: &Shared, size: Vec2) {
    let points = ctx.pixels_per_point();
    // `None` while it is minimised.
    let Some(outer) = ctx.input(|i| i.viewport().outer_rect) else {
        return;
    };
    let at = outer.min * points;
    let mut window = lock(&shared.run);
    match window.wanted.take() {
        Some(wanted) if (wanted - at).length() > 2.0 => {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(wanted / points));
        }
        _ => window.last = Some((at, size)),
    }
}

/// True if the user closes the window.
fn title_bar(ui: &Ui, window: Rect, run: &BungieRun, accent: Accent) -> bool {
    let bar = window.with_max_y(window.top() + TITLE_HEIGHT);
    let id = ui.scope_id();
    let drag = ui.interact(bar, id.with("title bar"), Sense::click_and_drag());
    if drag.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    let painter = ui.painter();
    let y = bar.center().y;
    Icon::Logo.paint(painter, pos2(bar.left() + 24.0, y), 0.8, accent.main);
    let at = pos2(bar.left() + 40.0, y);
    let name = run.name.as_deref().unwrap_or("Loading");
    let room = bar.width() - 90.0;
    text_elided(painter, at, room, name, ui_font(12.0), SEGMENT);
    let line = bar.x_range().shrink(1.0);
    painter.hline(line, bar.bottom(), Stroke::new(1.0, DIVIDER));
    let button = Rect::from_center_size(pos2(bar.right() - 24.0, y), vec2(28.0, 28.0));
    let response = click_area(ui, id.with("close run"), button, true);
    let color = if response.hovered() { TEXT } else { SEGMENT };
    Icon::Close.paint(painter, button.center(), 0.9, color);
    response.on_hover_text("Close (Esc)").clicked()
}

/// The window has no frame of its own to pull at.
fn resize_edges(ui: &Ui, window: Rect) {
    use ResizeDirection as To;
    let corner = |at: Pos2| Rect::from_center_size(at, Vec2::splat(20.0)).intersect(window);
    let (near, far) = (window.min + Vec2::splat(5.0), window.max - Vec2::splat(5.0));
    let vertical = CursorIcon::ResizeVertical;
    let horizontal = CursorIcon::ResizeHorizontal;
    let (falling, rising) = (CursorIcon::ResizeNwSe, CursorIcon::ResizeNeSw);
    // The corners last, since they are on top of the edges.
    for (to, rect, cursor) in [
        (To::North, window.with_max_y(near.y), vertical),
        (To::South, window.with_min_y(far.y), vertical),
        (To::West, window.with_max_x(near.x), horizontal),
        (To::East, window.with_min_x(far.x), horizontal),
        (To::NorthWest, corner(window.left_top()), falling),
        (To::SouthEast, corner(window.right_bottom()), falling),
        (To::NorthEast, corner(window.right_top()), rising),
        (To::SouthWest, corner(window.left_bottom()), rising),
    ] {
        let id = ui.scope_id().with(("resize", to as u8));
        let response = ui.interact(rect, id, Sense::drag()).on_hover_cursor(cursor);
        if response.drag_started() {
            let command = ViewportCommand::BeginResize(to);
            ui.ctx().send_viewport_cmd(command);
        }
    }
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

/// What the run was and how it went. Returns where it ends.
fn summary(ui: &Ui, body: Rect, run: &BungieRun, accent: Accent, shared: &Shared) -> f32 {
    let painter = ui.painter();
    let name = run.name.as_deref().unwrap_or("Loading");
    let at = body.min + vec2(0.0, 30.0);
    text_elided(painter, at, body.width(), name, semibold(21.0), TEXT);
    let result = run.result.as_deref();
    let date = run.started.map(|started| {
        let ago = format!("{} ago", age(started));
        match shared.backend.date(started) {
            Some(date) => format!("{date}  ({ago})"),
            None => ago,
        }
    });
    let shown_result = or_dash(result.map(str::to_owned));
    let duration = or_dash(run.duration.map(clock));
    for (x, label, value, color) in [
        (0.0, "Result", shown_result, result_color(result, accent)),
        (150.0, "Duration", duration, TEXT),
        (250.0, "Date", or_dash(date), TEXT),
    ] {
        let at = body.min + vec2(x, 62.0);
        text(painter, at, Align2::LEFT_CENTER, label, ui_font(10.5), HINT);
        let at = at + vec2(0.0, 18.0);
        let room = body.right() - at.x;
        text_elided(painter, at, room, &value, semibold(13.5), color);
    }
    body.top() + 92.0
}

fn failed(ui: &Ui, body: Rect, id: i64, why: &str, shared: &Shared) {
    let (painter, font) = (ui.painter(), ui_font(12.5));
    let galley = painter.layout(why.to_owned(), font, WARNING, body.width());
    let bottom = body.top() + galley.size().y;
    painter.galley(body.min, galley, WARNING);
    let button = Rect::from_min_size(pos2(body.left(), bottom + 12.0), vec2(84.0, 30.0));
    if button_at(ui, ui.scope_id().with("retry"), button, "Try again", true).clicked() {
        shared.backend.send(UiCommand::OpenRun(Some(id)));
    }
}

fn players(
    ui: &mut Ui,
    body: Rect,
    details: &RunDetails,
    status: BungieStatus,
    accent: Accent,
    shared: &Shared,
) {
    let players = &details.players;
    let painter = ui.painter();
    let line = body.top() + 6.0;
    header(painter, pos2(body.left(), line), "Players", SEGMENT);
    let mut more = vec![match players.len() {
        1 => "1 player".to_owned(),
        n => format!("{n} players"),
    }];
    match details.from_start {
        Some(true) => more.push("from the beginning".to_owned()),
        Some(false) => more.push("from a checkpoint".to_owned()),
        None => {}
    }
    let more = more.join("  \u{b7}  ");
    let at = pos2(body.right(), line);
    text(
        painter,
        at,
        Align2::RIGHT_CENTER,
        &more,
        ui_font(11.0),
        HINT,
    );
    let line = line + 24.0;
    let label = |x: f32, anchor, name: &str| {
        text(painter, pos2(x, line), anchor, name, ui_font(10.5), HINT);
    };
    label(body.left() + 12.0, Align2::LEFT_CENTER, "Name");
    label(body.right() - CLASS, Align2::LEFT_CENTER, "Class");
    for (name, right) in COLUMNS {
        label(body.right() - right, Align2::RIGHT_CENTER, name);
    }
    let list = body.with_min_y(line + 12.0);
    let divider = Stroke::new(1.0, DIVIDER);
    painter.hline(list.x_range(), list.top() - 2.0, divider);

    // In a run that nobody completed, it says nothing about a player.
    let done = players.iter().any(|p| p.completed == Some(true));
    let opened = lock(&shared.run).player;
    let bar = body.right() + 8.0;
    scroll(ui, accent, "run players", list, bar, |ui| {
        for (i, player) in players.iter().enumerate() {
            let open = opened == Some(i);
            let left_early = done && player.completed == Some(false);
            if player_row(ui, i, player, open, left_early, accent) {
                let open = (!open).then_some(i);
                lock(&shared.run).player = open;
                shared.backend.send(UiCommand::OpenPlayer(open));
                ui.ctx().request_repaint();
            }
            if open {
                opened_player(ui, player, status);
            }
        }
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 30.0));
        let note = "Click a player for weapons and more. A dash is something Bungie does not say.";
        let (at, room) = (rect.left_center() + vec2(12.0, 0.0), rect.width() - 12.0);
        text_elided(ui.painter(), at, room, note, ui_font(10.5), HINT);
    });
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
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
    let response = click_area(ui, ui.scope_id().with(("player", index)), rect, true);
    let painter = ui.painter();
    let fill = rect.shrink2(vec2(0.0, 1.0));
    if player.is_user {
        painter.rect_filled(fill, 7.0, accent.dark.gamma_multiply(0.6));
        let mark = Rect::from_min_size(fill.min, vec2(3.0, fill.height()));
        painter.rect_filled(mark, 1.5, accent.main);
    } else if open || response.hovered() {
        painter.rect_filled(fill, 7.0, TILE);
    }
    let y = rect.center().y;
    let (left, class) = (rect.left() + 12.0, rect.right() - CLASS);
    let (font, color) = match (player.is_user, left_early) {
        (true, _) => (semibold(13.5), TEXT),
        (false, false) => (ui_font(13.0), VALUE),
        (false, true) => (ui_font(13.0), SEGMENT),
    };
    let mark = if left_early { 62.0 } else { 0.0 };
    let room = class - left - mark - 10.0;
    let name = text_elided(painter, pos2(left, y), room, &player.name, font, color);
    if left_early {
        let (at, font) = (pos2(name.right() + 8.0, y + 1.0), ui_font(10.5));
        text(
            painter,
            at,
            Align2::LEFT_CENTER,
            "left early",
            font,
            WARNING,
        );
    }
    let known = Some(&player.class).filter(|class| !class.is_empty());
    let shown = or_dash(known.cloned());
    text_elided(
        painter,
        pos2(class, y),
        74.0,
        &shown,
        ui_font(11.5),
        SEGMENT,
    );
    let (main, other) = (mono_bold(13.0), mono(12.5));
    let ratio_color = if player.is_user { accent.main } else { TEXT };
    let cells = [
        (number(player.kills), main.clone(), TEXT),
        (number(player.deaths), other.clone(), VALUE),
        (number(player.assists), other, VALUE),
        (ratio(player.kills, player.deaths), main, ratio_color),
    ];
    for ((cell, font, color), (_, right)) in cells.into_iter().zip(COLUMNS) {
        let at = pos2(rect.right() - right, y);
        text(painter, at, Align2::RIGHT_CENTER, &cell, font, color);
    }
    response.clicked()
}

/// What matters less, in one line.
fn less_important(player: &RunPlayer) -> String {
    [
        ("Time played", or_dash(player.time_played.map(clock))),
        ("Precision", number(player.precision_kills)),
        ("Grenade", number(player.grenade_kills)),
        ("Melee", number(player.melee_kills)),
        ("Super", number(player.super_kills)),
    ]
    .map(|(label, value)| format!("{label} {value}"))
    .join("  \u{b7}  ")
}

fn opened_player(ui: &mut Ui, player: &RunPlayer, status: BungieStatus) {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 58.0));
    let (left, room) = (rect.left() + 12.0, rect.width() - 12.0);
    let painter = ui.painter();
    let (at, less) = (pos2(left, rect.top() + 14.0), less_important(player));
    text_elided(painter, at, room, &less, ui_font(11.0), HINT);
    let line = rect.top() + 42.0;
    let weapons = &player.weapons;
    if weapons.is_empty() {
        let (at, note) = (pos2(left, line - 4.0), "No weapons in the report.");
        text_elided(painter, at, room, note, ui_font(11.5), SEGMENT);
        return;
    }
    header(painter, pos2(left, line), "Weapons", SEGMENT);
    // Known names stay as they are when Bungie has a problem.
    let waits = !matches!(status, BungieStatus::Ready | BungieStatus::Loading);
    if waits && weapons.iter().any(|weapon| weapon.name.is_none()) {
        let (at, room) = (pos2(left + 90.0, line), room - 90.0);
        text_elided(painter, at, room, status.help(), ui_font(10.5), HINT);
    }
    let lines = weapons.len().div_ceil(columns(room));
    let height = lines as f32 * (CELL.y + GAP) + 6.0;
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let area = rect.with_min_x(left);
    for (index, weapon) in weapons.iter().enumerate() {
        weapon_cell(ui, cell(area, index), index, weapon);
    }
}

/// How many weapons fit side by side.
fn columns(width: f32) -> usize {
    (((width + GAP) / (CELL.x + GAP)) as usize).max(1)
}

/// The place of a weapon: from left to right, and then on the next line.
fn cell(area: Rect, index: usize) -> Rect {
    let columns = columns(area.width());
    let width = (area.width() + GAP) / columns as f32 - GAP;
    let (column, line) = ((index % columns) as f32, (index / columns) as f32);
    let at = area.min + vec2(column * (width + GAP), line * (CELL.y + GAP));
    Rect::from_min_size(at, vec2(width, CELL.y))
}

fn weapon_cell(ui: &Ui, rect: Rect, index: usize, weapon: &RunWeapon) {
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, CARD);
    let (name, color) = match &weapon.name {
        Some(name) => (name.as_str(), SEGMENT),
        None => ("Looking up", HINT),
    };
    let (at, room) = (rect.min + vec2(12.0, 16.0), rect.width() - 22.0);
    text_elided(painter, at, room, name, ui_font(11.5), color);
    let (at, kills) = (rect.min + vec2(12.0, 35.0), number(weapon.kills));
    text(
        painter,
        at,
        Align2::LEFT_CENTER,
        &kills,
        semibold(19.0),
        TEXT,
    );
    if let Some(name) = &weapon.name {
        let id = ui.scope_id().with(("weapon", index));
        ui.interact(rect, id, Sense::hover()).on_hover_text(name);
    }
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
        let player = RunPlayer {
            time_played: Some(Duration::from_secs(601)),
            grenade_kills: Some(0),
            ..Default::default()
        };
        let parts = [
            "Time played 10:01",
            "Precision -",
            "Grenade 0",
            "Melee -",
            "Super -",
        ];
        assert_eq!(less_important(&player), parts.join("  \u{b7}  "));
    }

    #[test]
    fn weapons_wrap_at_every_width() {
        assert_eq!(columns(10.0), 1);
        assert_eq!(columns(CELL.x * 2.0 + GAP - 1.0), 1);
        assert_eq!(columns(CELL.x * 2.0 + GAP), 2);
        for width in [100.0, 468.0, 588.0, 900.0, 1900.0] {
            let area = Rect::from_min_size(pos2(30.0, 50.0), vec2(width, 1000.0));
            let cells: Vec<Rect> = (0..23).map(|index| cell(area, index)).collect();
            assert_eq!(cells[0].min, area.min);
            let last = cells[columns(width) - 1];
            assert!((last.right() - area.right()).abs() < 0.1, "{width}: {last}");
            for pair in cells.windows(2) {
                let right = pair[1].left() - pair[0].right();
                let beside = pair[1].top() == pair[0].top() && (right - GAP).abs() < 0.1;
                let below = pair[1].left() == area.left() && pair[1].top() > pair[0].bottom();
                assert!(beside || below, "{width}: {pair:?}");
            }
        }
    }

    #[test]
    fn the_window_opens_where_it_can_be_reached() {
        let screen = |x, y, width, height| ScreenRect {
            x,
            y,
            width,
            height,
        };
        let one = [screen(0, 0, 1920, 1040)];
        // The second one is on the left.
        let two = [one[0], screen(-2560, -200, 2560, 1400)];
        let main = |x, y| Some(Rect::from_min_size(pos2(x, y), vec2(760.0, 800.0)));
        let size = vec2(640.0, 640.0);
        let near = pos2(872.0, 80.0);

        // Beside the main window, where there is room.
        assert_eq!(place(None, main(100.0, 80.0), size, &one), near);
        let left = place(None, main(1100.0, 80.0), size, &one);
        assert_eq!(left, pos2(448.0, 80.0));
        let other = place(None, main(-2500.0, 0.0), size, &two);
        assert_eq!(other, pos2(-1728.0, 0.0));
        // Not enough on either side, or a main window that is mostly outside.
        for main in [
            main(580.0, 120.0),
            main(1500.0, 900.0),
            main(-700.0, -790.0),
            None,
        ] {
            let window = Rect::from_min_size(place(None, main, size, &one), size);
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1040.0));
            assert!(screen.contains_rect(window), "{main:?}: {window}");
        }

        // Where it was, also partly outside, but not on a monitor that is gone.
        for at in [pos2(-2000.0, 100.0), pos2(1700.0, 900.0)] {
            assert_eq!(place(Some(at), main(100.0, 80.0), size, &two), at);
        }
        for at in [
            pos2(-2000.0, 100.0),
            pos2(300.0, 1035.0),
            pos2(300.0, -39.0),
        ] {
            let new = place(Some(at), main(100.0, 80.0), size, &one);
            assert_eq!(new, near, "not {at}");
        }
        // Nothing is known about the screens.
        assert_eq!(place(None, main(0.0, 0.0), size, &[]), pos2(48.0, 48.0));
    }
}
