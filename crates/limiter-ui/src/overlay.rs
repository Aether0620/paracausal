//! The in-game overlay: a transparent, click-through, always-on-top window
//! with movable widgets, and a second small window for the crosshair.
//!
//! Both are deferred viewports. They redraw on their own, when the snapshot
//! changes or a running clock ticks, without the main window redrawing. While
//! they show nothing they are not redrawn at all.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

use eframe::egui::{
    pos2, vec2, Align2, Color32, Context, CursorIcon, FontId, Key, Painter, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Ui, Vec2, ViewportBuilder, ViewportId,
};
use limiter_model::{
    key_label, AppSnapshot, AppWindow, BadgePosition, Direction, Level, MacroStatus, ModuleId,
    ModuleState, Notification, Port, ScreenRect, Settings, TimerState, WidgetId, WidgetSettings,
    WindowReason, WIDGET_SCALE,
};

use crate::backend::Backend;
use crate::crosshair;
use crate::icons::{direction_arrows, Icon};
use crate::images::Images;
use crate::pages::run::{run_viewport, RunWindow};
use crate::theme::{
    mono, mono_bold, semibold, ui_font, Accent, WidgetColors, BG, DIVIDER, HINT, TEXT, VALUE,
};
use crate::widgets::{accent_button_at, bytes, clock, clock_tenths};
use crate::window::Window;

pub fn overlay_viewport() -> ViewportId {
    ViewportId::from_hash_of("limiter overlay")
}

pub fn crosshair_viewport() -> ViewportId {
    ViewportId::from_hash_of("limiter crosshair")
}

/// State shared by the main window and the overlay windows.
pub struct Shared {
    pub backend: Arc<dyn Backend>,
    pub settings: RwLock<Arc<Settings>>,
    pub images: Mutex<Images>,
    /// Widgets can be dragged.
    pub editing: AtomicBool,
    /// Widgets changed in edit mode, waiting for the main window to save them.
    pub moved: Mutex<Vec<(WidgetId, WidgetSettings)>>,
    /// The window with the details of a run.
    pub run: Mutex<RunWindow>,
    pub(crate) run_window: Window,
    overlay: OverlayWindow,
    crosshair: OverlayWindow,
    /// What the overlay and the crosshair depended on in the last root frame.
    wanted: Mutex<Wanted>,
}

/// The overlay or the crosshair window.
struct OverlayWindow {
    window: Window,
    /// Something is on it, or is about to be.
    drawn: AtomicBool,
}

impl OverlayWindow {
    fn new(kind: AppWindow) -> Self {
        Self {
            window: Window::new(kind),
            drawn: AtomicBool::new(false),
        }
    }

    fn close(&self, shared: &Shared, reason: WindowReason) {
        self.window.close(&*shared.backend, reason);
        self.drawn.store(false, Ordering::SeqCst);
    }

    /// Call at the start of every frame of the window.
    fn set_up(&self, ctx: &Context, shared: &Shared) {
        let protect = shared.settings().overlay.hide_from_recordings;
        self.window.paint(ctx, &*shared.backend, true, protect);
    }

    /// Runs `draws` to find out whether this frame shows anything. Until then
    /// the window counts as drawn, so that a snapshot published in the
    /// meantime always leads to another frame.
    fn begin<T>(&self, draws: impl FnOnce() -> Option<T>) -> Option<T> {
        self.drawn.store(true, Ordering::SeqCst);
        let drawn = draws();
        self.drawn.store(drawn.is_some(), Ordering::SeqCst);
        drawn
    }

    /// Whether a new snapshot has to be painted.
    fn needs_frame(&self, draws: bool) -> bool {
        draws || self.drawn.load(Ordering::SeqCst)
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub fn new(backend: Arc<dyn Backend>, settings: Settings) -> Self {
        Self {
            backend,
            settings: RwLock::new(Arc::new(settings)),
            images: Mutex::default(),
            editing: AtomicBool::new(false),
            moved: Mutex::default(),
            run: Mutex::default(),
            run_window: Window::new(AppWindow::Run),
            overlay: OverlayWindow::new(AppWindow::Overlay),
            crosshair: OverlayWindow::new(AppWindow::Crosshair),
            wanted: Mutex::default(),
        }
    }

    /// Looks after the windows. Call at the start of every root frame, also
    /// while the main window is minimised.
    pub(crate) fn check_windows(&self, ctx: &Context, now: Instant) {
        for (window, id) in [
            (&self.overlay.window, overlay_viewport()),
            (&self.crosshair.window, crosshair_viewport()),
            (&self.run_window, run_viewport()),
        ] {
            window.check(ctx, id, &*self.backend, now);
        }
    }

    pub fn settings(&self) -> Arc<Settings> {
        self.settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn is_editing(&self) -> bool {
        self.editing.load(Ordering::Relaxed)
    }

    /// Whether the overlay has to be painted for a new snapshot: it shows
    /// something, or still has to be emptied.
    pub(crate) fn overlay_needs_frame(&self, snapshot: &AppSnapshot) -> bool {
        let draws = overlay_draws(&self.settings(), snapshot, self.is_editing());
        self.overlay.needs_frame(draws)
    }

    /// The same for the crosshair.
    pub(crate) fn crosshair_needs_frame(&self, snapshot: &AppSnapshot) -> bool {
        let draws = crosshair_draws(&self.settings(), snapshot);
        self.crosshair.needs_frame(draws)
    }
}

// ---- Windows ----

/// What decides whether the overlay and the crosshair have a window. Tells why
/// that changed.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wanted {
    editing: bool,
    running: bool,
    paused: bool,
}

impl Wanted {
    pub fn new(snapshot: &AppSnapshot, editing: bool) -> Self {
        Self {
            editing,
            running: snapshot.game.running,
            paused: game_paused(snapshot),
        }
    }

