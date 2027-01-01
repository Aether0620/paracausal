//! The thread that runs one provider's engine.

use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use limiter_core::{
    Action, Command, Event, PacketOutcome, ProviderEngine, ProviderId, RawPacket, Snapshot,
};

use crate::capture::{time_stamp, Capture, Channel, Driver, Message, Mode};
use crate::divert;
use crate::error::NetError;
use crate::events::Queued;
use crate::health::{Meter, Queue};
use crate::{NetEvent, Notice};

/// Tries to open a handle, and the wait between them. As in the original.
const OPEN_TRIES: u32 = 6;
const OPEN_WAIT: Duration = Duration::from_millis(100);
/// Times a failing handle is replaced before giving up.
const MAX_RESTARTS: u32 = 3;
/// Longest time to wait until a handle that is being closed seems to be empty, and
/// then for the packets that are left in it.
pub(crate) const DRAIN_LIMIT: Duration = Duration::from_secs(2);
/// The same for copies. Packets wait meanwhile, and if some copies are missed,
/// only the numbers suffer. Tests count them, also on a PC that is busy.
const COPIES_LIMIT: Duration = Duration::from_millis(if cfg!(test) { 8000 } else { 500 });
/// How long to go on diverting after the last need.
pub(crate) const QUIET: Duration = Duration::from_secs(5);
/// How often to look whether diverting is still needed.
const RECHECK: Duration = Duration::from_millis(250);
/// Time for the last packets that were sent to get past the handle that watches,
/// before its copies count.
const SETTLE: Duration = Duration::from_millis(1);
/// Longest time to divert ahead of a need.
const MAX_PREPARE: Duration = Duration::from_secs(10 * 60);
/// Shortest time between snapshots while traffic flows.
const SNAPSHOT_GAP: Duration = Duration::from_millis(50);
/// Shortest time between reports of failed sends.
const REPORT_GAP: Duration = Duration::from_secs(1);

/// Everyone who wants events.
#[derive(Default)]
pub(crate) struct Subscribers(Mutex<Vec<Sender<Queued>>>);

impl Subscribers {
    pub fn add(&self, sender: Sender<Queued>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sender);
    }

    fn tell(&self, event: &NetEvent, queue: &Arc<Queue>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|subscriber| subscriber.send((event.clone(), queue.enter())).is_ok());
    }
}

/// What a worker shares with the outside.
#[derive(Clone)]
pub(crate) struct Shared {
    pub provider: ProviderId,
    pub snapshot: Arc<Mutex<Snapshot>>,
    pub subscribers: Arc<Subscribers>,
    pub meter: Arc<Meter>,
}

impl Shared {
    fn tell(&self, notice: Notice) {
        let provider = self.provider;
        let event = NetEvent { provider, notice };
        self.subscribers.tell(&event, &self.meter.events);
    }

    fn publish(&self, snapshot: Snapshot) {
        self.meter.held(snapshot.held);
        *self.snapshot.lock().unwrap_or_else(PoisonError::into_inner) = snapshot;
    }
}

/// Threads that open or close a handle on the side, because that can take a
/// while. Dropping this waits for them, so that no handle outlives the worker.
#[derive(Default)]
struct Helpers(Vec<JoinHandle<()>>);

impl Helpers {
    /// Returns whether the work has begun. Otherwise it is dropped.
    fn run(&mut self, work: impl FnOnce() + Send + 'static) -> bool {
        self.0.retain(|helper| !helper.is_finished());
        let helper = std::thread::Builder::new()
            .name("limiter-helper".into())
            .spawn(work);
        match helper {
            Ok(helper) => {
                self.0.push(helper);
                true
            }
            Err(_) => false,
        }
    }
}

impl Drop for Helpers {
    fn drop(&mut self) {
        for helper in self.0.drain(..) {
            let _ = helper.join();
        }
    }
}

