//! How the windows beside the main window get on the screen, and when they go.
//!
//! Windows shows a window as soon as it exists: white, with a normal frame and
//! with a size of its own choice. So each of these windows is made hidden. Its
//! first frame sets it up and shows it cloaked, which means that Windows counts
//! it as shown and presents what is painted, but keeps it off the screen. Once
//! a frame was presented, the cloak goes.
//!
//! The window asks to be shown itself, and the builder always says hidden.
//! That way a window that egui replaces starts hidden as well.
//!
//! A window with nothing to show is cloaked too, and so is one that changes its
//! place or size, until it was painted there.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{Context, Rect, ViewportBuilder, ViewportCommand, ViewportId};
use limiter_model::{AppWindow, RealWindow, UiCommand, WindowReason};

use crate::backend::Backend;
use crate::overlay::lock;

/// A window that is not on the screen after this long is shown as it is. Better
/// a flash than no window.
pub(crate) const LATEST: Duration = Duration::from_secs(1);

/// How often to ask for the same size before a window is shown with the one that
/// it has.
const TRIES: u32 = 5;

/// What the window shows in this frame, and where.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    /// Where its builder says.
    Builder,
    /// Nothing, so it is off the screen.
    Empty,
    /// Something, here. In whole pixels of the screen.
    At(Rect),
}

/// Another frame, soon. egui turns one without a delay into two.
pub(crate) const SOON: Duration = Duration::from_millis(1);

pub struct Window {
    kind: AppWindow,
    /// For the test log.
    name: &'static str,
    /// How many windows of this kind there are, if they count as one.
    others: Option<Arc<AtomicUsize>>,
    /// `None` while the window should not exist.
    state: Mutex<Option<State>>,
}

struct State {
    builder: ViewportBuilder,
    reason: WindowReason,
    /// What Windows calls it, once it was seen.
    handle: Option<isize>,
    /// Since when it has been on its way to the screen.
    since: Instant,
    step: Step,
    /// The app was told that it is on the screen.
    told: bool,
    /// Windows no longer gives it a frame.
    frameless: bool,
    /// Last hide-from-recordings state sent to it.
    protected: Option<bool>,
    /// Where it was sent last, and how often.
    place: Option<Rect>,
    tries: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Hidden,
    /// Hidden or cloaked, since there is nothing to show.
    Away {
        window: Option<isize>,
    },
    /// Shown, but kept off the screen, since this frame.
    Cloaked {
        window: isize,
        frame: u64,
    },
    Shown,
}

impl Step {
    /// It is where it should be.
    fn rests(self) -> bool {
        matches!(self, Self::Shown | Self::Away { .. })
    }
}

impl State {
    fn new(builder: ViewportBuilder, reason: WindowReason, now: Instant) -> Self {
        Self {
            builder,
            reason,
            handle: None,
            since: now,
            step: Step::Hidden,
            told: false,
            frameless: false,
            protected: None,
            place: None,
            tries: 0,
        }
    }

    fn title(&self) -> &str {
        self.builder.title.as_deref().unwrap_or_default()
    }

    /// Takes it off the screen, if it can.
    fn empty(&mut self, backend: &dyn Backend) {
        self.step = match self.step {
            Step::Hidden => Step::Away { window: None },
            Step::Cloaked { window, .. } => Step::Away {
                window: Some(window),
            },
            // If that does not work, it stays there with nothing on it.
            Step::Shown => match self.handle.filter(|window| backend.cloak(*window, true)) {
                Some(window) => Step::Away {
                    window: Some(window),
                },
                None => Step::Shown,
            },
            away @ Step::Away { .. } => away,
        };
    }

    /// Sends it to its place, in pixels. Whether it still has to get there, so
    /// that this frame is not painted for it.
    fn go_to(&mut self, ctx: &Context, place: Rect) -> bool {
        let points = ctx.pixels_per_point();
        let is = (ctx.content_rect().size() * points).round();
        let sent = self.place == Some(place);
        if sent && (is == place.size() || self.tries >= TRIES) {
            return false;
        }
        // Again, since another monitor can have another scaling.
        self.tries = if sent { self.tries + 1 } else { 1 };
        self.place = Some(place);
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(place.min / points));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(place.size() / points));
        ctx.request_repaint_after(SOON);
        true
    }

    /// Starts to paint a cloaked window again.
    fn cover(&mut self, ctx: &Context, window: isize, frame: u64) {
        self.step = Step::Cloaked { window, frame };
        self.since = Instant::now();
        ctx.request_repaint_after(SOON);
        // For `check`, in case it does not get on the screen.
        ctx.request_repaint_after_for(LATEST, ViewportId::ROOT);
    }

    /// Begins again with a window that replaced the last one.
    fn start_again(&mut self, now: Instant) {
        let builder = std::mem::take(&mut self.builder);
        *self = Self::new(builder, WindowReason::Recreated, now);
    }
}

