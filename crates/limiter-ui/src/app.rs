//! The main window: title bar, sidebar, page area and event handling.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, Context, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    ViewportBuilder, ViewportCommand,
};
use limiter_model::{
    AppEvent, AppSnapshot, BadgePosition, CrosshairStyle, FileTarget, ImageFit, PixelTarget,
    ScreenRect, Settings, UiCommand, WidgetId,
};

use crate::backend::{Backend, Waker};
use crate::icons::Icon;
use crate::logo;
use crate::overlay::{lock, Shared, Wanted, Windows};
use crate::pages::{self, run, Capture, Cx, Page, UiState};
use crate::search;
use crate::theme::*;
use crate::widgets::{click_area, text, text_elided};
use crate::APP_NAME;

/// Size of the window while the sidebar is collapsed.
const SIZE: egui::Vec2 = vec2(760.0, 800.0);
/// How much wider the names make the sidebar, and so the window.
const NAMES_WIDTH: f32 = 100.0;
const TITLE_HEIGHT: f32 = 48.0;
/// Middle of the first page in the sidebar, below the search.
const PAGES_TOP: f32 = 113.0;

/// Room for the names in the sidebar.
fn names_width(settings: &Settings) -> f32 {
    if settings.general.sidebar_collapsed {
        0.0
    } else {
        NAMES_WIDTH
    }
}

fn window_size(settings: &Settings) -> egui::Vec2 {
    SIZE + vec2(names_width(settings), 0.0)
}

/// Shortest time between two frames of the main window. Every event of the mouse
/// asks for a frame, which can be 1000 a second, and nothing else limits that.
const FRAME: Duration = Duration::from_micros(16_667);

/// Window options for a [`UiApp`] with these settings.
pub fn native_options(settings: &Settings) -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_icon(logo::window_icon())
            .with_inner_size(window_size(settings))
            .with_resizable(false)
            .with_maximize_button(false)
            .with_decorations(false)
            .with_transparent(true),
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    }
}

/// Runs the UI until the window is closed. Call on the main thread. `started`
/// is called once the window system has been set up.
pub fn run(
    settings: Settings,
    backend: Arc<dyn Backend>,
    started: impl FnOnce(),
) -> eframe::Result {
    eframe::run_native(
        APP_NAME,
        native_options(&settings),
        Box::new(|cc| {
            started();
            Ok(Box::new(UiApp::new(&cc.egui_ctx, settings, backend)))
        }),
    )
}

/// The eframe app.
pub struct UiApp {
    settings: Settings,
    /// The settings last sent to the app.
    sent: Settings,
    shared: Arc<Shared>,
    waker: Waker,
    state: UiState,
    accent: Accent,
    windows: Windows,
    /// Whether the window is in front, as last said for the test log.
    focused: Option<bool>,
    /// The size that the window has or was asked to have.
    size: egui::Vec2,
    /// When its last frame began, and the shortest time to the next.
    last_frame: Option<Instant>,
    frame_gap: Duration,
}

impl UiApp {
    pub fn new(ctx: &Context, mut settings: Settings, backend: Arc<dyn Backend>) -> Self {
        settings.sanitize();
        install_fonts(ctx);
        let accent = Accent::new(settings.general.accent);
        apply_style(ctx, accent);
        let shared = Arc::new(Shared::new(backend, settings.clone()));
        let waker = Waker::new(ctx.clone(), Arc::downgrade(&shared));
        shared.backend.set_waker(waker.clone());
        Self {
            size: window_size(&settings),
            sent: settings.clone(),
            shared,
            settings,
            waker,
            state: UiState::default(),
            accent,
            windows: Windows::default(),
            focused: None,
            last_frame: None,
            frame_gap: FRAME,
        }
    }

    /// Switches to a page, as if its sidebar button was clicked.
    pub fn open_page(&mut self, page: Page) {
        self.state.page = page;
    }

    fn apply_event(&mut self, ctx: &Context, event: AppEvent) {
        match event {
            AppEvent::KeyCaptured { target, chord } => {
                self.settings.set_chord(target, chord);
                self.state.capture = None;
            }
            AppEvent::PixelCaptured { target, point } => match target {
                PixelTarget::Slot { profile, slot } => {
                    let slots = &mut self.settings.swaps.get_mut(profile).slots;
                    if let Some(slot) = slots.get_mut(usize::from(slot)) {
                        slot.point = Some(point);
                    }
                    // A run over all slots continues until `CaptureEnded`.
                    if !matches!(
                        self.state.capture,
                        Some(Capture::Pixel(PixelTarget::AllSlots { .. }))
                    ) {
                        self.state.capture = None;
                    }
                }
                PixelTarget::WatchPoint { profile } => {
                    self.settings.swaps.get_mut(profile).watch_point = Some(point);
                    self.state.capture = None;
                }
                // The app keeps the picture and shows it in the snapshot.
                PixelTarget::AllSlots { .. } | PixelTarget::GunPicture(_) => {}
            },
            AppEvent::SlotsFound(found) => self.settings.swaps.found_slots = Some(found),
            AppEvent::CaptureEnded => self.state.capture = None,
            AppEvent::FilePicked { target, path } => {
                lock(&self.shared.images).forget(&path);
                let general = &mut self.settings.general;
                match target {
                    FileTarget::WindowBackground => general.background = Some(path),
                    FileTarget::TickSound => general.tick_sound = Some(path),
                    FileTarget::BadgeIcon(module) => {
                        general.badge_icons.0.insert(module, path);
                    }
                    FileTarget::CrosshairImage => {
                        self.settings.crosshair.image = Some(path);
                        self.settings.crosshair.style = CrosshairStyle::Custom;
                    }
                    // The app copies it and lists it in the snapshot.
                    FileTarget::Script => {}
                }
            }
            AppEvent::SettingsReplaced(settings) => self.settings = *settings,
            AppEvent::ToggleCrosshair => {
                self.settings.crosshair.enabled = !self.settings.crosshair.enabled;
            }
            AppEvent::TestLogFailed => self.settings.general.test_log = false,
            AppEvent::Quit => {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
            }
        }
    }

    /// Publishes edited settings to the app and the overlay.
    fn sync_settings(&mut self, ctx: &Context) {
        if self.settings == self.sent {
            return;
        }
        self.settings.sanitize();
        let accent = Accent::new(self.settings.general.accent);
        if accent.main != self.accent.main {
            self.accent = accent.on(self.accent.backdrop);
            apply_style(ctx, accent);
        }
        self.sent = self.settings.clone();
        *self
            .shared
            .settings
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(self.settings.clone());
        self.shared
            .backend
            .send(UiCommand::SettingsChanged(Box::new(self.settings.clone())));
        self.shared.repaint_overlay(ctx);
        ctx.request_repaint_of(run::run_viewport());
    }

    /// Takes over widget positions changed on the overlay.
    fn apply_moved_widgets(&mut self, ctx: &Context) {
        let shared = self.shared.clone();
        // Held until the new settings are published, so that the overlay
        // never falls back to the old position in between.
        let mut moved = lock(&shared.moved);
        if moved.is_empty() {
            return;
        }
        for (id, look) in moved.drain(..) {
            if id == WidgetId::Badges {
                self.settings.overlay.badge_position = BadgePosition::Custom;
            }
            *self.settings.overlay.widget_mut(id) = look;
        }
        self.sync_settings(ctx);
    }

    fn title_bar(&mut self, ui: &Ui, window: Rect, snapshot: &AppSnapshot) {
        let bar = window.with_max_y(window.top() + TITLE_HEIGHT);
        let drag = ui.interact(
            bar,
            ui.scope_id().with("title bar"),
            Sense::click_and_drag(),
        );
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let painter = ui.painter();
        let y = window.top() + 24.0;
        let at = |x: f32| pos2(window.left() + x, y);
        logo::paint(painter, at(25.0), 20.0);
        let name = text(
            painter,
            at(41.0),
            Align2::LEFT_CENTER,
            APP_NAME,
            semibold(13.5),
            self.accent.readable(TEXT),
        );
        let version = concat!("v", env!("CARGO_PKG_VERSION"));
        let pill = Rect::from_min_size(pos2(name.right() + 9.0, y - 9.0), vec2(53.0, 18.0));
        painter.rect_filled(pill, 9.0, self.accent.faint);
        painter.text(
            pill.center(),
            Align2::CENTER_CENTER,
            version,
            mono_bold(11.5),
            self.accent.main,
        );
        text(
            painter,
            pos2(pill.right() + 12.0, y),
            Align2::LEFT_CENTER,
            self.state.page.title(),
            ui_font(13.0),
            self.accent.readable(HINT),
        );

        let from_right = |x: f32| pos2(window.right() - x, y);
        let right = window.right() - 112.0;
        if crate::status::show(ui, snapshot, self.accent, right, y) {
            self.shared.backend.send(UiCommand::StopSwap);
        }

        for (icon, x, tip) in [
            (Icon::Help, 88.0, "Help"),
            (Icon::Minimise, 58.0, "Minimise"),
            (Icon::Close, 28.0, "Close"),
        ] {
            let rect = Rect::from_center_size(from_right(x), vec2(28.0, 28.0));
            let response = click_area(ui, ui.scope_id().with(tip), rect, true);
            let color = if response.hovered() { TEXT } else { SEGMENT };
            icon.paint(painter, rect.center(), 1.0, self.accent.readable(color));
            if response.on_hover_text(tip).clicked() {
                match icon {
                    Icon::Help => self.state.page = Page::Help,
                    Icon::Minimise => ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true)),
                    _ => ui.ctx().send_viewport_cmd(ViewportCommand::Close),
                }
            }
        }
    }

    /// Returns true if the search is to be opened.
    fn sidebar(&mut self, ui: &mut Ui, window: Rect) -> bool {
        let collapsed = self.settings.general.sidebar_collapsed;
        let size = vec2(38.0 + names_width(&self.settings), 38.0);
        let tile = |y: f32| Rect::from_min_size(window.min + vec2(9.0, y - 19.0), size);
        let accent = self.accent;
        let open = &mut self.state.search;
        let search = search::button(ui, tile(71.0), collapsed, open, accent);
        let draw = |rect: Rect, icon: Icon, name: &str, icon_color, name_color| {
            let left = rect.left_center();
            icon.paint(ui.painter(), left + vec2(19.0, 0.0), 1.0, icon_color);
            if !collapsed {
                let (at, font) = (left + vec2(43.0, 0.0), ui_font(13.0));
                let anchor = Align2::LEFT_CENTER;
                text(ui.painter(), at, anchor, name, font, name_color);
            }
        };
        // A name that can be read needs no tooltip.
        let clicked = |response: egui::Response, tip: &str| {
            if collapsed {
                response.on_hover_text(tip).clicked()
            } else {
                response.clicked()
            }
        };
        for (i, (page, icon)) in Page::SIDEBAR.into_iter().enumerate() {
            let rect = tile(PAGES_TOP + 42.0 * i as f32);
            let response = click_area(ui, ui.scope_id().with(("page", i)), rect, true);
            let active = self.state.page == page;
            let on_tile = active || response.hovered();
            if on_tile {
                ui.painter().rect_filled(rect, 10.0, TILE);
            }
            let (icon_color, name_color) = match (active, on_tile) {
                (true, _) => (accent.main, TEXT),
                (false, true) => (VALUE, VALUE),
                (false, false) => (accent.readable(ICON), accent.readable(SEGMENT)),
            };
            draw(rect, icon, page.title(), icon_color, name_color);
            if clicked(response, page.title()) {
                self.state.page = page;
            }
        }

        let rect = tile(725.0);
        let response = click_area(ui, ui.scope_id().with("sidebar"), rect, true);
        let (icon_color, name_color) = if response.hovered() {
            ui.painter().rect_filled(rect, 10.0, TILE);
            (VALUE, VALUE)
        } else {
            (accent.readable(ICON), accent.readable(SEGMENT))
        };
        draw(rect, Icon::Sidebar, "Collapse", icon_color, name_color);
        if clicked(response, "Show the names") {
            self.settings.general.sidebar_collapsed = !collapsed;
        }

        let visible = &mut self.settings.overlay.visible;
        let rect = tile(767.0);
        let response = click_area(ui, ui.scope_id().with("eye"), rect, true);
        let (fill, icon_color, name_color, icon, name) = if *visible {
            (accent.dark, accent.main, TEXT, Icon::Eye, "Hide overlay")
        } else {
            (TILE, ICON, SEGMENT, Icon::EyeOff, "Show overlay")
        };
        ui.painter().rect_filled(rect, 10.0, fill);
        draw(rect, icon, name, icon_color, name_color);
        if clicked(response, name) {
            *visible = !*visible;
        }
        search
    }

    /// Makes the window as wide as the sidebar needs, also after a backup was
    /// restored.
    fn fit_window(&mut self, ctx: &Context) {
        let size = window_size(&self.settings);
        if size == self.size {
            return;
        }
        self.size = size;
        let points = ctx.pixels_per_point();
        let outer = ctx.input(|i| i.viewport().outer_rect);
        if let Some(outer) = outer.filter(|_| size.x > SIZE.x) {
            let wanted = Rect::from_min_size(outer.min * points, size * points);
            if let Some(at) = back_on_screen(wanted, &self.shared.backend.screens()) {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(at / points));
            }
        }
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        ctx.request_repaint();
    }

    /// Draws the image, or else the colour. Returns what texts are drawn on.
    fn background(&self, ui: &Ui, window: Rect) -> Color32 {
        let general = &self.settings.general;
        let path = general.background.as_ref();
        let image = path.and_then(|path| lock(&self.shared.images).get(ui.ctx(), path).ok());
        let Some(texture) = image else {
            let fill = color(general.background_color);
            ui.painter().rect_filled(window, 12.0, fill);
            return fill;
        };
        ui.painter().rect_filled(window, 12.0, BG);
        let uv = match general.background_fit {
            ImageFit::Resize => Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            ImageFit::Layover => cover_uv(texture.resolution_vec2(), window.size()),
        };
        // Dimmed, so that text stays readable.
        let tint = Color32::WHITE.gamma_multiply(0.35);
        ui.painter().add(
            egui::epaint::RectShape::filled(window, 12.0, tint).with_texture(texture.id(), uv),
        );
        BG
    }

    /// The oldest undismissed error, over the bottom of the page.
    fn error_bar(&self, ui: &Ui, origin: Pos2, snapshot: &AppSnapshot) {
        let Some(error) = snapshot.errors.first() else {
            return;
        };
        let rect = Rect::from_min_size(origin + vec2(80.0, 748.0), vec2(634.0, 38.0));
        let painter = ui.painter();
        painter.rect(
            rect,
            10.0,
            CARD,
            Stroke::new(1.0, WARNING.gamma_multiply(0.7)),
            StrokeKind::Inside,
        );
        painter.circle_filled(rect.left_center() + vec2(18.0, 0.0), 3.0, WARNING);
        let more = snapshot.errors.len() - 1;
        let message = if more > 0 {
            format!("{}  (+{more} more)", error.message)
        } else {
            error.message.clone()
        };
        let shown = text_elided(
            painter,
            rect.left_center() + vec2(30.0, 0.0),
            560.0,
            &message,
            ui_font(12.0),
            TEXT,
        );
        ui.interact(shown, ui.scope_id().with("error text"), Sense::hover())
            .on_hover_text(&message);
        let close = Rect::from_center_size(rect.right_center() - vec2(20.0, 0.0), vec2(26.0, 26.0));
        let response = click_area(ui, ui.scope_id().with("dismiss"), close, true);
        let color = if response.hovered() { TEXT } else { SEGMENT };
        Icon::Close.paint(painter, close.center(), 0.9, color);
        if response.on_hover_text("Dismiss").clicked() {
            self.shared.backend.send(UiCommand::DismissError(error.id));
        }
    }

    /// Only the test log wants to know.
    fn tell_focus(&mut self, ctx: &Context) {
        let wanted = self.settings.general.test_log;
        let focused = ctx.input(|i| i.viewport().focused).filter(|_| wanted);
        if self.focused != focused {
            self.focused = focused;
            if let Some(focused) = focused {
                let command = UiCommand::MainWindowFocus(focused);
                self.shared.backend.send(command);
            }
        }
    }

    fn plan_windows(&self, ctx: &Context, snapshot: &AppSnapshot) -> Windows {
        if let Some(size) = ctx.input(|i| i.viewport().monitor_size) {
            *lock(&self.shared.monitor) = Some(size * ctx.pixels_per_point());
        }
        let editing = self.shared.is_editing();
        Windows::plan(&self.settings, snapshot, editing, &self.windows)
    }
}

impl eframe::App for UiApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    /// Also runs while the window is minimised.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        // eframe has no limit of its own. Events that come in meanwhile share
        // the next frame.
        if let Some(last) = self.last_frame {
            std::thread::sleep(self.frame_gap.saturating_sub(last.elapsed()));
        }
        self.last_frame = Some(Instant::now());
        for event in self.shared.backend.take_events() {
            self.apply_event(ctx, event);
        }
        self.apply_moved_widgets(ctx);
        self.sync_settings(ctx);
        self.tell_focus(ctx);
        self.shared.check_windows(ctx, Instant::now());
        // Nobody sees the live data of a minimised window.
        let shown = ctx.input(|i| i.viewport().minimized) != Some(true);
        let mut main = lock(&self.shared.main_window);
        *main = main.or_else(|| self.shared.backend.window(APP_NAME));
        drop(main);
        let live = shown && self.state.page.shows_live_data();
        self.waker.live_page.store(live, Ordering::Relaxed);
        let hidden = ctx.input(|i| i.viewport().visible()) == Some(false);
        let outdated = || {
            lock(&self.shared.run).is_outdated()
                || self.plan_windows(ctx, &self.shared.backend.snapshot()) != self.windows
        };
        if hidden && outdated() {
            // Only `ui` can open, move or close the other windows.
            ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let began = Instant::now();
        let ctx = ui.ctx().clone();
        let snapshot = self.shared.backend.snapshot();
        let window = Rect::from_min_size(ui.max_rect().min, window_size(&self.settings));
        let origin = window.min + vec2(names_width(&self.settings), 0.0);
        let old_page = self.state.page;

        let mut commands = Vec::new();
        // Before anything on the page reads the keys.
        search::shortcut(&ctx, &mut self.state, &snapshot, &mut commands);
        self.accent.backdrop = self.background(ui, window);
        self.title_bar(ui, window, &snapshot);
        if self.sidebar(ui, window) {
            search::open(&ctx, &mut self.state, &snapshot, &mut commands);
        }
        let beside = window.min + vec2(15.0 + 38.0 + names_width(&self.settings), 52.0);
        if let Some(entry) = search::popup(&ctx, beside, &mut self.state.search, self.accent) {
            search::go(&ctx, &mut self.state, &self.settings, entry);
        }
        search::begin_page(&ctx);

        let mut cx = Cx {
            settings: &mut self.settings,
            snapshot: &snapshot,
            state: &mut self.state,
            accent: self.accent,
            commands: &mut commands,
            shared: &self.shared,
            origin,
        };
        pages::show(ui, &mut cx);
        search::end_page(ui, self.state.page, self.accent);
        if self.state.page != Page::Home || !self.settings.overlay.now_playing.enabled {
            self.state.cover.clear();
        }
        if self.state.page != old_page {
            ctx.request_repaint();
            // A capture belongs to the page it was started on.
            if self.state.capture.take().is_some() {
                commands.push(UiCommand::CancelCapture);
            }
        }
        self.error_bar(ui, origin, &snapshot);

        // Settings first, so that a command never runs with outdated ones.
        self.sync_settings(&ctx);
        self.fit_window(&ctx);
        for command in commands {
            self.shared.backend.send(command);
        }
        self.windows = self.plan_windows(&ctx, &snapshot);
        let wanted = Wanted::new(&self.settings, &snapshot, self.shared.is_editing());
        self.windows.show(&ctx, &self.shared, wanted);
        let capturing = self.state.capture.is_some();
        run::show(&ctx, &self.shared, &snapshot, capturing);
        self.shared.main_frames.count(&ctx, began);
    }
}

/// Where a window that reaches over the right edge of its screen has to go, in
/// pixels. `None` if it can stay.
fn back_on_screen(window: Rect, screens: &[ScreenRect]) -> Option<Pos2> {
    let screens = screens.iter().map(|s| {
        let min = pos2(s.x as f32, s.y as f32);
        Rect::from_min_size(min, vec2(s.width as f32, s.height as f32))
    });
    // The one that has most of it.
    let area = |screen: &Rect| {
        let seen = screen.intersect(window).size().max(egui::Vec2::ZERO);
        seen.x * seen.y
    };
    let screen = screens.max_by(|a, b| area(a).total_cmp(&area(b)))?;
    let left = (screen.right() - window.width()).max(screen.left());
    (window.left() > left && area(&screen) > 0.0).then(|| pos2(left, window.top()))
}

/// The part of an image that fills `target` without distortion.
fn cover_uv(image: egui::Vec2, target: egui::Vec2) -> Rect {
    let scale = (target / image).max_elem();
    let used = target / (image * scale);
    Rect::from_center_size(pos2(0.5, 0.5), used)
}

