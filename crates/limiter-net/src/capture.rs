//! An open capture and the thread that reads from it.

use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::JoinHandle;

use limiter_core::{Command, DivertAddress, RawPacket};

use crate::error::NetError;

/// `WINDIVERT_MTU_MAX`, the largest packet there can be.
const MAX_PACKET: usize = 40 + 0xFFFF;
/// Read errors in a row before giving up on a handle.
const MAX_ERRORS: u32 = 10;

/// Opens captures. Tests replace it, so that they never touch the real driver.
pub(crate) trait Driver: Send + Sync {
    fn open(&self, filter: &str) -> Result<Arc<dyn Channel>, NetError>;
}

/// An open capture. Dropping it must let traffic flow normally again.
pub(crate) trait Channel: Send + Sync {
    /// Waits for a packet. `None` means that receiving was stopped and nothing
    /// is left. Errors are Windows error codes.
    fn recv(&self, buffer: &mut [u8]) -> Result<Option<(usize, DivertAddress)>, u32>;
    fn send(&self, data: &[u8], address: &DivertAddress) -> Result<(), u32>;
    /// Recalculates the checksums and marks them as valid in the address.
    fn calculate_checksums(&self, data: &mut [u8], address: &mut DivertAddress);
    /// Captures nothing new. Packets already queued can still be received.
    fn stop_receiving(&self);
}

/// What a worker reacts to.
pub(crate) enum Message {
    Packet(RawPacket),
    /// The reader of this capture has ended, with an error code if it failed.
    ReaderDone {
        capture: u64,
        error: Option<u32>,
    },
    Command(Command),
    Stop,
}

/// An open handle with its reader thread. Dropping it, also during a panic,
/// stops the reader and closes the handle.
pub(crate) struct Capture {
    pub id: u64,
    channel: Option<Arc<dyn Channel>>,
    reader: Option<JoinHandle<()>>,
}

impl Capture {
    pub fn open(
        driver: &dyn Driver,
        filter: &str,
        id: u64,
        messages: Sender<Message>,
    ) -> Result<Self, NetError> {
        let channel = driver.open(filter)?;
        // From here on the handle is closed on every path.
        let mut capture = Self {
            id,
            channel: Some(Arc::clone(&channel)),
            reader: None,
        };
        let reader = std::thread::Builder::new()
            .name("limiter-reader".into())
            .spawn(move || {
                let error = read(&*channel, &messages);
                drop(channel);
                // If the worker is gone, nobody needs to know.
                let _ = messages.send(Message::ReaderDone { capture: id, error });
            })
            .map_err(|error| NetError::Os {
                call: "CreateThread",
                code: error.raw_os_error().map_or(0, i32::cast_unsigned),
            })?;
        capture.reader = Some(reader);
        Ok(capture)
    }

    pub fn channel(&self) -> Option<&dyn Channel> {
        self.channel.as_deref()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(channel) = self.channel.take() {
            channel.stop_receiving();
        }
        // The reader now runs out of packets. The handle closes when the last
        // of the two lets go of it.
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

/// Reads until receiving is stopped or keeps failing.
fn read(channel: &dyn Channel, messages: &Sender<Message>) -> Option<u32> {
    let mut buffer = vec![0; MAX_PACKET];
    let mut errors = 0;
    loop {
        match channel.recv(&mut buffer) {
            Ok(Some((length, addr))) => {
                errors = 0;
                let data = buffer.get(..length).unwrap_or(&buffer).to_vec();
                let packet = RawPacket { data, addr };
                if messages.send(Message::Packet(packet)).is_err() {
                    return None;
                }
            }
            Ok(None) => return None,
            Err(code) => {
                errors += 1;
                if errors > MAX_ERRORS {
                    return Some(code);
                }
            }
        }
    }
}