    /// Why the overlay was opened, if that is new.
    fn opens(self, before: Self) -> WindowReason {
        if self.editing && !before.editing {
            WindowReason::Editing
        } else if self.running && !before.running {
            WindowReason::GameStarted
        } else if self.paused && !before.paused {
            WindowReason::GamePaused
        } else {
            WindowReason::TurnedOn
        }
    }

    /// Why it was closed.
    fn closes(self, before: Self) -> WindowReason {
        if before.editing && !self.editing {
            WindowReason::EditingDone
        } else if before.running && !self.running {
            WindowReason::GameClosed
        } else if before.paused && !self.paused {
            WindowReason::PauseEnded
        } else {
            WindowReason::TurnedOff
        }
    }

    /// Only the game matters for the crosshair.
    fn of_crosshair(self) -> Self {
        Self {
            running: self.running,
            ..Self::default()
        }
    }
}

/// Which overlay windows should exist, and where, in points.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Windows {
    overlay: Option<Rect>,
    crosshair: Option<Rect>,
}

impl Windows {
    /// `monitor` is the size of the main window's monitor in points.
    pub fn plan(
        settings: &Settings,
        snapshot: &AppSnapshot,
        editing: bool,
        monitor: Option<Vec2>,
        pixels_per_point: f32,
    ) -> Self {
        let screen = match snapshot.game.window {
            Some(ScreenRect {
                x,
                y,
                width,
                height,
            }) if width > 0 && height > 0 => Rect::from_min_size(
                pos2(x as f32, y as f32) / pixels_per_point,
                vec2(width as f32, height as f32) / pixels_per_point,
            ),
            _ => Rect::from_min_size(Pos2::ZERO, monitor.unwrap_or(vec2(1920.0, 1080.0))),
        };
        let o = &settings.overlay;
        let overlay = editing
            || (o.visible && (snapshot.game.running || o.always_visible || game_paused(snapshot)));
        let crosshair = settings.crosshair.enabled && snapshot.game.running;
        // One pixel short of the full screen, or Windows treats the window
        // as a fullscreen app, which breaks transparency.
        let overlay_rect = screen.with_max_y(screen.bottom() - 1.0 / pixels_per_point);
        let side = crosshair::extent(&settings.crosshair) / pixels_per_point;
        Self {
            overlay: overlay.then_some(overlay_rect),
            crosshair: crosshair
                .then(|| Rect::from_center_size(screen.center(), Vec2::splat(side))),
        }
    }

    /// Opens, updates or closes the windows. Call on every root frame.
    pub fn show(self, ctx: &Context, shared: &Arc<Shared>, wanted: Wanted) {
        let before = std::mem::replace(&mut *lock(&shared.wanted), wanted);
        if let Some(rect) = self.overlay {
            let builder = window(OVERLAY, rect).with_mouse_passthrough(!shared.is_editing());
            let (id, reason) = (overlay_viewport(), wanted.opens(before));
            let builder = shared.overlay.window.open(ctx, id, builder, reason);
            let state = shared.clone();
            ctx.show_viewport_deferred(id, builder, move |ui, _| {
                paint_window(ui, &state, overlay_viewport());
            });
        } else {
            shared.overlay.close(shared, wanted.closes(before));
        }
        let (wanted, before) = (wanted.of_crosshair(), before.of_crosshair());
        if let Some(rect) = self.crosshair {
            let builder = window(CROSSHAIR, rect).with_mouse_passthrough(true);
            let (id, reason) = (crosshair_viewport(), wanted.opens(before));
            let builder = shared.crosshair.window.open(ctx, id, builder, reason);
            let state = shared.clone();
            ctx.show_viewport_deferred(id, builder, move |ui, _| {
                paint_window(ui, &state, crosshair_viewport());
            });
        } else {
            shared.crosshair.close(shared, wanted.closes(before));
        }
    }
}