impl Window {
    pub fn new(kind: AppWindow) -> Self {
        Self {
            kind,
            name: kind.label(),
            others: None,
            state: Mutex::default(),
        }
    }

    /// One of several windows that the app hears of as one. `others` counts them.
    pub fn one_of(kind: AppWindow, name: &'static str, others: &Arc<AtomicUsize>) -> Self {
        Self {
            name,
            others: Some(others.clone()),
            ..Self::new(kind)
        }
    }

    /// Whether it was brought on the screen.
    pub fn is_shown(&self) -> bool {
        let state = lock(&self.state);
        state.as_ref().is_some_and(|s| s.step == Step::Shown)
    }

    /// Whether it exists, and what Windows says about it.
    pub fn real(&self, backend: &dyn Backend) -> (bool, Option<RealWindow>) {
        let handle = lock(&self.state).as_ref().and_then(|state| state.handle);
        let real = handle.and_then(|window| backend.real_window(window));
        (handle.is_some(), real)
    }

    /// Call on every root frame while the window should exist, and use the
    /// result to show it. The reason only counts when that is new.
    pub fn open(
        &self,
        ctx: &Context,
        id: ViewportId,
        builder: ViewportBuilder,
        reason: WindowReason,
    ) -> ViewportBuilder {
        let builder = builder.with_visible(false);
        let mut state = lock(&self.state);
        let state = state.get_or_insert_with(|| {
            // Differs, so that the next root frame looks at the window.
            State::new(ViewportBuilder::default(), reason, Instant::now())
        });
        if state.builder != builder {
            // Only such a change can make egui create or replace it, which is
            // after this frame.
            state.builder = builder.clone();
            ctx.request_repaint();
        }
        if !state.step.rests() {
            // Its first frames.
            ctx.request_repaint_after_for(SOON, id);
        }
        builder
    }

    /// Call on every root frame while it should not exist.
    pub fn close(&self, backend: &dyn Backend, reason: WindowReason) {
        let state = lock(&self.state).take();
        if state.is_some_and(|state| state.handle.is_some()) {
            self.tell(backend, false, reason);
        }
    }

    /// Call at the start of every root frame, also while the main window is
    /// minimised: looks whether the window was created, replaced or lost, and
    /// shows it if that takes too long.
    pub fn check(&self, ctx: &Context, id: ViewportId, backend: &dyn Backend, now: Instant) {
        let mut state = lock(&self.state);
        let Some(state) = state.as_mut() else {
            return;
        };
        let handle = backend.window(state.title());
        if state.handle != handle {
            if state.handle.is_some() {
                if handle.is_none() {
                    self.tell(backend, false, WindowReason::Lost);
                }
                state.start_again(now);
                ctx.request_repaint_of(id);
            }
            state.handle = handle;
            if handle.is_some() {
                self.tell(backend, true, state.reason);
            }
        }
        if state.step.rests() {
            let window = state.handle;
            self.tell_shown(state, window, backend);
            return;
        }
        let waited = now.saturating_duration_since(state.since);
        if waited < LATEST {
            ctx.request_repaint_after(LATEST - waited);
            return;
        }
        let done = match state.step {
            Step::Cloaked { window, .. } => backend.cloak(window, false),
            Step::Hidden | Step::Away { .. } | Step::Shown => {
                ctx.send_viewport_cmd_to(id, ViewportCommand::Visible(true));
                true
            }
        };
        if done {
            state.step = Step::Shown;
            // For `tell_shown`.
            ctx.request_repaint_after(SOON);
        } else {
            state.since = now;
            ctx.request_repaint_after(LATEST);
        }
    }

