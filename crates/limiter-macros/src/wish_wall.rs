//! Wish Wall: shoots a wish into the wall in Last Wish.

use std::time::{Duration, Instant};

use crate::core::Core;
use crate::keys::GameKeys;
use crate::script::{Op, Script};
use crate::types::{after, Action, EndReason, Event, Input, Macro, MouseButton, Status};
use crate::wishes::parts;

/// Symbol positions, in mouse counts at [`BASE_SENSITIVITY`] from the first.
const COLUMNS: [i32; 5] = [0, 250, 515, 770, 1005];
const ROWS: [[i32; 5]; 4] = [
    [0, 0, 0, 0, 20],
    [220, 220, 250, 250, 250],
    [480; 5],
    [720; 5],
];
/// Where to aim between shots.
const REST: (i32, i32) = (515, 310);
const BASE_SENSITIVITY: f64 = 6.0;

const KEY_ESCAPE: Input = Input::Key(0x1B);
/// Shorter runs are not stopped by the hotkey.
const MIN_RUN: Duration = Duration::from_millis(500);
/// Between the hotkey coming up and the first move.
const SETTLE: Duration = Duration::from_millis(150);
/// How long the button is held for a shot, and the reload key. The game may only look
/// once per frame, and would not see them go down and up between two frames.
const HOLD: Duration = Duration::from_millis(35);
/// The player has aimed elsewhere if the mouse moved further than this.
const MAX_MOVED: u32 = 40;
/// The wishes, in the order of the app's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Wish {
    EtherealKey,
    GlitteringKey,
    NumbersOfPower,
    ShuroChi,
    Morgeth,
    Vault,
    Riven,
    HopeForTheFuture,
    Failsafe,
    Drifter,
    Party,
    HeadEffect,
    PetrasRun,
    CorruptedEggs,
}

impl Wish {
    /// All of them.
    pub const ALL: [Wish; 14] = [
        Wish::EtherealKey,
        Wish::GlitteringKey,
        Wish::NumbersOfPower,
        Wish::ShuroChi,
        Wish::Morgeth,
        Wish::Vault,
        Wish::Riven,
        Wish::HopeForTheFuture,
        Wish::Failsafe,
        Wish::Drifter,
        Wish::Party,
        Wish::HeadEffect,
        Wish::PetrasRun,
        Wish::CorruptedEggs,
    ];

    /// Name for the UI.
    pub fn name(self) -> &'static str {
        match self {
            Wish::EtherealKey => "Ethereal Key (once per account)",
            Wish::GlitteringKey => "Glittering Key chest",
            Wish::NumbersOfPower => "Numbers of Power emblem",
            Wish::ShuroChi => "Go to Shuro Chi",
            Wish::Morgeth => "Go to Morgeth",
            Wish::Vault => "Go to the Vault",
            Wish::Riven => "Go to Riven",
            Wish::HopeForTheFuture => "Hope for the Future (song)",
            Wish::Failsafe => "Failsafe voice lines",
            Wish::Drifter => "Drifter voice lines",
            Wish::Party => "Party effect",
            Wish::HeadEffect => "Head effect",
            Wish::PetrasRun => "Petra's Run",
            Wish::CorruptedEggs => "Corrupted Eggs",
        }
    }
}

/// Time per shot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum WishSpeed {
    /// 110 ms.
    Slow,
    /// 100 ms.
    #[default]
    Normal,
    /// 90 ms.
    Fast,
}

impl WishSpeed {
    fn cycle(self) -> Duration {
        Duration::from_millis(match self {
            WishSpeed::Slow => 110,
            WishSpeed::Normal => 100,
            WishSpeed::Fast => 90,
        })
    }

    /// How far the aim has to move against the recoil of a shot.
    fn recoil(self, shot: u32) -> i32 {
        match self {
            WishSpeed::Slow => 4,
            WishSpeed::Normal => 3 + i32::from(shot % 7 < 3),
            WishSpeed::Fast => 2 + i32::from(shot % 7 != 6),
        }
    }
}

/// Wish Wall settings.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WishWallConfig {
    /// The wish. The macro does not start without one.
    pub wish: Option<Wish>,
    /// The mouse sensitivity set in Destiny, 1 to 100. The macro does not start
    /// without it.
    pub sensitivity: Option<f64>,
    /// Time per shot.
    pub speed: WishSpeed,
    /// Step on the plate at the end. Off by default.
    pub step_on: bool,
    /// Destiny's keys. Uses `shoot`, `reload`, `forward` and `back`.
    pub keys: GameKeys,
}

