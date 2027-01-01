//! The receiving end of the events.

use std::sync::mpsc::{Receiver, RecvError, RecvTimeoutError, TryRecvError};
use std::time::Duration;

use crate::health::Waiting;
use crate::NetEvent;

/// An event on its way to a subscriber.
pub(crate) type Queued = (NetEvent, Waiting);

/// Events from [`Limiter::subscribe`](crate::Limiter::subscribe). Works like a
/// [`Receiver`], and counts what waits in it for the health numbers.
#[derive(Debug)]
pub struct Events(pub(crate) Receiver<Queued>);

fn take((event, _): Queued) -> NetEvent {
    event
}

impl Events {
    /// Like [`Receiver::recv`].
    pub fn recv(&self) -> Result<NetEvent, RecvError> {
        self.0.recv().map(take)
    }

    /// Like [`Receiver::try_recv`].
    pub fn try_recv(&self) -> Result<NetEvent, TryRecvError> {
        self.0.try_recv().map(take)
    }

    /// Like [`Receiver::recv_timeout`].
    pub fn recv_timeout(&self, time: Duration) -> Result<NetEvent, RecvTimeoutError> {
        self.0.recv_timeout(time).map(take)
    }

    /// Like [`Receiver::try_iter`].
    pub fn try_iter(&self) -> impl Iterator<Item = NetEvent> + '_ {
        self.0.try_iter().map(take)
    }
}

impl IntoIterator for Events {
    type Item = NetEvent;
    type IntoIter = Box<dyn Iterator<Item = NetEvent> + Send>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.0.into_iter().map(take))
    }
}