const OVERLAY: &str = "Overlay";
const CROSSHAIR: &str = "Crosshair";

fn title(name: &str) -> String {
    format!("{} {name}", crate::APP_NAME)
}

fn window(name: &str, rect: Rect) -> ViewportBuilder {
    ViewportBuilder::default()
        .with_title(title(name))
        .with_position(rect.min)
        .with_inner_size(rect.size())
        .with_clamp_size_to_monitor_size(false)
        .with_decorations(false)
        .with_has_shadow(false)
        .with_resizable(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_taskbar(false)
        .with_active(false)
}

/// A frame of the overlay or the crosshair window.
pub(crate) fn paint_window(ui: &mut Ui, shared: &Shared, id: ViewportId) {
    if id == overlay_viewport() {
        shared.overlay.set_up(ui.ctx(), shared);
        show_overlay(ui, shared);
    } else {
        shared.crosshair.set_up(ui.ctx(), shared);
        show_crosshair(ui, shared);
    }
}

/// Whether the crosshair window shows the crosshair. Decides both what is
/// painted and which snapshots wake the window.
fn crosshair_draws(settings: &Settings, snapshot: &AppSnapshot) -> bool {
    let (s, game) = (&settings.crosshair, &snapshot.game);
    s.enabled && game.focused && !(s.hide_in_menus && game.in_menu)
}

fn show_crosshair(ui: &Ui, shared: &Shared) {
    let settings = shared.crosshair.begin(|| {
        let settings = shared.settings();
        crosshair_draws(&settings, &shared.backend.snapshot()).then_some(settings)
    });
    if let Some(settings) = settings {
        let center = ui.max_rect().center();
        let images = &mut lock(&shared.images);
        crosshair::paint(ui.ctx(), ui.painter(), center, &settings.crosshair, images);
    }
}

/// Smallest size of a widget, in pixels for each of its points. The smallest
/// text has 10 points.
const MIN_SIZE: f32 = 0.9;

/// How much larger than designed to draw a widget: the user's size on top of one
/// that follows from the height of the game. `height` is in points.
fn widget_scale(chosen: f32, height: f32, pixels_per_point: f32) -> f32 {
    // The overlay is one pixel shorter than the game.
    let pixels = height * pixels_per_point + 1.0;
    // Designed for 1080p.
    let automatic = (pixels / 1080.0).clamp(0.8, 2.5);
    let chosen = chosen.clamp(WIDGET_SCALE.0, WIDGET_SCALE.1);
    // Windows' own scaling must not count on top of that.
    (automatic * chosen).max(MIN_SIZE) / pixels_per_point
}

fn show_overlay(ui: &mut Ui, shared: &Shared) {
    let state = shared.overlay.begin(|| {
        let state = (
            shared.backend.snapshot(),
            shared.settings(),
            shared.is_editing(),
        );
        overlay_draws(&state.1, &state.0, state.2).then_some(state)
    });
    let Some((snapshot, settings, editing)) = state else {
        return;
    };
    let o = &settings.overlay;
    let screen = ui.max_rect();
    let pixels_per_point = ui.ctx().pixels_per_point();
    let accent = Accent::new(settings.general.accent);
    let highlight = o.color.unwrap_or(settings.general.accent);
    if editing {
        ui.painter()
            .rect_filled(screen, 0.0, Color32::from_black_alpha(90));
    }
    if o.app_icon {
        let app_icon = widget_scale(1.0, screen.height(), pixels_per_point);
        Icon::Logo.paint(
            ui.painter(),
            screen.min + Vec2::splat(16.0) * app_icon,
            1.6 * app_icon,
            crate::theme::color(highlight),
        );
    }

    let sample = editing.then(|| sample_snapshot(&snapshot));
    let snapshot = sample.as_ref().unwrap_or(&snapshot);
    let now = Instant::now();
    let mut next_tick = None;
    for id in WidgetId::ALL {
        let moved = lock(&shared.moved)
            .iter()
            .rev()
            .find(|(w, _)| *w == id)
            .map(|(_, look)| look.clone());
        let mut look = moved.unwrap_or_else(|| o.widget(id).clone());
        if !look.enabled {
            continue;
        }
        if id == WidgetId::Badges && o.badge_position == BadgePosition::Default {
            (look.x, look.y) = (0.5, 0.02);
        }
        let colors = WidgetColors::new(
            look.color.or(o.color),
            highlight,
            look.background_color.unwrap_or(o.background_color),
            o.background_opacity,
        );
        let draw = |scale| {
            let mut drawing = Drawing {
                painter: ui.painter(),
                shapes: Vec::new(),
                size: Vec2::ZERO,
                scale,
                colors,
                now,
                next_tick: None,
            };
            drawing.widget(id, &settings, snapshot, &mut lock(&shared.images));
            drawing
        };
        let scale = widget_scale(look.scale, screen.height(), pixels_per_point);
        let mut drawing = draw(scale);
        if drawing.size.x > screen.width() {
            // Such as many badges. Smaller, but never too small to read.
            let fitting = scale * screen.width() / drawing.size.x;
            drawing = draw(fitting.max(MIN_SIZE / pixels_per_point));
        }
        let Drawing {
            shapes,
            size,
            next_tick: tick,
            ..
        } = drawing;
        next_tick = [next_tick, tick].into_iter().flatten().min();
        if size == Vec2::ZERO {
            continue;
        }

        let free = (screen.size() - size).max(Vec2::ZERO);
        let rect = Rect::from_min_size(screen.min + free * vec2(look.x, look.y), size);
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(look.opacity);
        painter.extend(shapes.into_iter().map(|mut shape| {
            shape.translate(rect.min.to_vec2());
            shape
        }));
        if editing {
            edit_widget(ui, shared, id, look, rect, free, accent);
        }
    }

    if editing {
        edit_toolbar(ui, shared, screen, accent);
    } else if let Some(delay) = next_tick {
        ui.ctx().request_repaint_after(delay);
    }
}

fn game_paused(snapshot: &AppSnapshot) -> bool {
    snapshot.module(ModuleId::GamePause).is_active()
}

/// Whether the overlay window shows anything. Decides both what is painted and
/// which snapshots wake the window.
fn overlay_draws(settings: &Settings, snapshot: &AppSnapshot, editing: bool) -> bool {
    editing || settings.overlay.visible && shown_now(settings, snapshot)
}

/// Whether an open overlay draws its widgets. A paused game keeps it up even
/// behind another window, so that the user can see the game is frozen.
fn shown_now(settings: &Settings, snapshot: &AppSnapshot) -> bool {
    settings.overlay.always_visible || snapshot.game.focused || game_paused(snapshot)
}

/// Why the overlay does not show anything now, if so.
pub fn why_hidden(settings: &Settings, snapshot: &AppSnapshot) -> Option<&'static str> {
    if !settings.overlay.visible {
        Some("turned off with the eye button")
    } else if shown_now(settings, snapshot) {
        None
    } else if snapshot.game.running {
        Some("Destiny is not in front. See Always visible below.")
    } else {
        Some("Destiny is not running. See Always visible below.")
    }
}

