//! A list of inputs and waits, carried out one after the other.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::core::Core;
use crate::types::{after, Action, Input};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Wait(Duration),
    /// Down and up at once, unless the user holds it.
    Tap(Input),
    Press(Input),
    Release(Input),
    MoveBy {
        dx: i32,
        dy: i32,
    },
}

#[derive(Debug, Default)]
pub(crate) struct Script {
    ops: VecDeque<Op>,
    /// End of the current wait.
    until: Option<Instant>,
}

impl Script {
    pub fn new(ops: impl IntoIterator<Item = Op>) -> Self {
        Self {
            ops: ops.into_iter().collect(),
            until: None,
        }
    }

    /// Does everything up to the next wait. True once nothing is left.
    pub fn run(&mut self, core: &mut Core, now: Instant) -> bool {
        loop {
            if self.until.is_some_and(|until| now < until) {
                return false;
            }
            self.until = None;
            match self.ops.pop_front() {
                None => return true,
                Some(Op::Wait(time)) => self.until = Some(after(now, time)),
                Some(Op::Tap(input)) => {
                    core.press_if_up(input);
                    core.release(input);
                }
                Some(Op::Press(input)) => core.press_if_up(input),
                Some(Op::Release(input)) => core.release(input),
                Some(Op::MoveBy { dx: 0, dy: 0 }) => {}
                Some(Op::MoveBy { dx, dy }) => core.push(Action::MoveMouseBy { dx, dy }),
            }
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.until
    }
}