/// Runs a worker until it is told to stop. If it panics, unwinding closes the
/// handle and the rest of the app keeps running. `quiet` is how long to go on
/// diverting after the last need.
pub(crate) fn run(
    driver: Arc<dyn Driver>,
    shared: Shared,
    sender: Sender<Message>,
    messages: Receiver<Message>,
    seed: u64,
    quiet: Duration,
) {
    divert::raise_priority();
    let mut worker = Worker {
        engine: ProviderEngine::with_seed(shared.provider, seed),
        driver,
        shared: shared.clone(),
        sender,
        messages,
        waiting: VecDeque::new(),
        capture: None,
        helpers: Helpers::default(),
        opening: None,
        opening_failed: false,
        copies_from: 0,
        quiet,
        needed_at: Instant::now(),
        prepared_until: None,
        recheck: None,
        captures: 0,
        restarts: 0,
        publish_at: None,
        published: None,
        reported: None,
    };
    let result = std::panic::catch_unwind(AssertUnwindSafe(move || worker.run()));
    if result.is_err() {
        shared.publish(ProviderEngine::new(shared.provider).snapshot());
        shared.meter.mode(None);
        shared.tell(Notice::CaptureStopped);
        shared.tell(Notice::Error(NetError::WorkerCrashed));
    }
}

struct Worker {
    engine: ProviderEngine,
    driver: Arc<dyn Driver>,
    shared: Shared,
    /// For the reader threads.
    sender: Sender<Message>,
    messages: Receiver<Message>,
    /// Messages that arrived while a handle was being closed.
    waiting: VecDeque<Message>,
    capture: Option<Capture>,
    helpers: Helpers,
    /// The capture that a helper opens to go back to watching, and whether it
    /// broke before it was put to use.
    opening: Option<u64>,
    opening_failed: bool,
    /// Copies with an older time stamp were counted when they were diverted.
    copies_from: i64,
    quiet: Duration,
    /// When diverting was last needed.
    needed_at: Instant,
    /// Divert until then, also if nothing needs it.
    prepared_until: Option<Instant>,
    /// While diverting: when to look again whether that is needed.
    recheck: Option<Instant>,
    captures: u64,
    restarts: u32,
    /// The snapshot is out of date and due to be published then.
    publish_at: Option<Instant>,
    published: Option<Instant>,
    reported: Option<Instant>,
}

impl Worker {
    fn run(&mut self) {
        loop {
            self.adjust_capture();
            self.publish_if_due();
            match self.next_message() {
                Some(Message::Packet {
                    capture, mode, raw, ..
                }) => {
                    // Copies from a handle that is not in use yet, or no longer.
                    let stray = self.capture.as_ref().is_none_or(|c| c.id != capture);
                    if mode == Mode::Divert || !stray {
                        self.packet(mode, raw);
                    }
                }
                Some(Message::Command(command)) => self.command(command),
                Some(Message::Prepare(time)) => {
                    let until = Instant::now() + time.min(MAX_PREPARE);
                    self.prepared_until = self.prepared_until.max(Some(until));
                }
                Some(Message::Opened(result)) => self.opened(result),
                Some(Message::ReaderDone { capture, error }) => self.reader_done(capture, error),
                Some(Message::Stop) => {
                    let actions = self.engine.shutdown(Instant::now());
                    self.carry_out(actions, true);
                    self.close_capture();
                    self.shared.publish(self.engine.snapshot());
                    return;
                }
                None => {
                    let actions = self.engine.poll(Instant::now());
                    self.carry_out(actions, true);
                }
            }
        }
    }

    /// The next message, or `None` when the engine, a snapshot or a look at the
    /// capture is due.
    fn next_message(&mut self) -> Option<Message> {
        if let Some(message) = self.waiting.pop_front() {
            return Some(message);
        }
        let due = [self.engine.next_deadline(), self.publish_at, self.recheck]
            .into_iter()
            .flatten()
            .min();
        let Some(due) = due else {
            // `self.sender` keeps the channel open, so this cannot fail.
            return self.messages.recv().ok();
        };
        let wait = due.saturating_duration_since(Instant::now());
        self.messages.recv_timeout(wait).ok()
    }

