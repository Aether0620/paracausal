//! Runs a [`Tracker`] on a thread of its own.

use std::thread;

use crossbeam_channel::{unbounded, RecvTimeoutError, Sender, TryRecvError};
use limiter_model::{BungieState, Secret};

use crate::{Now, Tracker, Transport};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Whose activity to look up. Without a key, nothing is asked.
    Account { key: Option<Secret>, name: String },
    /// Whether Destiny runs.
    Playing(bool),
    /// The user wants everything again.
    Refresh,
    /// The user looks at the details of this run, or wants to try again after a
    /// failure. `None` once they are closed. The first player is open in a run
    /// that was not open before.
    OpenRun(Option<i64>),
    /// The user looks at the weapons of this player of the open run.
    OpenPlayer(Option<usize>),
}

/// The thread ends soon after this is dropped, at the latest when the current
/// request does. Nothing has to wait for it, since it only reads.
pub struct Worker {
    commands: Sender<Command>,
}

impl Worker {
    /// `publish` is called on the new thread, whenever something changes.
    pub fn start(
        transport: Box<dyn Transport>,
        publish: impl Fn(BungieState) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (commands, queue) = unbounded();
        thread::Builder::new()
            .name("bungie".into())
            .spawn(move || {
                let mut tracker = Tracker::new(transport);
                let mut published = tracker.state().clone();
                let mut due = None;
                loop {
                    let first = match due {
                        Some(due) => queue.recv_deadline(due),
                        None => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    };
                    // Who set an account has forgotten the state, so it is told again.
                    let mut told = true;
                    let mut command = |tracker: &mut Tracker, command: Command| {
                        told &= !matches!(command, Command::Account { .. });
                        tracker.command(command);
                    };
                    match first {
                        Ok(first) => command(&mut tracker, first),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                    loop {
                        match queue.try_recv() {
                            Ok(next) => command(&mut tracker, next),
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => return,
                        }
                    }
                    due = tracker.step(Now::read());
                    if !told || *tracker.state() != published {
                        published = tracker.state().clone();
                        publish(published.clone());
                    }
                }
            })?;
        Ok(Self { commands })
    }

    pub fn send(&self, command: Command) {
        // Fails only if the thread is gone, and then nothing is looked up.
        let _ = self.commands.send(command);
    }
}
