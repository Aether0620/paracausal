//! All macros and timers, with their settings.

use std::time::{Duration, Instant};

use limiter_core::ProviderId;
use limiter_macros::{
    ActivityTimer, Capture, CaptureConfig, CaptureRequest, CaptureTarget, Damage75, DialogueSkip,
    FirstInputState, FirstInputTimer, FoundSlots, GroundSkate, LoadManipulation, Macro, RunState,
    RunTimer, SlotFinder, SmoothRelease, SwapMacro, SwapProfile, Throttle, WishWall,
};
use limiter_model::{Settings, SwapProfileId, TimerState};

use crate::configure::{self, Found};
use crate::map::MacroId;
use crate::quick_open::{QuickOpen, QuickOpenConfig};
use crate::world::Bests;

pub struct Macros {
    pub swap: SwapMacro,
    pub load: LoadManipulation,
    pub smooth_release: SmoothRelease,
    pub dialogue: DialogueSkip,
    pub ground_skate: GroundSkate,
    pub wish_wall: WishWall,
    pub damage_75: Damage75,
    pub slot_finder: SlotFinder,
    pub throttle: Throttle,
    pub quick_open: QuickOpen,
    pub capture: Capture,
    pub activity: ActivityTimer,
    pub run: RunTimer,
    pub first_input: FirstInputTimer,
    /// What `first_input` was made with.
    first_input_config: limiter_macros::FirstInputConfig,
    /// Whether `run` starts by itself.
    run_auto: bool,
}

fn quick_open_config(settings: &Settings) -> QuickOpenConfig {
    let s = &settings.swaps.quick_open;
    QuickOpenConfig {
        enabled: s.enabled,
        inventory_key: configure::inventory_key(settings),
        loadout_key: configure::loadout_key(settings),
        delay: Duration::from_millis(s.delay_ms.into()),
    }
}

impl Macros {
    pub fn new(settings: &Settings, bests: Bests) -> Self {
        let first_input_config = configure::first_input(settings);
        let skip = configure::swap(settings, SwapProfileId::Skip);
        let run_auto = settings.overlay.run_timer.enabled;
        let found = Found::default();
        Self {
            swap: SwapMacro::new(SwapProfile::default()),
            load: LoadManipulation::new(configure::load(settings)),
            smooth_release: SmoothRelease::new(configure::smooth_release(settings)),
            dialogue: DialogueSkip::new(configure::dialogue(settings), skip),
            ground_skate: GroundSkate::new(configure::ground_skate(settings, &found)),
            wish_wall: WishWall::new(configure::wish_wall(settings, &found)),
            damage_75: Damage75::new(configure::damage_75(settings, &found)),
            slot_finder: SlotFinder::new(configure::menu(settings)),
            throttle: Throttle::new(),
            quick_open: QuickOpen::new(quick_open_config(settings)),
            capture: Capture::new(
                CaptureRequest::One(CaptureTarget::WatchPoint),
                CaptureConfig::default(),
            ),
            activity: ActivityTimer::new(),
            run: RunTimer::new(run_auto, bests),
            first_input: FirstInputTimer::new(first_input_config.clone()),
            first_input_config,
            run_auto,
        }
    }

    pub fn get(&self, id: MacroId) -> &dyn Macro {
        match id {
            MacroId::Swap => &self.swap,
            MacroId::Load => &self.load,
            MacroId::SmoothRelease => &self.smooth_release,
            MacroId::Dialogue => &self.dialogue,
            MacroId::GroundSkate => &self.ground_skate,
            MacroId::WishWall => &self.wish_wall,
            MacroId::Damage75 => &self.damage_75,
            MacroId::SlotFinder => &self.slot_finder,
            MacroId::Throttle => &self.throttle,
            MacroId::QuickOpen => &self.quick_open,
            MacroId::Capture => &self.capture,
            MacroId::Activity => &self.activity,
            MacroId::Run => &self.run,
            MacroId::FirstInput => &self.first_input,
        }
    }

    pub fn get_mut(&mut self, id: MacroId) -> &mut dyn Macro {
        match id {
            MacroId::Swap => &mut self.swap,
            MacroId::Load => &mut self.load,
            MacroId::SmoothRelease => &mut self.smooth_release,
            MacroId::Dialogue => &mut self.dialogue,
            MacroId::GroundSkate => &mut self.ground_skate,
            MacroId::WishWall => &mut self.wish_wall,
            MacroId::Damage75 => &mut self.damage_75,
            MacroId::SlotFinder => &mut self.slot_finder,
            MacroId::Throttle => &mut self.throttle,
            MacroId::QuickOpen => &mut self.quick_open,
            MacroId::Capture => &mut self.capture,
            MacroId::Activity => &mut self.activity,
            MacroId::Run => &mut self.run,
            MacroId::FirstInput => &mut self.first_input,
        }
    }

    pub fn running(&self, id: MacroId) -> bool {
        self.get(id).status().state == RunState::Running
    }

    /// Whose switches a macro can turn on once it has started. Smooth release does
    /// that only in the moment it starts, so the controller prepares it earlier.
    pub fn ticks(&self, id: MacroId) -> Vec<ProviderId> {
        match id {
            MacroId::Swap => {
                let ports = self.swap.profile().ports;
                let p3074 = ports.up_3074 || ports.down_3074;
                let p27k = ports.up_27k || ports.down_27k;
                let p3074 = p3074.then_some(ProviderId::Xbox3074);
                let p27k = p27k.then_some(ProviderId::Players27k);
                p3074.into_iter().chain(p27k).collect()
            }
            MacroId::Load => vec![ProviderId::Tcp30k],
            MacroId::Damage75 => vec![ProviderId::Tcp7500, ProviderId::Xbox3074],
            // The swap of Dialogue Skip never holds ports.
            MacroId::Dialogue
            | MacroId::SmoothRelease
            | MacroId::GroundSkate
            | MacroId::WishWall
            | MacroId::SlotFinder
            | MacroId::Throttle
            | MacroId::QuickOpen
            | MacroId::Capture
            | MacroId::Activity
            | MacroId::Run
            | MacroId::FirstInput => Vec::new(),
        }
    }