    /// Call in every frame of the window, after anything that moves it.
    /// `frameless` takes the frame that Windows gives it. `protect` keeps it
    /// out of recordings.
    pub fn paint(
        &self,
        ctx: &Context,
        backend: &dyn Backend,
        frameless: bool,
        protect: bool,
        place: Place,
    ) {
        let mut state = lock(&self.state);
        let Some(state) = state.as_mut() else {
            return;
        };
        if frameless && !state.frameless {
            state.frameless = backend.remove_frame(state.title());
        }
        if state.protected.unwrap_or(false) != protect {
            ctx.send_viewport_cmd(ViewportCommand::ContentProtected(protect));
        }
        state.protected = Some(protect);

        // egui may run a pass twice, so that one frame presents nothing yet.
        let frame_now = ctx.cumulative_frame_nr();
        let moved = match place {
            Place::Builder => false,
            Place::Empty => {
                state.empty(backend);
                return;
            }
            Place::At(rect) => state.go_to(ctx, rect),
        };
        match state.step {
            Step::Shown if moved => {
                let window = state.handle;
                if let Some(window) = window.filter(|window| backend.cloak(*window, true)) {
                    state.cover(ctx, window, frame_now);
                }
            }
            Step::Shown => {}
            Step::Away {
                window: Some(window),
            } => {
                // What is painted now is presented before the next frame, unless
                // it first has to go somewhere else.
                let since = frame_now.saturating_sub(u64::from(!moved));
                state.cover(ctx, window, since);
            }
            Step::Hidden | Step::Away { window: None } => {
                if state.step != Step::Hidden {
                    (state.step, state.since) = (Step::Hidden, Instant::now());
                    ctx.request_repaint_after_for(LATEST, ViewportId::ROOT);
                }
                if frameless && !state.frameless {
                    // It is not found yet. `check` ends this at the latest.
                    ctx.request_repaint_after(SOON);
                    return;
                }
                let window = backend.window(state.title());
                // Without a cloak it still has this frame when it is shown.
                state.step = match window.filter(|window| backend.cloak(*window, true)) {
                    Some(window) => Step::Cloaked {
                        window,
                        frame: frame_now,
                    },
                    None => Step::Shown,
                };
                // Carried out after this frame was presented.
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.request_repaint_after(SOON);
            }
            // The frame after the command is the first one painted while the
            // window is shown, and the one after that finds it presented.
            Step::Cloaked { window, frame } => {
                if moved {
                    state.step = Step::Cloaked {
                        window,
                        frame: frame_now,
                    };
                } else if frame_now >= frame + 2 && backend.cloak(window, false) {
                    state.step = Step::Shown;
                    // `check` may not have seen it yet.
                    self.tell_shown(state, Some(window), backend);
                    return;
                }
                ctx.request_repaint_after(SOON);
            }
        }
    }

    /// Tells once that it is on the screen, and what Windows says about that.
    fn tell_shown(&self, state: &mut State, window: Option<isize>, backend: &dyn Backend) {
        if state.step == Step::Shown && !state.told {
            state.told = true;
            let real = window.and_then(|window| backend.real_window(window));
            let name = self.name;
            backend.send(UiCommand::WindowShown { name, real });
        }
    }

