//! Quick Open: after the user opens the inventory, goes on to the loadouts.
//!
//! It only sees the inventory key, so it cannot tell opening from closing.
//! Pressing the key again before the menu keys are sent calls them off.

use std::time::{Duration, Instant};

use limiter_macros::{Action, EndReason, Event, Input, Macro, MenuTiming, RunState, Status};

/// Quick Open settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuickOpenConfig {
    pub enabled: bool,
    /// The user's inventory key.
    pub inventory_key: Input,
    pub loadout_key: Input,
    /// Wait between the two.
    pub delay: Duration,
}

/// Runs by itself on each press of the inventory key.
#[derive(Debug)]
pub struct QuickOpen {
    config: QuickOpenConfig,
    focused: bool,
    /// Key presses left, and when the next one is due.
    next: Option<(u8, Instant)>,
}

impl QuickOpen {
    pub fn new(config: QuickOpenConfig) -> Self {
        Self {
            config,
            focused: false,
            next: None,
        }
    }

    /// Holds nothing down between calls, so this is fine at any time.
    pub fn configure(&mut self, config: QuickOpenConfig) {
        if self.config != config {
            self.config = config;
            self.next = None;
        }
    }

    pub fn enabled(&self) -> bool {
        self.config.enabled
    }
}

impl Macro for QuickOpen {
    fn start(&mut self, now: Instant) -> Vec<Action> {
        let presses = MenuTiming::default().loadout_presses;
        self.next = Some((presses, now + self.config.delay));
        Vec::new()
    }

    fn cancel(&mut self, _now: Instant) -> Vec<Action> {
        self.next = None;
        Vec::new()
    }

    fn on_event(&mut self, event: &Event, now: Instant) -> Vec<Action> {
        match *event {
            Event::Focus(focused) => {
                self.focused = focused;
                if !focused {
                    self.next = None;
                }
            }
            Event::Input {
                input, down: true, ..
            } if input == self.config.inventory_key && self.config.enabled && self.focused => {
                if self.next.is_some() {
                    self.next = None;
                } else {
                    return self.start(now);
                }
            }
            _ => {}
        }
        Vec::new()
    }

    fn poll(&mut self, now: Instant) -> Vec<Action> {
        match self.next {
            Some((left, at)) if now >= at => {
                let gap = MenuTiming::default().loadout_key_gap;
                self.next = (left > 1).then(|| (left - 1, now + gap));
                let key = self.config.loadout_key;
                vec![Action::Press(key), Action::Release(key)]
            }
            _ => Vec::new(),
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.next.map(|(_, at)| at)
    }

    fn status(&self) -> Status {
        Status {
            state: if self.next.is_some() {
                RunState::Running
            } else {
                RunState::Ended(EndReason::Completed)
            },
            text: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use limiter_macros::Point;

    const INVENTORY: Input = Input::Key(0x70);
    const LOADOUTS: Input = Input::Key(0x25);

    fn press(input: Input) -> Event {
        Event::Input {
            input,
            down: true,
            cursor: Point { x: 0, y: 0 },
        }
    }

    fn quick_open(enabled: bool) -> QuickOpen {
        QuickOpen::new(QuickOpenConfig {
            enabled,
            inventory_key: INVENTORY,
            loadout_key: LOADOUTS,
            delay: Duration::from_millis(500),
        })
    }

    #[test]
    fn presses_the_loadout_key_after_the_delay() {
        let now = Instant::now();
        let mut open = quick_open(true);
        open.on_event(&press(INVENTORY), now);
        assert_eq!(open.next_deadline(), None, "the game is not in front");

        open.on_event(&Event::Focus(true), now);
        open.on_event(&press(LOADOUTS), now);
        assert_eq!(open.next_deadline(), None);
        open.on_event(&press(INVENTORY), now);
        assert!(open.poll(now + Duration::from_millis(499)).is_empty());
        let mut presses = 0;
        while let Some(at) = open.next_deadline() {
            assert_eq!(
                open.poll(at),
                [Action::Press(LOADOUTS), Action::Release(LOADOUTS)]
            );
            presses += 1;
        }
        assert_eq!(presses, 5);
    }

    #[test]
    fn stops_when_called_off() {
        let now = Instant::now();
        let mut open = quick_open(true);
        open.on_event(&Event::Focus(true), now);
        for stop in [press(INVENTORY), Event::Focus(false)] {
            open.on_event(&Event::Focus(true), now);
            open.on_event(&press(INVENTORY), now);
            assert!(open.next_deadline().is_some());
            open.on_event(&stop, now);
            assert_eq!(open.next_deadline(), None);
        }
        let mut off = quick_open(false);
        off.on_event(&Event::Focus(true), now);
        off.on_event(&press(INVENTORY), now);
        assert_eq!(off.next_deadline(), None);
    }
}
