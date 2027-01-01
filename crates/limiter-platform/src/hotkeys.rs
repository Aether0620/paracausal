//! Global hotkeys, from low-level keyboard and mouse hooks.
//!
//! Two threads do the work. The hook thread only runs the hooks: each callback
//! passes the key on and returns, since Windows holds up all input until then.
//! The worker thread does everything else, including the focus check.
//!
//! Input sent by programs is ignored, and no input is ever blocked. Held keys
//! are for display only: do not log or save them.
//!
//! A program that has a window must call [`stop_raw_input`] once the window
//! system has started, or the hooks see no keys while that window is in front.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, unbounded, Receiver, RecvTimeoutError, Sender};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::Input::{RegisterRawInputDevices, RAWINPUTDEVICE, RIDEV_REMOVE};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetMessageW, PeekMessageW, PostThreadMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, HOOKPROC, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WINDOWS_HOOK_ID, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEMOVE, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
    XBUTTON1,
};

use crate::keys::Key;
use crate::win::buttons_swapped;

/// A binding does not fire again within this time.
pub const DEBOUNCE: Duration = Duration::from_millis(250);
/// While keys are held, how often to check that they still are.
const RESYNC: Duration = Duration::from_millis(500);

/// Set in the scan code of the Shift events that Windows makes up around a
/// numpad key, when Shift is held and Num Lock is on.
const MADE_UP: u32 = 0x200;

/// Stops raw keyboard and mouse input to this process.
///
/// Window libraries ask for raw input on their own: winit does, and eframe has
/// no option against it. While a window of a process with raw keyboard input is
/// in front, Windows does not call low-level keyboard hooks, so no key could be
/// captured in our own window. Normal keyboard and mouse messages are not
/// affected. Does nothing if there is no raw input.
pub fn stop_raw_input() -> windows::core::Result<()> {
    const GENERIC_DESKTOP: u16 = 1;
    const MOUSE: u16 = 2;
    const KEYBOARD: u16 = 6;
    let devices = [KEYBOARD, MOUSE].map(|usage| RAWINPUTDEVICE {
        usUsagePage: GENERIC_DESKTOP,
        usUsage: usage,
        dwFlags: RIDEV_REMOVE,
        ..Default::default()
    });
    // SAFETY: the size is that of the elements.
    unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) }
}

/// Whether the mouse hook adds up movement.
static WATCH_MOUSE: AtomicBool = AtomicBool::new(false);
/// How far the user has moved the mouse since then, in both axes together.
static MOUSE_TRAVEL: AtomicU32 = AtomicU32::new(0);

/// Why the hotkeys could not be started.
#[derive(Debug, Error)]
pub enum HotkeyError {
    /// Windows refused a hook.
    #[error("could not install the {0} hook: {1}")]
    Hook(&'static str, windows::core::Error),
    /// A thread could not be started.
    #[error("could not start the hotkey thread: {0}")]
    Thread(#[from] std::io::Error),
}

/// Keys that must be held together, in any order. Saved as a list of names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Chord(BTreeSet<Key>);

impl Chord {
    /// Creates a chord.
    pub fn new(keys: impl IntoIterator<Item = Key>) -> Self {
        Self(keys.into_iter().collect())
    }

    /// Reads key names, as in `limiter_model::Chord::keys`. `None` if any is
    /// unknown, since the remaining keys would be a different chord.
    pub fn from_names<S: AsRef<str>>(names: impl IntoIterator<Item = S>) -> Option<Self> {
        names
            .into_iter()
            .map(|n| Key::from_name(n.as_ref()))
            .collect::<Option<_>>()
            .map(Self)
    }

    /// Key names, as `limiter_model::Chord::new` takes them.
    pub fn names(&self) -> Vec<String> {
        self.0.iter().map(|k| k.name().into_owned()).collect()
    }

    /// Whether there are no keys. Such a chord never fires.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether pressing `pressed` completes the chord. Other keys may be held
    /// as well, but the pressed one must belong to the chord.
    fn completed_by(&self, pressed: Key, held: &BTreeSet<Key>) -> bool {
        self.0.iter().any(|k| k.covers(pressed))
            && self.0.iter().all(|k| held.iter().any(|h| k.covers(*h)))
    }
}

/// A hotkey.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// Sent back in [`HotkeyEvent::Fired`].
    pub id: String,
    /// The keys.
    pub chord: Chord,
    /// Only fire while the game is in front. Must be off for the key that
    /// unfreezes the game.
    pub game_focus_only: bool,
}

/// What the hotkey system reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyEvent {
    /// The binding with this id was pressed.
    Fired(String),
    /// The keys held at the first release after
    /// [`HotkeyManager::start_capture`].
    Captured(Chord),
    /// Escape was pressed during a capture.
    CaptureCancelled,
    /// A key went down or up, without repeats. Only sent if turned on with
    /// [`HotkeyManager::set_input_events`]. Do not log or save these.
    Input {
        /// The key or button.
        key: Key,
        /// True for down, false for up.
        down: bool,
        /// Mouse position in screen pixels.
        cursor: (i32, i32),
    },
}