/// The Wish Wall macro. The player stands behind the middle of the plate with
/// Divinity and a blank wall, and aims at the top left symbol.
///
/// It needs [`Event::Input`] (for Escape) and [`Event::MouseMoved`] while it
/// runs.
#[derive(Debug)]
pub struct WishWall {
    core: Core,
    config: WishWallConfig,
    step: Step,
    started: Option<Instant>,
    /// How far the user moved the mouse since the first shot.
    moved: u32,
}

#[derive(Debug)]
enum Step {
    Idle,
    /// Until the hotkey comes up.
    KeyUp,
    Settle(Instant),
    Shoot(Script),
    Plate(Script),
}

/// Turns symbols into mouse movement.
struct Aim {
    sensitivity: f64,
    /// Where the mouse is, in whole counts.
    at: (i32, i32),
}

impl Aim {
    /// Rounds the position rather than the distance, so that rounding errors do
    /// not add up.
    fn to(&mut self, x: i32, y: i32) -> Op {
        #[allow(clippy::cast_possible_truncation)]
        let counts =
            |units: i32| (f64::from(units) * BASE_SENSITIVITY / self.sensitivity).round() as i32;
        let to = (counts(x), counts(y));
        let from = std::mem::replace(&mut self.at, to);
        Op::MoveBy {
            dx: to.0 - from.0,
            dy: to.1 - from.1,
        }
    }
}

impl WishWallConfig {
    /// Everything up to the plate, or what is missing.
    fn shots(&self) -> Result<Script, &'static str> {
        let wish = self.wish.ok_or("Choose a wish first.")?;
        let sensitivity = self
            .sensitivity
            .filter(|value| (1.0..=100.0).contains(value))
            .ok_or("Set your Destiny mouse sensitivity (1 to 100) first.")?;
        let shoot = self.keys.shoot.unwrap_or(Input::Mouse(MouseButton::Left));
        let reload = self.keys.reload.unwrap_or(Input::Key(0x52));
        let wait = |ms| Op::Wait(Duration::from_millis(ms));
        let cycle = self.speed.cycle();
        let reload = [Op::Press(reload), Op::Wait(HOLD), Op::Release(reload)];

        let mut aim = Aim {
            sensitivity,
            at: (0, 0),
        };
        let (mut ops, mut recoil, mut shot) = (Vec::new(), 0, 0);
        // How long the aim rests. The button is down for the first part of the cycle
        // after a shot, and the aim only moves on once it is up.
        let mut rest = cycle;
        for (number, part) in parts(wish).iter().enumerate() {
            if number > 0 {
                ops.extend(reload);
                ops.push(wait(2100));
                rest = cycle;
            }
            for symbol in *part {
                match symbol.checked_sub(1).map(usize::from) {
                    None => {
                        ops.extend([aim.to(REST.0, REST.1 + recoil), Op::Wait(rest)]);
                        rest = cycle;
                        recoil -= i32::from(recoil % 2 == 0);
                    }
                    Some(index) => {
                        let (row, column) = (index / 5, index % 5);
                        let to = aim.to(COLUMNS[column], ROWS[row][column] + recoil);
                        ops.extend([to, Op::Wait(rest), Op::Press(shoot)]);
                        ops.extend([Op::Wait(HOLD), Op::Release(shoot)]);
                        rest = cycle - HOLD;
                        recoil += self.speed.recoil(shot);
                        shot += 1;
                    }
                }
            }
        }
        ops.extend(reload);
        ops.extend([aim.to(REST.0, REST.1 + recoil), Op::Wait(cycle), wait(500)]);
        Ok(Script::new(ops))
    }

    fn step_on(&self) -> Script {
        let forward = self.keys.forward.unwrap_or(Input::Key(0x57));
        let back = self.keys.back.unwrap_or(Input::Key(0x53));
        let wait = |ms| Op::Wait(Duration::from_millis(ms));
        Script::new([
            Op::Press(forward),
            wait(400),
            Op::Release(forward),
            wait(600),
            Op::Press(back),
            wait(450),
            Op::Release(back),
        ])
    }
}

