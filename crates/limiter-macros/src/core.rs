//! Bookkeeping shared by all macros: queued actions and what must be undone.

use std::collections::BTreeMap;

use crate::grid::{SlotSearch, Work};
use crate::guns::GunSearch;
use crate::image::ImageArea;
use crate::types::{Action, EndReason, Event, Input, Module, RunState, SampleArea, Status};

/// Queues actions and remembers which ones need undoing.
#[derive(Debug)]
pub(crate) struct Core {
    actions: Vec<Action>,
    held: Vec<Input>,
    suspended: bool,
    known: BTreeMap<Module, bool>,
    /// Modules this macro switched, with the state to go back to.
    changed: BTreeMap<Module, bool>,
    focused: Option<bool>,
    state: RunState,
    text: String,
    next_sample: u64,
    /// Samples below this id are stale.
    oldest_sample: u64,
}

impl Core {
    pub fn new() -> Self {
        Self::with_first_sample(1)
    }

    /// For a macro nested in another, so their sample ids cannot collide.
    pub fn with_first_sample(first: u64) -> Self {
        Self {
            actions: Vec::new(),
            held: Vec::new(),
            suspended: false,
            known: BTreeMap::new(),
            changed: BTreeMap::new(),
            focused: None,
            state: RunState::Idle,
            text: String::new(),
            next_sample: first,
            oldest_sample: first,
        }
    }

    pub fn take(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }

    pub fn push(&mut self, action: Action) {
        self.actions.push(action);
    }

    pub fn running(&self) -> bool {
        self.state == RunState::Running
    }

    pub fn focused(&self) -> Option<bool> {
        self.focused
    }

    pub fn status(&self) -> Status {
        Status {
            state: self.state,
            text: self.text.clone(),
        }
    }

    /// Updates the text without telling the app.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
    }

    /// Updates the text and shows it if it changed.
    pub fn say(&mut self, text: impl Into<String>) {
        let text = text.into();
        if text != self.text {
            self.text.clone_from(&text);
            self.push(Action::Status(text));
        }
    }

    pub fn begin(&mut self, text: impl Into<String>) {
        self.state = RunState::Running;
        self.oldest_sample = self.next_sample;
        self.say(text);
    }

    /// Records focus and module changes. Returns true if a running macro just
    /// lost game focus. A macro started while the game was known to be in the
    /// background has no focus to lose.
    pub fn observe(&mut self, event: &Event) -> bool {
        match *event {
            Event::Focus(focused) => {
                let before = self.focused.replace(focused);
                self.running() && !focused && before != Some(false)
            }
            Event::Module { module, on } => {
                if self.module(module) != on {
                    // Someone else took this module over.
                    self.changed.remove(&module);
                }
                self.known.insert(module, on);
                false
            }
            _ => false,
        }
    }

    pub fn module(&self, module: Module) -> bool {
        self.known
            .get(&module)
            .copied()
            .unwrap_or(matches!(module, Module::Buffering(_)))
    }

    /// Whether this macro has the module switched away from where it was.
    pub fn owns(&self, module: Module) -> bool {
        self.changed.contains_key(&module)
    }

    pub fn set_module(&mut self, module: Module, on: bool) {
        let before = self.module(module);
        if before == on {
            return;
        }
        self.push(Action::SetModule { module, on });
        self.known.insert(module, on);
        if self.changed.get(&module) == Some(&on) {
            self.changed.remove(&module);
        } else {
            self.changed.insert(module, before);
        }
    }

    /// Switches a module and leaves it that way when the macro ends.
    pub fn set_module_for_good(&mut self, module: Module, on: bool) {
        self.set_module(module, on);
        self.changed.remove(&module);
    }

    /// Puts a module back, if this macro changed it.
    pub fn restore(&mut self, module: Module) {
        if let Some(&before) = self.changed.get(&module) {
            self.set_module(module, before);
        }
    }

    pub fn press(&mut self, input: Input) {
        if !self.held.contains(&input) {
            self.held.push(input);
            self.push(Action::Press(input));
        }
    }

    /// Presses it unless the user holds it.
    pub fn press_if_up(&mut self, input: Input) {
        if !self.held.contains(&input) {
            self.held.push(input);
            self.push(Action::PressIfUp(input));
        }
    }

    pub fn release(&mut self, input: Input) {
        if let Some(index) = self.held.iter().position(|held| *held == input) {
            self.held.remove(index);
            self.push(Action::Release(input));
        }
    }

    pub fn suspend(&mut self) {
        if !self.suspended {
            self.suspended = true;
            self.push(Action::SuspendGame);
        }
    }

    pub fn resume(&mut self) {
        if self.suspended {
            self.suspended = false;
            self.push(Action::ResumeGame);
        }
    }

    /// The id that the next sample will have.
    pub fn next_sample(&self) -> u64 {
        self.next_sample
    }

    /// Asks for a sample and returns its id.
    pub fn request_sample(&mut self, area: SampleArea) -> u64 {
        let id = self.next_sample;
        self.next_sample += 1;
        self.push(Action::RequestSample { id, area });
        id
    }

    /// Asks for a picture and returns its id.
    pub fn request_image(&mut self, area: ImageArea) -> u64 {
        let id = self.next_sample;
        self.next_sample += 1;
        self.push(Action::RequestImage { id, area });
        id
    }

    /// Asks for a search and returns its id.
    pub fn search_image(&mut self, search: GunSearch) -> u64 {
        let id = self.next_sample;
        self.next_sample += 1;
        self.push(Action::SearchImage { id, search });
        id
    }

    /// Asks for work on pictures of the loadout page and returns its id.
    pub fn search_slots(&mut self, work: Work) -> u64 {
        let id = self.next_sample;
        self.next_sample += 1;
        let search = SlotSearch(work);
        self.push(Action::SearchSlots { id, search });
        id
    }

    /// Accepts a sample from this run unless a newer one already arrived.
    pub fn accept_sample(&mut self, id: u64) -> bool {
        if id < self.oldest_sample || id >= self.next_sample {
            return false;
        }
        self.oldest_sample = id + 1;
        true
    }

    /// Ends the run and undoes everything. The game resumes first so that it
    /// sees the key releases.
    pub fn end(&mut self, reason: EndReason, text: impl Into<String>) {
        self.resume();
        while let Some(input) = self.held.pop() {
            self.push(Action::Release(input));
        }
        let changed: Vec<Module> = self.changed.keys().copied().collect();
        for module in changed {
            self.restore(module);
        }
        self.state = RunState::Ended(reason);
        // Also if it is the same as last time: this is a new try.
        self.text = text.into();
        self.push(Action::Status(self.text.clone()));
    }
}
