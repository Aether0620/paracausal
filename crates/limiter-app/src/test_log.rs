//! The optional test log: what the app did and when, for finding mistakes after
//! a test in the game. One file per start of the app, one JSON object per line.
//!
//! Only what the app itself does goes in, never what the user presses or types,
//! and nothing that says who the user is. A thread of its own writes it, and
//! lines are dropped rather than waited for.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crossbeam_channel::{bounded, Receiver, Sender};
use limiter_platform::system::{local_time, LocalTime};
use serde_json::Value;

/// Lines that wait to be written.
const QUEUE: usize = 1024;
/// Largest file.
const MAX_SIZE: u64 = 5 * 1024 * 1024;
/// Files kept, with the new one.
const MAX_FILES: usize = 10;
/// The last line of a file that is full.
const FULL: &[u8] = b"{\"event\":\"log_full\"}\n";

const START: &str = "Test log ";
const END: &str = ".jsonl";

pub type Fields = Vec<(&'static str, Value)>;

struct Line {
    time: LocalTime,
    /// Since the start of the app.
    at: Duration,
    event: &'static str,
    fields: Fields,
}

impl Line {
    fn new(at: Duration, event: &'static str, fields: Fields) -> Self {
        Self {
            time: local_time(),
            at,
            event,
            fields,
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        let millis = self.at.as_micros() as f64 / 1000.0;
        let (time, event) = (self.time, self.event);
        let mut text = format!(r#"{{"time":"{time}","ms":{millis},"event":"{event}""#);
        for (name, value) in &self.fields {
            text += &format!(r#","{name}":{value}"#);
        }
        text += "}\n";
        out.extend_from_slice(text.as_bytes());
    }
}

/// Name of the file for an app that started at this time.
pub fn file_name(start: LocalTime) -> String {
    format!("{START}{}{END}", start.file_name())
}

/// Whether [`file_name`] makes such names.
fn is_own(name: &str) -> bool {
    let date = name.strip_prefix(START).and_then(|n| n.strip_suffix(END));
    date.is_some_and(|date| {
        let pattern = b"0000-00-00 00.00.00";
        date.len() == pattern.len()
            && date.bytes().zip(pattern).all(|(c, p)| match p {
                b'0' => c.is_ascii_digit(),
                p => c == *p,
            })
    })
}

/// Opens the file, and deletes the oldest ones if there are too many.
fn open(path: &Path) -> io::Result<(File, u64)> {
    let folder = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder)?;
    let file = File::options().create(true).append(true).open(path)?;
    let size = file.metadata()?.len();
    clean_up(folder);
    Ok((file, size))
}

fn clean_up(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let files = entries.flatten().filter(|entry| {
        let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        is_file && entry.file_name().to_str().is_some_and(is_own)
    });
    let mut files: Vec<PathBuf> = files.map(|entry| entry.path()).collect();
    // By date, since that is the name.
    files.sort();
    let extra = files.len().saturating_sub(MAX_FILES);
    for file in &files[..extra] {
        // There is another try at the next start.
        let _ = fs::remove_file(file);
    }
}

/// Writes lines until there are no more senders.
fn write(lines: &Receiver<Line>, mut file: impl Write, mut size: u64, max: u64) -> io::Result<()> {
    let end = FULL.len() as u64;
    // Already ended when it was open before.
    let mut full = size + end > max;
    let mut text = Vec::new();
    while let Ok(first) = lines.recv() {
        text.clear();
        for line in std::iter::once(first).chain(lines.try_iter()) {
            if full {
                continue;
            }
            let before = text.len();
            line.write(&mut text);
            if size + text.len() as u64 + end > max {
                text.truncate(before);
                text.extend_from_slice(FULL);
                full = true;
            }
        }
        file.write_all(&text)?;
        // Nothing can be added to a full one, whatever is left.
        size = if full { max } else { size + text.len() as u64 };
    }
    file.flush()
}

pub struct TestLog {
    lines: Sender<Line>,
    /// Disconnected once everything is written.
    done: Receiver<()>,
    /// Lines that had no room since the last one that had.
    dropped: u64,
}

impl TestLog {
    /// Adds to this file. `failed` is called at most once, if it cannot be
    /// written, and then nothing more is.
    pub fn start(path: PathBuf, failed: impl FnOnce() + Send + 'static) -> io::Result<Self> {
        Self::with(QUEUE, failed, move |lines| {
            let (file, size) = open(&path)?;
            write(lines, file, size, MAX_SIZE)
        })
    }

    fn with(
        room: usize,
        failed: impl FnOnce() + Send + 'static,
        work: impl FnOnce(&Receiver<Line>) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let (lines, receiver) = bounded(room);
        let (finished, done) = bounded(0);
        thread::Builder::new()
            .name("test log".into())
            .spawn(move || {
                let _finished: Sender<()> = finished;
                if work(&receiver).is_err() {
                    failed();
                }
            })?;
        Ok(Self {
            lines,
            done,
            dropped: 0,
        })
    }

    /// Never waits.
    pub fn add(&mut self, at: Duration, event: &'static str, fields: Fields) {
        if self.dropped > 0 {
            let lines = vec![("lines", self.dropped.into())];
            if !self.try_send(Line::new(at, "lines_dropped", lines)) {
                self.dropped += 1;
                return;
            }
            self.dropped = 0;
        }
        if !self.try_send(Line::new(at, event, fields)) {
            self.dropped += 1;
        }
    }

    /// False if there is no room. After an error it does not matter.
    fn try_send(&self, line: Line) -> bool {
        !matches!(self.lines.try_send(line), Err(error) if error.is_full())
    }

    /// Waits until everything is written, but not for longer than this.
    pub fn finish(self, patience: Duration) {
        let Self { lines, done, .. } = self;
        drop(lines);
        let _ = done.recv_timeout(patience);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Instant;

    use super::*;

    const SOON: Duration = Duration::from_secs(10);

    fn read(path: &Path) -> Vec<Value> {
        let text = fs::read_to_string(path).unwrap();
        assert!(text.ends_with('\n'));
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn millis(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn lines_are_json_and_a_second_log_goes_on_in_the_same_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("new").join(file_name(local_time()));
        for round in 0..2u64 {
            let mut log = TestLog::start(path.clone(), || panic!("failed")).unwrap();
            let text = "quotes \" and \\ and\nlines";
            log.add(
                Duration::from_micros(1500),
                "a",
                vec![("text", text.into())],
            );
            log.add(millis(2), "b", vec![("round", round.into())]);
            log.finish(SOON);
        }
        let lines = read(&path);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0]["ms"], 1.5);
        assert_eq!(lines[0]["text"], "quotes \" and \\ and\nlines");
        assert_eq!(lines[3]["event"], "b");
        assert_eq!(lines[3]["round"], 1);
        assert_eq!(lines[3]["time"].as_str().unwrap().len(), 12);
    }

    #[test]
    fn only_the_oldest_own_files_are_deleted() {
        let folder = tempfile::tempdir().unwrap();
        let old = |n: usize| format!("Test log 2020-01-{n:02} 10.00.00.jsonl");
        for n in 1..=14 {
            fs::write(folder.path().join(old(n)), "x").unwrap();
        }
        let foreign = [
            "Test log.jsonl",
            "Test log 2019-01-01 10.00.00.txt",
            "Test log 2019-01-01 10.00.00 copy.jsonl",
            "Test log 2019-01-0x 10.00.00.jsonl",
            "notes.txt",
        ];
        for name in foreign {
            fs::write(folder.path().join(name), "x").unwrap();
        }
        // A folder with such a name is not a log.
        let inner = folder.path().join("Test log 2018-01-01 10.00.00.jsonl");
        fs::create_dir(&inner).unwrap();

        let new = folder.path().join("Test log 2026-12-31 10.00.00.jsonl");
        let log = TestLog::start(new.clone(), || panic!("failed")).unwrap();
        log.finish(SOON);
        for name in foreign {
            assert!(folder.path().join(name).exists(), "{name}");
        }
        assert!(inner.exists() && new.exists());
        for n in 1..=14 {
            assert_eq!(folder.path().join(old(n)).exists(), n > 5, "{n}");
        }
    }

    #[test]
    fn a_file_does_not_grow_past_its_limit() {
        for max in [1000, 1001, 1050] {
            let (sender, lines) = bounded(100);
            for n in 0..100u64 {
                let line = Line::new(millis(n), "x", vec![("n", n.into())]);
                sender.send(line).unwrap();
            }
            drop(sender);
            let mut file = Vec::new();
            write(&lines, &mut file, 0, max).unwrap();
            assert!(file.len() as u64 <= max && file.len() > 900);
            assert!(file.ends_with(FULL));
            for line in file.split(|c| *c == b'\n').filter(|line| !line.is_empty()) {
                serde_json::from_slice::<Value>(line).unwrap();
            }
        }
        // Full from before.
        let (sender, lines) = bounded(1);
        sender.send(Line::new(millis(1), "x", vec![])).unwrap();
        drop(sender);
        let mut file = Vec::new();
        write(&lines, &mut file, 1000, 1000).unwrap();
        assert!(file.is_empty());
    }

    #[test]
    fn a_full_queue_does_not_wait_and_says_what_is_missing() {
        let (go, blocked) = mpsc::channel::<()>();
        let (result, written) = mpsc::channel();
        let mut log = TestLog::with(
            4,
            || panic!("failed"),
            move |lines| {
                blocked.recv().unwrap();
                let mut file = Vec::new();
                write(lines, &mut file, 0, MAX_SIZE)?;
                result.send(file).unwrap();
                Ok(())
            },
        )
        .unwrap();
        let start = Instant::now();
        for n in 0..1000u64 {
            log.add(millis(n), "x", vec![("n", n.into())]);
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        go.send(()).unwrap();
        while !log.lines.is_empty() {
            thread::yield_now();
        }
        log.add(millis(1000), "last", vec![]);
        log.finish(SOON);
        let file = String::from_utf8(written.recv().unwrap()).unwrap();
        let lines: Vec<Value> = file
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[3]["n"], 3);
        assert_eq!(lines[4]["event"], "lines_dropped");
        assert_eq!(lines[4]["lines"], 996);
        assert_eq!(lines[5]["event"], "last");
    }

    #[test]
    fn an_error_is_told_once_and_changes_nothing_else() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::other("full disk"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (tell, told) = mpsc::channel();
        let failed = move || tell.send(()).unwrap();
        let mut log = TestLog::with(4, failed, |lines| write(lines, Broken, 0, MAX_SIZE)).unwrap();
        log.add(millis(1), "x", vec![]);
        told.recv_timeout(SOON).unwrap();
        for n in 0..100 {
            log.add(millis(n), "x", vec![]);
        }
        log.finish(SOON);
        assert!(told.try_recv().is_err());

        // The folder cannot be made.
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("file"), "x").unwrap();
        let (tell, told) = mpsc::channel();
        let path = folder.path().join("file").join("log");
        let _log = TestLog::start(path, move || tell.send(()).unwrap()).unwrap();
        told.recv_timeout(SOON).unwrap();
    }
}