    fn tell(&self, backend: &dyn Backend, opened: bool, reason: WindowReason) {
        let expected = !matches!(reason, WindowReason::Recreated | WindowReason::Lost);
        if let Some(others) = &self.others {
            let left = if opened {
                others.fetch_add(1, Ordering::SeqCst)
            } else {
                others.fetch_sub(1, Ordering::SeqCst) - 1
            };
            if left > 0 && expected {
                return;
            }
        }
        backend.send(UiCommand::WindowChanged {
            window: self.kind,
            opened,
            reason,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eframe::egui::{self, pos2, vec2, RawInput, ViewportInfo};
    use limiter_model::{AppEvent, AppSnapshot};

    use super::*;
    use crate::backend::Waker;

    /// A window as Windows sees it.
    #[derive(Default)]
    struct Real {
        handle: isize,
        visible: bool,
        cloaked: bool,
        frameless: bool,
        protected: bool,
        /// A frame was presented while it counted as shown.
        presented: bool,
        /// The last one was painted for the place that the window has.
        right: bool,
    }

    #[derive(Default)]
    struct Desktop {
        window: Mutex<Option<Real>>,
        made: Mutex<isize>,
        sent: Mutex<Vec<UiCommand>>,
        cloaks: Mutex<u32>,
        no_cloak: bool,
        no_frame: bool,
        not_found: bool,
    }

    impl Backend for Desktop {
        fn snapshot(&self) -> Arc<AppSnapshot> {
            Arc::default()
        }
        fn send(&self, command: UiCommand) {
            lock(&self.sent).push(command);
        }
        fn take_events(&self) -> Vec<AppEvent> {
            Vec::new()
        }
        fn set_waker(&self, _waker: Waker) {}
        fn remove_frame(&self, _title: &str) -> bool {
            match &mut *lock(&self.window) {
                Some(window) if !self.no_frame => window.frameless = true,
                _ => return false,
            }
            true
        }
        fn window(&self, title: &str) -> Option<isize> {
            assert_eq!(title, "Test");
            let window = lock(&self.window);
            window
                .as_ref()
                .map(|w| w.handle)
                .filter(|_| !self.not_found)
        }
        fn cloak(&self, handle: isize, on: bool) -> bool {
            *lock(&self.cloaks) += 1;
            match &mut *lock(&self.window) {
                Some(window) if window.handle == handle && !self.no_cloak => window.cloaked = on,
                _ => return false,
            }
            true
        }
        fn real_window(&self, handle: isize) -> Option<RealWindow> {
            let window = lock(&self.window);
            let window = window.as_ref().filter(|w| w.handle == handle)?;
            Some(RealWindow {
                visible: window.visible,
                cloaked: window.cloaked,
                ..Default::default()
            })
        }
    }

    /// Does what eframe does, without any window.
    struct Loop {
        ctx: Context,
        window: Window,
        desktop: Desktop,
        commands: Vec<ViewportCommand>,
        now: Instant,
        place: Place,
        size: egui::Vec2,
    }

    fn id() -> ViewportId {
        ViewportId::from_hash_of("test")
    }

    impl Loop {
        fn new(desktop: Desktop) -> Self {
            let ctx = Context::default();
            ctx.set_embed_viewports(false);
            Self {
                ctx,
                window: Window::new(AppWindow::Overlay),
                desktop,
                commands: Vec::new(),
                now: Instant::now(),
                place: Place::Builder,
                size: egui::vec2(800.0, 600.0),
            }
        }

        fn input(id: ViewportId) -> RawInput {
            RawInput {
                viewport_id: id,
                viewports: [(id, ViewportInfo::default())].into_iter().collect(),
                ..Default::default()
            }
        }

        fn create(&self, builder: &ViewportBuilder) {
            let mut made = lock(&self.desktop.made);
            *made += 1;
            *lock(&self.desktop.window) = Some(Real {
                handle: *made,
                visible: builder.visible.unwrap_or(true),
                ..Default::default()
            });
        }

        fn carry_out(&mut self, commands: &[ViewportCommand]) {
            // egui itself sends the theme once.
            let ours = |c: &&ViewportCommand| !matches!(c, ViewportCommand::SetTheme(_));
            self.commands.extend(commands.iter().filter(ours).cloned());
            let mut window = lock(&self.desktop.window);
            let Some(window) = window.as_mut() else {
                return;
            };
            for command in commands {
                match command {
                    ViewportCommand::Visible(on) => window.visible = *on,
                    ViewportCommand::ContentProtected(on) => window.protected = *on,
                    _ => {}
                }
            }
        }

        fn root(&mut self, wanted: Option<WindowReason>) {
            let (window, desktop, now) = (&self.window, &self.desktop, self.now);
            let mut output = self.ctx.run_ui(Self::input(ViewportId::ROOT), |ui| {
                let ctx = ui.ctx();
                window.check(ctx, id(), desktop, now);
                if let Some(reason) = wanted {
                    let builder = ViewportBuilder::default().with_title("Test");
                    let builder = window.open(ctx, id(), builder, reason);
                    ctx.show_viewport_deferred(id(), builder, |_, _| {});
                } else {
                    window.close(desktop, WindowReason::TurnedOff);
                }
            });
            output.textures_delta.clear();
            match output.viewport_output.get(&id()) {
                Some(child) => {
                    if lock(&self.desktop.window).is_none() {
                        self.create(&child.builder);
                    }
                    self.carry_out(&child.commands);
                }
                None => *lock(&self.desktop.window) = None,
            }
        }

        fn child(&mut self) {
            let (window, desktop, place) = (&self.window, &self.desktop, self.place);
            let size = self.size;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
                ..Self::input(id())
            };
            let mut output = self.ctx.run_ui(input, |ui| {
                window.paint(ui.ctx(), desktop, true, true, place);
            });
            output.textures_delta.clear();
            // The pass runs before its frame is presented.
            self.look();
            if let Some(window) = lock(&self.desktop.window).as_mut() {
                window.presented |= window.visible;
                // What is on it is only right for the size that it has.
                window.right = match place {
                    Place::Empty => false,
                    Place::At(rect) => rect.size() == size,
                    Place::Builder => true,
                };
            }
            for command in &output.viewport_output[&id()].commands {
                if let ViewportCommand::InnerSize(size) = command {
                    self.size = *size;
                }
            }
            self.carry_out(&output.viewport_output[&id()].commands);
            self.look();
        }

        fn on_screen(&self) -> bool {
            let window = lock(&self.desktop.window);
            window.as_ref().is_some_and(|w| w.visible && !w.cloaked)
        }

        /// The user must never see an unfinished window.
        fn look(&self) {
            if self.on_screen() {
                let window = lock(&self.desktop.window);
                let window = window.as_ref().unwrap();
                assert!(window.presented, "nothing was painted");
                assert!(window.right, "empty or at the wrong place");
                assert!(window.frameless, "has a frame");
                assert!(window.protected, "is in recordings");
            }
        }

        /// How many frames of its own the window needs to get on the screen.
        fn frames(&mut self, reason: WindowReason) -> usize {
            for n in 0..10 {
                self.root(Some(reason));
                self.look();
                if self.on_screen() {
                    return n;
                }
                self.child();
            }
            panic!("never shown");
        }

        fn told(&self) -> Vec<(bool, WindowReason)> {
            let sent = std::mem::take(&mut *lock(&self.desktop.sent));
            let shown = |c: &UiCommand| matches!(c, UiCommand::WindowShown { .. });
            let told = sent
                .into_iter()
                .filter(|c| !shown(c))
                .map(|command| match command {
                    UiCommand::WindowChanged {
                        window: AppWindow::Overlay,
                        opened,
                        reason,
                    } => (opened, reason),
                    other => panic!("{other:?}"),
                });
            told.collect()
        }
    }

    use WindowReason::{GameStarted, Lost, Recreated, TurnedOff, TurnedOn};

    #[test]
    fn every_window_is_painted_before_it_is_seen() {
        let mut l = Loop::new(Desktop::default());
        for reason in [GameStarted, TurnedOn, TurnedOn] {
            l.root(Some(reason));
            assert!(!lock(&l.desktop.window).as_ref().unwrap().visible);
            assert_eq!(l.frames(reason), 3);
            l.root(None);
            assert!(!l.on_screen());
            assert_eq!(l.told(), [(true, reason), (false, TurnedOff)]);
        }
    }

    #[test]
    fn a_window_that_is_replaced_starts_hidden_again() {
        let mut l = Loop::new(Desktop::default());
        l.frames(GameStarted);
        l.told();
        // As egui does it: with the builder that it has.
        let builder = ViewportBuilder::default().with_title("Test");
        l.create(&l.window.open(&l.ctx, id(), builder, GameStarted));
        assert!(!l.on_screen());
        assert_eq!(l.frames(GameStarted), 3);
        assert_eq!(l.told(), [(true, Recreated)]);

        // Gone without being asked, and back later.
        *lock(&l.desktop.window) = None;
        l.root(Some(GameStarted));
        assert_eq!(l.told(), [(false, Lost)]);
        assert_eq!(l.frames(GameStarted), 3);
        assert_eq!(l.told(), [(true, Recreated)]);
    }

    #[test]
    fn a_window_is_only_seen_with_something_on_it_and_at_its_place() {
        let at = |width| Place::At(Rect::from_min_size(pos2(7.0, 9.0), vec2(width, 32.0)));
        let mut l = Loop::new(Desktop::default());
        // Nothing to show yet, for as long as it takes.
        l.place = Place::Empty;
        for _ in 0..5 {
            l.now += LATEST;
            l.root(Some(GameStarted));
            l.child();
            assert!(!l.on_screen());
        }
        let shown = [ViewportCommand::ContentProtected(true)];
        assert_eq!(l.commands, shown, "never shown, resized or cloaked");

        l.now = Instant::now();
        l.place = at(96.0);
        assert!(l.frames(GameStarted) <= 4);
        assert_eq!(l.size, vec2(96.0, 32.0));
        // It grows. `look` checks every step.
        l.place = at(192.0);
        l.child();
        assert!(!l.on_screen());
        assert!(l.frames(GameStarted) <= 3);
        // It goes and comes back, without another size or `Visible`.
        let commands = l.commands.len();
        for _ in 0..3 {
            l.place = Place::Empty;
            l.child();
            assert!(!l.on_screen());
            l.now += LATEST * 2;
            l.root(Some(GameStarted));
            assert!(!l.on_screen());
            l.now = Instant::now();
            l.place = at(192.0);
            l.child();
            assert!(!l.on_screen(), "it still shows the empty frame");
            assert!(l.frames(GameStarted) <= 2);
        }
        assert_eq!(l.commands.len(), commands);
        assert_eq!(l.told(), [(true, GameStarted)]);
    }

    /// Its own frames may all come before the next one of the main window.
    #[test]
    fn the_app_is_told_what_windows_says_when_it_is_shown() {
        let mut l = Loop::new(Desktop::default());
        l.root(Some(GameStarted));
        for _ in 0..5 {
            l.child();
        }
        let sent = lock(&l.desktop.sent).clone();
        let shown: Vec<_> = sent
            .iter()
            .filter_map(|command| match command {
                UiCommand::WindowShown { real, .. } => Some(real.unwrap()),
                _ => None,
            })
            .collect();
        assert_eq!(shown.len(), 1);
        assert!(shown[0].visible && !shown[0].cloaked);
    }

    #[test]
    fn nothing_is_repeated_once_the_window_is_shown() {
        let mut l = Loop::new(Desktop::default());
        l.frames(GameStarted);
        let cloaks = *lock(&l.desktop.cloaks);
        assert_eq!(cloaks, 2);
        for _ in 0..50 {
            l.now += LATEST;
            l.root(Some(GameStarted));
            l.child();
        }
        assert_eq!(*lock(&l.desktop.cloaks), cloaks);
        let expected = [
            ViewportCommand::ContentProtected(true),
            ViewportCommand::Visible(true),
        ];
        assert_eq!(l.commands, expected);
        assert_eq!(l.told(), [(true, GameStarted)]);
    }

    #[test]
    fn a_window_is_shown_in_time_whatever_fails() {
        let failing = |change: fn(&mut Desktop)| {
            let mut desktop = Desktop::default();
            change(&mut desktop);
            Loop::new(desktop)
        };
        // It never paints.
        let mut l = failing(|_| {});
        l.root(Some(GameStarted));
        l.now += LATEST / 2;
        l.root(Some(GameStarted));
        assert!(!l.on_screen(), "too early");
        l.now += LATEST;
        l.root(Some(GameStarted));
        assert!(l.on_screen());

        // It stops painting while it is cloaked.
        let mut l = failing(|_| {});
        l.root(Some(GameStarted));
        l.child();
        assert!(lock(&l.desktop.window).as_ref().unwrap().cloaked);
        l.now += LATEST * 2;
        l.root(Some(GameStarted));
        assert!(l.on_screen());

        for change in [
            |d: &mut Desktop| d.no_frame = true,
            |d: &mut Desktop| d.not_found = true,
        ] {
            let mut l = failing(change);
            l.root(Some(GameStarted));
            l.now += LATEST * 2;
            l.root(Some(GameStarted));
            assert!(l.on_screen());
        }

        // Without a cloak, its first frame must do.
        let mut l = failing(|d| d.no_cloak = true);
        l.root(Some(GameStarted));
        assert!(!l.on_screen());
        let (window, desktop) = (&l.window, &l.desktop);
        let output = l.ctx.run_ui(Loop::input(id()), |ui| {
            window.paint(ui.ctx(), desktop, true, true, Place::Builder);
        });
        let commands = &output.viewport_output[&id()].commands;
        assert!(commands.contains(&ViewportCommand::Visible(true)));
    }
}
