//! The in-game overlay: transparent, click-through windows that are always on
//! top, one for each widget and one for the crosshair.
//!
//! Each window is only as large as what it shows, and off the screen while that
//! is nothing. One window around all widgets would cover most of the game, since
//! they usually are in different corners, and would have to move all of them
//! whenever one appears. Only to move the widgets there is one over the whole
//! game.
//!
//! All are deferred viewports. They are painted on their own, without the main
//! window, and only when they would look different: see [`Shared::wake`].

mod content;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

use eframe::egui::{
    pos2, vec2, Align2, Color32, Context, CursorIcon, Key, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2, ViewportBuilder, ViewportId,
};
use limiter_model::{
    AppSnapshot, AppWindow, BadgePosition, Level, MacroStatus, ModuleId, ModuleState, Notification,
    NowPlaying, PlayState, RealWindow, Settings, Track, WidgetId, WidgetSettings, WindowNumbers,
    WindowReason, WIDGET_SCALE,
};

use self::content::{Content, Drawing, Live};
use crate::backend::Backend;
use crate::crosshair;
use crate::icons::Icon;
use crate::images::Images;
use crate::inputs;
use crate::pages::run::{run_viewport, RunWindow};
use crate::theme::{ui_font, Accent, WidgetColors, BG, DIVIDER, HINT, TEXT, VALUE};
use crate::widgets::accent_button_at;
use crate::window::{Place, Window, SOON};

/// Shortest time between two frames of a window because of new snapshots.
const FRAME_GAP: Duration = Duration::from_millis(100);
/// How long a window stays larger than it has to be.
const SHRINK_AFTER: Duration = Duration::from_secs(10);
/// Windows grow in steps of this, in pixels, so that a new digit rarely needs
/// another size.
const STEP: Vec2 = vec2(96.0, 32.0);
/// Around what a window shows, in pixels.
const MARGIN: f32 = 4.0;

const INPUTS: Part = Part::Widget(WidgetId::KeyDisplay);

/// What has a window of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// All widgets, to be moved. Covers the game.
    Edit,
    Logo,
    Widget(WidgetId),
    Crosshair,
}

impl Part {
    pub fn all() -> impl Iterator<Item = Self> {
        let widgets = WidgetId::ALL.into_iter().map(Self::Widget);
        [Self::Edit, Self::Logo]
            .into_iter()
            .chain(widgets)
            .chain([Self::Crosshair])
    }

    pub fn viewport(self) -> ViewportId {
        ViewportId::from_hash_of(("limiter overlay", self.label()))
    }

    /// Also for the test log.
    fn label(self) -> &'static str {
        match self {
            Self::Edit => "Edit positions",
            Self::Logo => "Logo",
            Self::Widget(id) => id.label(),
            Self::Crosshair => "Crosshair",
        }
    }

    pub(crate) fn title(self) -> String {
        match self {
            Self::Edit | Self::Crosshair => format!("{} {}", crate::APP_NAME, self.label()),
            part => format!("{} Overlay: {}", crate::APP_NAME, part.label()),
        }
    }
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
    panels: Vec<Panel>,
    /// What the overlay and the crosshair depended on in the last root frame.
    wanted: Mutex<Wanted>,
    /// Size of the main window's monitor in pixels.
    pub(crate) monitor: Mutex<Option<Vec2>>,
    /// For the test log.
    pub(crate) main_frames: Frames,
    pub(crate) run_frames: Frames,
    /// What Windows calls the main window.
    pub(crate) main_window: Mutex<Option<isize>>,
}

/// Counts the frames of a window. Costs next to nothing.
#[derive(Default)]
pub(crate) struct Frames(Mutex<Counted>);

#[derive(Default, Clone, Copy)]
struct Counted {
    last: Option<u64>,
    frames: u32,
    longest: Duration,
    size: Vec2,
}

impl Frames {
    /// Call at the end of a pass that began then.
    pub fn count(&self, ctx: &Context, began: Instant) {
        let mut counted = lock(&self.0);
        let frame = Some(ctx.cumulative_frame_nr());
        // egui may run a pass twice.
        counted.frames += u32::from(counted.last != frame);
        counted.last = frame;
        counted.longest = counted.longest.max(began.elapsed());
        counted.size = (ctx.content_rect().size() * ctx.pixels_per_point()).round();
    }