// ---- Edit mode ----

fn edit_widget(
    ui: &Ui,
    shared: &Shared,
    id: WidgetId,
    mut look: WidgetSettings,
    rect: Rect,
    free: Vec2,
    accent: Accent,
) {
    let response = ui
        .interact(rect, ui.scope_id().with(id), Sense::drag())
        .on_hover_cursor(CursorIcon::Grab);
    let before = look.clone();
    if response.dragged() {
        let delta = response.drag_delta();
        if free.x > 0.0 {
            look.x = (look.x + delta.x / free.x).clamp(0.0, 1.0);
        }
        if free.y > 0.0 {
            look.y = (look.y + delta.y / free.y).clamp(0.0, 1.0);
        }
    }
    if response.hovered() {
        let wheel = ui.input(|i| i.smooth_scroll_delta().y);
        look.scale = (look.scale * (1.0 + wheel * 0.002)).clamp(WIDGET_SCALE.0, WIDGET_SCALE.1);
    }
    let active = response.hovered() || response.dragged();
    let color = if active { accent.main } else { HINT };
    ui.painter().rect_stroke(
        rect.expand(4.0),
        8.0,
        Stroke::new(1.0, color),
        StrokeKind::Outside,
    );
    if active {
        let above = rect.top() > 24.0;
        let (pos, anchor) = if above {
            (rect.left_top() - vec2(4.0, 8.0), Align2::LEFT_BOTTOM)
        } else {
            (rect.left_bottom() + vec2(-4.0, 8.0), Align2::LEFT_TOP)
        };
        ui.painter().text(
            pos,
            anchor,
            format!("{}  {:.0}%", id.label(), look.scale * 100.0),
            ui_font(12.0),
            TEXT,
        );
    }
    if look != before {
        let mut moved = lock(&shared.moved);
        moved.retain(|(w, _)| *w != id);
        moved.push((id, look));
        ui.ctx().request_repaint_of(ViewportId::ROOT);
    }
}

