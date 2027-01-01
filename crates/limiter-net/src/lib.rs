//! Captures game traffic with WinDivert and runs it through `limiter-core`.
//!
//! Each provider has a worker thread that owns its engine. A worker only keeps
//! a WinDivert handle open while one of its modules is enabled or still has
//! packets to release. The handle is closed on stop, error and panic, and
//! traffic then flows normally. This needs `panic = "unwind"`.
//!
//! While nothing acts on packets, the handle only watches: the engine gets
//! copies, and the game's packets do not wait for this program. Before a switch
//! turns on, the worker opens a handle that diverts. Some seconds after the last
//! need it goes back to watching.
#![cfg(windows)]

mod capture;
mod divert;
mod error;
mod events;
mod health;
#[cfg(test)]
mod tests;
mod worker;

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::Path;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use limiter_core::{Command, Event, ProviderEngine, ProviderId, Snapshot};

use capture::{Driver, Message};
use health::Meter;
use worker::{Shared, Subscribers};

pub use error::NetError;
pub use events::Events;
pub use health::{CaptureMode, Health};

/// Something that happened on one provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetEvent {
    /// The provider.
    pub provider: ProviderId,
    /// What happened.
    pub notice: Notice,
}

/// What a [`NetEvent`] is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// A handle was opened: the engine now sees the traffic. Changes between
    /// watching and diverting are not reported.
    CaptureStarted,
    /// The handle was closed: traffic flows normally.
    CaptureStopped,
    /// An event from the engine.
    Engine(Event),
    /// Something failed. If capturing is not possible, the provider's modules
    /// have been disabled.
    Error(NetError),
}

struct Worker {
    provider: ProviderId,
    messages: Sender<Message>,
    snapshot: Arc<Mutex<Snapshot>>,
    meter: Arc<Meter>,
    thread: Option<JoinHandle<()>>,
}

/// The running packet engine. Dropping it stops it.
pub struct Limiter {
    workers: Vec<Worker>,
    subscribers: Arc<Subscribers>,
}

impl Limiter {
    /// Loads WinDivert.dll from `dll` and starts the workers. Nothing is
    /// captured, and the driver is not loaded, until a module is enabled.
    /// Problems with that arrive as [`Notice::Error`].
    pub fn start(dll: &Path) -> Result<Self, NetError> {
        Self::with_driver(Arc::new(divert::WinDivert::load(dll)?), worker::QUIET)
    }

    fn with_driver(driver: Arc<dyn Driver>, quiet: Duration) -> Result<Self, NetError> {
        let mut limiter = Self {
            workers: Vec::new(),
            subscribers: Arc::default(),
        };
        for provider in ProviderId::ALL {
            let (messages, inbox) = channel();
            let snapshot = Arc::new(Mutex::new(ProviderEngine::new(provider).snapshot()));
            let meter = Arc::new(Meter::default());
            let shared = Shared {
                provider,
                snapshot: Arc::clone(&snapshot),
                subscribers: Arc::clone(&limiter.subscribers),
                meter: Arc::clone(&meter),
            };
            let driver = Arc::clone(&driver);
            let sender = messages.clone();
            // The standard library's only source of randomness.
            let seed = RandomState::new().build_hasher().finish();
            let thread = std::thread::Builder::new()
                .name(format!("limiter-{provider:?}"))
                .spawn(move || worker::run(driver, shared, sender, inbox, seed, quiet))
                .map_err(|error| NetError::Os {
                    call: "CreateThread",
                    code: error.raw_os_error().map_or(0, i32::cast_unsigned),
                })?;
            limiter.workers.push(Worker {
                provider,
                messages,
                snapshot,
                meter,
                thread: Some(thread),
            });
        }
        Ok(limiter)
    }

    fn worker(&self, provider: ProviderId) -> Result<&Worker, NetError> {
        self.workers
            .iter()
            .find(|worker| worker.provider == provider)
            .ok_or(NetError::Stopped)
    }

    /// Hands a command to the worker it is for. Returns without waiting for it.
    pub fn send(&self, command: Command) -> Result<(), NetError> {
        self.worker(command.provider())?
            .messages
            .send(Message::Command(command))
            .map_err(|_| NetError::Stopped)
    }

    /// Makes a provider's packets go through the engine for this long, at most 10
    /// minutes, so that a switch turned on meanwhile works at once. For a macro
    /// that is about to tick something. Returns without waiting for it.
    ///
    /// It ends by itself. Calling it again can only make it longer. It has no
    /// effect while no module is enabled. A failure is not reported: the next tick
    /// tries again, and reports it if it fails too.
    pub fn prepare(&self, provider: ProviderId, time: Duration) -> Result<(), NetError> {
        self.worker(provider)?
            .messages
            .send(Message::Prepare(time))
            .map_err(|_| NetError::Stopped)
    }

    /// How a provider's capture is doing. Cheap, and never waits for the worker.
    pub fn health(&self, provider: ProviderId) -> Result<Health, NetError> {
        Ok(self.worker(provider)?.meter.read())
    }

    /// Events from now on. There is one per captured packet, so the receiver
    /// has to be read all the time, or dropped.
    pub fn subscribe(&self) -> Events {
        let (sender, receiver) = channel();
        self.subscribers.add(sender);
        Events(receiver)
    }

    /// A provider's state, at most about 50 ms old.
    pub fn snapshot(&self, provider: ProviderId) -> Result<Snapshot, NetError> {
        let worker = self.worker(provider)?;
        let snapshot = worker
            .snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Ok(snapshot.clone())
    }

    /// Turns every module off, closes all handles and waits for the workers.
    ///
    /// Held 30K and 7500 data and packets that are already on their way out
    /// (slowed, delayed or being replayed) are sent. What the 3074 and 27K
    /// blocks hold is dropped, as when those modules are disabled. To send it,
    /// untick the switches first.
    pub fn stop(mut self) {
        self.stop_workers();
    }

    fn stop_workers(&mut self) {
        for worker in &self.workers {
            // A worker that is gone has closed its handle already.
            let _ = worker.messages.send(Message::Stop);
        }
        for worker in &mut self.workers {
            if let Some(thread) = worker.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for Limiter {
    fn drop(&mut self) {
        self.stop_workers();
    }
}
