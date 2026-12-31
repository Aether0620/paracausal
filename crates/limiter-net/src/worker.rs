//! The thread that runs one provider's engine.

use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use limiter_core::{Action, ProviderEngine, ProviderId, Snapshot};

use crate::capture::{Capture, Driver, Message};
use crate::error::NetError;
use crate::{NetEvent, Notice};

/// Tries to open a handle, and the wait between them. As in the original.
const OPEN_TRIES: u32 = 6;
const OPEN_WAIT: Duration = Duration::from_millis(100);
/// Times a failing handle is replaced before giving up.
const MAX_RESTARTS: u32 = 3;
/// Longest wait for the packets left in a handle that is being closed.
const DRAIN_LIMIT: Duration = Duration::from_secs(2);
/// Shortest time between snapshots while traffic flows.
const SNAPSHOT_GAP: Duration = Duration::from_millis(50);
/// Shortest time between reports of failed sends.
const REPORT_GAP: Duration = Duration::from_secs(1);

/// Everyone who wants events.
#[derive(Default)]
pub(crate) struct Subscribers(Mutex<Vec<Sender<NetEvent>>>);

impl Subscribers {
    pub fn add(&self, sender: Sender<NetEvent>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sender);
    }

    fn tell(&self, event: &NetEvent) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|subscriber| subscriber.send(event.clone()).is_ok());
    }
}

/// What a worker shares with the outside.
#[derive(Clone)]
pub(crate) struct Shared {
    pub provider: ProviderId,
    pub snapshot: Arc<Mutex<Snapshot>>,
    pub subscribers: Arc<Subscribers>,
}

impl Shared {
    fn tell(&self, notice: Notice) {
        self.subscribers.tell(&NetEvent {
            provider: self.provider,
            notice,
        });
    }

    fn publish(&self, snapshot: Snapshot) {
        *self.snapshot.lock().unwrap_or_else(PoisonError::into_inner) = snapshot;
    }
}

/// Runs a worker until it is told to stop. If it panics, unwinding closes the
/// handle and the rest of the app keeps running.
pub(crate) fn run(
    driver: Arc<dyn Driver>,
    shared: Shared,
    sender: Sender<Message>,
    messages: Receiver<Message>,
    seed: u64,
) {
    let mut worker = Worker {
        engine: ProviderEngine::with_seed(shared.provider, seed),
        driver,
        shared: shared.clone(),
        sender,
        messages,
        waiting: VecDeque::new(),
        capture: None,
        captures: 0,
        restarts: 0,
        publish_at: None,
        published: None,
        reported: None,
    };
    let result = std::panic::catch_unwind(AssertUnwindSafe(move || worker.run()));
    if result.is_err() {
        shared.publish(ProviderEngine::new(shared.provider).snapshot());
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
                Some(Message::Packet(raw)) => {
                    self.restarts = 0;
                    let actions = self.engine.on_packet(raw, Instant::now());
                    self.carry_out(actions);
                }
                Some(Message::Command(command)) => {
                    let actions = self.engine.command(command, Instant::now());
                    self.carry_out(actions);
                    self.publish_at = Some(Instant::now());
                }
                Some(Message::ReaderDone { capture, error }) => self.reader_done(capture, error),
                Some(Message::Stop) => {
                    let actions = self.engine.shutdown(Instant::now());
                    self.carry_out(actions);
                    self.close_capture();
                    self.shared.publish(self.engine.snapshot());
                    return;
                }
                None => {
                    let actions = self.engine.poll(Instant::now());
                    self.carry_out(actions);
                }
            }
        }
    }

    /// The next message, or `None` when the engine or a snapshot is due.
    fn next_message(&mut self) -> Option<Message> {
        if let Some(message) = self.waiting.pop_front() {
            return Some(message);
        }
        let due = [self.engine.next_deadline(), self.publish_at]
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

    /// Opens or closes the handle to match what the engine needs.
    fn adjust_capture(&mut self) {
        if self.engine.wants_capture() == self.capture.is_some() {
            return;
        }
        if self.capture.is_some() {
            self.close_capture();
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
        match self.open_capture() {
            Ok(capture) => {
                self.capture = Some(capture);
                self.shared.tell(Notice::CaptureStarted);
            }
            Err(error) => self.give_up(error),
        }
    }

    fn open_capture(&mut self) -> Result<Capture, NetError> {
        self.captures += 1;
        let mut tries = 1;
        loop {
            let result = Capture::open(
                &*self.driver,
                self.shared.provider.filter(),
                self.captures,
                self.sender.clone(),
            );
            match result {
                // Only unknown errors may go away by themselves.
                Err(NetError::Os { .. }) if tries < OPEN_TRIES => {
                    tries += 1;
                    std::thread::sleep(OPEN_WAIT);
                }
                result => return result,
            }
        }
    }

    /// Turns everything off, so that nothing looks active that is not.
    fn give_up(&mut self, error: NetError) {
        self.shared.tell(Notice::Error(error));
        let actions = self.engine.shutdown(Instant::now());
        self.carry_out(actions);
        self.publish_at = Some(Instant::now());
    }

    /// Closes the handle after passing on the packets still queued in it.
    fn close_capture(&mut self) {
        let Some(capture) = self.capture.take() else {
            return;
        };
        if let Some(channel) = capture.channel() {
            channel.stop_receiving();
        }
        let id = capture.id;
        self.capture = Some(capture);
        let limit = Instant::now() + DRAIN_LIMIT;
        loop {
            let wait = limit.saturating_duration_since(Instant::now());
            match self.messages.recv_timeout(wait) {
                Ok(Message::Packet(raw)) => {
                    let actions = self.engine.on_packet(raw, Instant::now());
                    self.carry_out(actions);
                }
                Ok(Message::ReaderDone { capture, .. }) if capture == id => break,
                Ok(message) => self.waiting.push_back(message),
                Err(_) => break,
            }
        }
        self.capture = None;
        self.shared.tell(Notice::CaptureStopped);
    }

    /// Replaces a handle that stopped working. Held packets stay in the engine
    /// and go out through the next one.
    fn reader_done(&mut self, id: u64, error: Option<u32>) {
        if self.capture.as_ref().is_none_or(|capture| capture.id != id) {
            return;
        }
        self.capture = None;
        self.shared.tell(Notice::CaptureStopped);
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

    fn carry_out(&mut self, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::Send(mut packet) => {
                    // Without a handle there is no way to send.
                    let Some(channel) = self.capture.as_ref().and_then(Capture::channel) else {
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