fn edit_toolbar(ui: &Ui, shared: &Shared, screen: Rect, accent: Accent) {
    let bar = Rect::from_center_size(
        pos2(screen.center().x, screen.bottom() - 90.0),
        vec2(430.0, 50.0),
    );
    let painter = ui.painter();
    painter.rect(bar, 12.0, BG, Stroke::new(1.0, DIVIDER), StrokeKind::Inside);
    painter.text(
        bar.left_center() + vec2(18.0, 0.0),
        Align2::LEFT_CENTER,
        "Drag widgets to move them, scroll over one to resize it",
        ui_font(12.0),
        VALUE,
    );
    let button = Rect::from_center_size(bar.right_center() - vec2(46.0, 0.0), vec2(68.0, 30.0));
    let done = accent_button_at(ui, ui.scope_id().with("done"), button, "Done", accent).clicked();
    if done || ui.input(|i| i.key_pressed(Key::Escape)) {
        shared.editing.store(false, Ordering::Relaxed);
        ui.ctx().request_repaint_of(ViewportId::ROOT);
        ui.ctx().request_repaint();
    }
}

/// Fills empty widgets with example content, so they can be seen and placed.
fn sample_snapshot(real: &AppSnapshot) -> AppSnapshot {
    let now = Instant::now();
    let mut s = real.clone();
    if !s.modules.values().any(ModuleState::is_active) {
        for id in [ModuleId::Dl3074, ModuleId::Block30k] {
            s.modules.entry(id).or_default().active_since = Some(now);
        }
    }
    if s.pressed_keys.is_empty() {
        s.pressed_keys = vec!["W".into(), "LShift".into()];
    }
    if s.macros.is_empty() && s.swap.is_none() {
        s.macros.push(MacroStatus {
            name: "Macro".into(),
            detail: "running".into(),
            progress: Some(0.5),
        });
    }
    if s.notifications.is_empty() {
        s.notifications.push(Notification {
            text: "Notifications appear here".into(),
            level: Level::Info,
        });
    }
    s
}

// ---- Widgets ----

/// Longest line of a notification.
const NOTE_WIDTH: f32 = 400.0;

/// Collects the shapes of one widget with its top left at the origin.
struct Drawing<'a> {
    painter: &'a Painter,
    shapes: Vec<Shape>,
    size: Vec2,
    scale: f32,
    colors: WidgetColors,
    now: Instant,
    /// When the shown content changes by itself.
    next_tick: Option<Duration>,
}