struct BindingState {
    binding: Binding,
    last_fired: Option<Instant>,
}

/// The rules, without any Windows calls.
#[derive(Default)]
struct Engine {
    bindings: Vec<BindingState>,
    held: BTreeSet<Key>,
    /// Held Shift keys that Windows reports as up because of a numpad key.
    masked: BTreeSet<Key>,
    /// Set during a capture: whether a key was pressed since it started.
    capture: Option<bool>,
}

impl Engine {
    /// Replaces all bindings. Ones with the same id keep their debounce time.
    fn set_bindings(&mut self, bindings: Vec<Binding>) {
        let old = std::mem::take(&mut self.bindings);
        self.bindings = bindings
            .into_iter()
            .map(|binding| BindingState {
                last_fired: old
                    .iter()
                    .find(|o| o.binding.id == binding.id)
                    .and_then(|o| o.last_fired),
                binding,
            })
            .collect();
    }

    /// Handles a key going down. `false` for an auto-repeat.
    fn key_down(
        &mut self,
        key: Key,
        now: Instant,
        is_focused: &dyn Fn() -> bool,
        out: &mut Vec<HotkeyEvent>,
    ) -> bool {
        if !self.held.insert(key) {
            return false;
        }
        if self.capture.is_some() {
            if key == Key::Escape {
                self.capture = None;
                out.push(HotkeyEvent::CaptureCancelled);
            } else {
                self.capture = Some(true);
            }
            return true;
        }
        let mut focused = None;
        for state in &mut self.bindings {
            if !state.binding.chord.completed_by(key, &self.held)
                || state
                    .last_fired
                    .is_some_and(|t| now.saturating_duration_since(t) < DEBOUNCE)
                || state.binding.game_focus_only && !*focused.get_or_insert_with(is_focused)
            {
                continue;
            }
            state.last_fired = Some(now);
            out.push(HotkeyEvent::Fired(state.binding.id.clone()));
        }
        true
    }

    /// Handles a key going up. `false` if it was not known to be held.
    fn key_up(&mut self, key: Key, out: &mut Vec<HotkeyEvent>) -> bool {
        let chord = Chord(self.held.clone());
        self.masked.remove(&key);
        if !self.held.remove(&key) {
            return false;
        }
        // A plain left click is how the user presses buttons, so it cannot be
        // captured on its own.
        if self.capture == Some(true) && chord != Chord::new([Key::MouseLeft]) {
            self.capture = None;
            out.push(HotkeyEvent::Captured(chord));
        }
        true
    }

    /// Windows pretends that this Shift key went down or up.
    fn shift_masked(&mut self, key: Key, down: bool) {
        if down {
            self.masked.remove(&key);
        } else {
            self.masked.insert(key);
        }
    }

    /// Forgets keys whose release was missed, such as during a UAC prompt, and
    /// returns them.
    fn resync(&mut self, is_down: &dyn Fn(Key) -> bool, just_pressed: Option<Key>) -> Vec<Key> {
        // Shift only looks released while the numpad key is down.
        let numpad = self.held.iter().chain(&just_pressed);
        let masking = numpad.copied().any(Key::is_numpad_digit);
        let stale: Vec<Key> = self
            .held
            .iter()
            .copied()
            .filter(|k| {
                let masked = masking && self.masked.contains(k);
                Some(*k) != just_pressed && !masked && !is_down(*k)
            })
            .collect();
        self.held.retain(|k| !stale.contains(k));
        self.masked.retain(|k| !stale.contains(k));
        stale
    }
}

enum Message {
    Key {
        key: Key,
        down: bool,
        /// Known for mouse buttons only.
        cursor: Option<(i32, i32)>,
    },
    /// Windows made up this Shift event.
    ShiftMasked {
        key: Key,
        down: bool,
    },
    SetBindings(Vec<Binding>),
    StartCapture,
    CancelCapture,
    SetInputEvents(bool),
    OnHeldChange(Box<dyn Fn() + Send>),
    Stop,
}

/// The keys and mouse buttons held now, for a display. Any thread can read it,
/// without a lock. Input sent by programs is not in it. Do not log or save it.
#[derive(Debug, Default)]
pub struct HeldKeys([AtomicU64; 8]);