    /// Shows a packet, or a copy of one, to the engine.
    fn packet(&mut self, mode: Mode, raw: RawPacket) {
        let stamp = time_stamp(&raw.addr);
        if mode == Mode::Watch && stamp < self.copies_from {
            return;
        }
        self.restarts = 0;
        self.shared.meter.packet();
        let actions = self.engine.on_packet(raw, Instant::now());
        if mode == Mode::Watch {
            // The packet itself is long gone, and the engine has nothing else to
            // send, or packets would be diverted.
            self.carry_out(actions, false);
            return;
        }
        let kept = actions.iter().any(|action| {
            matches!(action, Action::Event(Event::Packet { outcome, .. })
                if !matches!(outcome, PacketOutcome::Passed | PacketOutcome::Modified))
        });
        self.carry_out(actions, true);
        if !kept {
            self.measure(stamp);
        }
    }

    /// Notes how long a packet that was just sent has waited.
    fn measure(&self, stamp: i64) {
        let ticks = self.driver.clock().saturating_sub(stamp);
        self.shared.meter.delay(self.driver.time(ticks));
    }

    /// Carries out a command. If it may act on packets, they are diverted first,
    /// so that nothing looks active, and no clock runs, before it can work.
    fn command(&mut self, command: Command) {
        if self.engine.command_needs_divert(command) {
            self.start_diverting();
        }
        if self.engine.needs_divert() {
            self.needed_at = Instant::now();
        }
        let actions = self.engine.command(command, Instant::now());
        self.carry_out(actions, true);
        self.publish_at = Some(Instant::now());
    }

    fn mode(&self) -> Option<Mode> {
        self.capture.as_ref().map(|capture| capture.mode)
    }

    fn is_prepared(&self) -> bool {
        self.prepared_until
            .is_some_and(|until| Instant::now() < until)
    }

    /// Opens, changes or closes the handle to match what the engine needs.
    fn adjust_capture(&mut self) {
        if !self.engine.wants_capture() {
            self.close_capture();
            return;
        }
        match self.mode() {
            None => self.start_capture(),
            Some(Mode::Watch) => {
                if self.is_prepared() && self.divert(1).is_err() {
                    // Nothing depends on it yet. A tick tries again and reports it.
                    self.prepared_until = None;
                }
            }
            Some(Mode::Divert) => self.rest_if_quiet(),
        }
    }

    fn start_capture(&mut self) {
        // If a handle broke while packets are held, the next command could release
        // them, and without a handle they would be lost.
        if self.engine.needs_divert() {
            self.start_diverting();
            return;
        }
        // Take in the commands that are here already, so that one attempt is
        // for all of them. Without a handle no packets can keep this going.
        if self.waiting.is_empty() {
            self.waiting.extend(self.messages.try_recv());
        }
        if !self.waiting.is_empty() {
            return;
        }
        if self.is_prepared() {
            self.start_diverting();
            return;
        }
        // What an earlier handle has sent is counted already.
        self.copies_from = self.driver.clock();
        match self.open_capture(Mode::Watch, OPEN_TRIES) {
            Ok(capture) => {
                self.capture = Some(capture);
                self.shared.meter.mode(Some(Mode::Watch));
                self.shared.tell(Notice::CaptureStarted);
            }
            Err(error) => self.give_up(error),
        }
    }

    fn open_capture(&mut self, mode: Mode, most: u32) -> Result<Capture, NetError> {
        self.captures += 1;
        let mut tries = 1;
        loop {
            let result = Capture::open(
                &*self.driver,
                self.shared.provider.filter(),
                mode,
                self.captures,
                self.sender.clone(),
                Arc::clone(&self.shared.meter.packets_in),
            );
            match result {
                // Only unknown errors may go away by themselves.
                Err(NetError::Os { .. }) if tries < most => {
                    tries += 1;
                    std::thread::sleep(OPEN_WAIT);
                }
                result => return result,
            }
        }
    }

    /// Diverts from here on, or turns everything off if that is not possible.
    fn start_diverting(&mut self) {
        if let Err(error) = self.divert(OPEN_TRIES) {
            self.give_up(error);
        }
    }

    /// Makes packets wait for the engine.
    ///
    /// The new handle comes before the one that watches. So from the moment the
    /// driver has it, packets are only in the new one, and the copies in the old
    /// one are exactly those from before. They are counted first. Nothing may be
    /// sent until the old one is shut, because it would see that too.
    fn divert(&mut self, tries: u32) -> Result<(), NetError> {
        if self.mode() == Some(Mode::Divert) {
            return Ok(());
        }
        let start = Instant::now();
        let new = self.open_capture(Mode::Divert, tries)?;
        match self.capture.replace(new) {
            Some(old) => self.retire(old),
            None => self.shared.tell(Notice::CaptureStarted),
        }
        self.keep_diverting();
        self.shared.meter.mode(Some(Mode::Divert));
        self.shared.meter.switched(start.elapsed());
        Ok(())
    }