impl Drawing<'_> {
    fn widget(
        &mut self,
        id: WidgetId,
        settings: &Settings,
        snapshot: &AppSnapshot,
        images: &mut Images,
    ) {
        match id {
            WidgetId::Badges => self.badges(settings, snapshot, images),
            WidgetId::ActivityTimer => self.timer("ACTIVITY", snapshot.activity_timer, None, false),
            WidgetId::RunTimer => {
                self.timer("RUN", snapshot.run_timer, snapshot.run_best, true);
            }
            WidgetId::FirstInputTimer => {
                self.timer("FIRST INPUT", snapshot.first_input_timer, None, true);
            }
            WidgetId::NetMonitor => self.net_monitor(snapshot),
            WidgetId::KeyDisplay => self.keys(snapshot),
            WidgetId::MacroStatus => self.macros(settings, snapshot),
            WidgetId::Notifications => self.notifications(snapshot),
        }
    }

    /// Unscaled text; returns its unscaled width.
    fn text(&mut self, pos: Pos2, anchor: Align2, text: &str, font: FontId, color: Color32) -> f32 {
        let font = FontId::new(font.size * self.scale, font.family);
        let galley = self.painter.layout_no_wrap(text.to_owned(), font, color);
        let rect = anchor.anchor_size(pos * self.scale, galley.size());
        let width = rect.width() / self.scale;
        self.shapes.push(Shape::galley(rect.min, galley, color));
        width
    }

    fn width(&self, text: &str, font: FontId) -> f32 {
        let galley = self
            .painter
            .layout_no_wrap(text.to_owned(), font, Color32::WHITE);
        galley.size().x
    }

    fn rect(&mut self, rect: Rect, radius: f32, fill: Color32) {
        self.shapes.push(Shape::rect_filled(
            rect * self.scale,
            radius * self.scale,
            fill,
        ));
    }

    fn icon(&mut self, icon: Icon, center: Pos2, scale: f32, color: Color32) {
        let shapes = icon.shapes(self.painter, center * self.scale, scale * self.scale, color);
        self.shapes.extend(shapes);
    }

    /// Grows the widget to include this unscaled rect.
    fn grow(&mut self, rect: Rect) {
        self.size = self.size.max(rect.max.to_vec2() * self.scale);
    }

    fn panel(&mut self, rect: Rect) {
        self.rect(rect, 8.0, self.colors.background);
        self.grow(rect);
    }

    fn tick_in(&mut self, delay: Duration) {
        self.next_tick = Some(self.next_tick.map_or(delay, |t| t.min(delay)));
    }

    /// Schedules a redraw for when a clock showing `elapsed` changes.
    fn tick(&mut self, elapsed: Duration, tenths: bool) {
        let step = if tenths { 100 } else { 1000 };
        let left = step - elapsed.as_millis() as u64 % step;
        self.tick_in(Duration::from_millis(left + 1));
    }

    fn badges(&mut self, settings: &Settings, snapshot: &AppSnapshot, images: &mut Images) {
        let o = &settings.overlay;
        let show_inactive = o.show_inactive && o.badge_position == BadgePosition::Default;
        let shown: Vec<_> = ModuleId::ALL
            .iter()
            .map(|id| (*id, snapshot.module(*id)))
            .filter(|(id, state)| {
                // With everything shown, only list the plain port blocks and
                // whatever else is on, or the row would fill the screen.
                state.is_active() || (show_inactive && is_main_module(*id))
            })
            .collect();
        if shown.is_empty() {
            return;
        }
        let height = 26.0;

        let mut x = 0.0;
        for (id, state) in &shown {
            let info = id.info();
            let on = state.is_active();
            let color = if on {
                self.colors.highlight
            } else {
                self.colors.off
            };
            let pill = self.shapes.len();
            self.shapes.push(Shape::Noop);
            let left = x;
            x += 11.0;
            let y = height / 2.0;
            if o.badge_icons {
                let custom = settings
                    .general
                    .badge_icons
                    .0
                    .get(id)
                    .and_then(|path| images.get(self.painter.ctx(), path).ok());
                if let Some(texture) = custom {
                    let size = texture.resolution_vec2();
                    let size = size * (18.0 / size.max_elem().max(1.0));
                    let rect = Rect::from_center_size(pos2(x + 8.0, y), size) * self.scale;
                    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                    let tint = Color32::WHITE.gamma_multiply(if on { 1.0 } else { 0.4 });
                    self.shapes.push(Shape::image(texture.id(), rect, uv, tint));
                } else {
                    self.icon(Icon::for_group(info.group), pos2(x + 8.0, y), 0.95, color);
                }
                x += 16.0;
            } else {
                x += self.text(
                    pos2(x, y),
                    Align2::LEFT_CENTER,
                    info.badge,
                    semibold(13.0),
                    if on {
                        self.colors.text
                    } else {
                        self.colors.off
                    },
                );
            }
            if o.direction_arrows && info.direction != Direction::None {
                x += 4.0;
                for arrow in direction_arrows(info.direction) {
                    self.icon(*arrow, pos2(x + 4.0, y), 0.9, color);
                    x += 9.0;
                }
            }
            if let (true, Some(since)) = (o.active_time, state.active_since) {
                let elapsed = self.now.saturating_duration_since(since);
                let label = if elapsed.as_secs() < 60 {
                    format!("{}s", elapsed.as_secs())
                } else {
                    clock(elapsed)
                };
                x += 6.0;
                x += self.text(
                    pos2(x, y),
                    Align2::LEFT_CENTER,
                    &label,
                    mono(12.0),
                    self.colors.highlight,
                );
                self.tick(elapsed, false);
            }
            x += 11.0;
            let rect = Rect::from_min_max(pos2(left, 0.0), pos2(x, height));
            self.shapes[pill] = Shape::rect_filled(
                rect * self.scale,
                height / 2.0 * self.scale,
                self.colors.background,
            );
            x += 6.0;
            self.grow(rect);
        }
    }

    fn timer(&mut self, label: &str, timer: TimerState, best: Option<Duration>, tenths: bool) {
        let elapsed = timer.elapsed(self.now);
        let (value, color) = if timer.armed {
            ("armed".to_owned(), self.colors.highlight)
        } else if tenths {
            (clock_tenths(elapsed), self.colors.text)
        } else {
            (clock(elapsed), self.colors.text)
        };
        if timer.running_since.is_some() {
            self.tick(elapsed, tenths);
        }
        let best = best.map(|b| format!("PB {}", clock_tenths(b)));
        let label_width = self.width(label, ui_font(10.0));
        // Digits have equal widths, so the panel does not wobble.
        let mut width = 12.0 + label_width + 10.0 + self.width(&value, mono_bold(16.0)) + 12.0;
        if let Some(best) = &best {
            width += 10.0 + self.width(best, mono(11.0));
        }
        self.panel(Rect::from_min_size(Pos2::ZERO, vec2(width, 28.0)));
        let y = 14.0;
        self.text(
            pos2(12.0, y),
            Align2::LEFT_CENTER,
            label,
            ui_font(10.0),
            self.colors.off,
        );
        let x = 12.0 + label_width + 10.0;
        let value_width = self.text(
            pos2(x, y),
            Align2::LEFT_CENTER,
            &value,
            mono_bold(16.0),
            color,
        );
        if let Some(best) = &best {
            self.text(
                pos2(x + value_width + 10.0, y),
                Align2::LEFT_CENTER,
                best,
                mono(11.0),
                self.colors.off,
            );
        }
    }

    fn net_monitor(&mut self, snapshot: &AppSnapshot) {
        let ports = [Port::P3074, Port::P27k, Port::P30k];
        let size = vec2(214.0, 12.0 + 18.0 * ports.len() as f32);
        self.panel(Rect::from_min_size(Pos2::ZERO, size));
        for (i, port) in ports.into_iter().enumerate() {
            let y = 15.0 + 18.0 * i as f32;
            let rate = snapshot.rate(port);
            self.text(
                pos2(12.0, y),
                Align2::LEFT_CENTER,
                port.label(),
                semibold(12.0),
                self.colors.value,
            );
            for (icon, value, right) in [
                (Icon::ArrowDown, rate.download, 128.0),
                (Icon::ArrowUp, rate.upload, 204.0),
            ] {
                let color = if value > 0.0 {
                    self.colors.highlight
                } else {
                    self.colors.off
                };
                self.icon(icon, pos2(right - 67.0, y), 0.8, color);
                self.text(
                    pos2(right, y),
                    Align2::RIGHT_CENTER,
                    &format!("{}/s", bytes(f64::from(value))),
                    mono(11.0),
                    if value > 0.0 {
                        self.colors.text
                    } else {
                        self.colors.off
                    },
                );
            }
        }
    }

    fn keys(&mut self, snapshot: &AppSnapshot) {
        let mut x = 0.0;
        for key in snapshot.pressed_keys.iter().take(10) {
            let label = key_label(key);
            let width = (self.width(&label, semibold(14.0)) + 20.0).max(32.0);
            let rect = Rect::from_min_size(pos2(x, 0.0), vec2(width, 32.0));
            self.panel(rect);
            self.shapes.push(Shape::rect_stroke(
                rect * self.scale,
                8.0 * self.scale,
                Stroke::new(self.scale, self.colors.highlight.gamma_multiply(0.6)),
                StrokeKind::Inside,
            ));
            self.text(
                rect.center(),
                Align2::CENTER_CENTER,
                &label,
                semibold(14.0),
                self.colors.text,
            );
            x += width + 6.0;
        }
    }

    fn macros(&mut self, settings: &Settings, snapshot: &AppSnapshot) {
        let swap = snapshot
            .swap
            .filter(|s| settings.swaps.get(s.profile).swap_counter)
            .map(|s| MacroStatus {
                name: format!("Swap {}", s.profile.label()),
                detail: s
                    .total
                    .map_or_else(|| s.done.to_string(), |t| format!("{} / {t}", s.done)),
                progress: s.total.map(|t| s.done as f32 / t.max(1) as f32),
            });
        for (i, status) in swap.iter().chain(&snapshot.macros).take(6).enumerate() {
            let rect = Rect::from_min_size(pos2(0.0, 34.0 * i as f32), vec2(200.0, 30.0));
            self.panel(rect);
            let y = rect.top() + 13.0;
            self.text(
                pos2(12.0, y),
                Align2::LEFT_CENTER,
                &status.name,
                semibold(12.0),
                self.colors.text,
            );
            self.text(
                pos2(188.0, y),
                Align2::RIGHT_CENTER,
                &status.detail,
                mono(12.0),
                self.colors.highlight,
            );
            if let Some(progress) = status.progress {
                let track = Rect::from_min_size(
                    pos2(12.0, rect.bottom() - 6.0),
                    vec2(176.0 * progress.clamp(0.0, 1.0), 2.0),
                );
                self.rect(track, 1.0, self.colors.highlight);
            }
        }
    }

    fn notifications(&mut self, snapshot: &AppSnapshot) {
        let list = &snapshot.notifications;
        let newest = &list[list.len().saturating_sub(4)..];
        // Long ones, such as the result of a swap, get more lines.
        let font = FontId::new(12.0 * self.scale, ui_font(12.0).family);
        let texts: Vec<_> = newest
            .iter()
            .map(|n| {
                let (text, color) = (n.text.clone(), self.colors.text);
                let width = NOTE_WIDTH * self.scale;
                self.painter.layout(text, font.clone(), color, width)
            })
            .collect();
        let widths = texts.iter().map(|text| text.size().x / self.scale + 36.0);
        let width = widths.fold(0.0, f32::max);
        let mut top = 0.0;
        for (notification, text) in newest.iter().zip(texts) {
            let height = (text.size().y / self.scale + 14.0).max(30.0);
            let rect = Rect::from_min_size(pos2(0.0, top), vec2(width, height));
            top += height + 4.0;
            self.panel(rect);
            let color = match notification.level {
                Level::Info => self.colors.value,
                Level::Success => self.colors.highlight,
                Level::Warning => self.colors.warning,
            };
            if notification.level == Level::Warning {
                // Not only a colour, which can look like the user's own.
                let at = pos2(14.0, rect.center().y);
                self.text(at, Align2::CENTER_CENTER, "!", semibold(15.0), color);
            } else {
                self.shapes.push(Shape::circle_filled(
                    pos2(14.0, rect.center().y) * self.scale,
                    3.0 * self.scale,
                    color,
                ));
            }
            let at = pos2(24.0, rect.center().y) * self.scale;
            let at = Align2::LEFT_CENTER.anchor_size(at, text.size()).min;
            self.shapes.push(Shape::galley(at, text, self.colors.text));
        }
    }
}