    /// Hands out the settings. False if a macro is busy: then call this again
    /// once it has ended. The swap macro gets its profile when it starts.
    pub fn configure(&mut self, settings: &Settings, found: &Found) -> bool {
        let skip = configure::swap(settings, SwapProfileId::Skip);
        self.quick_open.configure(quick_open_config(settings));
        let first_input = configure::first_input(settings);
        let first_input_done = if self.first_input_config == first_input {
            true
        } else if self.first_input.state() == FirstInputState::Off {
            self.first_input = FirstInputTimer::new(first_input.clone());
            self.first_input_config = first_input;
            true
        } else {
            false
        };
        // All of them, so no `&&`.
        [
            self.load.configure(configure::load(settings)),
            self.dialogue.configure(configure::dialogue(settings), skip),
            self.smooth_release
                .configure(configure::smooth_release(settings)),
            self.ground_skate
                .configure(configure::ground_skate(settings, found)),
            self.wish_wall
                .configure(configure::wish_wall(settings, found)),
            self.damage_75
                .configure(configure::damage_75(settings, found)),
            self.slot_finder.set_menu(configure::menu(settings)),
            first_input_done,
        ]
        .iter()
        .all(|done| *done)
    }

    /// Loadout slots that a swap or a test found, once it has ended.
    pub fn take_found_slots(&mut self) -> Option<FoundSlots> {
        let running = [MacroId::Swap, MacroId::Dialogue, MacroId::SlotFinder];
        if running.into_iter().any(|id| self.running(id)) {
            return None;
        }
        let swap = self.swap.take_found();
        let swap = swap.or_else(|| self.dialogue.take_found());
        swap.or_else(|| self.slot_finder.take_found())
    }

    /// A fresh capture. An old one can still think that a key is held, because
    /// input events stop when it ends.
    pub fn renew_capture(&mut self, request: CaptureRequest) {
        self.capture = Capture::new(request, CaptureConfig::default());
    }

    /// The same for the first input timer.
    pub fn renew_first_input(&mut self) {
        self.first_input = FirstInputTimer::new(self.first_input_config.clone());
    }

    /// Turns the run timer on or off. Forgets an unfinished run.
    pub fn set_run_timer(&mut self, on: bool) {
        if self.run_auto != on {
            self.run_auto = on;
            self.run = RunTimer::new(on, self.run.bests().clone());
        }
    }

    pub fn clear_bests(&mut self) {
        self.run = RunTimer::new(self.run_auto, Bests::new());
    }

    /// A run does not know its activity, so all count as the same one.
    pub fn best(&self) -> Option<Duration> {
        self.run.bests().values().min().copied()
    }

    pub fn activity_state(&self, now: Instant) -> TimerState {
        let running = self.running(MacroId::Activity);
        timer(self.activity.elapsed(now), running, now)
    }

    pub fn run_state(&self, now: Instant) -> TimerState {
        let running = self.running(MacroId::Run);
        timer(self.run.elapsed(now), running, now)
    }

    pub fn first_input_state(&self, now: Instant) -> TimerState {
        let state = self.first_input.state();
        let running = state == FirstInputState::Running;
        TimerState {
            armed: state == FirstInputState::Armed,
            ..timer(self.first_input.elapsed(now), running, now)
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        let all = MacroId::ALL.into_iter();
        all.filter_map(|id| self.get(id).next_deadline()).min()
    }

    /// Whether a macro needs to see keys and mouse buttons.
    pub fn needs_input(&self) -> bool {
        self.quick_open.enabled()
            || self.first_input.state() == FirstInputState::Armed
            || self.running(MacroId::WishWall)
            || self.running(MacroId::SlotFinder)
            || self.running(MacroId::Capture)
    }

    /// Whether a macro has to know when the user moves the mouse.
    pub fn needs_mouse(&self) -> bool {
        self.running(MacroId::WishWall)
    }

    /// Whether a macro looks at packets.
    pub fn needs_packets(&self) -> bool {
        self.running(MacroId::Swap) || self.running(MacroId::Dialogue)
    }

    /// Whether waits have to be accurate to the millisecond.
    pub fn needs_precision(&self) -> bool {
        use MacroId::{Damage75, GroundSkate, QuickOpen, SlotFinder, SmoothRelease, WishWall};
        let timed = [
            SmoothRelease,
            GroundSkate,
            WishWall,
            Damage75,
            SlotFinder,
            QuickOpen,
        ];
        self.needs_packets()
            || timed.into_iter().any(|id| self.running(id))
            // After its end it still has to let go of the inventory key.
            || self.damage_75.next_deadline().is_some()
    }
}

fn timer(elapsed: Duration, running: bool, now: Instant) -> TimerState {
    // As a start time, so that the snapshot stays the same while it runs.
    match now.checked_sub(elapsed).filter(|_| running) {
        Some(since) => TimerState {
            running_since: Some(since),
            ..TimerState::default()
        },
        None => TimerState {
            accumulated: elapsed,
            ..TimerState::default()
        },
    }
}