impl WishWall {
    /// Creates an idle macro.
    pub fn new(config: WishWallConfig) -> Self {
        Self {
            core: Core::new(),
            config,
            step: Step::Idle,
            started: None,
            moved: 0,
        }
    }

    /// Replaces the settings. Returns false and changes nothing while running.
    pub fn configure(&mut self, config: WishWallConfig) -> bool {
        if self.core.running() {
            return false;
        }
        self.config = config;
        true
    }

    /// The hotkey went down or up. Down starts the macro, or stops it if it has
    /// been running for at least 500 ms; earlier presses are ignored. After a
    /// start it waits for the key to come up before it does anything in the
    /// game, so always report that too. [`Macro::start`] is for a start without
    /// a key and does not wait.
    pub fn hotkey(&mut self, down: bool, now: Instant) -> Vec<Action> {
        if !down {
            if matches!(self.step, Step::KeyUp) {
                self.step = Step::Settle(after(now, SETTLE));
            }
        } else if !self.core.running() {
            self.begin(Step::KeyUp, now);
        } else if self.started.is_some_and(|start| now >= start + MIN_RUN) {
            self.finish(EndReason::Cancelled, "Wish Wall stopped.");
        }
        self.run(now)
    }

    fn begin(&mut self, step: Step, now: Instant) {
        if let Err(problem) = self.config.shots() {
            self.finish(EndReason::NotConfigured, problem);
        } else if self.core.focused() != Some(true) {
            self.finish(
                EndReason::FocusLost,
                "Wish Wall not run: Destiny is not in front.",
            );
        } else {
            self.started = Some(now);
            self.step = step;
            self.core.begin("Wish Wall: leave the mouse alone");
        }
    }

    fn finish(&mut self, reason: EndReason, text: &str) {
        self.step = Step::Idle;
        self.started = None;
        self.core.end(reason, text);
    }

    fn run(&mut self, now: Instant) -> Vec<Action> {
        loop {
            match &mut self.step {
                Step::Settle(until) if now >= *until => {
                    self.moved = 0;
                    // Checked at the start.
                    self.step = Step::Shoot(self.config.shots().unwrap_or_default());
                }
                Step::Shoot(script) => {
                    if !script.run(&mut self.core, now) {
                        break;
                    }
                    if !self.config.step_on {
                        self.finish(EndReason::Completed, "Wish done. Check it, then step on.");
                    } else if self.moved > MAX_MOVED {
                        self.finish(
                            EndReason::Completed,
                            "Wish done. Not stepping on, because you moved the mouse.",
                        );
                    } else {
                        self.step = Step::Plate(self.config.step_on());
                    }
                }
                Step::Plate(script) => {
                    if !script.run(&mut self.core, now) {
                        break;
                    }
                    self.finish(EndReason::Completed, "Wish done.");
                }
                Step::Idle | Step::KeyUp | Step::Settle(_) => break,
            }
        }
        self.core.take()
    }
}

impl Macro for WishWall {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        if !self.core.running() {
            self.begin(Step::Settle(after(now, SETTLE)), now);
        }
        self.run(now)
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        if self.core.running() {
            self.finish(EndReason::Cancelled, "Wish Wall stopped.");
        }
        self.core.take()
    }

    fn on_event(&mut self, event: &Event, _now: Instant) -> Vec<Action> {
        if self.core.observe(event) {
            self.finish(
                EndReason::FocusLost,
                "Wish Wall stopped: Destiny lost focus.",
            );
        }
        match *event {
            Event::Input {
                input: KEY_ESCAPE,
                down: true,
                ..
            } if self.core.running() => self.finish(EndReason::Cancelled, "Wish Wall stopped."),
            Event::MouseMoved { dx, dy } => {
                let distance = dx.unsigned_abs().saturating_add(dy.unsigned_abs());
                self.moved = self.moved.saturating_add(distance);
            }
            _ => {}
        }
        self.core.take()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        self.run(now)
    }

    fn next_deadline(&self) -> Option<Instant> {
        match &self.step {
            Step::Idle | Step::KeyUp => None,
            Step::Settle(until) => Some(*until),
            Step::Shoot(script) | Step::Plate(script) => script.deadline(),
        }
    }

    fn status(&self) -> Status {
        self.core.status()
    }
}