/// Modules listed by "Show inactive modules".
fn is_main_module(id: ModuleId) -> bool {
    matches!(
        id,
        ModuleId::Dl3074
            | ModuleId::Ul3074
            | ModuleId::Dl27k
            | ModuleId::Ul27k
            | ModuleId::Block30k
            | ModuleId::Block7500
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(running: bool) -> AppSnapshot {
        let mut s = AppSnapshot::default();
        s.game.running = running;
        s
    }

    #[test]
    fn widgets_have_the_planned_sizes() {
        // Pixels for each point, with the smallest and largest choice.
        for (height, sizes) in [
            (720.0, [0.9, 0.9, 1.4]),
            (1080.0, [0.9, 1.0, 1.75]),
            (1440.0, [1.0, 1.333, 2.333]),
            (2160.0, [1.5, 2.0, 3.5]),
            (4320.0, [1.875, 2.5, 4.375]),
        ] {
            for scaling in [1.0, 1.25, 1.5, 2.0] {
                for (chosen, expected) in [0.1, 1.0, 9.0].into_iter().zip(sizes) {
                    let points = (height - 1.0) / scaling;
                    let real = widget_scale(chosen, points, scaling) * scaling;
                    assert!((real - expected).abs() < 0.01, "{height} {scaling}: {real}");
                }
            }
        }
    }

    #[test]
    fn overlay_opens_only_when_needed() {
        let mut settings = Settings::default();
        let open = |s: &Settings, running, editing| {
            Windows::plan(s, &game(running), editing, None, 1.0)
                .overlay
                .is_some()
        };
        assert!(open(&settings, true, false));
        assert!(why_hidden(&settings, &game(true)).is_some_and(|w| w.contains("in front")));
        assert!(why_hidden(&settings, &game(false)).is_some_and(|w| w.contains("running")));
        assert!(!open(&settings, false, false));
        assert!(open(&settings, false, true));
        settings.overlay.always_visible = true;
        assert!(open(&settings, false, false));
        assert_eq!(why_hidden(&settings, &game(false)), None);
        settings.overlay.visible = false;
        assert!(!open(&settings, true, false));
        assert!(why_hidden(&settings, &game(true)).is_some_and(|w| w.contains("eye")));
    }

    #[test]
    fn overlay_stays_up_while_the_game_is_paused() {
        let settings = Settings::default();
        let mut snapshot = game(true);
        assert!(!shown_now(&settings, &snapshot));
        let state = snapshot.modules.entry(ModuleId::GamePause).or_default();
        state.active_since = Some(Instant::now());
        assert!(shown_now(&settings, &snapshot));
        // Even if the frozen game is briefly not found.
        snapshot.game.running = false;
        let plan = Windows::plan(&settings, &snapshot, false, None, 1.0);
        assert!(plan.overlay.is_some());
    }

    #[test]
    fn windows_follow_the_game_in_points() {
        let mut settings = Settings::default();
        settings.crosshair.enabled = true;
        let mut snapshot = game(true);
        snapshot.game.window = Some(ScreenRect {
            x: 2560,
            y: 0,
            width: 1920,
            height: 1080,
        });
        let plan = Windows::plan(&settings, &snapshot, false, None, 1.25);
        let overlay = plan.overlay.unwrap();
        assert_eq!(overlay.min, pos2(2048.0, 0.0));
        assert_eq!(overlay.width(), 1536.0);
        assert!(overlay.height() < 864.0);
        let center = plan.crosshair.unwrap().center();
        assert!((center - pos2(2816.0, 432.0)).length() < 0.01);
    }

    /// One row less than the game, or Windows takes it for a fullscreen app.
    #[test]
    fn the_overlay_is_exactly_one_pixel_lower_than_the_game() {
        let settings = Settings::default();
        let mut snapshot = game(true);
        for (width, height) in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
            for (x, y) in [(0, 0), (-3840, -2160), (2560, 361)] {
                for scaling in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 3.0] {
                    snapshot.game.window = Some(ScreenRect {
                        x,
                        y,
                        width,
                        height,
                    });
                    let plan = Windows::plan(&settings, &snapshot, false, None, scaling);
                    // As egui-winit and winit turn it into pixels.
                    let window = plan.overlay.unwrap() * scaling;
                    let size = window.size().round();
                    assert_eq!(size, vec2(width as f32, height as f32 - 1.0), "{scaling}");
                    assert_eq!(window.min.round(), pos2(x as f32, y as f32), "{scaling}");
                }
            }
        }
    }
}