/// These run egui without a window.
#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::Mutex;

    use eframe::egui::{
        Event, FullOutput, Modifiers, PointerButton, RawInput, Shape, ViewportId, ViewportInfo,
    };
    use eframe::App;
    use limiter_model::{
        AppError, BindAction, Chord, InputLayout, KeyTarget, ModuleId, ModuleState, NowPlaying,
        PlayState, RealWindow, SwapProfileId, Track,
    };

    use super::*;
    use crate::overlay::Part;
    use crate::window::SOON;

    #[derive(Default)]
    struct Fake {
        snapshot: Mutex<AppSnapshot>,
        events: Mutex<Vec<AppEvent>>,
        sent: Mutex<Vec<UiCommand>>,
        /// The windows that were said to be on the screen.
        shown: Mutex<Vec<(&'static str, Option<RealWindow>)>>,
        screens: Mutex<Vec<ScreenRect>>,
        held: Mutex<Vec<String>>,
        mouse: Mutex<(i32, i32, i32)>,
        /// How often the mouse was read.
        drained: AtomicUsize,
        /// Titles of the windows whose frame was to be removed.
        frames: Mutex<Vec<String>>,
        /// How often to pretend that the window is not there.
        no_window: AtomicUsize,
        /// Titles of the windows that exist whenever they are looked for.
        windows: Mutex<Vec<String>>,
        /// Those of them that are kept off the screen.
        cloaked: Mutex<Vec<isize>>,
    }

    impl Backend for Fake {
        fn snapshot(&self) -> Arc<AppSnapshot> {
            Arc::new(lock(&self.snapshot).clone())
        }
        fn send(&self, command: UiCommand) {
            if let UiCommand::WindowShown { name, real } = command {
                lock(&self.shown).push((name, real));
            } else {
                lock(&self.sent).push(command);
            }
        }
        fn take_events(&self) -> Vec<AppEvent> {
            std::mem::take(&mut lock(&self.events))
        }
        fn set_waker(&self, _waker: Waker) {}
        fn held_keys(&self) -> Vec<String> {
            lock(&self.held).clone()
        }
        fn drain_mouse(&self) -> (i32, i32, i32) {
            self.drained.fetch_add(1, SeqCst);
            std::mem::take(&mut lock(&self.mouse))
        }
        fn screens(&self) -> Vec<ScreenRect> {
            lock(&self.screens).clone()
        }
        fn remove_frame(&self, title: &str) -> bool {
            lock(&self.frames).push(title.to_owned());
            let less = |left: usize| left.checked_sub(1);
            let missing = &self.no_window;
            missing.try_update(SeqCst, SeqCst, less).is_err()
        }
        fn window(&self, title: &str) -> Option<isize> {
            let windows = lock(&self.windows);
            let at = windows.iter().position(|window| window == title)?;
            Some(at as isize + 1)
        }
        fn cloak(&self, window: isize, on: bool) -> bool {
            let mut cloaked = lock(&self.cloaked);
            cloaked.retain(|other| *other != window);
            if on {
                cloaked.push(window);
            }
            true
        }
        fn real_window(&self, window: isize) -> Option<RealWindow> {
            Some(RealWindow {
                visible: true,
                cloaked: lock(&self.cloaked).contains(&window),
                place: ScreenRect {
                    x: 0,
                    y: 0,
                    width: 9,
                    height: 9,
                },
                ..Default::default()
            })
        }
    }

    struct Harness {
        ctx: Context,
        app: UiApp,
        fake: Arc<Fake>,
        time: f64,
        /// Where the window is.
        at: Pos2,
        focused: Option<bool>,
        /// Where the overlay windows are, in pixels.
        places: HashMap<ViewportId, Rect>,
        minimised: bool,
    }

    /// What an overlay window shows once it asks for no more frames.
    struct Painted {
        output: FullOutput,
        place: Rect,
        frames: usize,
        /// Size and position were changed.
        moves: usize,
    }

    impl Painted {
        fn draws(&self) -> bool {
            let mut shapes = self.output.shapes.iter();
            shapes.any(|s| !matches!(s.shape, Shape::Noop))
        }
    }

    impl Harness {
        /// With a collapsed sidebar, where page and window coordinates are the
        /// same.
        fn new(mut settings: Settings) -> Self {
            settings.general.sidebar_collapsed = true;
            Self::with_sidebar(settings)
        }

        fn with_sidebar(settings: Settings) -> Self {
            let ctx = Context::default();
            ctx.set_embed_viewports(false);
            let fake = Arc::new(Fake::default());
            let mut app = UiApp::new(&ctx, settings, fake.clone());
            app.frame_gap = Duration::ZERO;
            Self {
                ctx,
                app,
                fake,
                time: 0.0,
                at: pos2(100.0, 100.0),
                focused: None,
                places: HashMap::new(),
                minimised: false,
            }
        }

        /// Does what eframe and Windows do with an overlay window.
        fn paint_part(&mut self, part: Part, points: f32) -> Painted {
            let id = part.viewport();
            // As winit makes a window without a size.
            let new = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
            let (mut frames, mut moves) = (0, 0);
            loop {
                frames += 1;
                assert!(frames <= 12, "never stops painting");
                let place = *self.places.entry(id).or_insert(new);
                let info = || ViewportInfo {
                    native_pixels_per_point: Some(points),
                    ..Default::default()
                };
                let input = RawInput {
                    viewport_id: id,
                    viewports: [ViewportId::ROOT, id]
                        .map(|id| (id, info()))
                        .into_iter()
                        .collect(),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, place.size() / points)),
                    time: Some(self.time),
                    ..Default::default()
                };
                let shared = &self.app.shared;
                let mut output = self.ctx.run_ui(input, |ui| {
                    crate::overlay::paint_window(ui, shared, part);
                });
                output.textures_delta.clear();
                let (mut at, mut size) = (place.min, place.size());
                let asked = &output.viewport_output[&id];
                for command in &asked.commands {
                    match command {
                        ViewportCommand::OuterPosition(to) => at = (*to * points).round(),
                        ViewportCommand::InnerSize(to) => size = (*to * points).round(),
                        _ => {}
                    }
                }
                let now = Rect::from_min_size(at, size);
                moves += usize::from(now != place);
                self.places.insert(id, now);
                if asked.repaint_delay > SOON {
                    return Painted {
                        output,
                        place,
                        frames,
                        moves,
                    };
                }
            }
        }

        fn on_screen(&self, part: Part) -> bool {
            let window = self.fake.window(&part.title());
            window.is_some_and(|window| !lock(&self.fake.cloaked).contains(&window))
        }

        fn frame(&mut self, events: Vec<Event>) -> FullOutput {
            self.time += 0.1;
            let info = ViewportInfo {
                monitor_size: Some(vec2(1920.0, 1080.0)),
                outer_rect: Some(Rect::from_min_size(self.at, self.app.size)),
                focused: self.focused,
                minimized: Some(self.minimised),
                ..Default::default()
            };
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.app.size)),
                viewports: [(ViewportId::ROOT, info)].into_iter().collect(),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut frame = eframe::Frame::_new_kittest();
            let app = &mut self.app;
            let mut first = true;
            let mut output = self.ctx.clone().run_ui(input, |ui| {
                // egui may run a pass twice; eframe calls `logic` once.
                if std::mem::take(&mut first) {
                    let ctx = ui.ctx().clone();
                    app.logic(&ctx, &mut frame);
                }
                app.ui(ui, &mut frame);
            });
            // No painter takes these here, and egui checks that one did.
            output.textures_delta.clear();
            output
        }

        fn click(&mut self, x: f32, y: f32) {
            let pos = pos2(x, y);
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.frame(vec![Event::PointerGone]);
        }

        fn sent(&self) -> Vec<UiCommand> {
            std::mem::take(&mut lock(&self.fake.sent))
        }
    }

    /// Whether a clock shows this many seconds, plus the time since the test began.
    fn shows_clock(shown: &[String], seconds: u64, began: Instant) -> bool {
        (seconds..=seconds + began.elapsed().as_secs() + 1).any(|s| {
            let clock = crate::widgets::clock(Duration::from_secs(s));
            shown.contains(&clock)
        })
    }

    fn texts(output: &FullOutput) -> Vec<String> {
        fn collect(shape: &Shape, out: &mut Vec<String>) {
            match shape {
                Shape::Text(text) => out.push(text.galley.job.text.clone()),
                Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut out);
        }
        out
    }

    #[test]
    fn every_page_renders_without_changing_anything() {
        for page in Page::ALL {
            let mut h = Harness::new(Settings::default());
            h.app.open_page(page);
            for _ in 0..4 {
                h.frame(vec![]);
            }
            let shown = texts(&h.frame(vec![]));
            assert!(shown.iter().any(|t| t == page.title()), "{page:?}");
            assert!(
                !shown.iter().any(|t| t.contains("use of")),
                "duplicate widget id on {page:?}"
            );
            assert!(h.sent().is_empty(), "{page:?} sent a command by itself");
        }
    }

    /// A harness that also counts the requests to paint the overlay windows.
    struct Overlays {
        h: Harness,
        requests: Arc<Mutex<HashMap<ViewportId, Duration>>>,
    }

    const ACTIVITY: Part = Part::Widget(WidgetId::ActivityTimer);
    const BADGES: Part = Part::Widget(WidgetId::Badges);
    const KEYS: Part = Part::Widget(WidgetId::KeyDisplay);
    const RUN: Part = Part::Widget(WidgetId::RunTimer);
    const NOTES: Part = Part::Widget(WidgetId::Notifications);

    impl Overlays {
        fn new(settings: Settings) -> Self {
            let h = Harness::new(settings);
            *lock(&h.fake.windows) = Part::all().map(Part::title).collect();
            let requests: Arc<Mutex<HashMap<ViewportId, Duration>>> = Arc::default();
            let counted = requests.clone();
            h.ctx.set_request_repaint_callback(move |info| {
                lock(&counted).insert(info.viewport_id, info.delay);
            });
            Self { h, requests }
        }

        fn requested(&self, part: Part) -> bool {
            self.delay(part).is_some()
        }

        /// How soon it is to be painted.
        fn delay(&self, part: Part) -> Option<Duration> {
            lock(&self.requests).remove(&part.viewport())
        }

        /// All that are to be painted.
        fn all_requested(&self) -> Vec<Part> {
            Part::all().filter(|part| self.requested(*part)).collect()
        }

        /// Publishes the changed snapshot, as the app does.
        fn publish(&self, change: impl FnOnce(&mut AppSnapshot)) {
            let snapshot = {
                let mut snapshot = lock(&self.h.fake.snapshot);
                change(&mut snapshot);
                snapshot.clone()
            };
            self.h.app.waker.snapshot_changed(&snapshot);
        }

        /// Paints a window until it asks for no more.
        fn paint(&mut self, part: Part) -> Painted {
            let painted = self.h.paint_part(part, 1.0);
            self.requested(part);
            painted
        }

        /// Opens the windows that are needed and paints what asks for it.
        fn settle(&mut self) {
            self.h.frame(vec![]);
            self.h.frame(vec![]);
            for part in self.all_requested() {
                self.paint(part);
            }
        }
    }

    fn overlay_settings() -> Settings {
        let mut settings = Settings::default();
        settings.crosshair.enabled = true;
        settings.crosshair.hide_in_menus = true;
        settings.overlay.app_icon = true;
        settings.overlay.key_display.enabled = true;
        // Released keys go at once.
        settings.overlay.inputs.transitions = false;
        settings
    }

    /// Does for a second what eframe does with the main window. Returns how many
    /// frames it got.
    fn main_frames_in_a_second(
        o: &mut Overlays,
        mut step: impl FnMut(&Overlays) -> Vec<Event>,
    ) -> usize {
        let due = Arc::new(Mutex::new(None::<Instant>));
        let asked = due.clone();
        o.h.ctx.set_request_repaint_callback(move |info| {
            if info.viewport_id == ViewportId::ROOT {
                let (mut asked, at) = (lock(&asked), Instant::now() + info.delay);
                *asked = Some(asked.map_or(at, |first| first.min(at)));
            }
        });
        // What was asked for before is not seen here.
        o.h.frame(vec![]);
        let (began, mut frames) = (Instant::now(), 0);
        while began.elapsed() < Duration::from_secs(1) {
            let events = step(o);
            let wanted = lock(&due).is_some_and(|at| at <= Instant::now());
            if wanted || !events.is_empty() {
                *lock(&due) = None;
                let output = o.h.frame(events);
                let delay = output.viewport_output[&ViewportId::ROOT].repaint_delay;
                if delay < Duration::from_secs(60) {
                    let (mut due, at) = (lock(&due), Instant::now() + delay);
                    *due = Some(due.map_or(at, |first| first.min(at)));
                }
                frames += 1;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        frames
    }

    #[test]
    fn the_mouse_paints_the_main_window_at_most_60_times_a_second() {
        let mut o = Overlays::new(Settings::default());
        o.h.app.frame_gap = FRAME;
        let mut n = 0u16;
        let frames = main_frames_in_a_second(&mut o, |_| {
            n += 1;
            vec![Event::PointerMoved(pos2(200.0 + f32::from(n % 300), 300.0))]
        });
        assert!((20..=61).contains(&frames), "{frames}");
    }

    #[test]
    fn traffic_and_the_overlay_hardly_paint_the_main_window() {
        for page in [Page::Home, Page::Log, Page::General] {
            let mut o = Overlays::new(overlay_settings());
            o.h.app.open_page(page);
            o.publish(|s| (s.game.running, s.game.focused) = (true, true));
            o.settle();
            // The mouse rests over the window.
            for _ in 0..5 {
                o.h.frame(vec![Event::PointerMoved(pos2(420.0, 24.0))]);
            }
            let mut n = 0u64;
            let (began, mut next) = (Instant::now(), 0);
            let frames = main_frames_in_a_second(&mut o, |o| {
                // Ten snapshots a second, each with a key for the inputs overlay.
                if began.elapsed() >= Duration::from_millis(100) * next {
                    next += 1;
                    n += 1;
                    *lock(&o.h.fake.held) = vec![n.to_string()];
                    o.publish(|s| {
                        s.stats
                            .entry(limiter_model::Port::P3074)
                            .or_default()
                            .packets = n;
                    });
                }
                Vec::new()
            });
            assert!(frames <= 6, "{page:?}: {frames}");
            assert!(frames >= 1, "{page:?} still shows new numbers");
        }
    }

    #[test]
    fn what_the_user_waits_for_is_painted_at_once() {
        let o = Overlays::new(Settings::default());
        o.h.app.waker.live_page.store(true, SeqCst);
        let root = |o: &Overlays| lock(&o.requests).remove(&ViewportId::ROOT);
        root(&o);
        o.publish(|s| {
            s.modules.insert(ModuleId::Dl3074, on_since(0));
        });
        assert_eq!(root(&o), Some(SOON));
    }

    fn on_since(seconds: u64) -> ModuleState {
        ModuleState {
            active_since: Some(Instant::now() - Duration::from_secs(seconds)),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_is_on_the_screen_while_there_is_nothing_to_show() {
        let mut o = Overlays::new(overlay_settings());
        o.publish(|s| s.game.running = true);
        o.h.frame(vec![]);
        // Only the crosshair has a window already.
        assert_eq!(o.all_requested(), [Part::Crosshair]);
        let painted = o.paint(Part::Crosshair);
        assert!(!painted.draws(), "Destiny is not in front");
        assert!(painted.frames <= 3, "egui's own first ones");
        let commands = &painted.output.viewport_output[&Part::Crosshair.viewport()].commands;
        let shows = |c: &ViewportCommand| matches!(c, ViewportCommand::Visible(_));
        assert!(!commands.iter().any(shows), "it stays hidden");
        // Whatever changes, and also when the main window is painted.
        for n in 0..20 {
            o.publish(|_| *lock(&o.h.fake.held) = vec![n.to_string()]);
            o.h.frame(vec![]);
            assert_eq!(o.all_requested(), [], "{n}");
        }

        o.publish(|s| s.game.focused = true);
        assert!(o.requested(Part::Crosshair), "shown at once");
        o.settle();
        let shown = [Part::Logo, ACTIVITY, KEYS, Part::Crosshair];
        for part in Part::all() {
            assert_eq!(
                o.h.on_screen(part),
                shown.contains(&part) || !open(&o, part)
            );
            if shown.contains(&part) {
                assert!(o.paint(part).draws(), "{part:?}");
            }
        }
        for n in 0..5 {
            o.publish(|_| *lock(&o.h.fake.held) = vec![n.to_string()]);
            assert_eq!(o.all_requested(), [KEYS], "only that changed");
            assert!(o.paint(KEYS).draws());
        }

        o.publish(|s| s.game.focused = false);
        for part in shown {
            assert_eq!(o.delay(part), Some(SOON), "goes at once");
            assert!(!o.paint(part).draws());
            assert!(!o.h.on_screen(part));
        }
        o.publish(|_| lock(&o.h.fake.held).clear());
        assert_eq!(o.all_requested(), [], "only once");
        // The same windows come back.
        o.publish(|s| {
            s.game.focused = true;
            *lock(&o.h.fake.held) = vec!["W".into()];
        });
        for part in shown {
            let painted = o.paint(part);
            assert!(painted.draws() && o.h.on_screen(part));
            assert_eq!(painted.moves, 0);
            assert!(painted.frames <= 3, "{}", painted.frames);
        }
    }

    fn running(layout: InputLayout) -> Overlays {
        let mut settings = overlay_settings();
        settings.overlay.inputs.layout = layout;
        settings.overlay.now_playing.enabled = true;
        let mut o = Overlays::new(settings);
        o.publish(|s| (s.game.running, s.game.focused) = (true, true));
        o.settle();
        o.requests.lock().unwrap().clear();
        o
    }

    #[test]
    fn a_key_or_the_mouse_wakes_only_the_inputs_window_and_only_if_it_shows_it() {
        let o = running(InputLayout::WasdMouse);
        let read = o.h.fake.drained.load(SeqCst);
        let hold = |key: &str| {
            *lock(&o.h.fake.held) = vec![key.into()];
            o.h.app.waker.keys_changed();
            o.all_requested()
        };
        assert_eq!(hold("J"), [], "not in the layout");
        assert_eq!(hold("W"), [KEYS]);
        o.h.app.waker.mouse_moved();
        assert_eq!(o.all_requested(), [KEYS]);
        assert_eq!(o.h.fake.drained.load(SeqCst), read, "no frame yet");

        let o = running(InputLayout::Keys);
        o.h.app.waker.mouse_moved();
        assert_eq!(o.all_requested(), [], "no mouse in this layout");
        assert_eq!(o.h.fake.drained.load(SeqCst), 0);

        // Not open: nothing is asked for.
        let o = Overlays::new(overlay_settings());
        *lock(&o.h.fake.held) = vec!["W".into()];
        o.h.app.waker.keys_changed();
        o.h.app.waker.mouse_moved();
        assert_eq!(o.all_requested(), []);
    }

    /// egui passes a delay on as it is, so nothing is taken off the frame time.
    #[test]
    fn egui_waits_as_long_as_it_is_asked_to_and_input_keeps_to_60_frames() {
        let ctx = Context::default();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let record = asked.clone();
        ctx.set_request_repaint_callback(move |info| lock(&record).push(info.delay));
        // egui's own first repaints.
        for _ in 0..4 {
            let mut output = ctx.run_ui(RawInput::default(), |_| {});
            output.textures_delta.clear();
        }
        lock(&asked).clear();
        ctx.request_repaint_after_for(crate::inputs::FRAME, ViewportId::ROOT);
        assert_eq!(*lock(&asked), [crate::inputs::FRAME]);

        let mut o = running(InputLayout::Mouse);
        let began = Instant::now();
        *lock(&o.h.fake.mouse) = (30, 0, 0);
        o.h.app.waker.mouse_moved();
        o.paint(KEYS);
        o.h.app.waker.mouse_moved();
        let wait = o.delay(KEYS).unwrap();
        let least = crate::inputs::FRAME.saturating_sub(began.elapsed());
        assert!(wait >= least && wait <= crate::inputs::FRAME, "{wait:?}");
        assert!(wait > SOON, "{wait:?}");
    }

    #[test]
    fn the_mouse_is_read_once_for_a_frame_and_not_to_compare() {
        let mut o = running(InputLayout::Mouse);
        let drained = |o: &Overlays| o.h.fake.drained.load(SeqCst);
        let before = drained(&o);
        for _ in 0..5 {
            o.publish(|_| {});
            o.h.app.waker.keys_changed();
            o.h.app.waker.mouse_moved();
        }
        assert_eq!(drained(&o), before);
        *lock(&o.h.fake.mouse) = (600, 0, 0);
        let painted = o.paint(KEYS);
        assert_eq!(drained(&o), before + painted.frames);
    }

    #[test]
    fn what_plays_is_painted_each_second_and_only_while_it_plays() {
        let mut o = running(InputLayout::Keys);
        let part = Part::Widget(WidgetId::NowPlaying);
        let track = |state| {
            NowPlaying::Track(Track {
                title: "Some title".into(),
                artist: "Some artist".into(),
                album: String::new(),
                state,
                position: Duration::from_secs(3),
                read_at: Instant::now(),
                length: Duration::from_secs(200),
                cover: None,
            })
        };
        let playing = track(PlayState::Playing);
        o.publish(|s| s.now_playing = playing.clone());
        o.settle();
        let output = o.paint(part).output;
        assert!(texts(&output).contains(&"Some title".to_owned()));
        let delay = output.viewport_output[&part.viewport()].repaint_delay;
        assert!(delay > Duration::from_millis(100) && delay <= Duration::from_millis(1001));
        o.requested(part);
        o.publish(|s| s.now_playing = playing.clone());
        assert!(!o.requested(part), "nothing changed");
        o.publish(|s| s.now_playing = track(PlayState::Paused));
        assert!(o.requested(part));
        let output = o.paint(part).output;
        let delay = output.viewport_output[&part.viewport()].repaint_delay;
        assert_eq!(delay, Duration::MAX);
    }

    #[test]
    fn home_has_a_tile_and_the_page_has_settings_only_while_a_widget_is_on() {
        let shown = |page, on| {
            let mut settings = Settings::default();
            settings.overlay.now_playing.enabled = on;
            settings.overlay.key_display.enabled = on;
            settings.overlay.inputs.layout = InputLayout::Full;
            let mut h = Harness::new(settings);
            h.app.open_page(page);
            for _ in 0..4 {
                h.frame(vec![]);
            }
            let shown = texts(&h.frame(vec![]));
            assert!(!shown.iter().any(|t| t.contains("use of")), "{page:?}");
            assert!(h.sent().is_empty());
            shown
        };
        let has = |shown: &[String], text: &str| shown.iter().any(|t| t.contains(text));
        assert!(has(&shown(Page::Home, true), "Spotify is not running"));
        assert!(!has(&shown(Page::Home, false), "Spotify"));
        for text in [
            "Layout",
            "Pad sensitivity",
            "costs more",
            "Hide while paused",
        ] {
            assert!(has(&shown(Page::Overlay, true), text), "{text}");
            assert!(!has(&shown(Page::Overlay, false), text), "{text}");
        }
    }

    /// Whether the main window asks for a window for this.
    fn open(o: &Overlays, part: Part) -> bool {
        let windows = format!("{:?}", o.h.app.windows);
        windows.contains(&format!("{part:?}"))
    }

    #[test]
    fn only_a_visible_change_paints_a_window() {
        let mut settings = overlay_settings();
        settings.overlay.net_monitor.enabled = true;
        let mut o = Overlays::new(settings);
        o.publish(|s| {
            (s.game.running, s.game.focused) = (true, true);
            s.modules.insert(ModuleId::Dl3074, on_since(75));
            let running = Some(Instant::now());
            s.activity_timer.running_since = running;
            let rate = limiter_model::PortRate {
                download: 1510.0,
                upload: 0.0,
            };
            s.rates.insert(limiter_model::Port::P3074, rate);
        });
        o.settle();
        assert!(o.h.on_screen(BADGES));
        // Much of a snapshot is not on the overlay, and rates are rounded.
        for n in 0..50u64 {
            o.publish(|s| {
                let rate = s.rates.get_mut(&limiter_model::Port::P3074).unwrap();
                rate.download = 1510.0 + n as f32 / 2.0;
                let stats = s.stats.entry(limiter_model::Port::P3074).or_default();
                stats.packets = n;
                s.game.in_menu = false;
            });
            assert_eq!(o.all_requested(), [], "{n}");
        }
        let net = Part::Widget(WidgetId::NetMonitor);
        o.publish(|s| {
            let rate = s.rates.get_mut(&limiter_model::Port::P3074).unwrap();
            rate.download = 1700.0;
        });
        // Not sooner than a tenth of a second after the last frame.
        let delay = o.delay(net).unwrap();
        assert!(delay > SOON && delay <= Duration::from_millis(100));
        o.publish(|s| s.modules.get_mut(&ModuleId::Dl3074).unwrap().active_since = None);
        assert!(o.requested(BADGES));
        // The game was moved.
        o.publish(|s| {
            s.game.window = Some(ScreenRect {
                x: 100,
                y: 50,
                width: 1280,
                height: 720,
            });
        });
        assert!(o.requested(ACTIVITY) && o.requested(Part::Crosshair));
        assert_eq!(o.paint(Part::Logo).place.min, pos2(100.0, 50.0));
        // Changed looks are not in a snapshot.
        o.h.app.settings.overlay.activity_timer.opacity = 0.5;
        o.h.frame(vec![]);
        assert!(o.requested(ACTIVITY));
    }

    #[test]
    fn running_clocks_paint_at_the_rate_of_their_digits() {
        let mut settings = overlay_settings();
        settings.overlay.run_timer.enabled = true;
        let mut o = Overlays::new(settings);
        o.publish(|s| {
            (s.game.running, s.game.focused) = (true, true);
            s.modules.insert(ModuleId::Dl3074, on_since(3));
            s.run_timer.running_since = Some(Instant::now());
            s.activity_timer.running_since = Some(Instant::now());
        });
        o.settle();
        for (part, milliseconds) in [(BADGES, 1001), (ACTIVITY, 1001), (RUN, 101)] {
            let output = o.paint(part).output;
            let delay = output.viewport_output[&part.viewport()].repaint_delay;
            assert!(delay > SOON, "{part:?}: {delay:?}");
            assert!(delay <= Duration::from_millis(milliseconds), "{part:?}");
        }
        // The time alone is no reason for another frame. They ask themselves.
        std::thread::sleep(Duration::from_millis(250));
        for _ in 0..5 {
            o.publish(|_| {});
            assert_eq!(o.all_requested(), []);
        }
        // A clock that stands does not ask.
        o.publish(|s| {
            s.run_timer = limiter_model::TimerState {
                accumulated: Duration::from_secs(61),
                ..Default::default()
            };
        });
        assert!(o.requested(RUN));
        let output = o.paint(RUN).output;
        assert_eq!(texts(&output), ["RUN", "1:01.0"]);
        let delay = output.viewport_output[&RUN.viewport()].repaint_delay;
        assert_eq!(delay, Duration::MAX);
    }

    #[test]
    fn the_crosshair_is_painted_once() {
        let mut o = Overlays::new(overlay_settings());
        let crosshair = Part::Crosshair;
        o.publish(|s| (s.game.running, s.game.focused) = (true, true));
        o.settle();
        for n in 0..50u64 {
            o.publish(|s| {
                *lock(&o.h.fake.held) = vec![n.to_string()];
                s.run_timer.running_since = Some(Instant::now());
                // This wakes the main window.
                let message = n.to_string();
                s.errors = vec![AppError { id: n, message }];
            });
            o.h.frame(vec![]);
            assert!(!o.requested(crosshair), "{n}");
        }
        for (in_menu, on_screen) in [(true, false), (false, true)] {
            o.publish(|s| s.game.in_menu = in_menu);
            assert!(o.requested(crosshair));
            assert_eq!(o.paint(crosshair).draws(), on_screen);
            assert_eq!(o.h.on_screen(crosshair), on_screen);
            o.publish(|_| {});
            assert!(!o.requested(crosshair));
        }
        o.h.app.settings.crosshair.size += 3;
        o.h.frame(vec![]);
        assert!(o.requested(crosshair));
        // In the middle of the game, and no larger than it has to be.
        let place = o.paint(crosshair).place;
        assert!((place.center() - pos2(960.0, 540.0)).length() <= 1.0);
        assert!(place.width() < 60.0 && place.width() == place.height());
    }

    #[test]
    fn windows_are_as_large_as_their_widgets_which_stay_where_they_were() {
        for points in [1.0, 1.25, 1.5, 2.0] {
            let mut settings = overlay_settings();
            settings.overlay.net_monitor.enabled = true;
            let mut h = Harness::new(settings);
            {
                let mut s = lock(&h.fake.snapshot);
                (s.game.running, s.game.focused) = (true, true);
                s.game.window = Some(ScreenRect {
                    x: 1920,
                    y: 120,
                    width: 2560,
                    height: 1440,
                });
                *lock(&h.fake.held) = vec!["W".into()];
                s.modules.insert(ModuleId::Dl3074, on_since(0));
            }
            h.frame(vec![]);
            let area = Rect::from_min_size(pos2(1920.0, 120.0), vec2(2560.0, 1439.0));
            let net = Part::Widget(WidgetId::NetMonitor);
            let mut covered = 0.0;
            for part in [BADGES, ACTIVITY, net, KEYS] {
                // egui takes over the scaling with the second frame.
                h.paint_part(part, points);
                let painted = h.paint_part(part, points);
                let place = painted.place;
                let window = Rect::from_min_size(Pos2::ZERO, place.size());
                assert!(area.contains_rect(place), "{part:?} {place}");
                let mut drawn = Rect::NOTHING;
                for shape in &painted.output.shapes {
                    drawn = drawn.union(shape.shape.visual_bounding_rect() * points);
                }
                assert!(window.expand(0.1).contains_rect(drawn), "{part:?}");
                let spare = place.size() - drawn.size();
                assert!(spare.x <= 110.0 && spare.y <= 50.0, "{part:?}: {spare}");
                // Where the user put it, as with one window over the game.
                let Part::Widget(id) = part else { panic!() };
                let look = h.app.settings.overlay.widget(id);
                let (x, y) = (look.x, look.y);
                let expected = area.min + (area.size() - drawn.size()) * vec2(x, y);
                let real = drawn.min + place.min.to_vec2();
                assert!(
                    (real - expected).abs().max_elem() < 2.0,
                    "{part:?} {points}: {real}, not {expected}"
                );
                covered += place.area();
            }
            assert!(covered < area.area() * 0.05, "{covered}");
        }
    }

    #[test]
    fn a_window_that_grows_is_off_the_screen_until_it_is_painted() {
        let mut o = Overlays::new(overlay_settings());
        o.publish(|s| {
            (s.game.running, s.game.focused) = (true, true);
            let level = limiter_model::Level::Info;
            let text = "Short".into();
            s.notifications = vec![limiter_model::Notification { text, level }];
        });
        o.settle();
        let small = o.h.places[&NOTES.viewport()];
        assert!(o.h.on_screen(NOTES));
        // Only a little longer: the window has room for that.
        o.publish(|s| s.notifications[0].text = "Shorts".into());
        let painted = o.paint(NOTES);
        assert_eq!((painted.frames, painted.moves), (1, 0));

        o.publish(|s| s.notifications[0].text = "A much longer text than before".into());
        let painted = o.paint(NOTES);
        assert!(painted.place.contains_rect(small));
        assert_eq!(painted.moves, 1);
        assert!(painted.frames >= 3, "painted before it is seen");
        assert!(painted.draws() && o.h.on_screen(NOTES));
        // It does not shrink at once.
        o.publish(|s| s.notifications[0].text = "Short".into());
        assert_eq!(o.paint(NOTES).moves, 0);
    }

    #[test]
    fn a_change_before_the_overlay_was_emptied_is_not_lost() {
        let mut o = Overlays::new(overlay_settings());
        o.publish(|s| {
            (s.game.running, s.game.focused) = (true, true);
            *lock(&o.h.fake.held) = vec!["Q".into()];
        });
        o.settle();
        assert!(o.paint(KEYS).draws());
        // Two snapshots before the next frame.
        o.publish(|s| s.game.focused = false);
        o.publish(|_| *lock(&o.h.fake.held) = vec!["W".into()]);
        assert!(o.requested(KEYS));
        assert!(!o.paint(KEYS).draws());
    }

    /// At that moment it still shows the same time as before.
    #[test]
    fn a_clock_that_starts_or_goes_on_begins_to_move() {
        for accumulated in [Duration::ZERO, Duration::from_secs(61)] {
            let mut settings = overlay_settings();
            settings.overlay.run_timer.enabled = true;
            let mut o = Overlays::new(settings);
            o.publish(|s| {
                (s.game.running, s.game.focused) = (true, true);
                s.run_timer.accumulated = accumulated;
            });
            o.settle();
            o.publish(|_| {});
            assert!(!o.requested(RUN), "it stands");
            o.publish(|s| s.run_timer.running_since = Some(Instant::now()));
            assert!(o.requested(RUN), "{accumulated:?}");
            let output = o.paint(RUN).output;
            let delay = output.viewport_output[&RUN.viewport()].repaint_delay;
            assert!(delay <= Duration::from_millis(101), "{delay:?}");
        }
    }

    #[test]
    fn inputs_from_before_or_behind_another_window_are_not_shown_later() {
        // A key that was held when the game lost the focus.
        let mut o = running(InputLayout::Keys);
        o.h.app.settings.overlay.inputs.transitions = true;
        o.publish(|_| *lock(&o.h.fake.held) = vec!["W".into()]);
        o.settle();
        assert!(o.paint(KEYS).draws());
        o.publish(|s| s.game.focused = false);
        assert!(!o.paint(KEYS).draws());
        o.publish(|_| lock(&o.h.fake.held).clear());
        o.publish(|s| s.game.focused = true);
        assert!(!o.paint(KEYS).draws(), "it does not fade now");

        // Mouse movement and wheel from meanwhile.
        let mut o = running(InputLayout::Mouse);
        o.publish(|s| s.game.focused = false);
        o.paint(KEYS);
        *lock(&o.h.fake.mouse) = (600, 0, 120);
        o.publish(|s| s.game.focused = true);
        let delay = |o: &mut Overlays| {
            let painted = o.paint(KEYS);
            assert!(painted.draws());
            painted.output.viewport_output[&KEYS.viewport()].repaint_delay
        };
        assert_eq!(delay(&mut o), Duration::MAX, "nothing moves");
        *lock(&o.h.fake.mouse) = (30, 0, 0);
        assert_eq!(delay(&mut o), crate::inputs::FRAME, "but now it does");
    }

    #[test]
    fn edit_mode_shows_a_paused_track_and_lets_released_keys_fade() {
        let mut settings = overlay_settings();
        settings.overlay.now_playing.enabled = true;
        settings.overlay.now_playing_hide_paused = true;
        settings.overlay.inputs.transitions = true;
        let mut o = Overlays::new(settings);
        *lock(&o.h.fake.held) = vec!["Q".into()];
        o.h.app.shared.editing.store(true, SeqCst);
        o.settle();
        let shown = texts(&o.paint(Part::Edit).output);
        assert!(shown.iter().any(|t| t == "Song title"), "{shown:?}");
        lock(&o.h.fake.held).clear();
        let painted = o.paint(Part::Edit).output;
        let delay = painted.viewport_output[&Part::Edit.viewport()].repaint_delay;
        assert_eq!(delay, crate::inputs::FRAME);
    }

    #[test]
    fn settings_edit_mode_and_game_pause_wake_an_empty_overlay() {
        let mut o = Overlays::new(overlay_settings());
        o.publish(|s| s.game.running = true);
        o.settle();
        assert!(!open(&o, BADGES));

        o.publish(|s| {
            s.modules.insert(ModuleId::GamePause, on_since(0));
        });
        o.settle();
        assert!(o.h.on_screen(BADGES) && o.paint(BADGES).draws());
        o.publish(|s| s.modules.clear());
        assert!(o.requested(BADGES) && !o.paint(BADGES).draws());

        for always in [true, false] {
            o.h.app.settings.overlay.always_visible = always;
            o.h.frame(vec![]);
            assert!(o.requested(ACTIVITY));
            assert_eq!(o.paint(ACTIVITY).draws(), always);
            assert_eq!(o.h.on_screen(ACTIVITY), always);
        }
        o.publish(|_| {});
        assert!(!o.requested(ACTIVITY));

        // Over the whole game but one row, and only while it is needed.
        o.h.app.settings.overlay.always_visible = true;
        o.h.app.shared.editing.store(true, SeqCst);
        o.settle();
        let edit = o.paint(Part::Edit);
        assert!(edit.draws() && o.h.on_screen(Part::Edit));
        assert_eq!(edit.place.size(), vec2(1920.0, 1079.0));
        for text in ["ACTIVITY", "Notifications appear here", "Done"] {
            assert!(texts(&edit.output).iter().any(|t| t == text), "{text}");
        }
        assert!(!o.h.on_screen(ACTIVITY), "not twice");
        o.h.app.shared.editing.store(false, SeqCst);
        o.h.frame(vec![]);
        assert!(!open(&o, Part::Edit));
        assert!(o.requested(ACTIVITY) && o.paint(ACTIVITY).draws());
        assert!(o.h.on_screen(ACTIVITY));
    }

    #[test]
    fn every_new_overlay_window_loses_its_frame_once() {
        let mut o = Overlays::new(overlay_settings());
        o.h.fake.no_window.store(1, SeqCst);
        let titles = |o: &Overlays| std::mem::take(&mut *lock(&o.h.fake.frames));
        for expected in [2, 1] {
            o.publish(|s| (s.game.running, s.game.focused) = (true, true));
            o.h.frame(vec![]);
            assert!(o.requested(ACTIVITY));
            for _ in 0..4 {
                o.paint(ACTIVITY);
            }
            // The first time the window is not found at once.
            let title = "Paracausal Overlay: Activity timer";
            assert_eq!(titles(&o), vec![title; expected]);
            o.publish(|s| s.game.running = false);
            o.h.frame(vec![]);
        }
        o.publish(|s| s.game.running = true);
        o.h.frame(vec![]);
        o.paint(Part::Crosshair);
        assert_eq!(titles(&o), ["Paracausal Crosshair"]);
    }

    #[test]
    fn the_app_is_told_why_windows_come_and_go() {
        use limiter_model::{AppWindow, WindowReason::*};
        use AppWindow::{Crosshair, Overlay};
        let mut settings = overlay_settings();
        settings.overlay.always_visible = false;
        let mut o = Overlays::new(settings);
        let told = |o: &mut Overlays| {
            o.h.frame(vec![]);
            o.h.frame(vec![]);
            let sent = o.h.sent().into_iter();
            let told = sent.filter_map(|command| match command {
                UiCommand::WindowChanged {
                    window,
                    opened,
                    reason,
                } => Some((window, opened, reason)),
                _ => None,
            });
            told.collect::<Vec<_>>()
        };
        assert_eq!(told(&mut o), []);
        o.publish(|s| (s.game.running, s.game.focused) = (true, true));
        // However many windows the overlay has, it is one for the log.
        let both = |opened, reason| [(Overlay, opened, reason), (Crosshair, opened, reason)];
        assert_eq!(told(&mut o), both(true, GameStarted));
        assert_eq!(told(&mut o), [], "once");
        o.publish(|_| *lock(&o.h.fake.held) = vec!["W".into()]);
        assert_eq!(told(&mut o), [], "another widget");
        o.h.app.settings.overlay.visible = false;
        o.h.app.settings.crosshair.enabled = false;
        assert_eq!(told(&mut o), both(false, TurnedOff));
        o.h.app.shared.editing.store(true, SeqCst);
        assert_eq!(told(&mut o), [(Overlay, true, Editing)]);
        o.h.app.shared.editing.store(false, SeqCst);
        assert_eq!(told(&mut o), [(Overlay, false, EditingDone)]);
        o.h.app.settings.overlay.visible = true;
        o.h.app.settings.crosshair.enabled = true;
        assert_eq!(told(&mut o), both(true, TurnedOn));
        o.publish(|s| s.game.running = false);
        assert_eq!(told(&mut o), both(false, GameClosed));
    }

    #[test]
    fn the_overlay_and_the_crosshair_are_made_hidden_and_shown_later() {
        let mut o = Overlays::new(overlay_settings());
        o.publish(|s| (s.game.running, s.game.focused) = (true, true));
        let output = o.h.frame(vec![]);
        for part in [ACTIVITY, Part::Logo, Part::Crosshair] {
            let id = part.viewport();
            let builder = &output.viewport_output[&id].builder;
            assert_eq!(builder.visible, Some(false), "{:?}", builder.title);
            // Each frame on its own.
            let mut shows = 0;
            for frame in 1..=5 {
                let shared = &o.h.app.shared;
                let size = o.h.places.get(&id).map_or(vec2(800.0, 600.0), Rect::size);
                let input = RawInput {
                    viewport_id: id,
                    viewports: [(id, ViewportInfo::default())].into_iter().collect(),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                };
                let mut output = o.h.ctx.run_ui(input, |ui| {
                    crate::overlay::paint_window(ui, shared, part);
                });
                output.textures_delta.clear();
                for command in &output.viewport_output[&id].commands {
                    match command {
                        ViewportCommand::Visible(true) => shows += 1,
                        ViewportCommand::InnerSize(size) => {
                            let place = Rect::from_min_size(Pos2::ZERO, *size);
                            o.h.places.insert(id, place);
                        }
                        _ => {}
                    }
                }
                assert_eq!(o.h.on_screen(part), frame >= 3, "{part:?} {frame}");
            }
            assert_eq!(shows, 1);
        }
    }

    #[test]
    fn the_windows_are_counted_for_the_test_log() {
        let mut o = Overlays::new(overlay_settings());
        o.publish(|s| (s.game.running, s.game.focused) = (true, true));
        o.settle();
        o.h.app.waker.window_numbers();
        for n in 0..3 {
            o.publish(|_| *lock(&o.h.fake.held) = vec![n.to_string()]);
            o.settle();
        }
        let numbers = o.h.app.waker.window_numbers();
        let of = |name: &str| numbers.iter().find(|w| w.name == name);
        let keys = of("Inputs").unwrap();
        assert!(keys.exists && keys.repaints >= 3);
        assert!(keys.real.unwrap().is_shown());
        assert!(keys.width > 0 && keys.width < 300, "{keys:?}");
        assert!(keys.longest > Duration::ZERO);
        assert_eq!(of("Crosshair").unwrap().repaints, 0);
        assert!(of("Main window").unwrap().repaints >= 6);
        assert_eq!(of("Net monitor"), None, "it has no window");
        // Told once for each window, with what Windows says.
        let shown = std::mem::take(&mut *lock(&o.h.fake.shown));
        let inputs: Vec<_> = shown.iter().filter(|(name, _)| *name == "Inputs").collect();
        assert_eq!(inputs.len(), 1);
        assert!(inputs[0].1.unwrap().is_shown());
        let again = o.h.app.waker.window_numbers();
        assert!(again.iter().all(|w| w.repaints == 0 && w.longest.is_zero()));
        assert_eq!(again.len(), numbers.len());
    }

    /// Does for two seconds what eframe does, while traffic changes every
    /// snapshot. Returns how many frames the overlay windows got.
    fn frames_in_two_seconds(change: impl FnOnce(&mut Settings, &mut AppSnapshot)) -> usize {
        let (mut settings, mut first) = (Settings::default(), AppSnapshot::default());
        settings.crosshair.enabled = true;
        (first.game.running, first.game.focused) = (true, true);
        change(&mut settings, &mut first);
        let mut o = Overlays::new(settings);
        o.publish(|s| *s = first);
        o.settle();
        let due: Arc<Mutex<HashMap<ViewportId, Instant>>> = Arc::default();
        let asked = due.clone();
        o.h.ctx.set_request_repaint_callback(move |info| {
            let (mut asked, at) = (lock(&asked), Instant::now() + info.delay);
            let first = asked.entry(info.viewport_id).or_insert(at);
            *first = at.min(*first);
        });
        // As the clocks of the windows that are open already.
        o.h.app.shared.repaint_overlay(&o.h.ctx);
        o.h.app.waker.window_numbers();
        let (began, mut frames, mut published) = (Instant::now(), 0, 0);
        while began.elapsed() < Duration::from_secs(2) {
            if began.elapsed() >= Duration::from_millis(100) * published {
                published += 1;
                o.publish(|s| {
                    let stats = s.stats.entry(limiter_model::Port::P3074).or_default();
                    stats.packets += 1;
                });
            }
            for part in Part::all() {
                let id = part.viewport();
                let mut all = lock(&due);
                if all.get(&id).is_some_and(|at| *at <= Instant::now()) {
                    all.remove(&id);
                    drop(all);
                    frames += o.h.paint_part(part, 1.0).frames;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let counted = o.h.app.waker.window_numbers();
        let counted = counted.iter().filter(|w| w.name != "Main window");
        let counted: u32 = counted.map(|w| w.repaints).sum();
        assert_eq!(frames, counted as usize, "the test log has the same number");
        frames
    }

    #[test]
    fn traffic_alone_paints_nothing_and_clocks_paint_as_often_as_they_change() {
        // One frame of each window belongs to the start.
        let nothing = frames_in_two_seconds(|_, _| {});
        assert!(nothing <= 2, "{nothing}");
        let block = frames_in_two_seconds(|_, s| {
            s.modules.insert(ModuleId::Dl3074, on_since(0));
        });
        assert!((2..=6).contains(&block), "{block}");
        let run = frames_in_two_seconds(|settings, s| {
            settings.overlay.run_timer.enabled = true;
            s.run_timer.running_since = Some(Instant::now());
        });
        assert!((15..=24).contains(&run), "{run}");
        println!("frames in 2 s: nothing {nothing}, block {block}, run timer {run}");
    }

    /// Nobody sees them. They were a lot of work for nothing.
    #[test]
    fn live_data_does_not_paint_a_minimised_main_window() {
        let mut o = Overlays::new(Settings::default());
        o.h.app.open_page(Page::Home);
        for minimised in [false, true] {
            o.h.minimised = minimised;
            for _ in 0..10 {
                o.h.frame(vec![]);
            }
            lock(&o.requests).clear();
            o.publish(|_| {});
            let delay = lock(&o.requests).remove(&ViewportId::ROOT);
            let soon = delay.is_some_and(|delay| delay == crate::backend::LIVE_GAP);
            assert_eq!(soon, !minimised, "{delay:?}");
        }
    }

    fn fills(output: &FullOutput) -> Vec<egui::epaint::RectShape> {
        let shapes = output.shapes.iter().map(|clipped| &clipped.shape);
        shapes
            .filter_map(|shape| match shape {
                Shape::Rect(rect) => Some(rect.clone()),
                _ => None,
            })
            .collect()
    }

    /// Colours of the texts that contain `part`.
    fn text_colors(output: &FullOutput, part: &str) -> Vec<Color32> {
        let shapes = output.shapes.iter().map(|clipped| &clipped.shape);
        shapes
            .filter_map(|shape| match shape {
                Shape::Text(text) if text.galley.job.text.contains(part) => {
                    Some(text.galley.job.sections[0].format.color)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_background_colour_fills_the_window_and_texts_adapt() {
        let mut settings = Settings::default();
        settings.general.background_color = limiter_model::Rgb(0xFF, 0xF4, 0xE0);
        let mut h = Harness::new(settings);
        h.app.open_page(Page::General);
        let output = h.frame(vec![]);
        let window = &fills(&output)[0];
        assert_eq!(window.fill, Color32::from_rgb(0xFF, 0xF4, 0xE0));
        assert_eq!(window.rect.size(), SIZE);
        // Grey hints can be read on this, but not on grey. Inside a card
        // nothing changes.
        assert_eq!(text_colors(&output, "BEHAVIOUR"), [HINT]);
        assert_eq!(text_colors(&output, "Background colour"), [TEXT]);
        h.app.settings.general.background_color = limiter_model::Rgb(0x80, 0x80, 0x80);
        let output = h.frame(vec![]);
        assert_eq!(text_colors(&output, "BEHAVIOUR"), [BG]);
        assert_eq!(text_colors(&output, "Background colour"), [TEXT]);

        let output = Harness::new(Settings::default()).frame(vec![]);
        assert_eq!(fills(&output)[0].fill, BG);
        assert_eq!(text_colors(&output, "LIVE TRAFFIC"), [HINT]);
    }

    #[test]
    fn the_background_image_covers_the_colour() {
        let path = std::env::temp_dir().join(format!("limiter-ui-{}.png", std::process::id()));
        image::RgbImage::from_pixel(40, 20, image::Rgb([200, 10, 10]))
            .save(&path)
            .unwrap();
        let mut h = Harness::new(Settings::default());
        h.app.settings.general.background_color = limiter_model::Rgb(255, 255, 255);
        h.app.open_page(Page::General);
        // As after the file dialog.
        lock(&h.fake.events).push(AppEvent::FilePicked {
            target: FileTarget::WindowBackground,
            path: path.to_string_lossy().into_owned(),
        });
        let output = h.frame(vec![]);
        std::fs::remove_file(&path).unwrap();
        let shown = texts(&output);
        assert!(shown.iter().any(|t| t == "image set"), "{shown:?}");
        let image = fills(&output)
            .into_iter()
            .find(|rect| rect.fill_texture_id() != egui::TextureId::default())
            .expect("the image is drawn");
        assert_eq!(image.rect.size(), SIZE);
        assert_eq!(text_colors(&output, "BEHAVIOUR"), [HINT]);

        // A file that is gone says so, and the colour is back.
        h.app.settings.general.background = Some("Z:\\gone.png".into());
        let output = h.frame(vec![]);
        assert!(texts(&output).iter().any(|t| t.contains("Could not open")));
        assert_eq!(fills(&output)[0].fill, Color32::WHITE);
    }

    #[test]
    fn the_log_lists_changes_and_filters_by_port() {
        use limiter_model::{LogCause, LogChange, LogRow, Port};
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Log);
        let row = |port, name: &str, change, cause| {
            Arc::new(LogRow {
                time: "21:04:17.352".into(),
                port,
                name: name.into(),
                change,
                cause,
            })
        };
        lock(&h.fake.snapshot).log = Arc::new(vec![
            row(Some(Port::P3074), "3074 DL", LogChange::On, LogCause::Key),
            row(None, "Game Pause", LogChange::Off, LogCause::Automatic),
        ]);
        h.frame(vec![]);
        let shown = texts(&h.frame(vec![]));
        for wanted in ["3074 DL", "on", "keybind", "Game Pause", "off", "automatic"] {
            assert!(shown.iter().any(|t| t == wanted), "{wanted}: {shown:?}");
        }
        // The 3074 filter.
        h.click(188.0, 250.0);
        let shown = texts(&h.frame(vec![]));
        assert!(shown.iter().any(|t| t == "3074 DL"));
        assert!(!shown.iter().any(|t| t == "Game Pause"), "{shown:?}");
    }

    #[test]
    fn the_test_log_has_a_switch_and_a_folder_and_hears_of_the_focus() {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Log);
        h.focused = Some(true);
        h.frame(vec![]);
        h.focused = Some(false);
        let output = h.frame(vec![]);
        assert_eq!(h.sent(), [], "nobody wants to know");

        let hint = "writes what the app does to a file. Saved only on this PC";
        let (hint, folder) = (find(&output, hint), find(&output, "Folder"));
        assert!(hint.right() < folder.left());
        h.click(folder.center().x, folder.center().y);
        assert_eq!(h.sent(), [UiCommand::OpenTestLogsFolder]);

        h.click(690.0, folder.center().y);
        assert!(h.app.settings.general.test_log);
        let sent = h.sent();
        let is_on =
            |c: &UiCommand| matches!(c, UiCommand::SettingsChanged(s) if s.general.test_log);
        assert!(sent.iter().any(is_on));
        assert!(sent.contains(&UiCommand::MainWindowFocus(false)));
        h.focused = Some(true);
        h.frame(vec![]);
        h.frame(vec![]);
        assert_eq!(h.sent(), [UiCommand::MainWindowFocus(true)]);

        // It could not be written.
        h.fake.events.lock().unwrap().push(AppEvent::TestLogFailed);
        h.frame(vec![]);
        assert!(!h.app.settings.general.test_log);
    }

    /// Draws the overlay. Returns its texts with their positions.
    fn draw_overlay(h: &mut Harness) -> Vec<(String, Rect)> {
        let output = overlay_output(h, vec2(1920.0, 1079.0), 1.0);
        let shapes = output.shapes.iter().map(|clipped| &clipped.shape);
        shapes
            .filter_map(|shape| match shape {
                Shape::Text(t) => Some((t.galley.job.text.clone(), t.visual_bounding_rect())),
                _ => None,
            })
            .collect()
    }

    /// What all overlay windows show together, over a game that is one row
    /// higher than this, in pixels.
    fn overlay_output(h: &mut Harness, pixels: egui::Vec2, points: f32) -> FullOutput {
        lock(&h.fake.snapshot).game.window = Some(ScreenRect {
            x: 0,
            y: 0,
            width: pixels.x as u32,
            height: pixels.y as u32 + 1,
        });
        let output = h.frame(vec![]);
        let open = output.viewport_output;
        let mut all: Option<FullOutput> = None;
        for part in Part::all().filter(|part| *part != Part::Crosshair) {
            if !open.contains_key(&part.viewport()) {
                continue;
            }
            let Painted {
                mut output, place, ..
            } = h.paint_part(part, points);
            for clipped in &mut output.shapes {
                clipped.shape.translate(place.min.to_vec2() / points);
            }
            match &mut all {
                Some(all) => all.shapes.append(&mut output.shapes),
                None => all = Some(output),
            }
        }
        all.unwrap_or_default()
    }

    #[test]
    fn overlay_texts_grow_with_the_resolution_and_not_with_windows_scaling() {
        let mut settings = Settings::default();
        settings.overlay.net_monitor.enabled = true;
        let mut h = Harness::new(settings);
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.game.running = true;
            snapshot.game.focused = true;
        }
        // Height of a text in pixels.
        let mut height = |pixels: egui::Vec2, scaling: f32, chosen: f32| {
            h.app.settings.overlay.net_monitor.scale = chosen;
            // egui takes over a new scaling with the next frame.
            overlay_output(&mut h, pixels, scaling);
            let output = overlay_output(&mut h, pixels, scaling);
            assert_eq!(output.pixels_per_point, scaling);
            find(&output, "3074").height() * scaling
        };
        let screens = [
            (vec2(1920.0, 1079.0), 1.0),
            (vec2(2560.0, 1439.0), 1440.0 / 1080.0),
            (vec2(3840.0, 2159.0), 2.0),
        ];
        let normal = height(screens[0].0, 1.0, 1.0);
        for (pixels, factor) in screens {
            for scaling in [1.0, 1.5, 2.0] {
                for chosen in [0.75_f32, 1.0, 1.75] {
                    let expected = normal * (factor * chosen).max(0.9);
                    let real = height(pixels, scaling, chosen);
                    let error = (real / expected - 1.0).abs();
                    // Letters are placed on whole pixels.
                    assert!(
                        error < 0.12,
                        "{pixels} {scaling} {chosen}: {real}, not {expected}"
                    );
                }
            }
        }
    }

    #[test]
    fn many_badges_shrink_to_fit_the_screen() {
        let mut settings = Settings::default();
        settings.overlay.badges.scale = 1.75;
        let mut h = Harness::new(settings);
        let width = |h: &mut Harness, count: usize| {
            {
                let mut snapshot = lock(&h.fake.snapshot);
                snapshot.game.running = true;
                snapshot.game.focused = true;
                snapshot.modules.clear();
                for id in ModuleId::ALL.iter().take(count) {
                    let state = ModuleState {
                        active_since: Some(Instant::now()),
                        ..Default::default()
                    };
                    snapshot.modules.insert(*id, state);
                }
            }
            let drawn = draw_overlay(h);
            let left = drawn.iter().map(|(_, r)| r.left()).fold(9e9, f32::min);
            let right = drawn.iter().map(|(_, r)| r.right()).fold(0.0, f32::max);
            (left, right, drawn[0].1.height())
        };
        let (_, _, large) = width(&mut h, 1);
        let (left, right, small) = width(&mut h, 9);
        assert!(small <= large);
        assert!(left >= 0.0 && right <= 1920.0, "{left} to {right}");
    }

    #[test]
    fn overlay_colours_are_its_own_and_a_widget_can_have_others() {
        use limiter_model::Rgb;
        let mut h = Harness::new(Settings::default());
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.game.running = true;
            snapshot.game.focused = true;
            snapshot.rates.insert(
                limiter_model::Port::P3074,
                limiter_model::PortRate {
                    download: 1500.0,
                    upload: 0.0,
                },
            );
            let state = ModuleState {
                active_since: Some(Instant::now()),
                ..Default::default()
            };
            snapshot.modules.insert(ModuleId::GamePause, state);
        }
        h.app.settings.overlay.net_monitor.enabled = true;
        let screen = vec2(1920.0, 1079.0);
        let has = |output: &FullOutput, wanted: Rgb| {
            let opacity = Settings::default().overlay.background_opacity;
            let wanted = color(wanted).gamma_multiply(opacity);
            fills(output).iter().any(|rect| rect.fill == wanted)
        };
        let output = overlay_output(&mut h, screen, 1.0);
        assert!(has(&output, Rgb(0x0E, 0x0F, 0x11)), "as before");
        assert_eq!(text_colors(&output, "3074"), [VALUE]);

        let (light, blue) = (Rgb(0xF4, 0xF4, 0xF0), Rgb(0x10, 0x20, 0x60));
        h.app.settings.overlay.background_color = light;
        h.app.settings.overlay.badges.background_color = Some(blue);
        let output = overlay_output(&mut h, screen, 1.0);
        assert!(has(&output, light) && has(&output, blue));
        assert!(!has(&output, Rgb(0x0E, 0x0F, 0x11)));
        assert_eq!(text_colors(&output, "3074"), [BG], "dark on light");
        assert_eq!(text_colors(&output, "Pause"), [TEXT], "light on dark");
        // The window itself keeps its own colours.
        assert_eq!(h.app.accent.main, color(Settings::default().general.accent));
    }

    #[test]
    fn a_chosen_colour_is_also_that_of_the_texts() {
        use limiter_model::{Level, Notification, Rgb};
        let mut settings = Settings::default();
        settings.overlay.net_monitor.enabled = true;
        settings.overlay.activity_timer.enabled = true;
        settings.overlay.notifications.enabled = true;
        let mut h = Harness::new(settings);
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.game.running = true;
            snapshot.game.focused = true;
            snapshot.rates.insert(
                limiter_model::Port::P3074,
                limiter_model::PortRate {
                    download: 1500.0,
                    upload: 0.0,
                },
            );
            snapshot.notifications = vec![Notification {
                text: "Careful".into(),
                level: Level::Warning,
            }];
        }
        let colors = |h: &mut Harness| {
            let output = overlay_output(h, vec2(1920.0, 1079.0), 1.0);
            [
                "3074", "1.5 KB/s", "0 B/s", "ACTIVITY", "0:00", "Careful", "!",
            ]
            .map(|text| text_colors(&output, text)[0])
        };
        // Nothing is chosen: as it was.
        let before = colors(&mut h);
        assert_eq!(before, [VALUE, TEXT, HINT, HINT, TEXT, TEXT, WARNING]);

        // For all widgets, and then another one for one of them.
        let (pink, yellow) = (Rgb(0xFF, 0x60, 0xC0), Rgb(0xF0, 0xE0, 0x40));
        let dim = |chosen| {
            let background = Settings::default().overlay.background_color;
            WidgetColors::new(Some(chosen), chosen, background, 1.0).off
        };
        h.app.settings.overlay.color = Some(pink);
        let (main, dimmed) = (color(pink), dim(pink));
        let expected = [main, main, dimmed, dimmed, main, main, WARNING];
        assert_eq!(colors(&mut h), expected);
        h.app.settings.overlay.net_monitor.color = Some(yellow);
        let own = color(yellow);
        let expected = [own, own, dim(yellow), dimmed, main, main, WARNING];
        assert_eq!(colors(&mut h), expected);
        h.app.settings.overlay.color = None;
        let expected = [own, own, dim(yellow), HINT, TEXT, TEXT, WARNING];
        assert_eq!(colors(&mut h), expected);
    }

    #[test]
    fn a_chosen_colour_reaches_badges_keys_macros_and_the_other_timers() {
        use limiter_model::{MacroStatus, Rgb, WidgetId};
        let mut settings = Settings::default();
        settings.overlay.badge_icons = false;
        for id in WidgetId::ALL {
            settings.overlay.widget_mut(id).enabled = true;
        }
        let accent = color(settings.general.accent);
        let background = settings.overlay.background_color;
        let mut h = Harness::new(settings);
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.game.running = true;
            snapshot.game.focused = true;
            *lock(&h.fake.held) = vec!["Q".into()];
            snapshot.run_best = Some(Duration::from_secs(61));
            snapshot.first_input_timer.armed = true;
            snapshot.macros = vec![MacroStatus {
                name: "Some macro".into(),
                detail: "round 3".into(),
                progress: None,
            }];
            let state = ModuleState {
                active_since: Some(Instant::now()),
                ..Default::default()
            };
            snapshot.modules.insert(ModuleId::GamePause, state);
        }
        let badge = ModuleId::GamePause.info().badge;
        let colors = |h: &mut Harness| {
            let output = overlay_output(h, vec2(1920.0, 1079.0), 1.0);
            [badge, "Q", "Some macro", "round 3", "armed", "RUN", "PB "].map(|text| {
                let all = text_colors(&output, text);
                assert_eq!(all.len(), 1, "{text}");
                all[0]
            })
        };
        // What is on or running has the accent, and the rest is white or grey.
        let expected = [TEXT, TEXT, TEXT, accent, accent, HINT, HINT];
        assert_eq!(colors(&mut h), expected);
        let pink = Rgb(0xFF, 0x60, 0xC0);
        h.app.settings.overlay.color = Some(pink);
        let (main, dim) = (
            color(pink),
            WidgetColors::new(Some(pink), pink, background, 1.0).off,
        );
        assert_eq!(colors(&mut h), [main, main, main, main, main, dim, dim]);
        h.app.settings.overlay.color = None;
        assert_eq!(colors(&mut h), expected);
    }

    #[test]
    fn texts_in_a_colour_close_to_the_background_are_drawn_once_without_a_border() {
        use limiter_model::{Level, Notification, Rgb};
        let mut settings = Settings::default();
        settings.overlay.net_monitor.enabled = true;
        settings.overlay.activity_timer.enabled = true;
        settings.overlay.notifications.enabled = true;
        // As the user has it.
        let (chosen, background) = (Rgb(0x56, 0x57, 0x58), Rgb(0x08, 0x08, 0x08));
        assert!(!crate::theme::stands_out(chosen, background));
        settings.overlay.color = Some(chosen);
        settings.overlay.background_color = background;
        let mut h = Harness::new(settings);
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.game.running = true;
            snapshot.game.focused = true;
            snapshot.notifications = vec![Notification {
                text: "Careful".into(),
                level: Level::Warning,
            }];
        }
        let output = overlay_output(&mut h, vec2(1920.0, 1079.0), 1.0);
        // The colour that each text is really drawn in.
        let drawn: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                Shape::Text(t) => {
                    let own = t.galley.job.sections[0].format.color;
                    let drawn = t.override_text_color.unwrap_or(own);
                    Some((t.galley.job.text.as_str(), t.pos, drawn))
                }
                _ => None,
            })
            .collect();
        let main = color(chosen);
        let dim = WidgetColors::new(Some(chosen), chosen, background, 1.0).off;
        for (text, wanted) in [
            ("3074", main),
            ("ACTIVITY", dim),
            ("Careful", main),
            ("!", WARNING),
        ] {
            let of_text = drawn.iter().filter(|(t, ..)| *t == text);
            let colors: Vec<_> = of_text.map(|(.., color)| *color).collect();
            assert_eq!(colors, [wanted], "{text}");
        }
        for (n, (text, at, color)) in drawn.iter().enumerate() {
            assert!([main, dim, WARNING].contains(color), "{text}: {color:?}");
            let copy =
                |(t, other, _): &&(&str, Pos2, Color32)| t == text && other.distance(*at) < 5.0;
            assert_eq!(drawn[n + 1..].iter().filter(copy).count(), 0, "{text}");
        }
    }

    // ---- Title bar ----

    #[test]
    fn traffic_can_be_paused_on_the_log_page_and_every_page_shows_it() {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Log);
        let output = h.frame(vec![]);
        assert!(!texts(&output).iter().any(|t| t.contains("Traffic paused")));
        let at = find(&output, "Pause traffic handling").center().y;
        for pause in [true, false] {
            h.click(690.0, at);
            assert_eq!(h.sent(), [UiCommand::PauseTraffic(pause)]);
            // The switch shows what the app says.
            lock(&h.fake.snapshot).traffic_paused = pause;
            for page in Page::ALL {
                h.app.open_page(page);
                let shown = texts(&h.frame(vec![]));
                let sign = shown.iter().any(|t| t == "Traffic paused");
                assert_eq!(sign, pause, "{page:?}");
            }
            h.app.open_page(Page::Log);
            h.frame(vec![]);
        }
        assert_eq!(h.sent(), [], "it is not a setting");
    }

    /// What was asked of the main window.
    fn window_commands(output: &FullOutput) -> &[ViewportCommand] {
        &output.viewport_output[&ViewportId::ROOT].commands
    }

    #[test]
    fn chips_show_the_status_on_every_page() {
        use limiter_model::DriverState;
        let mut h = Harness::new(Settings::default());
        for page in Page::ALL {
            h.app.open_page(page);
            h.frame(vec![]);
            let output = h.frame(vec![]);
            let title = find_in(&output, page.title(), 48.0);
            let chips: Vec<_> = ["Driver off", "No admin", "Destiny off"]
                .map(|label| find_in(&output, label, 48.0))
                .into();
            assert!(title.right() + 100.0 < chips[0].left(), "{page:?}");
            assert!(chips[0].right() < chips[1].left() && chips[1].right() < chips[2].left());
            assert!(chips[2].right() < 655.0, "free of the buttons");
        }
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.admin = true;
            snapshot.driver = DriverState::Running;
            snapshot.game.running = true;
        }
        h.app.open_page(Page::Home);
        let output = h.frame(vec![]);
        for label in ["Driver", "Admin", "Destiny"] {
            find_in(&output, label, 48.0);
        }
        let shown = texts(&output);
        assert!(!shown.iter().any(|t| t == "PROBLEM" || t == "STATUS"));
    }

    #[test]
    fn a_problem_is_a_red_chip_with_the_full_text_and_a_card_on_home() {
        use limiter_model::DriverState;
        let mut h = Harness::new(Settings::default());
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.admin = true;
            snapshot.driver = DriverState::Failed("the file is blocked".into());
        }
        let output = h.frame(vec![]);
        assert!(texts(&output).iter().any(|t| t == "PROBLEM"));
        assert_eq!(text_colors(&output, "the file is blocked"), [WARNING]);
        assert_eq!(text_colors(&output, "Driver failed"), [WARNING]);

        // Elsewhere the text is on the chip.
        h.app.open_page(Page::Log);
        let chip = find(&h.frame(vec![]), "Driver failed").center();
        h.frame(vec![Event::PointerMoved(chip)]);
        for _ in 0..15 {
            h.frame(vec![]);
        }
        let shown = texts(&h.frame(vec![]));
        assert!(shown.iter().any(|t| t.contains("the file is blocked")));

        lock(&h.fake.snapshot).driver = DriverState::Running;
        h.app.open_page(Page::Home);
        h.frame(vec![]);
        assert!(!texts(&h.frame(vec![])).iter().any(|t| t == "PROBLEM"));
    }

    #[test]
    fn a_running_swap_can_be_stopped_from_the_title_bar() {
        use limiter_model::SwapStatus;
        let mut h = Harness::new(Settings::default());
        lock(&h.fake.snapshot).swap = Some(SwapStatus {
            profile: SwapProfileId::Numbered(0),
            done: 12,
            total: Some(25),
        });
        let chip = find_in(&h.frame(vec![]), "Swap 12/25", 48.0);
        let title = find_in(&h.frame(vec![]), Page::Home.title(), 48.0);
        assert!(title.right() + 12.0 < chip.left());
        h.click(chip.center().x, 24.0);
        assert_eq!(h.sent(), [], "only the cross stops it");
        h.click(chip.right() + 11.0, 24.0);
        assert_eq!(h.sent(), [UiCommand::StopSwap]);
        lock(&h.fake.snapshot).swap = None;
        assert!(!texts(&h.frame(vec![])).iter().any(|t| t.contains("Swap 1")));
    }

    #[test]
    fn the_window_can_be_dragged_by_the_chips_and_its_buttons_work() {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut h = Harness::new(Settings::default());
        let chip = find(&h.frame(vec![]), "No admin").center();
        for from in [chip, pos2(300.0, 24.0)] {
            h.frame(vec![Event::PointerMoved(from)]);
            h.frame(vec![button(from, true)]);
            let to = from + vec2(30.0, 5.0);
            let output = h.frame(vec![Event::PointerMoved(to)]);
            assert!(window_commands(&output).contains(&ViewportCommand::StartDrag));
            h.frame(vec![button(to, false)]);
        }
        for (x, command) in [
            (702.0, ViewportCommand::Minimized(true)),
            (732.0, ViewportCommand::Close),
        ] {
            let at = pos2(x, 24.0);
            h.frame(vec![Event::PointerMoved(at)]);
            h.frame(vec![button(at, true)]);
            let output = h.frame(vec![button(at, false)]);
            assert!(window_commands(&output).contains(&command));
        }
    }

    // ---- Runs ----

    fn bungie_run(id: i64, name: &str, completed: Option<bool>) -> limiter_model::BungieRun {
        limiter_model::BungieRun {
            id,
            name: Some(name.into()),
            started: None,
            duration: Some(Duration::from_secs(605)),
            result: Some("Defeat".into()),
            completed,
            kills: Some(7),
            deaths: Some(5),
            report: limiter_model::RunReport::NotAsked,
        }
    }

    /// Home with these runs.
    fn with_runs(runs: Vec<limiter_model::BungieRun>) -> Harness {
        let h = Harness::new(Settings::default());
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.admin = true;
            snapshot.bungie_on = true;
            snapshot.bungie = Arc::new(limiter_model::BungieState {
                status: limiter_model::BungieStatus::Ready,
                history: limiter_model::HistoryState::Ready,
                runs,
                ..Default::default()
            });
        }
        h
    }

    fn set_report(h: &Harness, report: limiter_model::RunReport) {
        let mut snapshot = lock(&h.fake.snapshot);
        let mut state = (*snapshot.bungie).clone();
        state.runs[0].report = report;
        snapshot.bungie = Arc::new(state);
    }

    #[test]
    fn only_completed_runs_can_be_shown() {
        // Six that were not, or where nothing is known, and then one that was.
        let mut runs: Vec<_> = (0..6)
            .map(|id| bungie_run(id, "Lost", (id > 2).then_some(false)))
            .collect();
        runs.push(bungie_run(9, "Won", Some(true)));
        let mut h = with_runs(runs);
        let count = |h: &mut Harness, name: &str| {
            let shown = texts(&h.frame(vec![]));
            shown.iter().filter(|t| *t == name).count()
        };
        assert_eq!((count(&mut h, "Lost"), count(&mut h, "Won")), (6, 1));
        let switch = find(&h.frame(vec![]), "Completed").center();
        h.click(switch.x, switch.y);
        assert!(h.app.settings.general.completed_runs_only);
        assert!(matches!(&h.sent()[..], [UiCommand::SettingsChanged(_)]));
        assert_eq!((count(&mut h, "Lost"), count(&mut h, "Won")), (0, 1));
        set_report(&h, limiter_model::RunReport::NotAsked);
        lock(&h.fake.snapshot).bungie = Arc::new(limiter_model::BungieState {
            history: limiter_model::HistoryState::Ready,
            runs: vec![bungie_run(1, "Lost", None)],
            ..Default::default()
        });
        assert_eq!(count(&mut h, "No completed run among the last ones."), 1);
    }

    #[test]
    fn the_runs_scroll_in_a_list_of_their_own() {
        let name = |id: i64| format!("Place {id}");
        let runs = |ids: std::ops::Range<i64>| -> Vec<_> {
            // Most were completed.
            let run = |id: i64| bungie_run(id, &name(id), Some(id % 4 != 0));
            ids.rev().map(run).collect()
        };
        let mut h = with_runs(runs(1..51));
        let wheel = |h: &mut Harness, at: Pos2, y: f32| {
            h.frame(vec![
                Event::PointerMoved(at),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, y),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: Modifiers::NONE,
                },
            ]);
            for _ in 0..12 {
                h.frame(vec![]);
            }
        };
        let drawn = |h: &mut Harness| -> Vec<(i64, Rect)> {
            let output = h.frame(vec![]);
            let shapes = output.shapes.iter().filter_map(|c| match &c.shape {
                Shape::Text(t) => {
                    let id = t.galley.job.text.strip_prefix("Place ")?.parse().ok()?;
                    Some((id, t.visual_bounding_rect()))
                }
                _ => None,
            });
            shapes.collect()
        };
        for _ in 0..3 {
            h.frame(vec![]);
        }
        let list = drawn(&mut h);
        assert!(
            (6..=8).contains(&list.len()),
            "only those visible: {list:?}"
        );
        assert_eq!(list[0].0, 50, "the newest first");
        let label = |h: &mut Harness| find(&h.frame(vec![]), "Recent runs").center().y;
        let before = label(&mut h);
        let bar = |output: &FullOutput| {
            let bars = fills(output).into_iter().map(|rect| rect.rect);
            bars.filter(|r| r.width() == 3.0 && r.top() > before)
                .map(|r| r.top())
                .next()
        };
        let top = bar(&h.frame(vec![])).expect("the list has a scrollbar");

        // The wheel moves the list and not the page.
        let over = list[2].1.center();
        wheel(&mut h, over, -400.0);
        assert_eq!(label(&mut h), before);
        let moved = drawn(&mut h);
        assert!(moved.len() <= 9 && moved[0].0 < 45, "{moved:?}");
        assert!(bar(&h.frame(vec![])).unwrap() > top);

        // New data does not move it, and a click opens the run under it.
        lock(&h.fake.snapshot).rates.clear();
        set_report(&h, limiter_model::RunReport::Loading);
        assert_eq!(drawn(&mut h), moved);
        h.sent();
        let (id, rect) = moved[3];
        h.click(rect.center().x, rect.center().y);
        assert_eq!(h.sent(), [UiCommand::OpenRun(Some(id))]);
        lock(&h.app.shared.run).open = None;
        h.frame(vec![]);

        // The filter starts at the top again.
        let switch = find(&h.frame(vec![]), "Completed").center();
        h.click(switch.x, switch.y);
        let completed = drawn(&mut h);
        let ids: Vec<_> = completed.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids[..5], [50, 49, 47, 46, 45]);

        // At its end the page goes on.
        // 37 completed runs, 7 rows of 40 points at once: 1200 points to go.
        for _ in 0..3 {
            wheel(&mut h, over, -390.0);
            assert_eq!(label(&mut h), before);
        }
        wheel(&mut h, over, -90.0);
        assert_eq!(drawn(&mut h).last().unwrap().0, 1);
        assert!(label(&mut h) < before);
    }

    /// The run window as Windows would show it.
    struct RunFrame {
        /// Where it is, in pixels.
        at: Pos2,
        size: egui::Vec2,
        pixels_per_point: f32,
        closed_by_windows: bool,
    }

    const RUN_FRAME: RunFrame = RunFrame {
        at: pos2(48.0, 48.0),
        size: vec2(640.0, 640.0),
        pixels_per_point: 1.0,
        closed_by_windows: false,
    };

    fn is_run_open(h: &mut Harness) -> bool {
        let output = h.frame(vec![]);
        output.viewport_output.contains_key(&run::run_viewport())
    }

    /// Draws only the run window.
    fn run_frame(h: &mut Harness, frame: &RunFrame, events: Vec<Event>) -> FullOutput {
        let output = h.frame(vec![]);
        let draw = output.viewport_output[&run::run_viewport()]
            .viewport_ui_cb
            .clone()
            .expect("a deferred viewport, which does not hold up the main window");
        h.time += 0.05;
        let scale = frame.pixels_per_point;
        let info = ViewportInfo {
            native_pixels_per_point: Some(scale),
            outer_rect: Some(Rect::from_min_size(frame.at / scale, frame.size)),
            events: frame
                .closed_by_windows
                .then_some(egui::ViewportEvent::Close)
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let input = RawInput {
            viewport_id: run::run_viewport(),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, frame.size)),
            viewports: [
                (ViewportId::ROOT, ViewportInfo::default()),
                (run::run_viewport(), info),
            ]
            .into_iter()
            .collect(),
            time: Some(h.time),
            events,
            ..Default::default()
        };
        let mut output = h.ctx.run_ui(input, |ui| draw(ui));
        output.textures_delta.clear();
        output
    }

    fn run_window(h: &mut Harness) -> FullOutput {
        run_frame(h, &RUN_FRAME, vec![]);
        run_frame(h, &RUN_FRAME, vec![])
    }

    fn primary(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn click_run(h: &mut Harness, at: Pos2) {
        for event in [
            Event::PointerMoved(at),
            primary(at, true),
            primary(at, false),
        ] {
            run_frame(h, &RUN_FRAME, vec![event]);
        }
        // It may be closed now.
        h.frame(vec![]);
    }

    fn open_run(h: &mut Harness, id: i64) {
        {
            let mut window = lock(&h.app.shared.run);
            window.open = Some(id);
            window.player = Some(0);
        }
        h.frame(vec![]);
        h.sent();
    }

    #[test]
    fn the_run_window_is_hidden_until_it_is_painted() {
        let mut h = with_runs(vec![bungie_run(5, "Control", Some(true))]);
        for closed_by_user in [true, false] {
            open_run(&mut h, 5);
            let mut shows = 0;
            for _ in 0..5 {
                let builder = h.frame(vec![]).viewport_output[&run::run_viewport()]
                    .builder
                    .clone();
                assert_eq!(builder.visible, Some(false));
                *lock(&h.fake.windows) = vec![builder.title.unwrap()];
                let output = run_frame(&mut h, &RUN_FRAME, vec![]);
                let commands = &output.viewport_output[&run::run_viewport()].commands;
                let show = |c: &&ViewportCommand| matches!(c, ViewportCommand::Visible(true));
                shows += commands.iter().filter(show).count();
            }
            assert_eq!(shows, 1);
            let changed = |opened, reason| UiCommand::WindowChanged {
                window: limiter_model::AppWindow::Run,
                opened,
                reason,
            };
            use limiter_model::WindowReason::{NothingToShow, User};
            assert_eq!(h.sent(), [changed(true, User)]);
            let reason = if closed_by_user {
                lock(&h.app.shared.run).open = None;
                User
            } else {
                lock(&h.fake.snapshot).bungie_on = false;
                NothingToShow
            };
            h.frame(vec![]);
            assert!(h.sent().contains(&changed(false, reason)));
        }
    }

    fn opened_run(h: &Harness) -> Option<i64> {
        lock(&h.app.shared.run).open
    }

    fn ready(players: Vec<limiter_model::RunPlayer>) -> limiter_model::RunReport {
        limiter_model::RunReport::Ready(Arc::new(limiter_model::RunDetails {
            from_start: Some(false),
            players,
        }))
    }

    #[test]
    fn a_run_opens_in_a_window_that_shows_every_state() {
        use limiter_model::{RunPlayer, RunReport};
        let mut h = with_runs(vec![bungie_run(5, "Control", Some(true))]);
        let row = find(&h.frame(vec![]), "Control").center();
        assert!(!is_run_open(&mut h));
        h.sent();
        h.click(row.x, row.y);
        assert_eq!(h.sent(), [UiCommand::OpenRun(Some(5))]);
        let has = |h: &mut Harness, wanted: &str| {
            let shown = texts(&run_window(h));
            shown.iter().any(|t| t.contains(wanted))
        };
        // What the list knows is there at once.
        for wanted in ["Control", "Defeat", "10:05"] {
            assert!(has(&mut h, wanted), "{wanted}");
        }
        assert!(has(&mut h, "The players are being looked up."));
        set_report(&h, RunReport::Loading);
        assert!(has(&mut h, "The players are being looked up."));
        let status = |status| {
            let mut snapshot = lock(&h.fake.snapshot);
            let mut state = (*snapshot.bungie).clone();
            state.status = status;
            snapshot.bungie = Arc::new(state);
        };
        status(limiter_model::BungieStatus::RateLimited);
        assert!(has(&mut h, "Not looked up yet: "));

        set_report(&h, RunReport::Failed("Bungie has no report.".into()));
        assert!(has(&mut h, "Bungie has no report."));
        assert!(!has(&mut h, "looked up"));
        let retry = find(&run_window(&mut h), "Try again").center();
        click_run(&mut h, retry);
        assert_eq!(h.sent(), [UiCommand::OpenRun(Some(5))]);

        let me = RunPlayer {
            name: "Me".into(),
            is_user: true,
            class: "Titan".into(),
            completed: Some(true),
            time_played: Some(Duration::from_secs(601)),
            kills: Some(20),
            deaths: Some(8),
            assists: Some(3),
            grenade_kills: Some(0),
            ..Default::default()
        };
        let left = RunPlayer {
            name: "Gone".into(),
            completed: Some(false),
            ..Default::default()
        };
        set_report(&h, ready(vec![me, left]));
        let output = run_window(&mut h);
        let shown = texts(&output);
        let more = shown.iter().find(|t| t.contains("2 players")).unwrap();
        assert!(more.contains("from a checkpoint"));
        for wanted in ["Titan", "20", "8", "3", "2.50", "left early"] {
            assert!(shown.iter().any(|t| t == wanted), "{wanted}: {shown:?}");
        }
        let count = |shown: &[String], wanted: &str| shown.iter().filter(|t| *t == wanted).count();
        // The date, and everything of the second player.
        assert_eq!(count(&shown, "-"), 1 + 5, "{shown:?}");
        assert_eq!(count(&shown, "0"), 0, "{shown:?}");
        // The rest is in one line, only for the opened player.
        let line = "Time played 10:01  \u{b7}  Precision -  \u{b7}  Grenade 0";
        assert_eq!(shown.iter().filter(|t| t.contains(line)).count(), 1);
        for hidden in ["Time", "Grenade", "Team"] {
            assert_eq!(count(&shown, hidden), 0, "{hidden}: {shown:?}");
        }

        // Every number is under its heading, and the own row stands out.
        for (heading, value) in [
            ("Kills", "20"),
            ("Deaths", "8"),
            ("Assists", "3"),
            ("K/D", "2.50"),
        ] {
            let (heading, value) = (find(&output, heading), find(&output, value));
            assert!((heading.right() - value.right()).abs() < 2.0);
        }
        let sizes = ["Control", "Me", "Gone", "Kills"].map(|t| {
            let heights = output.shapes.iter().filter_map(|c| match &c.shape {
                Shape::Text(s) if s.galley.job.text == t => {
                    Some(s.galley.job.sections[0].format.font_id.size)
                }
                _ => None,
            });
            heights.fold(0.0, f32::max)
        });
        assert!(sizes.windows(2).all(|s| s[0] > s[1]), "{sizes:?}");
        let mark = fills(&output).into_iter().find(|r| r.rect.width() == 3.0);
        let mark = mark.expect("a mark beside the own row");
        assert_eq!(mark.fill, h.app.accent.main);
        assert!(mark.rect.y_range().contains(find(&output, "Me").center().y));

        // More about the other player instead.
        let other = find(&output, "Gone").center();
        click_run(&mut h, other);
        assert_eq!(h.sent(), [UiCommand::OpenPlayer(Some(1))]);
        let shown = texts(&run_window(&mut h));
        assert!(shown.iter().any(|t| t.starts_with("Time played -")));
        assert!(!shown.iter().any(|t| t.contains("10:01")));
        assert!(!shown.iter().any(|t| t.contains("use of")), "{shown:?}");
    }

    #[test]
    fn the_run_window_stays_on_every_page_and_goes_with_the_lookups() {
        let mut h = with_runs(vec![bungie_run(5, "Control", Some(true))]);
        open_run(&mut h, 5);
        for page in Page::ALL {
            h.app.open_page(page);
            assert!(is_run_open(&mut h), "{page:?}");
            let shown = texts(&run_window(&mut h));
            assert!(shown.iter().any(|t| t == "Control"), "{page:?}");
        }
        let closed = |h: &Harness| h.sent().contains(&UiCommand::OpenRun(None));
        assert!(!closed(&h));
        lock(&h.fake.snapshot).bungie_on = false;
        h.frame(vec![]);
        assert!(!is_run_open(&mut h));
        assert!(closed(&h), "or its report would still be looked up");
        // Turning them on again does not bring it back.
        lock(&h.fake.snapshot).bungie_on = true;
        assert!(!is_run_open(&mut h));
    }

    #[test]
    fn a_late_report_never_shows_in_another_run_or_opens_the_window() {
        use limiter_model::{RunPlayer, RunReport};
        let mut h = with_runs(vec![
            bungie_run(5, "Control", Some(true)),
            bungie_run(6, "Clash", Some(true)),
        ]);
        let report = |h: &Harness, index: usize, report| {
            let mut snapshot = lock(&h.fake.snapshot);
            let mut state = (*snapshot.bungie).clone();
            state.runs[index].report = report;
            snapshot.bungie = Arc::new(state);
        };
        let players = |names: [&str; 2]| {
            let player = |name: &str| RunPlayer {
                name: name.into(),
                ..Default::default()
            };
            ready(names.map(player).into())
        };
        let click = |h: &mut Harness, name: &str| {
            let at = find(&h.frame(vec![]), name).center();
            h.click(at.x, at.y);
        };
        let loading = "The players are being looked up.";
        click(&mut h, "Control");
        report(&h, 0, RunReport::Loading);
        assert!(texts(&run_window(&mut h)).iter().any(|t| t == loading));

        // Another one before the first has come.
        click(&mut h, "Clash");
        let sent = [5, 6].map(|id| UiCommand::OpenRun(Some(id)));
        assert_eq!(h.sent(), sent);
        for late in [
            RunReport::Failed("Too late".into()),
            players(["Old one", "Old two"]),
        ] {
            report(&h, 0, late);
            let shown = texts(&run_window(&mut h));
            assert!(shown.iter().any(|t| t == "Clash"), "{shown:?}");
            assert!(shown.iter().any(|t| t == loading), "{shown:?}");
            for old in ["Control", "Too late", "Old one", "Try again"] {
                assert!(!shown.iter().any(|t| t == old), "{old}: {shown:?}");
            }
        }
        report(&h, 1, players(["New one", "New two"]));
        let output = run_window(&mut h);
        find(&output, "New one");
        assert!(!texts(&output).iter().any(|t| t == "Old one"));

        // The player opened in one run is not the one opened in the next.
        let second = find(&output, "New two").center();
        click_run(&mut h, second);
        assert_eq!(lock(&h.app.shared.run).player, Some(1));
        click(&mut h, "Control");
        assert_eq!(lock(&h.app.shared.run).player, Some(0));

        // Closed while it loads: the answer does not open it again.
        report(&h, 0, RunReport::Loading);
        lock(&h.app.shared.run).open = None;
        assert!(!is_run_open(&mut h));
        report(&h, 0, players(["Old one", "Old two"]));
        assert!(!is_run_open(&mut h));
        assert_eq!(opened_run(&h), None);
    }

    #[test]
    fn weapons_are_side_by_side_and_wrap() {
        use limiter_model::{RunPlayer, RunWeapon};
        let mut h = with_runs(vec![bungie_run(5, "Control", Some(true))]);
        let report = |weapons: Vec<RunWeapon>| {
            let player = |name: &str, weapons| RunPlayer {
                name: name.into(),
                weapons,
                ..Default::default()
            };
            ready(vec![player("Me", weapons), player("Other", Vec::new())])
        };
        let weapon = |hash, name: Option<&str>, kills, precision_kills| RunWeapon {
            hash,
            name: name.map(Into::into),
            kills,
            precision_kills,
        };
        let long = "A weapon with a name that is much longer than its place has room for";
        let some = vec![
            weapon(1, Some("Big Gun"), Some(41), Some(17)),
            weapon(2, None, Some(23), None),
            weapon(3, Some(long), Some(22), None),
            weapon(4, Some("Fourth"), Some(21), None),
            weapon(5, Some("Unknown weapon"), None, None),
        ];
        set_report(&h, report(some));
        open_run(&mut h, 5);
        let output = run_window(&mut h);
        let place = |output: &FullOutput, name: &str| find(output, name);
        // The kills are right under the name, and larger.
        for (name, kills) in [("Big Gun", "41"), ("Looking up", "23"), (long, "22")] {
            let (name, kills) = (place(&output, name), place(&output, kills));
            assert!((name.left() - kills.left()).abs() < 3.0, "{name} {kills}");
            let gap = kills.top() - name.bottom();
            assert!((-6.0..8.0).contains(&gap), "{name} {kills}");
            assert!(kills.height() > name.height());
        }
        assert!(!texts(&output).iter().any(|t| t == "17"), "no precision");
        // One of the fifth weapon, the date, and both players.
        let dashes = texts(&output).iter().filter(|t| *t == "-").count();
        assert_eq!(dashes, 1 + 1 + 5 + 5);
        // Four fit, and the fifth is on the next line below the first.
        let names = ["Big Gun", "Looking up", long, "Fourth", "Unknown weapon"];
        let at = names.map(|name| place(&output, name));
        for pair in at[..4].windows(2) {
            assert!((pair[0].center().y - pair[1].center().y).abs() < 2.0);
            assert!(pair[0].right() < pair[1].left(), "{pair:?}");
        }
        assert!(at[4].top() > place(&output, "41").bottom());
        assert!((at[4].left() - at[0].left()).abs() < 2.0);
        // Fewer in a narrow window.
        let narrow = RunFrame {
            size: vec2(520.0, 640.0),
            ..RUN_FRAME
        };
        run_frame(&mut h, &narrow, vec![]);
        let output = run_frame(&mut h, &narrow, vec![]);
        assert!(place(&output, "Fourth").top() > place(&output, "Big Gun").bottom());

        // The full name on hover.
        let over = place(&run_window(&mut h), long).center();
        run_frame(&mut h, &RUN_FRAME, vec![Event::PointerMoved(over)]);
        for _ in 0..30 {
            run_frame(&mut h, &RUN_FRAME, vec![]);
        }
        let output = run_frame(&mut h, &RUN_FRAME, vec![]);
        let whole = output.shapes.iter().any(|c| match &c.shape {
            Shape::Text(t) => t.galley.job.text == long && !t.galley.elided,
            _ => false,
        });
        assert!(whole, "{:?}", texts(&output));
        run_frame(&mut h, &RUN_FRAME, vec![Event::PointerGone]);

        // Why it takes long.
        let help = limiter_model::BungieStatus::Maintenance.help();
        assert!(!texts(&run_window(&mut h)).iter().any(|t| t == help));
        {
            let mut snapshot = lock(&h.fake.snapshot);
            let mut state = (*snapshot.bungie).clone();
            state.status = limiter_model::BungieStatus::Maintenance;
            snapshot.bungie = Arc::new(state);
        }
        assert!(texts(&run_window(&mut h)).iter().any(|t| t == help));

        // Closed, and nothing about weapons is left.
        let me = find(&run_window(&mut h), "Me").center();
        h.sent();
        click_run(&mut h, me);
        assert_eq!(h.sent(), [UiCommand::OpenPlayer(None)]);
        let output = run_window(&mut h);
        assert!(!texts(&output).iter().any(|t| t == "Big Gun"));
        // A player without any.
        let other = find(&output, "Other").center();
        click_run(&mut h, other);
        let shown = texts(&run_window(&mut h));
        assert!(shown.iter().any(|t| t == "No weapons in the report."));

        // Far more than there is room for.
        let mut many: Vec<_> = (0..80)
            .map(|n| weapon(n + 10, Some(long), Some(9), Some(9)))
            .collect();
        many.push(weapon(9, Some("Last Gun"), Some(1), None));
        set_report(&h, report(many));
        lock(&h.app.shared.run).player = Some(0);
        let visible = |output: &FullOutput| {
            output.shapes.iter().any(|c| match &c.shape {
                Shape::Text(t) if t.galley.job.text == "Last Gun" => {
                    c.clip_rect.contains_rect(t.visual_bounding_rect())
                }
                _ => false,
            })
        };
        assert!(!visible(&run_window(&mut h)));
        for _ in 0..60 {
            let wheel = Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -100.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            };
            let over = Event::PointerMoved(pos2(300.0, 400.0));
            run_frame(&mut h, &RUN_FRAME, vec![over, wheel]);
        }
        assert!(visible(&run_window(&mut h)), "can be scrolled to");
    }

    fn run_commands(output: &FullOutput) -> &[ViewportCommand] {
        &output.viewport_output[&run::run_viewport()].commands
    }

    #[test]
    fn the_run_window_can_be_moved_resized_and_closed() {
        let runs = vec![
            bungie_run(5, "Control", Some(true)),
            bungie_run(6, "Clash", Some(true)),
        ];
        let mut h = with_runs(runs);
        open_run(&mut h, 5);
        let output = h.frame(vec![]);
        let builder = &output.viewport_output[&run::run_viewport()].builder;
        assert_eq!(builder.resizable, Some(true));
        assert!(builder.min_inner_size.is_some());
        assert_eq!(builder.decorations, Some(false));
        // An ordinary window: not over the game, and it takes clicks.
        assert_eq!(builder.window_level, None);
        assert_eq!(builder.mouse_passthrough, None);

        run_window(&mut h);
        for (at, wanted) in [
            (pos2(300.0, 20.0), ViewportCommand::StartDrag),
            (
                pos2(638.0, 300.0),
                ViewportCommand::BeginResize(egui::ResizeDirection::East),
            ),
            (
                pos2(637.0, 637.0),
                ViewportCommand::BeginResize(egui::ResizeDirection::SouthEast),
            ),
        ] {
            run_frame(&mut h, &RUN_FRAME, vec![Event::PointerMoved(at)]);
            let mut asked = Vec::new();
            for event in [
                primary(at, true),
                Event::PointerMoved(at + vec2(-20.0, 8.0)),
                primary(at + vec2(-20.0, 8.0), false),
            ] {
                let output = run_frame(&mut h, &RUN_FRAME, vec![event]);
                asked.extend(run_commands(&output).to_vec());
            }
            assert_eq!(asked, [wanted]);
        }
        assert_eq!(h.sent(), [], "moving is not a click");

        // Another run in the same window, which comes to the front. The window
        // is not made again.
        let output = h.frame(vec![]);
        let before = output.viewport_output[&run::run_viewport()].builder.clone();
        let other = find(&output, "Clash").center();
        h.frame(vec![Event::PointerMoved(other)]);
        h.frame(vec![primary(other, true)]);
        let output = h.frame(vec![primary(other, false)]);
        assert!(run_commands(&output).contains(&ViewportCommand::Focus));
        assert_eq!(h.sent(), [UiCommand::OpenRun(Some(6))]);
        let output = h.frame(vec![]);
        let after = &output.viewport_output[&run::run_viewport()];
        assert_eq!(after.builder.position, before.position);
        assert!(
            !after.commands.contains(&ViewportCommand::Focus),
            "only once"
        );
        assert!(texts(&run_window(&mut h)).iter().any(|t| t == "Clash"));

        // Escape closes it, but not while a key is captured, nor in the main
        // window.
        let escape = Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![escape.clone()]);
        assert_eq!(opened_run(&h), Some(6));
        h.app.state.capture = Some(Capture::Key(KeyTarget::Bind(BindAction::ArmTimer)));
        run_frame(&mut h, &RUN_FRAME, vec![escape.clone()]);
        assert_eq!(opened_run(&h), Some(6));
        h.app.state.capture = None;
        run_frame(&mut h, &RUN_FRAME, vec![escape]);
        assert_eq!(h.sent(), [UiCommand::OpenRun(None)]);
        assert!(!is_run_open(&mut h));

        // The cross, and what Windows offers.
        open_run(&mut h, 5);
        run_window(&mut h);
        click_run(&mut h, pos2(616.0, 20.0));
        assert_eq!(h.sent(), [UiCommand::OpenRun(None)]);
        assert!(!is_run_open(&mut h));
        open_run(&mut h, 5);
        let closed = RunFrame {
            closed_by_windows: true,
            ..RUN_FRAME
        };
        run_frame(&mut h, &closed, vec![]);
        assert!(!is_run_open(&mut h));
        h.sent();

        // It stays on other pages, but not without its run.
        open_run(&mut h, 5);
        h.app.open_page(Page::Log);
        assert!(is_run_open(&mut h));
        assert_eq!(h.sent(), []);
        lock(&h.app.shared.run).open = Some(77);
        assert!(!is_run_open(&mut h));
        assert_eq!(h.sent(), [UiCommand::OpenRun(None)]);
    }

    #[test]
    fn the_run_window_opens_again_where_it_was() {
        let mut h = with_runs(vec![bungie_run(5, "Control", Some(true))]);
        let builder = |h: &mut Harness| {
            let output = h.frame(vec![]);
            let builder = &output.viewport_output[&run::run_viewport()].builder;
            (builder.position.unwrap(), builder.inner_size.unwrap())
        };
        let position = |output: &FullOutput| {
            run_commands(output).iter().find_map(|c| match c {
                ViewportCommand::OuterPosition(at) => Some(*at),
                _ => None,
            })
        };
        open_run(&mut h, 5);
        let first = builder(&mut h);
        // The user moves it to another monitor and makes it larger.
        let moved = RunFrame {
            at: pos2(-900.0, 300.0),
            size: vec2(700.0, 800.0),
            pixels_per_point: 1.0,
            closed_by_windows: false,
        };
        let output = run_window(&mut h);
        assert_eq!(position(&output), None);
        let output = run_frame(&mut h, &moved, vec![]);
        assert_eq!(position(&output), None, "it goes where the user wants");
        assert_eq!(builder(&mut h), first, "and is not moved back");
        lock(&h.app.shared.run).open = None;
        assert!(!is_run_open(&mut h));
        open_run(&mut h, 5);
        assert_eq!(builder(&mut h), (moved.at, moved.size));

        // Windows put it elsewhere, because of a scaling of 150 %.
        let elsewhere = RunFrame {
            at: pos2(-600.0, 200.0),
            pixels_per_point: 1.5,
            ..moved
        };
        let output = run_frame(&mut h, &elsewhere, vec![]);
        let back = position(&output).expect("it is moved back");
        assert!((back * 1.5 - moved.at).length() < 1.0, "{back:?}");
        // Only once, and that is no new place to remember.
        let there = RunFrame {
            at: moved.at,
            ..elsewhere
        };
        assert_eq!(position(&run_frame(&mut h, &there, vec![])), None);
        assert_eq!(builder(&mut h).0, moved.at);
    }

    #[test]
    fn the_run_window_opens_and_closes_while_the_main_one_is_hidden() {
        let mut h = with_runs(vec![bungie_run(5, "Control", Some(true))]);
        open_run(&mut h, 5);
        run_window(&mut h);
        assert!(!lock(&h.app.shared.run).is_outdated());
        lock(&h.app.shared.run).open = None;
        // The main window is asked to draw, or the other one would stay.
        assert!(lock(&h.app.shared.run).is_outdated());
        h.frame(vec![]);
        assert!(!lock(&h.app.shared.run).is_outdated());
    }

    #[test]
    fn the_net_monitor_shows_only_over_the_game_and_the_page_says_so() {
        use limiter_model::{Port, PortRate};
        let mut settings = Settings::default();
        // As the user had it: near the right edge, enlarged.
        settings.overlay.net_monitor.enabled = true;
        settings.overlay.net_monitor.scale = 1.49;
        let mut h = Harness::new(settings);
        h.app.open_page(Page::Overlay);
        let rate = PortRate {
            download: 1500.0,
            upload: 0.0,
        };
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.game.running = true;
            snapshot.rates.insert(Port::P3074, rate);
        }
        // Our own window is in front, so the overlay is empty.
        assert_eq!(draw_overlay(&mut h), []);
        let shown = texts(&h.frame(vec![]));
        assert!(
            shown.iter().any(|t| t.contains("is not in front. See")),
            "{shown:?}"
        );

        for always in [false, true] {
            lock(&h.fake.snapshot).game.focused = !always;
            h.app.settings.overlay.always_visible = always;
            let drawn = draw_overlay(&mut h);
            for wanted in ["3074", "27K", "30K", "1.5 KB/s", "0 B/s"] {
                let found = drawn.iter().find(|(text, _)| text == wanted);
                let (_, rect) = found.unwrap_or_else(|| panic!("no {wanted}: {drawn:?}"));
                assert!(rect.min.x > 0.0 && rect.max.x < 1920.0, "{rect:?}");
            }
            let shown = texts(&h.frame(vec![]));
            assert!(!shown.iter().any(|t| t.contains("is not in front. See")));
        }
    }

    #[test]
    fn without_lookups_home_only_shows_the_connection_and_a_hint() {
        let began = Instant::now();
        let mut h = Harness::new(Settings::default());
        let shown = texts(&h.frame(vec![]));
        for wanted in ["INSTANCE", "not in one", "Activity and fireteam"] {
            assert!(shown.iter().any(|t| t == wanted), "{wanted}: {shown:?}");
        }
        assert!(shown
            .iter()
            .any(|t| t == "needs Bungie lookups, in General"));
        for hidden in ["BUNGIE", "Fireteam"] {
            assert!(!shown.iter().any(|t| t == hidden), "{shown:?}");
        }
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.instance.since = Instant::now().checked_sub(Duration::from_secs(75));
            snapshot.instance.server = Some("1.2.3.4:30000".into());
        }
        let shown = texts(&h.frame(vec![]));
        for wanted in ["in an instance", "server 1.2.3.4:30000"] {
            assert!(shown.iter().any(|t| t == wanted), "{wanted}: {shown:?}");
        }
        assert!(shows_clock(&shown, 75, began), "{shown:?}");
        for gone in ["30K speed", "Run timer"] {
            assert!(!shown.iter().any(|t| t == gone), "{gone}: {shown:?}");
        }
    }

    #[test]
    fn with_lookups_home_shows_what_bungie_says() {
        let began = Instant::now();
        use limiter_model::{
            BungieActivity, BungieRun, BungieState, BungieStatus, HistoryState, RunDetails,
            RunPlayer, RunReport,
        };
        use std::time::SystemTime;
        let ago = |secs| SystemTime::now().checked_sub(Duration::from_secs(secs));
        let mut h = Harness::new(Settings::default());
        let player = RunPlayer {
            name: "Friend".into(),
            class: "Titan".into(),
            kills: Some(20),
            deaths: Some(2),
            ..Default::default()
        };
        let state = BungieState {
            status: BungieStatus::Ready,
            activity: BungieActivity::In {
                name: Some("Last Wish".into()),
                started: ago(600),
            },
            fireteam: Some(vec!["Me".into(), "Friend".into()]),
            updated: ago(12),
            history: HistoryState::Ready,
            runs: vec![BungieRun {
                id: 5,
                name: Some("Control".into()),
                started: ago(7200),
                duration: Some(Duration::from_secs(605)),
                result: Some("Victory".into()),
                completed: Some(true),
                kills: Some(7),
                deaths: Some(5),
                report: RunReport::Ready(Arc::new(RunDetails {
                    from_start: None,
                    players: vec![player],
                })),
            }],
        };
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.bungie_on = true;
            snapshot.game.running = true;
            // The connection came 10 s after the activity.
            snapshot.instance.since = Instant::now().checked_sub(Duration::from_secs(590));
            snapshot.instance.server = Some("1.2.3.4:30000".into());
            snapshot.bungie = Arc::new(state.clone());
        }
        let shown = texts(&h.frame(vec![]));
        let source = "start of the activity, from Bungie";
        for wanted in [
            "BUNGIE",
            "connected",
            "Last Wish",
            "in an instance",
            "Server",
            "1.2.3.4:30000",
            "Me, Friend",
            source,
            "Control",
            "Victory",
            "10:05",
            "7 / 5",
            "2 h ago",
        ] {
            assert!(shown.iter().any(|t| t == wanted), "{wanted}: {shown:?}");
        }
        assert!(shown.iter().any(|t| t.starts_with("data 1")), "{shown:?}");
        assert!(shows_clock(&shown, 600, began), "{shown:?}");
        let names = shown.iter().filter(|t| *t == "Last Wish");
        assert_eq!(names.count(), 1, "only once: {shown:?}");
        assert!(!shown.iter().any(|t| t == "Friend"));
        open_run(&mut h, 5);
        assert!(texts(&run_window(&mut h)).iter().any(|t| t == "Friend"));
        assert!(!texts(&h.frame(vec![])).iter().any(|t| t == "Friend"));
        lock(&h.app.shared.run).open = None;

        // Without the fireteam the activity stays. On errors the local clock is
        // used and the reason shown.
        lock(&h.fake.snapshot).bungie = Arc::new(BungieState {
            status: BungieStatus::Maintenance,
            fireteam: None,
            ..state
        });
        let shown = texts(&h.frame(vec![]));
        for wanted in ["Last Wish", "not available", "maintenance"] {
            assert!(shown.iter().any(|t| t == wanted), "{wanted}: {shown:?}");
        }
        assert!(!shown.iter().any(|t| t == source));
        assert!(shows_clock(&shown, 590, began), "{shown:?}");
    }

    /// Where a text is, on the page that is open.
    fn find(output: &FullOutput, wanted: &str) -> Rect {
        let texts = output.shapes.iter().filter_map(|c| match &c.shape {
            Shape::Text(t) if t.galley.job.text == wanted => Some(t.visual_bounding_rect()),
            _ => None,
        });
        let found: Vec<_> = texts.collect();
        assert_eq!(found.len(), 1, "{wanted}");
        found[0]
    }

    /// The same, above this height.
    fn find_in(output: &FullOutput, wanted: &str, bottom: f32) -> Rect {
        let mut above = output.clone();
        above
            .shapes
            .retain(|c| c.shape.visual_bounding_rect().bottom() < bottom);
        find(&above, wanted)
    }

    /// The General page of an app with another background colour.
    fn colours() -> (Harness, Rect) {
        let mut settings = Settings::default();
        settings.general.background_color = limiter_model::Rgb(0xF0, 0xE0, 0xD0);
        let mut h = Harness::new(settings);
        h.app.open_page(Page::General);
        h.frame(vec![]);
        let row = find(&h.frame(vec![]), "Accent colour");
        let below = find(&h.frame(vec![]), "Background colour");
        // Directly above. The letters are not equally tall.
        let gap = below.center().y - row.center().y;
        assert!((35.0..45.0).contains(&gap), "{gap}");
        h.sent();
        (h, row)
    }

    /// The settings, the window and the app all have the new accent.
    fn assert_new_accent(h: &Harness, old: Accent) {
        let new = h.app.settings.general.accent;
        assert_ne!(new, Settings::default().general.accent);
        assert_eq!(h.app.accent.main, color(new));
        assert_ne!(h.app.accent.main, old.main);
        assert_eq!(h.app.accent.backdrop, Color32::from_rgb(0xF0, 0xE0, 0xD0));
        let sent = h.sent();
        let last = sent.last();
        assert!(
            matches!(last, Some(UiCommand::SettingsChanged(s)) if s.general.accent == new),
            "{sent:?}"
        );
    }

    #[test]
    fn the_accent_can_be_picked_and_reset() {
        let (mut h, row) = colours();
        let old = h.app.accent;
        // Reset, Pick and the hex field, from the right.
        let (y, pick) = (row.center().y, 568.0);
        h.click(pick, y);
        for _ in 0..3 {
            h.frame(vec![]);
        }
        // Inside the square for saturation and brightness.
        h.click(pick + 40.0, y + 150.0);
        h.frame(vec![]);
        assert_new_accent(&h, old);

        // The first click closes the picker.
        h.click(200.0, y);
        h.click(658.0, y);
        h.frame(vec![]);
        assert_eq!(
            h.app.settings.general.accent,
            Settings::default().general.accent
        );
        assert_eq!(h.app.accent.main, old.main);
    }

    #[test]
    fn the_accent_can_be_typed() {
        let (mut h, row) = colours();
        let old = h.app.accent;
        let key = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        h.click(478.0, row.center().y);
        h.frame(vec![key(egui::Key::A, Modifiers::COMMAND)]);
        h.frame(vec![Event::Text("#3366CC".into())]);
        h.frame(vec![key(egui::Key::Enter, Modifiers::NONE)]);
        h.frame(vec![]);
        let new = limiter_model::Rgb(0x33, 0x66, 0xCC);
        assert_eq!(h.app.settings.general.accent, new);
        assert_new_accent(&h, old);
    }

    #[test]
    fn the_switch_for_bungie_lookups_says_if_the_key_is_missing() {
        const NO_KEY: &str = "the .env file has no usable BUNGIE_API_KEY";
        let has = |output: &FullOutput, text: &str| texts(output).iter().any(|t| t == text);
        for (on, key) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut h = Harness::new(Settings::default());
            h.app.settings.general.bungie_lookups = on;
            {
                let mut snapshot = lock(&h.fake.snapshot);
                snapshot.admin = true;
                snapshot.bungie_key = key;
                snapshot.bungie_on = on && key;
            }
            h.frame(vec![]);
            let home = h.frame(vec![]);
            assert_eq!(has(&home, "Set up"), !(on && key), "{on} {key}");
            assert_eq!(has(&home, NO_KEY), on && !key, "{on} {key}");

            h.app.open_page(Page::General);
            let mut general = h.frame(vec![]);
            // Scrolls until all of it is in view.
            for _ in 0..80 {
                general = h.frame(vec![
                    Event::PointerMoved(pos2(400.0, 400.0)),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, -20.0),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            assert!(has(&general, "Bungie lookups") && !has(&general, "API key"));
            assert_eq!(has(&general, NO_KEY), on && !key, "{on} {key}");
            assert_eq!(has(&general, "Get a key"), on && !key, "{on} {key}");
            let name = if on { TEXT } else { HINT };
            assert_eq!(text_colors(&general, "Bungie name"), [name]);

            let row = find(&general, "Bungie lookups").center().y;
            h.sent();
            h.click(688.0, row);
            assert_eq!(h.app.settings.general.bungie_lookups, !on);
            assert!(matches!(&h.sent()[..], [UiCommand::SettingsChanged(_)]));
        }
    }

    #[test]
    fn swap_tabs_show_their_settings() {
        use crate::pages::swaps::Tab;
        let both = [SwapProfileId::Numbered(0), SwapProfileId::Skip];
        for (tab, expected) in [
            (Tab::Sequence, ["Watch point", "Watch point"]),
            (
                Tab::Ports,
                ["27K DL", "The Skip profile never holds ports."],
            ),
            (Tab::Timing, ["Loadout menu key", "Hover confirm"]),
        ] {
            for (profile, expected) in both.into_iter().zip(expected) {
                let mut h = Harness::new(Settings::default());
                h.app.open_page(Page::Swaps);
                h.app.state.swaps.tab = tab;
                h.app.state.swaps.profile = profile;
                h.frame(vec![]);
                let shown = texts(&h.frame(vec![]));
                assert!(shown.iter().any(|t| t == expected), "{tab:?} {profile:?}");
                assert!(!shown.iter().any(|t| t.contains("use of")), "{tab:?}");
                assert!(h.sent().is_empty());
            }
        }
    }

    fn swaps_page(tab: crate::pages::swaps::Tab) -> Harness {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Swaps);
        h.app.state.swaps.tab = tab;
        h.frame(vec![]);
        h
    }

    fn some_slots(width: u32, count: i32) -> limiter_model::FoundSlots {
        limiter_model::FoundSlots {
            version: limiter_model::FoundSlots::VERSION,
            width,
            height: 1080,
            points: (0..count)
                .map(|n| limiter_model::WindowPoint {
                    x: 100 + n % 2 * 90,
                    y: 200 + n / 2 * 90,
                })
                .collect(),
        }
    }

    #[test]
    fn loadouts_need_no_setup_and_detection_can_be_tested() {
        use crate::pages::swaps::Tab;
        use limiter_model::SlotSearch;
        let has = |h: &mut Harness, wanted: &str| {
            let shown = texts(&h.frame(vec![]));
            shown.iter().any(|t| t.contains(wanted))
        };
        // Nothing to capture or to search for beside the loadouts.
        let mut h = swaps_page(Tab::Sequence);
        assert!(has(&mut h, "found automatically in every swap"));
        for gone in ["Edit", "Capture all", "Test detection", "by hand"] {
            assert!(!has(&mut h, gone), "{gone}");
        }
        h.click(120.0, 520.0);
        let on = h.app.settings.swaps.profiles[0].slots[0].enabled;
        assert_ne!(on, Settings::default().swaps.profiles[0].slots[0].enabled);

        let mut h = swaps_page(Tab::Advanced);
        for wanted in [
            "never clicks",
            "nothing yet",
            "Only used if detection fails",
            "Capture all",
        ] {
            assert!(has(&mut h, wanted), "{wanted}");
        }
        let shown = texts(&h.frame(vec![])).join("\n").to_lowercase();
        assert_eq!(shown.matches("detection fails").count(), 1);
        let button = find(&h.frame(vec![]), "Test detection").center();
        h.click(button.x, button.y);
        assert_eq!(h.sent(), [UiCommand::FindSlots]);
        let search = |running, failed, text: &str| {
            Some(SlotSearch {
                running,
                failed,
                text: text.into(),
            })
        };
        lock(&h.fake.snapshot).slot_search = search(true, false, "Opening the loadout page");
        assert!(has(&mut h, "Opening the loadout page"));
        let stop = find(&h.frame(vec![]), "Stop test").center();
        h.click(stop.x, stop.y);
        assert_eq!(h.sent(), [UiCommand::StopFindSlots]);
        let why = "Finding the slots failed: no loadout slots were recognised.";
        lock(&h.fake.snapshot).slot_search = search(false, true, why);
        assert_eq!(text_colors(&h.frame(vec![]), why), [WARNING]);
        find(&h.frame(vec![]), "Test detection");
        // All of it, above the next row.
        let why = format!(
            "Finding the slots failed. {LONG_PROBLEM} Check the inventory key and the loadout key, \
             or capture the loadouts by hand."
        );
        lock(&h.fake.snapshot).slot_search = search(false, true, &why);
        let output = h.frame(vec![]);
        let next = find(&output, "Last found");
        assert!(find(&output, &why).bottom() <= next.top(), "{next}");

        // What was found is kept for all profiles, beside the captured points.
        let point = limiter_model::PixelPoint {
            x: 3,
            y: 4,
            color: limiter_model::Rgb(0, 0, 0),
        };
        h.app.settings.swaps.profiles[0].slots[0].point = Some(point);
        h.frame(vec![]);
        h.sent();
        let mut expected = h.app.settings.clone();
        lock(&h.fake.events).push(AppEvent::SlotsFound(some_slots(1920, 14)));
        h.frame(vec![]);
        expected.swaps.found_slots = Some(some_slots(1920, 14));
        let sent = UiCommand::SettingsChanged(Box::new(expected));
        assert_eq!(h.sent(), [sent]);
        let shown = "14 slots, 2 columns x 7 rows, in a window of 1920 x 1080";
        assert!(has(&mut h, shown));
        let texts = texts(&h.frame(vec![]));
        assert_eq!(texts.iter().filter(|t| *t == "by hand").count(), 1);
    }

    #[test]
    fn captured_points_are_cleared_one_by_one_or_all_at_once() {
        use crate::pages::swaps::Tab;
        let mut h = swaps_page(Tab::Advanced);
        let point = limiter_model::PixelPoint {
            x: 3,
            y: 4,
            color: limiter_model::Rgb(0, 0, 0),
        };
        for profile in &mut h.app.settings.swaps.profiles[..2] {
            for slot in &mut profile.slots[..3] {
                slot.point = Some(point);
            }
        }
        let captured = |h: &Harness, profile: usize| {
            let slots = &h.app.settings.swaps.profiles[profile].slots;
            slots.iter().filter(|slot| slot.point.is_some()).count()
        };
        // The Edit button of loadout 1.
        let at = pos2(90.0 + 145.0 - 31.0, 520.0);
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![Event::PointerMoved(at)]);
        h.frame(vec![button(true)]);
        h.frame(vec![button(false)]);
        h.frame(vec![Event::PointerGone]);
        assert_eq!(h.app.settings.swaps.profiles[0].slots[0].point, None);
        assert_eq!(captured(&h, 0), 2);
        assert_eq!(h.app.state.capture, None);
        let all = find(&h.frame(vec![]), "Clear all").center();
        h.click(all.x, all.y);
        assert_eq!((captured(&h, 0), captured(&h, 1)), (0, 3));
    }

    #[test]
    fn settings_without_effect_at_this_pace_are_greyed_out() {
        use crate::pages::swaps::Tab;
        use limiter_model::SwapPace;
        let label = |tab, pace, name: &str| {
            let mut h = swaps_page(tab);
            h.app.settings.swaps.profiles[0].pace = pace;
            let output = h.frame(vec![]);
            let shown = texts(&output);
            let reason = shown.iter().any(|t| t == "only with the timer");
            (text_colors(&output, name), reason)
        };
        for (tab, name) in [
            (Tab::Sequence, "Advanced delay"),
            (Tab::Timing, "Equip confirm"),
        ] {
            for pace in [SwapPace::Sent, SwapPace::Applied] {
                assert_eq!(label(tab, pace, name), (vec![HINT], true), "{name}");
            }
            assert_eq!(
                label(tab, SwapPace::Fixed, name),
                (vec![TEXT], false),
                "{name}"
            );
        }

        let mut h = swaps_page(Tab::Timing);
        let shown = texts(&h.frame(vec![]));
        assert!(!shown.iter().any(|t| t.contains("Sent size")), "{shown:?}");
        let timer = find(&h.frame(vec![]), "Timer").center();
        h.click(timer.x, timer.y);
        assert_eq!(h.app.settings.swaps.profiles[0].pace, SwapPace::Fixed);
        assert_eq!(h.app.settings.swaps.profiles[1].pace, SwapPace::Sent);
    }

    /// The longest that the swap macro can say.
    const LONG_RESULT: &str = "Swap done, but the ending loadout is not confirmed. Swaps 999 / \
        999, 120.0 s. 9999 clicks, 9999 sent, 9999 confirmed, 9999 missed. The game did not send \
        the ending loadout. It may have been on already. The loadout page was not recognised. If \
        clicks missed the slots, search for them again.";

    /// The longest reason why the loadout page was not seen.
    const LONG_PROBLEM: &str = "The loadout page did not open. The inventory was not recognised \
        and may still be open, and the loadout key was pressed 2 times. Best match: 10 columns and \
        10 rows, 20 squares of 100 px, 100 px apart, the first at 1000, 1000 in a window of \
        3840 x 2160, match 100 % (too few squares, the page needs at least 6).";

    #[test]
    fn the_result_of_a_swap_is_shown_in_full() {
        use crate::pages::swaps::Tab;
        let stopped = format!("Swap stopped before the first click. {LONG_PROBLEM}");
        let tabs = [Tab::Sequence, Tab::Timing, Tab::Advanced];
        for (tab, text) in tabs
            .into_iter()
            .flat_map(|tab| [(tab, LONG_RESULT), (tab, &stopped)])
        {
            let result = limiter_model::SwapResult {
                name: "Skip profile".into(),
                text: text.into(),
                good: false,
            };
            let wanted = format!("Skip profile: {text}");
            let mut h = swaps_page(tab);
            lock(&h.fake.snapshot).swap_result = Some(result.clone());
            let output = h.frame(vec![]);
            let space = find(&output, &wanted);
            // Between the title bar and the tabs, right of the profiles.
            let free = Rect::from_min_max(pos2(384.0, 48.0), pos2(730.0, 140.0));
            assert!(free.contains_rect(space), "{space}");
            assert!(!is_cut_off(&output, &wanted));
            assert_eq!(text_colors(&output, &wanted), [WARNING]);
        }
    }

    fn is_cut_off(output: &FullOutput, wanted: &str) -> bool {
        output.shapes.iter().any(|c| match &c.shape {
            Shape::Text(t) if t.galley.job.text == wanted => t.galley.elided,
            _ => false,
        })
    }

    #[test]
    fn a_long_notification_is_not_cut_off() {
        use limiter_model::{Level, Notification};
        let mut h = Harness::new(Settings::default());
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.game.running = true;
            snapshot.game.focused = true;
            let note = |text: &str| Notification {
                text: text.into(),
                level: Level::Warning,
            };
            snapshot.notifications = vec![note("first"), note(LONG_RESULT), note("last")];
        }
        let drawn = draw_overlay(&mut h);
        let of = |wanted: &str| {
            let mut all = drawn.iter();
            all.find(|(text, _)| text == wanted).expect(wanted).1
        };
        let (first, long, last) = (of("first"), of(LONG_RESULT), of("last"));
        assert!(long.width() <= 402.0 && long.right() <= 1920.0, "{long}");
        assert!(long.height() > 3.0 * first.height(), "{long}");
        assert!(first.bottom() < long.top() && long.bottom() < last.top());
    }

    /// All texts on a page, scrolled from top to bottom.
    fn whole_page(h: &mut Harness, page: Page) -> Vec<String> {
        h.app.open_page(page);
        let mut shown = texts(&h.frame(vec![]));
        for _ in 0..40 {
            let wheel = Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -200.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            };
            h.frame(vec![Event::PointerMoved(pos2(400.0, 400.0)), wheel]);
            for _ in 0..4 {
                shown.extend(texts(&h.frame(vec![])));
            }
        }
        shown
    }

    #[test]
    fn the_75_damage_time_says_what_it_counts_from() {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Modules);
        let hint = "from the inventory key that closes the inventory";
        let mut output = h.frame(vec![]);
        for _ in 0..200 {
            if texts(&output).iter().any(|text| text == hint) {
                break;
            }
            let wheel = Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -20.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            };
            output = h.frame(vec![Event::PointerMoved(pos2(400.0, 400.0)), wheel]);
        }
        let (hint, value) = (find(&output, hint), find(&output, "1500ms"));
        assert!((hint.center().y - value.center().y).abs() < 4.0);
        // The field begins a little to the left of its value.
        assert!(hint.right() + 20.0 < value.left(), "{hint} {value}");
        let shown = whole_page(&mut h, Page::Modules);
        let note = "The shot comes 50 ms before it.";
        assert!(shown.iter().any(|text| text.contains(note)));
    }

    #[test]
    fn how_to_start_75_damage_is_shown_with_its_bind_and_its_settings() {
        let mut h = Harness::new(Settings::default());
        let is_it = |text: &str| {
            let parts = [
                "have Duality and Lorentz Driver in the energy slot",
                "the energy slot's inventory",
                "Keep your hands off the mouse",
            ];
            parts.iter().all(|part| text.contains(part))
        };
        for page in [Page::Modules, Page::Keybinds] {
            let shown = whole_page(&mut h, page);
            assert!(shown.iter().any(|text| is_it(text)), "{page:?}");
            for old in [
                "shots in a row",
                "first step that fails",
                "starts again from",
            ] {
                assert!(!shown.iter().any(|text| text.contains(old)), "{old}");
            }
        }
        // Below its own bind, without covering anything.
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Keybinds);
        for _ in 0..200 {
            let wheel = Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -20.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            };
            let output = h.frame(vec![Event::PointerMoved(pos2(400.0, 400.0)), wheel]);
            let places = text_places(&output);
            let Some((_, note)) = places.iter().find(|(text, _)| is_it(text)) else {
                continue;
            };
            let bind = find(&output, "75 Damage");
            assert!(bind.bottom() < note.top() && note.right() < 720.0);
            let covered = places.iter().filter(|(_, at)| at.intersects(*note));
            assert_eq!(covered.count(), 1, "only itself: {places:?}");
            return;
        }
        panic!("not found");
    }

    #[test]
    fn the_new_macros_say_what_they_still_need() {
        use limiter_model::{
            DestinyKeys, FoundKey, GameKey, Gun, GunIcons, GunPicture, GUN_PICTURE_SIZE,
        };
        let mut h = Harness::new(Settings::default());
        let shown = whole_page(&mut h, Page::Modules);
        let has = |shown: &[String], wanted: &str| shown.iter().any(|t| t.contains(wanted));
        for wanted in [
            "Smooth release",
            "Swap off sword",
            "choose one first",
            "aim at the top left symbol",
            "Getting their pictures from Bungie",
            "Your own pictures are optional",
            "press F2",
            "not found in Destiny",
        ] {
            assert!(has(&shown, wanted), "{wanted}: {shown:?}");
        }
        assert!(!has(&shown, "INFINITE 30K") && !has(&shown, "Infinite 30K"));
        // The app is told once that the pictures are wanted now.
        assert_eq!(h.sent(), [UiCommand::LoadGunIcons]);

        h.app.settings.modules.wish_wall.wish = 7;
        h.app
            .settings
            .set_chord(KeyTarget::Game(GameKey::Reload), Chord::new(["I"]));
        {
            let mut snapshot = lock(&h.fake.snapshot);
            let picture = GunPicture::new(&[90; GUN_PICTURE_SIZE * GUN_PICTURE_SIZE * 3]);
            snapshot.guns.insert(Gun::Duality, picture.unwrap());
            snapshot.gun_icons = GunIcons::Failed("Nobody answered.".into());
            let keys = [
                (GameKey::Jump, FoundKey::Key("Space".into())),
                (
                    GameKey::AirDive,
                    FoundKey::Unusable("mouse wheel up".into()),
                ),
            ];
            snapshot.destiny_keys = Arc::new(DestinyKeys {
                keys: keys.into(),
                problem: None,
            });
        }
        h.app.open_page(Page::Home);
        let mut h2 = Harness::new(h.app.settings.clone());
        *lock(&h2.fake.snapshot) = lock(&h.fake.snapshot).clone();
        let shown = whole_page(&mut h2, Page::Modules);
        for wanted in [
            "Go to Riven",
            "used first",
            "Not recognised yet",
            "Nobody answered.",
            "from Destiny",
            "set by you",
            "\"mouse wheel up\", which cannot be pressed",
        ] {
            assert!(has(&shown, wanted), "{wanted}: {shown:?}");
        }
        assert_eq!(h2.sent(), [], "a failure is not tried again from here");
        lock(&h2.fake.snapshot).gun_icons = GunIcons::Ready;
        let shown = whole_page(&mut h2, Page::Modules);
        assert!(has(&shown, "Recognised automatically"));
        assert!(!has(&shown, "Nobody answered."));
        assert_eq!(h2.sent(), []);
    }

    #[test]
    fn hide_in_menus_can_be_switched() {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Crosshair);
        let output = h.frame(vec![]);
        assert!(texts(&output).iter().any(|t| t == "Hide in menus"));
        assert!(h.app.settings.crosshair.hide_in_menus);
        // The second row of the first card.
        h.click(421.0, 168.0);
        assert!(!h.app.settings.crosshair.hide_in_menus);
    }

    #[test]
    fn idle_window_does_not_repaint() {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Modules);
        for _ in 0..10 {
            h.frame(vec![]);
        }
        let output = h.frame(vec![]);
        let delay = output.viewport_output[&ViewportId::ROOT].repaint_delay;
        assert!(delay > Duration::from_secs(60), "repaints after {delay:?}");
    }

    #[test]
    fn toggles_and_sidebar_react_to_clicks() {
        let mut h = Harness::new(Settings::default());
        h.click(28.0, PAGES_TOP + 42.0);
        assert_eq!(h.app.state.page, Page::Modules);
        // 3074 > Buffering, at its place in the reference.
        h.click(680.0, 106.0);
        assert!(!h.app.settings.modules.p3074.hold.buffering);
        let sent = h.sent();
        assert!(
            matches!(&sent[..], [UiCommand::SettingsChanged(s)] if !s.modules.p3074.hold.buffering)
        );
    }

    #[test]
    fn typed_values_are_clamped() {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Modules);
        h.frame(vec![]);
        // 3074 > DL Slow gap.
        h.click(644.0, 186.0);
        let select_all = Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        h.frame(vec![select_all]);
        h.frame(vec![Event::Text("90s".into())]);
        let enter = Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![enter]);
        h.frame(vec![]);
        assert_eq!(h.app.settings.modules.p3074.slow_dl_ms, 10_000);
    }

    #[test]
    fn swap_bind_capture_round_trip() {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Swaps);
        h.frame(vec![]);
        h.click(310.0, 228.0);
        let target = KeyTarget::Swap(SwapProfileId::Numbered(0));
        assert_eq!(h.sent(), [UiCommand::StartKeyCapture(target)]);
        let chord = Chord::new(["F6"]);
        lock(&h.fake.events).push(AppEvent::KeyCaptured {
            target,
            chord: chord.clone(),
        });
        h.frame(vec![]);
        assert_eq!(h.app.settings.chord(target), Some(&chord));
        assert_eq!(h.app.state.capture, None);
    }

    // ---- Sidebar ----

    fn text_places(output: &FullOutput) -> Vec<(String, Rect)> {
        let shapes = output.shapes.iter().map(|clipped| &clipped.shape);
        shapes
            .filter_map(|shape| match shape {
                Shape::Text(t) => Some((t.galley.job.text.clone(), t.visual_bounding_rect())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_sidebar_shows_every_name_and_the_pages_keep_their_layout() {
        assert!(!Settings::default().general.sidebar_collapsed);
        let error = AppError {
            id: 7,
            message: "broken".into(),
        };
        for page in Page::ALL {
            let mut narrow = Harness::new(Settings::default());
            let mut wide = Harness::with_sidebar(Settings::default());
            let [narrow, wide] = [&mut narrow, &mut wide].map(|h| {
                lock(&h.fake.snapshot).errors.push(error.clone());
                h.app.open_page(page);
                h.frame(vec![]);
                h.frame(vec![])
            });
            assert_eq!(fills(&narrow)[0].rect.size(), vec2(760.0, 800.0));
            assert_eq!(fills(&wide)[0].rect.size(), vec2(860.0, 800.0));

            // The names come on top, and what is on the page moves as a whole.
            let below = |output: &FullOutput| {
                let mut places = text_places(output);
                places.retain(|(_, rect)| rect.top() > TITLE_HEIGHT);
                places
            };
            let (names, moved): (Vec<_>, Vec<_>) = below(&wide)
                .into_iter()
                .partition(|(_, rect)| rect.left() < 150.0);
            let still = below(&narrow);
            assert_eq!(still.len(), moved.len(), "{page:?}");
            for ((a, from), (b, to)) in still.iter().zip(&moved) {
                assert_eq!(a, b, "{page:?}");
                let by = to.min - from.min;
                assert!((by - vec2(100.0, 0.0)).length() < 0.6, "{page:?} {a}: {by}");
            }
            let mut wanted = vec!["Search"];
            wanted.extend(Page::SIDEBAR.map(|(page, _)| page.title()));
            wanted.extend(["Collapse", "Hide overlay"]);
            let shown: Vec<_> = names.iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!(shown, wanted);
            for (name, rect) in &names {
                // Inside the tile, which ends at 147.
                assert!(rect.left() > 45.0 && rect.right() < 143.0, "{name} {rect}");
                assert!(!is_cut_off(&wide, name));
            }
            // The title bar uses the whole width.
            let chip = |output: &FullOutput| find_in(output, "Destiny off", 48.0).right();
            assert!((chip(&wide) - chip(&narrow) - 100.0).abs() < 0.6);
        }
    }

    #[test]
    fn every_page_has_one_way_to_it() {
        let in_sidebar = |page| Page::SIDEBAR.iter().filter(|(p, _)| *p == page).count();
        for page in Page::ALL {
            // Help is in the title bar.
            assert_eq!(in_sidebar(page), usize::from(page != Page::Help));
        }
        let mut h = Harness::with_sidebar(Settings::default());
        for (i, (page, _)) in Page::SIDEBAR.into_iter().enumerate() {
            // On the name.
            h.click(130.0, PAGES_TOP + 42.0 * i as f32);
            assert_eq!(h.app.state.page, page);
        }
        h.click(772.0, 24.0);
        assert_eq!(h.app.state.page, Page::Help);
        // Where the button for the scripts was.
        h.click(742.0, 24.0);
        assert_eq!(h.app.state.page, Page::Help);
    }

    /// The size and the position asked of the main window.
    fn placed(output: &FullOutput) -> (Option<egui::Vec2>, Option<Pos2>) {
        let commands = window_commands(output).iter();
        commands.fold((None, None), |(size, at), command| match command {
            ViewportCommand::InnerSize(new) => (Some(*new), at),
            ViewportCommand::OuterPosition(new) => (size, Some(*new)),
            _ => (size, at),
        })
    }

    #[test]
    fn the_sidebar_collapses_and_the_window_stays_on_the_screen() {
        let mut h = Harness::with_sidebar(Settings::default());
        lock(&h.fake.screens).push(ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        });
        let click = |h: &mut Harness, x: f32| {
            let at = pos2(x, 725.0);
            h.frame(vec![Event::PointerMoved(at)]);
            h.frame(vec![primary(at, true)]);
            let output = h.frame(vec![primary(at, false)]);
            h.frame(vec![Event::PointerGone]);
            output
        };
        assert_eq!(placed(&h.frame(vec![])), (None, None));
        let output = click(&mut h, 100.0);
        assert_eq!(placed(&output), (Some(vec2(760.0, 800.0)), None));
        assert!(h.app.settings.general.sidebar_collapsed);
        assert!(
            matches!(&h.sent()[..], [UiCommand::SettingsChanged(s)] if s.general.sidebar_collapsed)
        );
        assert_eq!(placed(&h.frame(vec![])), (None, None), "asked only once");
        assert!(!texts(&h.frame(vec![])).iter().any(|t| t == "Collapse"));

        // Back at the right edge.
        h.at = pos2(1160.0, 100.0);
        let output = click(&mut h, 28.0);
        let place = Some(pos2(1060.0, 100.0));
        assert_eq!(placed(&output), (Some(vec2(860.0, 800.0)), place));

        // Restored from a backup.
        let mut restored = h.app.settings.clone();
        restored.general.sidebar_collapsed = true;
        lock(&h.fake.events).push(AppEvent::SettingsReplaced(Box::new(restored)));
        let output = h.frame(vec![]);
        assert_eq!(placed(&output).0, Some(vec2(760.0, 800.0)));
    }

    #[test]
    fn only_the_collapsed_sidebar_has_tooltips() {
        for collapsed in [false, true] {
            let mut h = Harness::with_sidebar(Settings::default());
            h.app.settings.general.sidebar_collapsed = collapsed;
            h.frame(vec![]);
            for (y, tip) in [(PAGES_TOP + 42.0, "Modules"), (767.0, "Hide overlay")] {
                h.frame(vec![Event::PointerMoved(pos2(28.0, y))]);
                for _ in 0..15 {
                    h.frame(vec![]);
                }
                let output = h.frame(vec![]);
                let count = |wanted: &str| texts(&output).iter().filter(|t| *t == wanted).count();
                // Either the name or the tooltip, never both.
                assert_eq!(count(tip), 1, "{tip} {collapsed}");
            }
        }
    }

    #[test]
    fn a_window_moves_only_if_it_is_over_the_right_edge() {
        let screen = |x, width| ScreenRect {
            x,
            y: 0,
            width,
            height: 1040,
        };
        let two = [screen(0, 1920), screen(-1280, 1280)];
        let moved = |x: f32, screens: &[ScreenRect]| {
            let window = Rect::from_min_size(pos2(x, 50.0), vec2(860.0, 800.0));
            back_on_screen(window, screens).map(|at| at.x)
        };
        assert_eq!(moved(500.0, &two), None);
        assert_eq!(moved(1060.0, &two), None);
        assert_eq!(moved(1100.0, &two), Some(1060.0));
        // On the left screen, and a screen that is too narrow.
        assert_eq!(moved(-700.0, &two), Some(-860.0));
        assert_eq!(moved(50.0, &[screen(0, 800)]), Some(0.0));
        assert_eq!(moved(5000.0, &two), None);
        assert_eq!(moved(1100.0, &[]), None);
    }

    #[test]
    fn quit_closes_the_window() {
        let mut h = Harness::new(Settings::default());
        lock(&h.fake.events).push(AppEvent::Quit);
        let output = h.frame(vec![]);
        let root = &output.viewport_output[&ViewportId::ROOT];
        assert!(root.commands.contains(&ViewportCommand::Close));
    }

    #[test]
    fn a_timer_has_one_switch_and_the_personal_best_is_beside_it() {
        let has = |h: &mut Harness, wanted: &str| {
            let shown = texts(&h.frame(vec![]));
            shown.iter().any(|t| t.contains(wanted))
        };
        let mut h = Harness::new(Settings::default());
        let shown = whole_page(&mut h, Page::General);
        assert!(shown.iter().any(|t| t == "Config backup"), "to the bottom");
        for gone in ["TIMERS", "Run timer", "First input timer", "Personal best"] {
            assert!(!shown.iter().any(|t| t == gone), "{gone}");
        }
        for on in [false, true] {
            h.app.settings.overlay.first_input_timer.enabled = on;
            let shown = whole_page(&mut h, Page::Keybinds);
            assert!(shown.iter().any(|t| t == "Arm Timer"));
            assert_eq!(shown.iter().any(|t| t == "timer off in Overlay"), !on);
        }

        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Overlay);
        h.frame(vec![]);
        for hidden in ["Personal best", "Finish", "Restart", "none yet"] {
            assert!(!has(&mut h, hidden), "{hidden}");
        }
        // The switch is at the right end of its row.
        let row = find(&h.frame(vec![]), "Run timer").center();
        h.click(690.0, row.y);
        assert!(h.app.settings.overlay.run_timer.enabled);
        let expected = UiCommand::SettingsChanged(Box::new(h.app.settings.clone()));
        assert_eq!(h.sent(), [expected]);
        assert!(has(&mut h, "Personal best") && has(&mut h, "none yet"));
        lock(&h.fake.snapshot).run_best = Some(Duration::from_secs(61));
        assert!(has(&mut h, "1:01"));
        for (label, command) in [
            ("Finish", UiCommand::FinishRun),
            ("Restart", UiCommand::RestartRun),
            ("Clear", UiCommand::ClearPersonalBest),
        ] {
            let at = find(&h.frame(vec![]), label).center();
            h.click(at.x, at.y);
            assert_eq!(h.sent(), [command]);
        }
        h.click(690.0, row.y);
        assert!(!h.app.settings.overlay.run_timer.enabled);
        assert!(!has(&mut h, "Personal best"));
    }

    #[test]
    fn leaving_the_page_cancels_a_capture() {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Keybinds);
        h.app.state.capture = Some(Capture::Key(KeyTarget::Bind(BindAction::ArmTimer)));
        h.click(28.0, PAGES_TOP);
        assert_eq!(h.app.state.page, Page::Home);
        assert_eq!(h.sent(), [UiCommand::CancelCapture]);
    }

    #[test]
    fn errors_can_be_dismissed() {
        let mut h = Harness::new(Settings::default());
        lock(&h.fake.snapshot).errors.push(AppError {
            id: 7,
            message: "broken".into(),
        });
        h.click(694.0, 767.0);
        assert_eq!(h.sent(), [UiCommand::DismissError(7)]);
    }

    #[test]
    fn overlay_windows_are_click_through_and_draw() {
        let began = Instant::now();
        let mut settings = Settings::default();
        settings.crosshair.enabled = true;
        settings.overlay.hide_from_recordings = true;
        let mut h = Harness::new(settings);
        {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.game.running = true;
            // Not focused, but paused: the overlay must stay up.
            snapshot.modules.insert(
                ModuleId::GamePause,
                ModuleState {
                    active_since: Some(Instant::now() - Duration::from_secs(75)),
                    ..Default::default()
                },
            );
        }
        let output = h.frame(vec![]);
        for part in [BADGES, Part::Crosshair] {
            let builder = &output.viewport_output[&part.viewport()].builder;
            assert_eq!(builder.mouse_passthrough, Some(true));
            assert_eq!(builder.transparent, Some(true));
            assert_eq!(
                builder.window_level,
                Some(egui::viewport::WindowLevel::AlwaysOnTop)
            );
        }

        let id = BADGES.viewport();
        let draw = output.viewport_output[&id].viewport_ui_cb.clone();
        let draw = draw.expect("it is a deferred viewport");
        let mut commands = Vec::new();
        let mut shown = Vec::new();
        let mut delay = Duration::ZERO;
        // The first frames of a window always repaint.
        for i in 1..=8 {
            let input = RawInput {
                viewport_id: id,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1079.0))),
                viewports: [ViewportId::ROOT, id]
                    .map(|id| (id, ViewportInfo::default()))
                    .into_iter()
                    .collect(),
                time: Some(h.time + 0.1 * f64::from(i)),
                ..Default::default()
            };
            let mut output = h.ctx.run_ui(input, |ui| draw(ui));
            output.textures_delta.clear();
            shown = texts(&output);
            let overlay = &output.viewport_output[&id];
            commands.extend(overlay.commands.iter().cloned());
            delay = overlay.repaint_delay;
        }
        assert!(shown.iter().any(|t| t == "Pause"), "{shown:?}");
        assert!(shows_clock(&shown, 75, began), "{shown:?}");
        // It never gets its size here. It is shown all the same.
        let sizes = commands.iter();
        let sizes = sizes.filter(|c| matches!(c, ViewportCommand::InnerSize(_)));
        assert_eq!(sizes.count(), 5);
        // Sent once, not on every frame.
        commands.retain(|c| matches!(c, ViewportCommand::ContentProtected(_)));
        assert_eq!(commands, [ViewportCommand::ContentProtected(true)]);
        // Redraws when the shown second changes, not continuously.
        assert!(delay > SOON, "{delay:?}");
        assert!(delay <= Duration::from_millis(1001), "{delay:?}");
    }

    #[test]
    fn cover_crops_the_longer_side() {
        let uv = cover_uv(vec2(200.0, 100.0), vec2(100.0, 100.0));
        assert_eq!(uv, Rect::from_min_max(pos2(0.25, 0.0), pos2(0.75, 1.0)));
    }

    // ---- Search ----

    fn key(key: egui::Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn press(h: &mut Harness, k: egui::Key) -> FullOutput {
        h.frame(vec![key(k, Modifiers::NONE)]);
        h.frame(vec![])
    }

    fn ctrl_f(h: &mut Harness) {
        h.frame(vec![key(egui::Key::F, Modifiers::COMMAND)]);
        h.frame(vec![]);
    }

    fn type_text(h: &mut Harness, typed: &str) -> FullOutput {
        h.frame(vec![Event::Text(typed.into())]);
        h.frame(vec![]);
        h.frame(vec![])
    }

    /// Every widget on, so that every card and row can be drawn. `variant`
    /// covers the rows that exclude each other.
    fn everything(variant: usize) -> Harness {
        let mut settings = Settings::default();
        if variant > 0 {
            for id in WidgetId::ALL {
                settings.overlay.widget_mut(id).enabled = true;
            }
            settings.overlay.inputs.layout = InputLayout::WasdMouse;
            settings.overlay.inputs.mouse_pad = true;
            settings.general.bungie_lookups = true;
            settings.general.traffic_log = true;
            let profile = settings.swaps.get_mut(SwapProfileId::Numbered(0));
            profile.end_on = if variant == 1 {
                limiter_model::SwapEnd::Time
            } else {
                limiter_model::SwapEnd::Sent
            };
            profile.order = limiter_model::SwapOrder::Custom;
        }
        let h = Harness::new(settings);
        if variant > 0 {
            let mut snapshot = lock(&h.fake.snapshot);
            snapshot.bungie_on = true;
            snapshot.backups = vec!["backup.json".into()];
            snapshot.scripts = vec![limiter_model::ScriptInfo {
                name: "jump.ahk".into(),
                running: false,
            }];
            if variant == 1 {
                snapshot.instance.since = Some(Instant::now());
            }
        }
        h
    }

    const VARIANTS: usize = 3;

    /// Where the flash is a few frames after an entry was opened.
    fn open_entry(h: &mut Harness, entry: &search::Entry) -> (FullOutput, bool) {
        let ctx = h.ctx.clone();
        h.frame(vec![]);
        search::go(&ctx, &mut h.app.state, &h.app.settings, entry.clone());
        let mut output = h.frame(vec![]);
        for _ in 0..3 {
            output = h.frame(vec![]);
        }
        let name = format!("{} ({})", entry.name, entry.path());
        assert_eq!(h.app.state.page, entry.page, "{name}");
        match entry.tab {
            search::Tab::None => {}
            search::Tab::Swaps(tab) => assert_eq!(h.app.state.swaps.tab, tab, "{name}"),
            search::Tab::Log(tab) => assert_eq!(h.app.state.log.tab, tab, "{name}"),
        }
        let (target, rect, clip) = search::flashing(&ctx).unwrap_or_else(|| panic!("no {name}"));
        let window = Rect::from_min_size(Pos2::ZERO, h.app.size);
        let seen = clip.intersect(window).expand(0.5);
        // A card can be taller than the view. Then its top is shown.
        if rect.height() <= seen.height() {
            assert!(seen.contains_rect(rect), "{name}: {rect} in {seen}");
        } else {
            assert!(seen.y_range().contains(rect.top()), "{name}: {rect}");
        }
        let outlined = output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, Shape::Rect(r)
                if r.rect == rect.shrink(2.0) && r.fill == Color32::TRANSPARENT
                    && r.stroke.width > 0.0)
        });
        assert!(outlined, "no outline for {name} at {rect}");
        (output, target == entry.targets[0])
    }

    #[test]
    fn every_entry_of_the_search_leads_to_its_row_and_flashes_it() {
        let count = search::index(&lock(&everything(1).fake.snapshot)).len();
        let mut itself = vec![false; count];
        for variant in 0..VARIANTS {
            // With and without the optional rows.
            let entries = search::index(&lock(&everything(1).fake.snapshot));
            // One window for all, so that each starts where the last one was.
            let mut h = everything(variant);
            for (i, entry) in entries.iter().enumerate() {
                h.app.state.swaps.profile = SwapProfileId::Numbered(0);
                itself[i] |= open_entry(&mut h, entry).1;
            }
        }
        let entries = search::index(&lock(&everything(1).fake.snapshot));
        let never: Vec<String> = entries
            .iter()
            .zip(itself)
            .filter(|(_, itself)| !itself)
            .map(|(e, _)| format!("{} ({})", e.name, e.path()))
            .collect();
        // Every one of them is there in some state.
        assert!(never.is_empty(), "{never:#?}");
    }

    #[test]
    fn every_row_that_a_page_draws_is_found_by_the_search() {
        use crate::pages::{log, swaps};
        let mut tabs = vec![search::Tab::None];
        tabs.extend(
            [
                swaps::Tab::Sequence,
                swaps::Tab::Ports,
                swaps::Tab::Timing,
                swaps::Tab::Advanced,
            ]
            .map(search::Tab::Swaps),
        );
        tabs.extend([log::Tab::Log, log::Tab::Stats, log::Tab::Crashes].map(search::Tab::Log));
        let mut missing = std::collections::BTreeSet::new();
        for variant in 0..VARIANTS {
            for page in Page::ALL {
                for &tab in &tabs {
                    let mut h = everything(variant);
                    match tab {
                        search::Tab::None if matches!(page, Page::Swaps | Page::Log) => continue,
                        search::Tab::None => {}
                        search::Tab::Swaps(t) if page == Page::Swaps => h.app.state.swaps.tab = t,
                        search::Tab::Log(t) if page == Page::Log => h.app.state.log.tab = t,
                        _ => continue,
                    }
                    h.app.open_page(page);
                    h.frame(vec![]);
                    h.frame(vec![]);
                    let snapshot = lock(&h.fake.snapshot).clone();
                    let entries = search::index(&snapshot);
                    let drawn = search::drawn(&h.ctx);
                    assert!(!drawn.is_empty(), "{page:?}");
                    for (card, label) in drawn {
                        // The exceptions: what is wrong right now, and the
                        // files of the backups.
                        let backup = card == "Backups" && label == "backup.json";
                        if label == "Problem" || card == "Problem" || backup {
                            continue;
                        }
                        let target = (card.clone(), label.clone());
                        let found = search::search(&entries, &label).into_iter().any(|i| {
                            let e = &entries[i];
                            // The profile buttons are above every tab.
                            let any_tab = label == "Swap profiles";
                            e.page == page && (e.tab == tab || any_tab) && e.targets[0] == target
                        });
                        if !found {
                            missing.insert(format!("{page:?} {tab:?}: {card:?} {label:?}"));
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }

    #[test]
    fn the_search_is_used_with_the_keys() {
        let mut h = Harness::new(Settings::default());
        h.frame(vec![]);
        ctrl_f(&mut h);
        assert!(h.app.state.search.open);
        let shown = texts(&type_text(&mut h, "ground skate"));
        assert!(shown.iter().any(|t| t == "GroundSkate"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "Modules"), "{shown:?}");
        press(&mut h, egui::Key::Escape);
        assert!(!h.app.state.search.open);
        // Cleared.
        ctrl_f(&mut h);
        let shown = texts(&h.frame(vec![]));
        assert!(!shown.iter().any(|t| t == "ground skate"), "{shown:?}");
        let shown = texts(&type_text(&mut h, "zzz"));
        assert!(shown.iter().any(|t| t == "nothing found"), "{shown:?}");
        press(&mut h, egui::Key::Enter);
        assert!(h.app.state.search.open, "nothing to open");
        press(&mut h, egui::Key::Escape);

        // Down and up choose, Enter opens.
        let entries = search::index(&AppSnapshot::default());
        let results = search::search(&entries, "delay");
        let second = &entries[results[1]];
        ctrl_f(&mut h);
        type_text(&mut h, "delay");
        press(&mut h, egui::Key::ArrowDown);
        press(&mut h, egui::Key::ArrowDown);
        press(&mut h, egui::Key::ArrowUp);
        press(&mut h, egui::Key::Enter);
        assert!(!h.app.state.search.open);
        assert_eq!(h.app.state.page, second.page);
        for _ in 0..3 {
            h.frame(vec![]);
        }
        let (target, ..) = search::flashing(&h.ctx).unwrap();
        assert!(second.targets.contains(&target));
        assert!(h.sent().is_empty(), "typing did something else");
    }

    #[test]
    fn the_list_of_results_scrolls_along_with_the_keys() {
        let mut h = Harness::new(Settings::default());
        h.frame(vec![]);
        ctrl_f(&mut h);
        type_text(&mut h, "a");
        let entries = search::index(&AppSnapshot::default());
        let results = search::search(&entries, "a");
        for _ in 0..20 {
            press(&mut h, egui::Key::ArrowDown);
        }
        let shown = texts(&h.frame(vec![]));
        let chosen = &entries[results[20]];
        assert!(shown.contains(&chosen.path()), "{shown:?}");
        press(&mut h, egui::Key::Enter);
        assert_eq!(h.app.state.page, chosen.page);
    }

    #[test]
    fn ctrl_f_leaves_captures_and_text_fields_alone() {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Keybinds);
        h.app.state.capture = Some(Capture::Key(KeyTarget::Bind(BindAction::ArmTimer)));
        h.frame(vec![]);
        ctrl_f(&mut h);
        assert!(!h.app.state.search.open);
        assert!(h.sent().is_empty());
        // Clicking the field ends the capture, so that typing is not taken.
        h.click(28.0, 71.0);
        assert!(h.app.state.search.open);
        assert_eq!(h.app.state.capture, None);
        assert_eq!(h.sent(), [UiCommand::CancelCapture]);

        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Modules);
        h.frame(vec![]);
        // 3074 > DL Slow gap, a text field.
        h.click(644.0, 186.0);
        h.frame(vec![]);
        ctrl_f(&mut h);
        assert!(!h.app.state.search.open);
    }

    #[test]
    fn a_collapsed_sidebar_searches_without_opening() {
        let mut h = Harness::new(Settings::default());
        h.frame(vec![]);
        h.click(28.0, 71.0);
        assert!(h.app.state.search.open);
        let shown = texts(&type_text(&mut h, "spotify"));
        assert!(shown.iter().any(|t| t == "Now playing"), "{shown:?}");
        press(&mut h, egui::Key::Enter);
        assert_eq!(h.app.state.page, Page::Home);
        assert!(h.app.settings.general.sidebar_collapsed);
        assert!(h.sent().is_empty());

        // The same with the names, where the field is in the sidebar.
        let mut h = Harness::with_sidebar(Settings::default());
        h.frame(vec![]);
        h.click(80.0, 71.0);
        assert!(h.app.state.search.open);
        type_text(&mut h, "crosshair");
        press(&mut h, egui::Key::Enter);
        assert_eq!(h.app.state.page, Page::Crosshair);
    }

    #[test]
    fn a_click_on_a_result_opens_it_and_does_not_reach_the_page() {
        let mut h = Harness::new(Settings::default());
        h.app.open_page(Page::Crosshair);
        h.frame(vec![]);
        ctrl_f(&mut h);
        type_text(&mut h, "spotify");
        // The second result is over "Show crosshair", which is not switched.
        h.click(421.0, 150.0);
        assert!(!h.app.settings.crosshair.enabled);
        assert!(!h.app.state.search.open);
        assert_ne!(h.app.state.page, Page::Crosshair);
        assert!(h.sent().is_empty());

        // A click elsewhere closes.
        ctrl_f(&mut h);
        type_text(&mut h, "spotify");
        h.click(700.0, 700.0);
        assert!(!h.app.state.search.open);
    }

    #[test]
    fn the_flash_ends_and_then_nothing_is_painted_again() {
        let mut h = Harness::new(Settings::default());
        h.frame(vec![]);
        let entries = search::index(&AppSnapshot::default());
        let i = search::search(&entries, "3074 perma")[0];
        let ctx = h.ctx.clone();
        search::go(&ctx, &mut h.app.state, &h.app.settings, entries[i].clone());
        let mut output = h.frame(vec![]);
        // 1.5 seconds, of frames that are 0.1 apart.
        for _ in 0..14 {
            let delay = output.viewport_output[&ViewportId::ROOT].repaint_delay;
            assert_eq!(delay, Duration::ZERO);
            output = h.frame(vec![]);
        }
        assert!(search::flashing(&ctx).is_some());
        for _ in 0..8 {
            output = h.frame(vec![]);
        }
        assert!(search::flashing(&ctx).is_none());
        let delay = output.viewport_output[&ViewportId::ROOT].repaint_delay;
        assert!(delay > Duration::from_secs(60), "repaints after {delay:?}");
    }
}