    /// Does not think of going back before the quiet time has passed again.
    fn keep_diverting(&mut self) {
        self.needed_at = Instant::now();
        self.recheck = Some(self.needed_at);
    }

    /// How long to go on diverting at least, or `None` if nothing needs it and the
    /// quiet time is over.
    fn divert_for(&mut self, now: Instant) -> Option<Duration> {
        if self.engine.needs_divert() {
            self.needed_at = now;
            return Some(RECHECK);
        }
        let quiet = self.needed_at + self.quiet;
        let until = self.prepared_until.map_or(quiet, |until| until.max(quiet));
        (now < until).then(|| until - now)
    }

    /// Prepares to go back to watching after a quiet time. The handle for it is
    /// opened on the side, so that no packet waits for that.
    fn rest_if_quiet(&mut self) {
        let now = Instant::now();
        if self.recheck.is_none_or(|at| now < at) {
            return;
        }
        if let Some(wait) = self.divert_for(now) {
            self.recheck = Some(now + wait.min(RECHECK));
            return;
        }
        // From here on `opened` decides.
        self.recheck = None;
        if self.opening.is_some() {
            return;
        }
        self.captures += 1;
        let id = self.captures;
        let (driver, sender) = (Arc::clone(&self.driver), self.sender.clone());
        let filter = self.shared.provider.filter();
        let queue = Arc::clone(&self.shared.meter.packets_in);
        self.opening_failed = false;
        let begun = self.helpers.run(move || {
            let capture = Capture::open(&*driver, filter, Mode::Watch, id, sender.clone(), queue);
            // If the worker is gone, this closes it.
            let _ = sender.send(Message::Opened(capture));
        });
        if begun {
            self.opening = Some(id);
        } else {
            self.keep_diverting();
        }
    }

    /// The handle for watching is there. Goes over to it, unless something needs
    /// diverting again. If it could not be opened, diverting goes on.
    ///
    /// It also has copies of what the diverting handle has sent since it was opened.
    /// Those are counted already, so they are told by their time stamps and left
    /// out. What is still left in the diverting handle is sent through the new one,
    /// and a handle does not see what it sends itself.
    fn opened(&mut self, result: Result<Capture, NetError>) {
        self.opening = None;
        let new = match result {
            Ok(new) if !self.opening_failed => new,
            Ok(broken) => {
                self.close_later(broken);
                self.keep_diverting();
                return;
            }
            Err(_) => {
                self.keep_diverting();
                return;
            }
        };
        if self.mode() != Some(Mode::Divert) {
            self.close_later(new);
            return;
        }
        let now = Instant::now();
        if self.divert_for(now).is_some() {
            self.close_later(new);
            self.recheck = Some(now);
            return;
        }
        std::thread::sleep(SETTLE);
        self.copies_from = self.driver.clock();
        if let Some(old) = self.capture.replace(new) {
            self.retire(old);
        }
        self.recheck = None;
        self.shared.meter.mode(Some(Mode::Watch));
    }

    /// Finishes with a handle that was replaced. No packet has to wait until it is
    /// closed.
    fn retire(&mut self, old: Capture) {
        if let Some(channel) = old.channel().cloned() {
            self.empty(old.id, old.mode, &*channel);
        }
        self.close_later(old);
    }

    fn close_later(&mut self, capture: Capture) {
        self.helpers.run(move || drop(capture));
    }