impl HeldKeys {
    /// Whether this key or button is held. Left and right modifiers are told
    /// apart: ask for `LShift` and `RShift`, not `Shift`.
    pub fn is_down(&self, key: Key) -> bool {
        let code = usize::from(key.code());
        let word = self.0.get(code / 64);
        word.is_some_and(|word| word.load(Ordering::Relaxed) & (1 << (code % 64)) != 0)
    }

    fn set(&self, held: &BTreeSet<Key>) {
        let mut words = [0u64; 8];
        for key in held {
            let code = usize::from(key.code());
            if let Some(word) = words.get_mut(code / 64) {
                *word |= 1 << (code % 64);
            }
        }
        for (shared, word) in self.0.iter().zip(words) {
            shared.store(word, Ordering::Relaxed);
        }
    }
}

/// Runs the hooks until dropped.
pub struct HotkeyManager {
    messages: Sender<Message>,
    held: Arc<Mutex<Vec<Key>>>,
    held_state: Arc<HeldKeys>,
    hook_thread_id: u32,
    hook_thread: Option<JoinHandle<()>>,
    worker: Option<JoinHandle<()>>,
}

impl HotkeyManager {
    /// Installs the hooks, or reports why that failed.
    ///
    /// `is_game_focused` runs on a separate thread, and only when a binding
    /// needs it. Pass [`crate::game::is_game_focused`].
    pub fn start(
        is_game_focused: impl Fn() -> bool + Send + 'static,
    ) -> Result<(Self, Receiver<HotkeyEvent>), HotkeyError> {
        let (messages, message_queue) = unbounded();
        let (events, event_queue) = unbounded();
        let (ready, started) = bounded(1);
        let to_worker = messages.clone();
        let hook_thread = thread::Builder::new()
            .name("hotkey hooks".into())
            .spawn(move || run_hooks(to_worker, &ready))?;
        let hook_thread_id = match started.recv() {
            Ok(Ok(id)) => id,
            Ok(Err(error)) => {
                let _ = hook_thread.join();
                return Err(error);
            }
            Err(_) => return Err(std::io::Error::other("it ended at once").into()),
        };
        let held = Arc::new(Mutex::new(Vec::new()));
        let held_state = Arc::new(HeldKeys::default());
        let shown = held_state.clone();
        let mut manager = Self {
            messages,
            held: held.clone(),
            held_state,
            hook_thread_id,
            hook_thread: Some(hook_thread),
            worker: None,
        };
        // On an error here, dropping the manager removes the hooks.
        let worker = thread::Builder::new()
            .name("hotkeys".into())
            .spawn(move || {
                run_worker(&message_queue, &events, &held, &shown, &is_game_focused);
            })?;
        manager.worker = Some(worker);
        Ok((manager, event_queue))
    }

    /// Replaces all bindings.
    pub fn set_bindings(&self, bindings: Vec<Binding>) {
        self.send(Message::SetBindings(bindings));
    }

    /// Reports the next chord as [`HotkeyEvent::Captured`]. No binding fires
    /// until the capture has ended.
    pub fn start_capture(&self) {
        self.send(Message::StartCapture);
    }

    /// Ends a capture without an event.
    pub fn cancel_capture(&self) {
        self.send(Message::CancelCapture);
    }

    /// Turns [`HotkeyEvent::Input`] on or off. Off at first.
    pub fn set_input_events(&self, on: bool) {
        self.send(Message::SetInputEvents(on));
    }

    /// Starts or stops adding up how far the user moves the mouse. Starting
    /// also sets the sum back to 0.
    pub fn watch_mouse(&self, on: bool) {
        if on {
            MOUSE_TRAVEL.store(0, Ordering::Relaxed);
        }
        WATCH_MOUSE.store(on, Ordering::Relaxed);
    }

    /// How far the user has moved the mouse since [`Self::watch_mouse`], left
    /// and right added to up and down. Movement sent by programs does not
    /// count. In pixels, so the pointer speed set in Windows matters a little.
    pub fn mouse_travel(&self) -> u32 {
        MOUSE_TRAVEL.load(Ordering::Relaxed)
    }