    /// The numbers since the last call.
    fn take(
        &self,
        name: &'static str,
        (exists, real): (bool, Option<RealWindow>),
    ) -> WindowNumbers {
        let mut counted = lock(&self.0);
        let now = *counted;
        (counted.frames, counted.longest) = (0, Duration::ZERO);
        WindowNumbers {
            name,
            exists,
            real,
            width: now.size.x as u32,
            height: now.size.y as u32,
            repaints: now.frames,
            longest: now.longest,
        }
    }
}

/// One overlay window.
struct Panel {
    part: Part,
    window: Window,
    /// It should exist.
    open: AtomicBool,
    drawn: Mutex<Drawn>,
    live: Mutex<Live>,
    frames: Frames,
}

/// The last frame of a window.
#[derive(Default)]
struct Drawn {
    content: Option<Content>,
    /// Where the game was, in pixels.
    area: Option<Rect>,
    at: Option<Instant>,
    /// Its own place, and since when that is larger than needed.
    place: Option<Rect>,
    loose: Option<Instant>,
}

impl Drawn {
    /// Where the window goes for something that needs `needed`, and would get
    /// `roomy` if it was new. Stays where it is if it can.
    fn fit(&mut self, needed: Rect, roomy: Rect, shown: bool, now: Instant) -> Rect {
        let area = |rect: Rect| rect.width() * rect.height();
        if let Some(place) = self.place.filter(|place| place.contains_rect(needed)) {
            if area(place) <= area(roomy) {
                self.loose = None;
                return place;
            }
            let since = *self.loose.get_or_insert(now);
            // Nobody sees the change of a window that is off the screen.
            if shown && now.saturating_duration_since(since) < SHRINK_AFTER {
                return place;
            }
        }
        (self.place, self.loose) = (Some(roomy), None);
        roomy
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub fn new(backend: Arc<dyn Backend>, settings: Settings) -> Self {
        // For the app all but the crosshair are one overlay.
        let overlay = Arc::new(AtomicUsize::new(0));
        let panels = Part::all().map(|part| Panel {
            part,
            window: match part {
                Part::Crosshair => Window::new(AppWindow::Crosshair),
                _ => Window::one_of(AppWindow::Overlay, part.label(), &overlay),
            },
            open: AtomicBool::new(false),
            drawn: Mutex::default(),
            live: Mutex::default(),
            frames: Frames::default(),
        });
        Self {
            panels: panels.collect(),
            backend,
            settings: RwLock::new(Arc::new(settings)),
            images: Mutex::default(),
            editing: AtomicBool::new(false),
            moved: Mutex::default(),
            run: Mutex::default(),
            run_window: Window::new(AppWindow::Run),
            wanted: Mutex::default(),
            monitor: Mutex::default(),
            main_frames: Frames::default(),
            run_frames: Frames::default(),
            main_window: Mutex::default(),
        }
    }

    /// Looks after the windows. Call at the start of every root frame, also
    /// while the main window is minimised.
    pub(crate) fn check_windows(&self, ctx: &Context, now: Instant) {
        for panel in &self.panels {
            let id = panel.part.viewport();
            panel.window.check(ctx, id, &*self.backend, now);
        }
        self.run_window
            .check(ctx, run_viewport(), &*self.backend, now);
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

    /// Asks for a frame of every overlay window that looks different with this
    /// snapshot, and for one of the main window if it has to open another.
    pub(crate) fn wake(&self, ctx: &Context, snapshot: &AppSnapshot) {
        let (settings, editing) = (self.settings(), self.is_editing());
        let now = Instant::now();
        let area = self.area(snapshot);
        let held = self.backend.held_keys();
        for panel in &self.panels {
            let drawn = lock(&panel.drawn);
            // At the time of the last frame, since a clock that runs on has asked
            // for its next frame itself.
            let then = drawn.at.unwrap_or(now);
            let (content, _) = view(panel.part, &settings, snapshot, editing, &held, then);
            if !panel.open.load(Ordering::SeqCst) {
                if content.is_some() {
                    ctx.request_repaint_after_for(SOON, ViewportId::ROOT);
                }
                continue;
            }
            let moved = content.is_some() && drawn.area != Some(area);
            if content == drawn.content && !moved {
                continue;
            }
            let delay = match drawn.at {
                // Something that appears or goes does so at once.
                Some(at) if content.is_some() && drawn.content.is_some() => {
                    // A held key has to show at once.
                    let gap = match panel.part {
                        INPUTS => inputs::FRAME,
                        _ => FRAME_GAP,
                    };
                    gap.saturating_sub(now.saturating_duration_since(at))
                }
                _ => SOON,
            };
            ctx.request_repaint_after_for(delay.max(SOON), panel.part.viewport());
        }
    }

    /// For a change of the held keys, which is not in the snapshot.
    pub(crate) fn wake_keys(&self, ctx: &Context) {
        self.wake_inputs(ctx, false);
    }

    /// For mouse movement or a turn of the wheel.
    pub(crate) fn wake_mouse(&self, ctx: &Context) {
        self.wake_inputs(ctx, true);
    }

    /// Asks for a frame of the inputs overlay, if it is open and shows this.
    fn wake_inputs(&self, ctx: &Context, mouse: bool) {
        let Some(panel) = self.panels.iter().find(|panel| panel.part == INPUTS) else {
            return;
        };
        if !panel.open.load(Ordering::SeqCst) {
            return;
        }
        let settings = self.settings();
        let snapshot = self.backend.snapshot();
        let held = self.backend.held_keys();
        let now = Instant::now();
        let drawn = lock(&panel.drawn);
        let editing = self.is_editing();
        let (content, _) = view(INPUTS, &settings, &snapshot, editing, &held, now);
        if content.is_none() {
            return;
        }
        let inputs = &settings.overlay.inputs;
        let changes = if mouse {
            shows_mouse(&settings) && (inputs.mouse_pad || inputs.wheel)
        } else {
            content != drawn.content
        };
        if changes {
            let wait = drawn.at.map_or(SOON, |at| {
                inputs::FRAME.saturating_sub(now.saturating_duration_since(at))
            });
            ctx.request_repaint_after_for(wait.max(SOON), INPUTS.viewport());
        }
    }

    /// For changes that [`Self::wake`] does not see, such as the settings.
    pub(crate) fn repaint_overlay(&self, ctx: &Context) {
        for panel in &self.panels {
            if panel.open.load(Ordering::SeqCst) {
                ctx.request_repaint_after_for(SOON, panel.part.viewport());
            }
        }
    }

    /// Where the widgets go, in pixels: over the game, but one pixel lower than
    /// it, or Windows treats a window of that size as a fullscreen app, which
    /// breaks transparency.
    fn area(&self, snapshot: &AppSnapshot) -> Rect {
        let game = snapshot.game.window;
        let screen = match game.filter(|window| window.width > 0 && window.height > 0) {
            Some(window) => Rect::from_min_size(
                pos2(window.x as f32, window.y as f32),
                vec2(window.width as f32, window.height as f32),
            ),
            None => {
                let size = lock(&self.monitor).unwrap_or(vec2(1920.0, 1080.0));
                Rect::from_min_size(Pos2::ZERO, size.round())
            }
        };
        screen.with_max_y(screen.bottom() - 1.0)
    }

    /// What the windows did since the last call, for the test log.
    pub(crate) fn window_numbers(&self) -> Vec<WindowNumbers> {
        let backend = &*self.backend;
        let main = *lock(&self.main_window);
        let main = main.and_then(|window| backend.real_window(window));
        let mut all = vec![
            self.main_frames.take("Main window", (true, main)),
            self.run_frames
                .take("Run window", self.run_window.real(backend)),
        ];
        let panels = self.panels.iter();
        all.extend(panels.map(|p| p.frames.take(p.part.label(), p.window.real(backend))));
        all.retain(|window| window.exists || window.repaints > 0);
        all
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
    /// The user has it turned on.
    on: bool,
}

impl Wanted {
    pub fn new(settings: &Settings, snapshot: &AppSnapshot, editing: bool) -> Self {
        Self {
            editing,
            running: snapshot.game.running,
            paused: game_paused(snapshot),
            on: settings.overlay.visible,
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
        } else if self.on && !before.on {
            WindowReason::TurnedOn
        } else {
            WindowReason::SomethingToShow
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

    /// The crosshair is there whenever it is on and the game runs.
    fn of_crosshair(self, open: bool) -> Self {
        Self {
            running: self.running,
            on: open,
            ..Self::default()
        }
    }
}

/// Which overlay windows should exist.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Windows(Vec<Part>);

/// Whether this can show something, now or later.
fn may_open(part: Part, settings: &Settings, snapshot: &AppSnapshot, editing: bool) -> bool {
    let (o, running) = (&settings.overlay, snapshot.game.running);
    let overlay = o.visible && (running || o.always_visible || game_paused(snapshot));
    match part {
        Part::Edit => editing,
        Part::Logo => overlay && o.app_icon,
        Part::Widget(id) => overlay && o.widget(id).enabled,
        Part::Crosshair => running && settings.crosshair.enabled,
    }
}

/// What this shows at `now`, if anything, and when that changes by itself.
fn view(
    part: Part,
    settings: &Settings,
    snapshot: &AppSnapshot,
    editing: bool,
    held: &[String],
    now: Instant,
) -> (Option<Content>, Option<Duration>) {
    if !may_open(part, settings, snapshot, editing) {
        return (None, None);
    }
    match part {
        Part::Edit => {
            let snapshot = sample_snapshot(snapshot, now);
            let mut shown = settings.clone();
            shown.overlay.now_playing_hide_paused = false;
            let settings = &shown;
            let held = if held.is_empty() {
                &["W".to_owned(), "LShift".to_owned()][..]
            } else {
                held
            };
            let enabled = WidgetId::ALL
                .into_iter()
                .filter(|id| settings.overlay.widget(*id).enabled);
            let widgets = enabled.filter_map(|id| {
                let (content, _) = content::widget(id, settings, &snapshot, held, now);
                Some((id, content?))
            });
            (Some(Content::Edit(widgets.collect())), None)
        }
        Part::Crosshair => {
            let (s, game) = (&settings.crosshair, &snapshot.game);
            let shown = game.focused && !(s.hide_in_menus && game.in_menu);
            (shown.then_some(Content::Crosshair), None)
        }
        // The window to move them shows them meanwhile.
        _ if editing || !shown_now(settings, snapshot) => (None, None),
        Part::Logo => (Some(Content::Logo), None),
        Part::Widget(id) => content::widget(id, settings, snapshot, held, now),
    }
}

/// Whether the inputs overlay's layout has a mouse.
fn shows_mouse(settings: &Settings) -> bool {
    let layout = settings.overlay.inputs.layout.data();
    layout.is_some_and(|layout| layout.mouse.is_some())
}

impl Windows {
    /// A widget gets its window once it has something to show, and keeps it
    /// while the overlay is on. `before` are the windows that exist.
    pub fn plan(settings: &Settings, snapshot: &AppSnapshot, editing: bool, before: &Self) -> Self {
        let now = Instant::now();
        let open = Part::all().filter(|part| {
            may_open(*part, settings, snapshot, editing)
                && (*part == Part::Crosshair
                    || before.0.contains(part)
                    || view(*part, settings, snapshot, editing, &[], now)
                        .0
                        .is_some())
        });
        Self(open.collect())
    }

    /// Opens, keeps or closes the windows. Call on every root frame.
    pub fn show(&self, ctx: &Context, shared: &Arc<Shared>, wanted: Wanted) {
        let before = std::mem::replace(&mut *lock(&shared.wanted), wanted);
        for panel in &shared.panels {
            let part = panel.part;
            let open = self.0.contains(&part);
            let was_open = panel.open.swap(open, Ordering::SeqCst);
            let (wanted, before) = match part {
                Part::Crosshair => (wanted.of_crosshair(open), before.of_crosshair(was_open)),
                _ => (wanted, before),
            };
            if open {
                let id = part.viewport();
                let builder = panel
                    .window
                    .open(ctx, id, builder(part), wanted.opens(before));
                let state = shared.clone();
                ctx.show_viewport_deferred(id, builder, move |ui, _| {
                    paint_window(ui, &state, part);
                });
            } else {
                panel.window.close(&*shared.backend, wanted.closes(before));
                if was_open {
                    *lock(&panel.drawn) = Drawn::default();
                    // Also frees its cover.
                    *lock(&panel.live) = Live::default();
                }
            }
        }
        if wanted.editing != before.editing {
            shared.repaint_overlay(ctx);
        }
    }
}

/// The first frame of the window sends it to its place.
fn builder(part: Part) -> ViewportBuilder {
    ViewportBuilder::default()
        .with_title(part.title())
        .with_clamp_size_to_monitor_size(false)
        .with_decorations(false)
        .with_has_shadow(false)
        .with_resizable(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_taskbar(false)
        .with_active(false)
        .with_mouse_passthrough(part != Part::Edit)
}

// ---- Painting ----

/// A frame of one of the windows.
pub(crate) fn paint_window(ui: &mut Ui, shared: &Shared, part: Part) {
    let began = Instant::now();
    if let Some(panel) = shared.panels.iter().find(|panel| panel.part == part) {
        panel.paint(ui, shared, began);
        panel.frames.count(ui.ctx(), began);
    }
}

impl Panel {
    fn paint(&self, ui: &Ui, shared: &Shared, now: Instant) {
        let (settings, editing) = (shared.settings(), shared.is_editing());
        let ctx = ui.ctx();
        let points = ctx.pixels_per_point();
        let mut drawn = lock(&self.drawn);
        // Read while this is locked, so that a later snapshot is compared with
        // this frame.
        let snapshot = shared.backend.snapshot();
        let held = shared.backend.held_keys();
        let (content, next) = view(self.part, &settings, &snapshot, editing, &held, now);
        let area = shared.area(&snapshot);
        (drawn.area, drawn.at) = (Some(area), Some(now));
        let appears = drawn.content.is_none();
        drawn.content.clone_from(&content);

        let mut live = lock(&self.live);
        match content {
            Some(Content::NowPlaying(_) | Content::Edit(_)) => {}
            Some(_) => live.cover.clear(),
            // What is held now must not fade when the window comes back.
            None => *live = Live::default(),
        }
        // The only reader of the mouse, once for each frame that shows it.
        let mut mouse = (0, 0, 0);
        let frame = Some(ctx.cumulative_frame_nr());
        let shows = self.part == INPUTS && content.is_some() && shows_mouse(&settings);
        if shows && live.frame != frame {
            live.frame = frame;
            let moved = shared.backend.drain_mouse();
            // What came in while nothing was shown is old.
            if !appears {
                mouse = moved;
            }
        }

        // The game, in points and from its own corner.
        let screen = Rect::from_min_size(Pos2::ZERO, area.size() / points);
        let mut widget = None;
        let place = match (&content, self.part) {
            (None, _) => None,
            (Some(_), Part::Edit) => Some(area),
            (Some(_), Part::Crosshair) => {
                let side = Vec2::splat(crosshair::extent(&settings.crosshair));
                let center = area.with_max_y(area.bottom() + 1.0).center();
                Some(Rect::from_min_size(
                    (center - side / 2.0).round(),
                    side.round(),
                ))
            }
            (Some(_), Part::Logo) => {
                let side = 32.0 * widget_scale(1.0, screen.height(), points) * points;
                Some(Rect::from_min_size(area.min, Vec2::splat(side).ceil()))
            }
            (Some(content), Part::Widget(id)) => {
                let mut input = (&mut *live, &mut mouse, now);
                widget = prepare(ui, shared, &settings, id, content, screen, &mut input);
                widget.as_ref().map(|widget| {
                    let size = widget.rect.size() * points;
                    let roomy = ((size / STEP).ceil() * STEP).min(area.size()).max(size);
                    // At the same spot as the widget, which therefore is inside.
                    let place = |size: Vec2| {
                        let free = (area.size() - size).max(Vec2::ZERO);
                        let at = area.min + free * vec2(widget.look.x, widget.look.y);
                        let rect = Rect::from_min_size(at, size).expand(MARGIN);
                        Rect::from_min_max(rect.min.floor(), rect.max.ceil()).intersect(area)
                    };
                    let shown = self.window.is_shown();
                    drawn.fit(place(size), place(roomy), shown, now)
                })
            }
        };
        drop(drawn);

        let protect = settings.overlay.hide_from_recordings;
        let to = place.map_or(Place::Empty, Place::At);
        self.window.paint(ctx, &*shared.backend, true, protect, to);
        let Some(place) = place else {
            return;
        };
        // From the corner of the game to that of this window.
        let corner = ui.max_rect().min;
        let offset = corner.to_vec2() - (place.min - area.min) / points;
        match &content {
            Some(Content::Edit(widgets)) => {
                let screen = screen.translate(offset);
                let mut input = (&mut *live, &mut mouse, now);
                edit(ui, shared, &settings, widgets, screen, &mut input);
            }
            Some(Content::Crosshair) => {
                let center = corner + place.size() / points / 2.0;
                let images = &mut lock(&shared.images);
                crosshair::paint(ctx, ui.painter(), center, &settings.crosshair, images);
            }
            Some(Content::Logo) => logo(ui, &settings, screen.translate(offset)),
            _ => {
                if let Some(widget) = widget {
                    if let Some(delay) = widget.repaint {
                        ctx.request_repaint_after(delay);
                    }
                    widget.paint(ui, offset);
                }
            }
        }
        if let Some(delay) = next {
            ctx.request_repaint_after(delay);
        }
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

fn logo(ui: &Ui, settings: &Settings, screen: Rect) {
    let scale = widget_scale(1.0, screen.height(), ui.ctx().pixels_per_point());
    let color = settings.overlay.color.unwrap_or(settings.general.accent);
    Icon::Logo.paint(
        ui.painter(),
        screen.min + Vec2::splat(16.0) * scale,
        1.6 * scale,
        crate::theme::color(color),
    );
}

/// A widget that only has to be painted.
struct Ready {
    shapes: Vec<Shape>,
    look: WidgetSettings,
    /// Where it is on the screen, and how far it can be moved.
    rect: Rect,
    free: Vec2,
    repaint: Option<Duration>,
}

/// What the painters that remember something get.
type Painting<'a> = (&'a mut Live, &'a mut (i32, i32, i32), Instant);

impl Ready {
    /// Returns where it is in the window.
    fn paint(self, ui: &Ui, offset: Vec2) -> Rect {
        let rect = self.rect.translate(offset);
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(self.look.opacity);
        painter.extend(self.shapes.into_iter().map(|mut shape| {
            shape.translate(rect.min.to_vec2());
            shape
        }));
        rect
    }
}

/// Draws a widget for this screen, in points.
fn prepare(
    ui: &Ui,
    shared: &Shared,
    settings: &Settings,
    id: WidgetId,
    content: &Content,
    screen: Rect,
    (live, mouse, now): &mut Painting<'_>,
) -> Option<Ready> {
    let o = &settings.overlay;
    let points = ui.ctx().pixels_per_point();
    let moved = lock(&shared.moved)
        .iter()
        .rev()
        .find(|(w, _)| *w == id)
        .map(|(_, look)| look.clone());
    let mut look = moved.unwrap_or_else(|| o.widget(id).clone());
    if id == WidgetId::Badges && o.badge_position == BadgePosition::Default {
        (look.x, look.y) = (0.5, 0.02);
    }
    let colors = WidgetColors::new(
        look.color.or(o.color),
        o.color.unwrap_or(settings.general.accent),
        look.background_color.unwrap_or(o.background_color),
        o.background_opacity,
    );
    let mut draw = |scale| {
        let mut drawing = Drawing {
            painter: ui.painter(),
            shapes: Vec::new(),
            size: Vec2::ZERO,
            scale,
            colors,
            live,
            mouse,
            now: *now,
            repaint: None,
        };
        drawing.widget(settings, content, &mut lock(&shared.images));
        (drawing.shapes, drawing.size, drawing.repaint)
    };
    let scale = widget_scale(look.scale, screen.height(), points);
    let (mut shapes, mut size, mut repaint) = draw(scale);
    if size.x > screen.width() {
        // Such as many badges. Smaller, but never too small to read.
        let fitting = scale * screen.width() / size.x;
        (shapes, size, repaint) = draw(fitting.max(MIN_SIZE / points));
    }
    let free = (screen.size() - size).max(Vec2::ZERO);
    (size != Vec2::ZERO).then(|| Ready {
        shapes,
        rect: Rect::from_min_size(screen.min + free * vec2(look.x, look.y), size),
        look,
        free,
        repaint,
    })
}

fn game_paused(snapshot: &AppSnapshot) -> bool {
    snapshot.module(ModuleId::GamePause).is_active()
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

fn edit(
    ui: &Ui,
    shared: &Shared,
    settings: &Settings,
    widgets: &[(WidgetId, Content)],
    screen: Rect,
    input: &mut Painting<'_>,
) {
    let accent = Accent::new(settings.general.accent);
    ui.painter()
        .rect_filled(screen, 0.0, Color32::from_black_alpha(90));
    if settings.overlay.app_icon {
        logo(ui, settings, screen);
    }
    for (id, content) in widgets {
        if let Some(widget) = prepare(ui, shared, settings, *id, content, screen, input) {
            let (look, free) = (widget.look.clone(), widget.free);
            if let Some(delay) = widget.repaint {
                ui.ctx().request_repaint_after(delay);
            }
            let rect = widget.paint(ui, Vec2::ZERO);
            edit_widget(ui, shared, *id, look, rect, free, accent);
        }
    }
    edit_toolbar(ui, shared, screen, accent);
}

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
    }
}

/// Fills empty widgets with example content, so they can be seen and placed.
fn sample_snapshot(real: &AppSnapshot, now: Instant) -> AppSnapshot {
    let mut s = real.clone();
    if !s.modules.values().any(ModuleState::is_active) {
        for id in [ModuleId::Dl3074, ModuleId::Block30k] {
            s.modules.entry(id).or_default().active_since = Some(now);
        }
    }
    if !matches!(s.now_playing, NowPlaying::Track(_)) {
        s.now_playing = NowPlaying::Track(Track {
            title: "Song title".into(),
            artist: "Artist".into(),
            album: String::new(),
            state: PlayState::Paused,
            position: Duration::from_secs(74),
            read_at: now,
            length: Duration::from_secs(201),
            cover: None,
        });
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

#[cfg(test)]
mod tests {
    use limiter_model::ScreenRect;

    use super::*;

    fn game(running: bool) -> AppSnapshot {
        let mut s = AppSnapshot::default();
        s.game.running = running;
        s
    }

    fn plan(settings: &Settings, snapshot: &AppSnapshot, editing: bool) -> Vec<Part> {
        Windows::plan(settings, snapshot, editing, &Windows::default()).0
    }

    const TIMER: Part = Part::Widget(WidgetId::ActivityTimer);
    const BADGES: Part = Part::Widget(WidgetId::Badges);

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
        let mut snapshot = game(true);
        assert_eq!(plan(&settings, &snapshot, false), [], "nothing to show yet");
        assert!(why_hidden(&settings, &snapshot).is_some_and(|w| w.contains("in front")));
        snapshot.game.focused = true;
        // Nothing else has anything to show.
        assert_eq!(plan(&settings, &snapshot, false), [TIMER]);
        let paused = snapshot.modules.entry(ModuleId::GamePause).or_default();
        paused.active_since = Some(Instant::now());
        let both = Windows(plan(&settings, &snapshot, false));
        assert_eq!(both.0, [BADGES, TIMER]);
        // They stay, also with nothing on them.
        let plan_after =
            |settings: &Settings, running| Windows::plan(settings, &game(running), false, &both);
        assert_eq!(plan_after(&settings, true), both);
        assert_eq!(plan_after(&settings, false).0, []);

        assert!(why_hidden(&settings, &game(false)).is_some_and(|w| w.contains("running")));
        assert_eq!(plan(&settings, &game(false), false), []);
        assert_eq!(plan(&settings, &game(false), true), [Part::Edit]);
        settings.overlay.always_visible = true;
        assert_eq!(plan(&settings, &game(false), false), [TIMER]);
        assert_eq!(why_hidden(&settings, &game(false)), None);
        settings.overlay.visible = false;
        assert_eq!(plan(&settings, &game(true), false), []);
        assert_eq!(plan_after(&settings, true).0, []);
        assert!(why_hidden(&settings, &game(true)).is_some_and(|w| w.contains("eye")));
        settings.crosshair.enabled = true;
        assert_eq!(plan(&settings, &game(true), false), [Part::Crosshair]);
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
        assert!(plan(&settings, &snapshot, false).contains(&BADGES));
    }

    #[test]
    fn a_window_grows_at_once_and_shrinks_later() {
        let rect = |w: f32| Rect::from_min_size(pos2(10.0, 10.0), vec2(w, 30.0));
        let (mut drawn, start) = (Drawn::default(), Instant::now());
        let at = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(drawn.fit(rect(50.0), rect(96.0), true, at(0)), rect(96.0));
        // A few more digits still fit, and two fewer change nothing.
        for (needed, seconds) in [(90.0, 1), (40.0, 2), (96.0, 300)] {
            let place = drawn.fit(rect(needed), rect(96.0), true, at(seconds));
            assert_eq!(place, rect(96.0));
        }
        let wide = rect(192.0);
        assert_eq!(drawn.fit(rect(97.0), wide, true, at(301)), wide);
        for seconds in [302, 308, 311] {
            assert_eq!(drawn.fit(rect(50.0), rect(96.0), true, at(seconds)), wide);
        }
        // Needed again in between, so it starts to wait again.
        assert_eq!(drawn.fit(rect(150.0), wide, true, at(311)), wide);
        assert_eq!(drawn.fit(rect(50.0), rect(96.0), true, at(313)), wide);
        assert_eq!(drawn.fit(rect(50.0), rect(96.0), true, at(322)), wide);
        let small = drawn.fit(rect(50.0), rect(96.0), true, at(323));
        assert_eq!(small, rect(96.0));
        // Off the screen it can change at once.
        drawn.fit(rect(97.0), wide, true, at(324));
        let small = drawn.fit(rect(50.0), rect(96.0), false, at(325));
        assert_eq!(small, rect(96.0));
        // The game was moved.
        let other = rect(96.0).translate(vec2(500.0, 0.0));
        assert_eq!(drawn.fit(other, other, true, at(326)), other);
    }

    /// One row less than the game, or Windows takes it for a fullscreen app.
    #[test]
    fn the_overlay_is_exactly_one_pixel_lower_than_the_game() {
        struct Nothing;
        impl Backend for Nothing {
            fn snapshot(&self) -> Arc<AppSnapshot> {
                Arc::default()
            }
            fn send(&self, _command: limiter_model::UiCommand) {}
            fn take_events(&self) -> Vec<limiter_model::AppEvent> {
                Vec::new()
            }
            fn set_waker(&self, _waker: crate::backend::Waker) {}
        }
        let shared = Shared::new(Arc::new(Nothing), Settings::default());
        let mut snapshot = game(true);
        for (width, height) in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
            for (x, y) in [(0, 0), (-3840, -2160), (2560, 361)] {
                snapshot.game.window = Some(ScreenRect {
                    x,
                    y,
                    width,
                    height,
                });
                let area = shared.area(&snapshot);
                assert_eq!(area.size(), vec2(width as f32, height as f32 - 1.0));
                assert_eq!(area.min, pos2(x as f32, y as f32));
                for scaling in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 3.0] {
                    // As egui-winit and winit turn it into pixels.
                    let size = (area.size() / scaling * scaling).round();
                    assert_eq!(size, area.size(), "{scaling}");
                    let at = ((area.min / scaling) * scaling).round();
                    assert_eq!(at, area.min, "{scaling}");
                }
            }
        }
    }
}