    /// Shuts a handle, and shows the engine what is left in it. Other messages are
    /// kept.
    fn empty(&mut self, id: u64, mode: Mode, channel: &dyn Channel) {
        let time = match mode {
            Mode::Watch => COPIES_LIMIT,
            Mode::Divert => DRAIN_LIMIT,
        };
        let mut limit = Instant::now() + time;
        // Packets go around a diverting handle once it is shut, and would overtake
        // the ones inside. So that is only done when it seems to be empty.
        let mut shut = mode == Mode::Watch;
        if shut {
            channel.stop_receiving();
        }
        let mut earlier = std::mem::take(&mut self.waiting);
        loop {
            let message = if let Some(message) = earlier.pop_front() {
                message
            } else if shut {
                let wait = limit.saturating_duration_since(Instant::now());
                match self.messages.recv_timeout(wait) {
                    Ok(message) => message,
                    Err(_) => break,
                }
            } else {
                let message = self.messages.try_recv().ok();
                if message.is_none() || Instant::now() >= limit {
                    channel.stop_receiving();
                    shut = true;
                    // The reader gets time for the rest, also after a stall.
                    limit = Instant::now() + time;
                }
                let Some(message) = message else { continue };
                message
            };
            match message {
                Message::Packet { capture, raw, .. } if capture == id => {
                    self.packet(mode, raw);
                }
                Message::ReaderDone { capture, .. } if capture == id => break,
                message => self.waiting.push_back(message),
            }
        }
        self.waiting.append(&mut earlier);
    }

    /// Turns everything off, so that nothing looks active that is not.
    fn give_up(&mut self, error: NetError) {
        self.shared.tell(Notice::Error(error));
        let actions = self.engine.shutdown(Instant::now());
        self.carry_out(actions, true);
        self.publish_at = Some(Instant::now());
    }

    /// Closes the handle after passing on the packets still queued in it.
    fn close_capture(&mut self) {
        let Some(old) = &self.capture else {
            return;
        };
        let (id, mode) = (old.id, old.mode);
        // It stays in place, because what the engine sends goes through it.
        if let Some(channel) = old.channel().cloned() {
            self.empty(id, mode, &*channel);
        }
        self.capture = None;
        self.stopped();
    }

    /// Replaces a handle that stopped working. Held packets stay in the engine
    /// and go out through the next one.
    fn reader_done(&mut self, id: u64, error: Option<u32>) {
        if self.opening == Some(id) {
            self.opening_failed = true;
            return;
        }
        if self.capture.as_ref().is_none_or(|capture| capture.id != id) {
            return;
        }
        self.capture = None;
        self.stopped();
        let error = NetError::Os {
            call: "WinDivertRecv",
            code: error.unwrap_or(0),
        };
        self.restarts += 1;
        if self.restarts > MAX_RESTARTS {
            self.restarts = 0;
            self.give_up(error);
        } else {
            self.shared.tell(Notice::Error(error));
        }
    }

    fn stopped(&mut self) {
        self.recheck = None;
        self.shared.meter.mode(None);
        self.shared.tell(Notice::CaptureStopped);
    }

    /// Carries out what the engine says, in order. Without `send` it only passes
    /// on the events.
    fn carry_out(&mut self, actions: Vec<Action>, send: bool) {
        let channel = self.capture.as_ref().and_then(Capture::channel).cloned();
        // Without a handle there is no way to send.
        let channel = channel.as_deref().filter(|_| send);
        for action in actions {
            match action {
                Action::Send(mut packet) => {
                    let Some(channel) = channel else {
                        continue;
                    };
                    let raw = &mut packet.raw;
                    if packet.recalculate {
                        channel.calculate_checksums(&mut raw.data, &mut raw.addr);
                    }
                    if let Err(code) = channel.send(&raw.data, &raw.addr) {
                        self.report_send(code);
                    }
                }
                Action::Event(event) => self.shared.tell(Notice::Engine(event)),
            }
        }
        if self.publish_at.is_none() {
            let now = Instant::now();
            let due = self.published.map_or(now, |last| last + SNAPSHOT_GAP);
            self.publish_at = Some(due.max(now));
        }
    }

    fn report_send(&mut self, code: u32) {
        let now = Instant::now();
        if self.reported.is_none_or(|last| now - last > REPORT_GAP) {
            self.reported = Some(now);
            self.shared.tell(Notice::Error(NetError::Os {
                call: "WinDivertSend",
                code,
            }));
        }
    }

    fn publish_if_due(&mut self) {
        let now = Instant::now();
        if self.publish_at.is_some_and(|at| now >= at) {
            self.publish_at = None;
            self.published = Some(now);
            self.shared.publish(self.engine.snapshot());
        }
    }
}