    /// Keys held now, for the key display.
    pub fn held_keys(&self) -> Vec<Key> {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The same keys, to be read at any time without a lock.
    pub fn held_state(&self) -> Arc<HeldKeys> {
        self.held_state.clone()
    }

    /// Calls `changed` after [`Self::held_state`] has changed, on the hotkey
    /// thread. It must return quickly. Replaces an earlier one.
    pub fn on_held_change(&self, changed: impl Fn() + Send + 'static) {
        self.send(Message::OnHeldChange(Box::new(changed)));
    }

    fn send(&self, message: Message) {
        // Only fails if the worker is gone, and then nothing can fire anyway.
        let _ = self.messages.send(message);
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        if let Some(thread) = self.hook_thread.take() {
            // The message queue exists since before `start` returned. Posting
            // can only fail if it is full, or if the thread has ended.
            // SAFETY: no pointers involved.
            while unsafe {
                PostThreadMessageW(self.hook_thread_id, WM_QUIT, WPARAM(0), LPARAM(0)).is_err()
            } && !thread.is_finished()
            {
                thread::sleep(Duration::from_millis(1));
            }
            let _ = thread.join();
        }
        self.send(Message::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run_worker(
    messages: &Receiver<Message>,
    events: &Sender<HotkeyEvent>,
    held: &Mutex<Vec<Key>>,
    held_state: &HeldKeys,
    is_focused: &dyn Fn() -> bool,
) {
    let mut engine = Engine::default();
    let mut input_events = false;
    let mut held_changed: Option<Box<dyn Fn() + Send>> = None;
    let mut out = Vec::new();
    loop {
        // With no key held there is nothing to check, so sleep until needed.
        let message = if engine.held.is_empty() {
            messages.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            messages.recv_timeout(RESYNC)
        };
        let mut changes = Vec::new();
        let mut position = None;
        match message {
            Ok(Message::Key { key, down, cursor }) => {
                position = cursor;
                if down {
                    let stale = engine.resync(&is_physically_down, Some(key));
                    changes.extend(stale.into_iter().map(|k| (k, false)));
                    if engine.key_down(key, Instant::now(), is_focused, &mut out) {
                        changes.push((key, true));
                    }
                } else if engine.key_up(key, &mut out) {
                    changes.push((key, false));
                }
            }
            Ok(Message::ShiftMasked { key, down }) => engine.shift_masked(key, down),
            Ok(Message::SetBindings(bindings)) => engine.set_bindings(bindings),
            Ok(Message::StartCapture) => engine.capture = Some(false),
            Ok(Message::CancelCapture) => engine.capture = None,
            Ok(Message::SetInputEvents(on)) => input_events = on,
            Ok(Message::OnHeldChange(changed)) => held_changed = Some(changed),
            Err(RecvTimeoutError::Timeout) => {
                let stale = engine.resync(&is_physically_down, None);
                changes.extend(stale.into_iter().map(|k| (k, false)));
            }
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return,
        }
        if !changes.is_empty() {
            *held.lock().unwrap_or_else(PoisonError::into_inner) =
                engine.held.iter().copied().collect();
            held_state.set(&engine.held);
            if let Some(changed) = &held_changed {
                changed();
            }
            if input_events {
                let cursor = position.unwrap_or_else(cursor_position);
                out.extend(changes.into_iter().map(|(key, down)| HotkeyEvent::Input {
                    key,
                    down,
                    cursor,
                }));
            }
        }
        for event in out.drain(..) {
            // The receiver may be gone while the app shuts down.
            let _ = events.send(event);
        }
    }
}

/// Of both axes together. A jump to another screen is capped, so that adding
/// up cannot overflow soon.
fn distance(from: (i32, i32), to: (i32, i32)) -> u32 {
    let travel = from.0.abs_diff(to.0).saturating_add(from.1.abs_diff(to.1));
    travel.min(10_000)
}

/// How far the user has just moved the mouse. Nothing if a program did it, such
/// as a macro of this app.
fn user_travel(info: &MSLLHOOKSTRUCT, from: (i32, i32)) -> u32 {
    if info.flags & LLMHF_INJECTED != 0 {
        return 0;
    }
    distance(from, (info.pt.x, info.pt.y))
}

fn cursor_position() -> (i32, i32) {
    let mut point = POINT::default();
    // SAFETY: the pointer is valid. On failure the position stays at 0, 0.
    let _ = unsafe { GetCursorPos(&mut point) };
    (point.x, point.y)
}

fn is_physically_down(key: Key) -> bool {
    // Hooks report buttons after swapping, this call before.
    let key = match key {
        Key::MouseLeft if buttons_swapped() => Key::MouseRight,
        Key::MouseRight if buttons_swapped() => Key::MouseLeft,
        other => other,
    };
    // Windows goes by what the key did when it was pressed.
    let codes = std::iter::once(key.vk()).chain(key.without_num_lock());
    codes
        .into_iter()
        // SAFETY: no pointers involved. The top bit means "down now".
        .any(|vk| unsafe { GetAsyncKeyState(i32::from(vk)) < 0 })
}

thread_local! {
    static TO_WORKER: RefCell<Option<Sender<Message>>> = const { RefCell::new(None) };
}

struct Hook(HHOOK);

impl Hook {
    fn install(
        id: WINDOWS_HOOK_ID,
        name: &'static str,
        callback: HOOKPROC,
    ) -> Result<Self, HotkeyError> {
        // SAFETY: the callbacks below match what these hook types expect.
        unsafe {
            GetModuleHandleW(None)
                .and_then(|module| SetWindowsHookExW(id, callback, Some(module.into()), 0))
                .map(Self)
                .map_err(|e| HotkeyError::Hook(name, e))
        }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: installed by `install` and removed only here.
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// Windows holds up all input until the hooks return, so their thread should
/// not wait behind a busy game.
fn raise_priority() {
    // Without it the hooks work as well, only later under load.
    // SAFETY: the pseudo handle of the calling thread is always valid.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
}

fn run_hooks(to_worker: Sender<Message>, ready: &Sender<Result<u32, HotkeyError>>) {
    TO_WORKER.set(Some(to_worker));
    raise_priority();
    let mut message = MSG::default();
    // SAFETY: `message` is valid for each call. Peeking creates the message
    // queue, which WM_QUIT is posted to.
    let id = unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        GetCurrentThreadId()
    };
    let hooks = Hook::install(WH_KEYBOARD_LL, "keyboard", Some(on_keyboard))
        .and_then(|k| Ok((k, Hook::install(WH_MOUSE_LL, "mouse", Some(on_mouse))?)));
    let _hooks = match hooks {
        Ok(hooks) => hooks,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let _ = ready.send(Ok(id));
    // Windows runs the hooks inside GetMessageW. It returns 0 on WM_QUIT and
    // -1 on an error.
    // SAFETY: as above.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
}

fn pass_on(message: Message) {
    TO_WORKER.with_borrow(|to_worker| {
        if let Some(to_worker) = to_worker {
            let _ = to_worker.send(message);
        }
    });
}

/// What a keyboard event means. `None` if it is to be ignored.
fn keyboard_message(info: &KBDLLHOOKSTRUCT, down: bool) -> Option<Message> {
    if info.flags.contains(LLKHF_INJECTED) || !(1..=0xFE).contains(&info.vkCode) {
        return None;
    }
    let vk = info.vkCode as u16;
    let key = Key::from_event(vk, info.scanCode, info.flags.contains(LLKHF_EXTENDED));
    if [Key::LShift, Key::RShift].contains(&key) && info.scanCode & MADE_UP != 0 {
        return Some(Message::ShiftMasked { key, down });
    }
    Some(Message::Key {
        key,
        down,
        cursor: None,
    })
}

/// What a mouse event means for the buttons. `None` if it is to be ignored.
fn button_message(event: u32, info: &MSLLHOOKSTRUCT) -> Option<Message> {
    if info.flags & LLMHF_INJECTED != 0 {
        return None;
    }
    let side_button = if info.mouseData >> 16 == u32::from(XBUTTON1) {
        Key::MouseX1
    } else {
        Key::MouseX2
    };
    let (key, down) = match event {
        WM_LBUTTONDOWN => (Key::MouseLeft, true),
        WM_LBUTTONUP => (Key::MouseLeft, false),
        WM_RBUTTONDOWN => (Key::MouseRight, true),
        WM_RBUTTONUP => (Key::MouseRight, false),
        WM_MBUTTONDOWN => (Key::MouseMiddle, true),
        WM_MBUTTONUP => (Key::MouseMiddle, false),
        WM_XBUTTONDOWN => (side_button, true),
        WM_XBUTTONUP => (side_button, false),
        _ => return None,
    };
    let cursor = Some((info.pt.x, info.pt.y));
    Some(Message::Key { key, down, cursor })
}

unsafe extern "system" fn on_keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: Windows passes this structure when the code is not negative.
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = !matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP);
        if let Some(message) = keyboard_message(info, down) {
            pass_on(message);
        }
    }
    // SAFETY: passes on exactly what Windows passed in.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: Windows passes this structure when the code is not negative.
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if wparam.0 as u32 == WM_MOUSEMOVE && WATCH_MOUSE.load(Ordering::Relaxed) {
            // The pointer has not moved yet, so this works even if the game
            // keeps it in place.
            let travel = user_travel(info, cursor_position());
            MOUSE_TRAVEL.fetch_add(travel, Ordering::Relaxed);
        }
        if let Some(message) = button_message(wparam.0 as u32, info) {
            pass_on(message);
        }
    }
    // SAFETY: passes on exactly what Windows passed in.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Only the rules are tested here, without hooks or real input.
#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use windows::Win32::System::Threading::GetThreadPriority;

    use super::*;

    struct Test {
        engine: Engine,
        now: Instant,
        focused: Cell<bool>,
        focus_checks: Cell<u32>,
    }

    impl Test {
        fn new(bindings: &[(&str, &[Key], bool)]) -> Self {
            let mut engine = Engine::default();
            engine.set_bindings(
                bindings
                    .iter()
                    .map(|(id, keys, game_focus_only)| Binding {
                        id: (*id).into(),
                        chord: Chord::new(keys.iter().copied()),
                        game_focus_only: *game_focus_only,
                    })
                    .collect(),
            );
            Self {
                engine,
                now: Instant::now(),
                focused: Cell::new(false),
                focus_checks: Cell::new(0),
            }
        }

        fn wait(&mut self, ms: u64) {
            self.now += Duration::from_millis(ms);
        }

        fn down(&mut self, key: Key) -> Vec<HotkeyEvent> {
            let mut out = Vec::new();
            let is_focused = || {
                self.focus_checks.set(self.focus_checks.get() + 1);
                self.focused.get()
            };
            self.engine.key_down(key, self.now, &is_focused, &mut out);
            out
        }

        fn up(&mut self, key: Key) -> Vec<HotkeyEvent> {
            let mut out = Vec::new();
            self.engine.key_up(key, &mut out);
            out
        }
    }

    fn fired(id: &str) -> Vec<HotkeyEvent> {
        vec![HotkeyEvent::Fired(id.into())]
    }

    #[test]
    fn chords_fire_in_any_order_with_extra_keys() {
        let mut t = Test::new(&[("a", &[Key::LControl, Key::F1], false)]);
        assert_eq!(t.down(Key::W), []);
        assert_eq!(t.down(Key::F1), []);
        assert_eq!(t.down(Key::LControl), fired("a"));
        t.up(Key::LControl);
        t.up(Key::F1);
        t.wait(1000);
        assert_eq!(t.down(Key::LControl), []);
        assert_eq!(t.down(Key::F1), fired("a"));
    }

    #[test]
    fn unrelated_keys_do_not_fire_a_held_chord() {
        let mut t = Test::new(&[("a", &[Key::F1], false)]);
        assert_eq!(t.down(Key::F1), fired("a"));
        t.wait(1000);
        assert_eq!(t.down(Key::W), []);
    }

    #[test]
    fn auto_repeat_and_empty_chords_never_fire() {
        let mut t = Test::new(&[("a", &[Key::F1], false), ("empty", &[], false)]);
        assert_eq!(t.down(Key::F1), fired("a"));
        t.wait(1000);
        assert_eq!(t.down(Key::F1), []);
        assert_eq!(t.down(Key::W), []);
    }

    #[test]
    fn debounce_is_per_binding_and_survives_an_update() {
        let mut t = Test::new(&[("a", &[Key::F1], false), ("b", &[Key::F2], false)]);
        assert_eq!(t.down(Key::F1), fired("a"));
        t.up(Key::F1);
        t.wait(100);
        assert_eq!(t.down(Key::F2), fired("b"));
        assert_eq!(t.down(Key::F1), []);
        t.up(Key::F1);
        let bindings = t
            .engine
            .bindings
            .iter()
            .map(|b| b.binding.clone())
            .collect();
        t.engine.set_bindings(bindings);
        t.wait(100);
        assert_eq!(t.down(Key::F1), []);
        t.up(Key::F1);
        t.wait(51);
        assert_eq!(t.down(Key::F1), fired("a"));
    }

    #[test]
    fn focus_only_matters_to_bindings_that_ask_for_it() {
        let mut t = Test::new(&[("game", &[Key::F1], true), ("pause", &[Key::F1], false)]);
        assert_eq!(t.down(Key::W), []);
        assert_eq!(t.focus_checks.get(), 0);
        assert_eq!(t.down(Key::F1), fired("pause"));
        assert_eq!(t.focus_checks.get(), 1);
        t.up(Key::F1);
        // Not firing for lack of focus does not count for the debounce.
        t.focused.set(true);
        t.wait(10);
        assert_eq!(t.down(Key::F1), fired("game"));
    }

    #[test]
    fn plain_modifier_names_mean_either_side() {
        let mut t = Test::new(&[("a", &[Key::Control, Key::C], false)]);
        t.down(Key::RControl);
        assert_eq!(t.down(Key::C), fired("a"));
    }

    #[test]
    fn capture_takes_everything_held_at_the_first_release() {
        let mut t = Test::new(&[("a", &[Key::F1], false)]);
        // Released during the capture, but pressed before it.
        t.down(Key::MouseLeft);
        t.engine.capture = Some(false);
        assert_eq!(t.up(Key::MouseLeft), []);

        assert_eq!(t.down(Key::LShift), []);
        assert_eq!(t.down(Key::F1), []);
        let chord = Chord::new([Key::F1, Key::LShift]);
        assert_eq!(t.up(Key::LShift), [HotkeyEvent::Captured(chord)]);
        assert_eq!(t.up(Key::F1), []);
        assert_eq!(t.down(Key::F1), fired("a"));
    }

    #[test]
    fn capture_ignores_a_plain_left_click_and_ends_on_escape() {
        let mut t = Test::new(&[("esc", &[Key::Escape], false)]);
        t.engine.capture = Some(false);
        t.down(Key::MouseLeft);
        assert_eq!(t.up(Key::MouseLeft), []);
        assert_eq!(t.down(Key::Escape), [HotkeyEvent::CaptureCancelled]);
        assert_eq!(t.up(Key::Escape), []);
        assert_eq!(t.down(Key::Escape), fired("esc"));
    }

    #[test]
    fn resync_forgets_missed_releases() {
        let mut t = Test::new(&[("a", &[Key::LControl, Key::F1], false)]);
        t.down(Key::LControl);
        t.down(Key::W);
        let stale = t.engine.resync(&|k| k == Key::W, Some(Key::F1));
        assert_eq!(stale, [Key::LControl]);
        assert_eq!(t.down(Key::F1), []);
        assert_eq!(t.engine.resync(&|k| k == Key::W, Some(Key::F1)), []);
        assert_eq!(t.engine.held, BTreeSet::from([Key::W, Key::F1]));
    }

    /// Feeds an event as Windows reports it.
    fn event(t: &mut Test, vk: u16, scan: u32, extended: bool, down: bool) -> Vec<HotkeyEvent> {
        let mut info = KBDLLHOOKSTRUCT {
            vkCode: vk.into(),
            scanCode: scan,
            ..Default::default()
        };
        if extended {
            info.flags |= LLKHF_EXTENDED;
        }
        match keyboard_message(&info, down) {
            Some(Message::Key { key, down, .. }) if down => {
                // What Windows says while a numpad key masks Shift.
                t.engine.resync(&|k| k != Key::LShift, Some(key));
                t.down(key)
            }
            Some(Message::Key { key, .. }) => t.up(key),
            Some(Message::ShiftMasked { key, down }) => {
                t.engine.shift_masked(key, down);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    #[test]
    fn numpad_binds_ignore_num_lock_and_the_arrows() {
        let mut t = Test::new(&[
            ("numpad", &[Key::Numpad4], false),
            ("arrow", &[Key::Left], false),
            ("enter", &[Key::Return], false),
            ("numpad enter", &[Key::NumpadEnter], false),
        ]);
        for (vk, scan, extended, id) in [
            (0x64, 0x4B, false, "numpad"),
            (0x25, 0x4B, false, "numpad"),
            (0x25, 0x4B, true, "arrow"),
            (0x0D, 0x1C, false, "enter"),
            (0x0D, 0x1C, true, "numpad enter"),
        ] {
            assert_eq!(event(&mut t, vk, scan, extended, true), fired(id));
            event(&mut t, vk, scan, extended, false);
            t.wait(1000);
        }
        // Num Lock was pressed in between.
        event(&mut t, 0x64, 0x4B, false, true);
        event(&mut t, 0x25, 0x4B, false, false);
        assert!(t.engine.held.is_empty());
    }

    #[test]
    fn shift_with_the_numpad_works_with_num_lock_on() {
        let mut t = Test::new(&[("a", &[Key::LShift, Key::Numpad4], false)]);
        let round = |t: &mut Test| {
            // Windows releases Shift around the numpad key by itself.
            event(t, 0xA0, 0x2A, false, true);
            event(t, 0xA0, 0x22A, false, false);
            let pressed = event(t, 0x25, 0x4B, false, true);
            t.engine.resync(&|k| k != Key::LShift, None);
            assert!(t.engine.held.contains(&Key::LShift));
            let released = event(t, 0x25, 0x4B, false, false);
            event(t, 0xA0, 0x22A, false, true);
            event(t, 0xA0, 0x2A, false, false);
            assert!(t.engine.held.is_empty() && t.engine.masked.is_empty());
            t.wait(1000);
            (pressed, released)
        };
        assert_eq!(round(&mut t).0, fired("a"));
        t.engine.capture = Some(false);
        let chord = Chord::new([Key::LShift, Key::Numpad4]);
        assert_eq!(round(&mut t).1, [HotkeyEvent::Captured(chord)]);
        // Without a numpad key, a missed release of Shift is noticed.
        t.down(Key::LShift);
        t.engine.shift_masked(Key::LShift, false);
        assert_eq!(t.engine.resync(&|_| false, None), [Key::LShift]);
    }

    #[test]
    fn mouse_travel_adds_both_axes() {
        assert_eq!(distance((100, 100), (97, 104)), 7);
        assert_eq!(distance((-5, 0), (-5, 0)), 0);
        assert_eq!(distance((i32::MIN, 0), (i32::MAX, i32::MAX)), 10_000);
    }

    #[test]
    fn mouse_movement_from_programs_does_not_count() {
        let mut info = MSLLHOOKSTRUCT {
            pt: POINT { x: 105, y: 98 },
            ..Default::default()
        };
        assert_eq!(user_travel(&info, (100, 100)), 7);
        info.flags = LLMHF_INJECTED;
        assert_eq!(user_travel(&info, (100, 100)), 0);
    }

    #[test]
    fn input_from_programs_is_ignored() {
        let info = KBDLLHOOKSTRUCT {
            vkCode: 0x70,
            scanCode: 0x3B,
            flags: LLKHF_INJECTED,
            ..Default::default()
        };
        assert!(keyboard_message(&info, true).is_none());
    }

    /// Runs the worker over these messages, and returns which of the keys
    /// asked about were held after each change.
    fn published(messages: Vec<Message>) -> Vec<Vec<Key>> {
        let (send, queue) = unbounded();
        let (events, _events) = unbounded();
        let held = Arc::new(HeldKeys::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (state, record) = (held.clone(), seen.clone());
        send.send(Message::OnHeldChange(Box::new(move || {
            let asked = [Key::W, Key::MouseLeft, Key::NumpadEnter, Key::Return];
            let down = asked.into_iter().filter(|key| state.is_down(*key));
            record.lock().unwrap().push(down.collect());
        })))
        .unwrap();
        for message in messages.into_iter().chain([Message::Stop]) {
            send.send(message).unwrap();
        }
        run_worker(&queue, &events, &Mutex::new(Vec::new()), &held, &|| false);
        let seen = seen.lock().unwrap().clone();
        seen
    }

    #[test]
    fn held_keys_are_published_on_press_and_release() {
        for key in [Key::W, Key::MouseLeft, Key::NumpadEnter] {
            let message = |down| Message::Key {
                key,
                down,
                cursor: Some((0, 0)),
            };
            // The second press is an auto-repeat, which changes nothing.
            let seen = published(vec![message(true), message(true), message(false)]);
            assert_eq!(seen, [vec![key], vec![]]);
        }
    }

    #[test]
    fn several_keys_are_held_at_once() {
        let held = HeldKeys::default();
        let keys = [Key::W, Key::NumpadEnter, Key::from_vk(0xFE)];
        held.set(&BTreeSet::from(keys));
        assert!(keys.into_iter().all(|key| held.is_down(key)));
        assert!(!held.is_down(Key::Return) && !held.is_down(Key::from_code(u16::MAX)));
        held.set(&BTreeSet::new());
        assert!(!keys.into_iter().any(|key| held.is_down(key)));
    }

    #[test]
    fn mouse_buttons_from_programs_are_not_held() {
        let mut info = MSLLHOOKSTRUCT::default();
        let message = button_message(WM_LBUTTONDOWN, &info);
        assert_eq!(published(message.into_iter().collect()), [[Key::MouseLeft]]);
        info.flags = LLMHF_INJECTED;
        assert!(button_message(WM_LBUTTONDOWN, &info).is_none());
    }

    #[test]
    fn the_hook_thread_gets_the_highest_priority() {
        thread::spawn(|| {
            raise_priority();
            // SAFETY: the pseudo handle of the calling thread is always valid.
            let priority = unsafe { GetThreadPriority(GetCurrentThread()) };
            assert_eq!(priority, THREAD_PRIORITY_HIGHEST.0);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn chords_convert_to_and_from_the_model() {
        let chord = Chord::new([Key::LControl, Key::Numpad1, Key::from_vk(0xE3)]);
        let model = limiter_model::Chord::new(chord.names());
        assert_eq!(Chord::from_names(model.keys()), Some(chord.clone()));

        let json = serde_json::to_string(&model).unwrap();
        assert_eq!(serde_json::from_str::<Chord>(&json).unwrap(), chord);
        let json = serde_json::to_string(&chord).unwrap();
        assert_eq!(
            serde_json::from_str::<limiter_model::Chord>(&json).unwrap(),
            model
        );
        assert_eq!(Chord::from_names(["F1", "nonsense"]), None);
    }
}
