//! What Spotify is playing, from Windows' media sessions. No account and no
//! internet: only what Spotify hands to Windows. Other players are ignored.
//!
//! Titles, artists and albums are private: do not log or save them.

use std::fmt;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender};
use windows::core::Result;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

/// A larger cover is left out.
pub const MAX_COVER_BYTES: usize = 4 * 1024 * 1024;
/// The longest wait for an answer from Windows.
const WAIT: Duration = Duration::from_secs(5);
/// After a failure to reach Windows' media sessions.
const RETRY: Duration = Duration::from_secs(10);
/// From 1601, where Windows counts from, to 1970.
const EPOCHS_APART: Duration = Duration::from_secs(11_644_473_600);

/// Playing or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    /// The position moves on.
    Playing,
    /// Paused, stopped or between tracks.
    Paused,
}

/// The track in Spotify. `Debug` leaves out its names.
#[derive(Clone, PartialEq, Eq)]
pub struct NowPlaying {
    /// Title of the track.
    pub title: String,
    /// Artist of the track.
    pub artist: String,
    /// Album, often empty.
    pub album: String,
    /// Whether it plays.
    pub state: PlayState,
    /// Position in the track at `read_at`.
    pub position: Duration,
    /// When `position` was true.
    pub read_at: Instant,
    /// Length of the track. Zero if Spotify does not say.
    pub length: Duration,
}

impl NowPlaying {
    /// The position at `now`: it moves on while playing, up to the length.
    pub fn position_at(&self, now: Instant) -> Duration {
        let elapsed = now.saturating_duration_since(self.read_at);
        advance(self.position, elapsed, self.state, self.length)
    }
}

impl fmt::Debug for NowPlaying {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NowPlaying")
            .field("state", &self.state)
            .field("position", &self.position)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

/// What there is to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaState {
    /// Spotify has no media session: it is closed, or has not played yet.
    NotRunning,
    /// Spotify's session, playing or paused.
    Track(NowPlaying),
    /// Windows could not be asked. A later event can follow.
    Failed(String),
}

/// A cover picture as Spotify gave it, usually PNG or JPEG, of at most
/// [`MAX_COVER_BYTES`].
#[derive(Clone, PartialEq, Eq)]
pub struct Cover(pub Arc<[u8]>);

impl fmt::Debug for Cover {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Cover({} bytes)", self.0.len())
    }
}

/// What the watcher reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaEvent {
    /// The newest state. The first one comes soon after the start.
    State(MediaState),
    /// The cover to show from now on, or none. Only sent when it changes,
    /// which is with the track, or a moment after it. None before the first.
    Cover(Option<Cover>),
}

fn advance(position: Duration, elapsed: Duration, state: PlayState, length: Duration) -> Duration {
    let moved = match state {
        PlayState::Playing => position.saturating_add(elapsed),
        PlayState::Paused => position,
    };
    if length.is_zero() {
        moved
    } else {
        moved.min(length)
    }
}

/// Whether a session belongs to Spotify, from its app id.
fn is_spotify(app_id: &str) -> bool {
    app_id.eq_ignore_ascii_case("Spotify.exe") || app_id.starts_with("SpotifyAB.SpotifyMusic")
}

/// Which session to show, from each one's app id and whether it plays:
/// Spotify's, and of several the first that plays.
fn choose<'a>(sessions: impl IntoIterator<Item = (&'a str, bool)>) -> Option<usize> {
    let mut first = None;
    for (index, (app_id, playing)) in sessions.into_iter().enumerate() {
        if is_spotify(app_id) {
            if playing {
                return Some(index);
            }
            first.get_or_insert(index);
        }
    }
    first
}

/// How many bytes to read of a cover of this size. `None` to leave it out.
fn cover_length(size: u64) -> Option<u32> {
    let fits = (1..=MAX_COVER_BYTES as u64).contains(&size);
    fits.then(|| u32::try_from(size).ok()).flatten()
}

/// Hands on what is new.
struct Publisher<F> {
    out: F,
    state: Option<MediaState>,
    cover: Option<Cover>,
}

impl<F: FnMut(MediaEvent)> Publisher<F> {
    fn new(out: F) -> Self {
        Self {
            out,
            state: None,
            cover: None,
        }
    }

    fn state(&mut self, state: MediaState) {
        if self.state.as_ref() != Some(&state) {
            self.state = Some(state.clone());
            (self.out)(MediaEvent::State(state));
        }
    }

    fn cover(&mut self, cover: Option<Cover>) {
        if self.cover != cover {
            self.cover.clone_from(&cover);
            (self.out)(MediaEvent::Cover(cover));
        }
    }
}

enum Signal {
    /// Sessions came or went.
    Sessions,
    /// Another track, or its details arrived.
    Media,
    /// Playing, paused or moved.
    Playback,
    Stop,
}

/// Watches Spotify's media session until dropped.
pub struct MediaWatcher {
    signals: Sender<Signal>,
    thread: Option<JoinHandle<()>>,
}

impl MediaWatcher {
    /// Starts a thread that calls `on_event` with every change. `on_event`
    /// must return quickly and must not drop the watcher.
    pub fn start(on_event: impl FnMut(MediaEvent) + Send + 'static) -> std::io::Result<Self> {
        let (signals, queue) = unbounded();
        let sender = signals.clone();
        let thread = thread::Builder::new()
            .name("media sessions".into())
            .spawn(move || run(&queue, &sender, &mut Publisher::new(on_event)))?;
        Ok(Self {
            signals,
            thread: Some(thread),
        })
    }
}

impl Drop for MediaWatcher {
    /// Removes the event handlers and ends the thread. Nothing is reported
    /// after this returns.
    fn drop(&mut self) {
        // Fails only if the thread has ended.
        let _ = self.signals.send(Signal::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run<F: FnMut(MediaEvent)>(
    signals: &Receiver<Signal>,
    sender: &Sender<Signal>,
    publisher: &mut Publisher<F>,
) {
    // SAFETY: ended below, on the same thread, after all objects are gone.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    while let Err(error) = watch(signals, sender, publisher) {
        publisher.state(MediaState::Failed(error.message()));
        publisher.cover(None);
        if stopped_within(signals, RETRY) {
            break;
        }
    }
    if com.is_ok() {
        // SAFETY: initialised above.
        unsafe { CoUninitialize() };
    }
}

fn stopped_within(signals: &Receiver<Signal>, time: Duration) -> bool {
    let until = Instant::now() + time;
    loop {
        match signals.recv_deadline(until) {
            Ok(Signal::Stop) | Err(RecvTimeoutError::Disconnected) => return true,
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => return false,
        }
    }
}

/// `AsyncStatus::Started`, which the `windows` crate does not pass on.
const STARTED: i32 = 0;

/// Waits for an asynchronous call, but not for ever.
macro_rules! wait {
    ($operation:expr) => {{
        let operation = $operation;
        let until = Instant::now() + WAIT;
        while operation.Status()?.0 == STARTED {
            if Instant::now() >= until {
                let _ = operation.Cancel();
                return Err(E_ABORT.into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        operation.GetResults()
    }};
}

/// Calls the sender with this signal, as an event handler.
fn handler<S, A>(sender: &Sender<Signal>, signal: fn() -> Signal) -> TypedEventHandler<S, A>
where
    S: windows::core::RuntimeType + 'static,
    A: windows::core::RuntimeType + 'static,
{
    let sender = sender.clone();
    TypedEventHandler::new(move |_, _| {
        let _ = sender.send(signal());
        Ok(())
    })
}

/// The manager with its event handler, removed on drop.
struct Sessions {
    manager: Manager,
    changed: i64,
}

impl Drop for Sessions {
    fn drop(&mut self) {
        let _ = self.manager.RemoveSessionsChanged(self.changed);
    }
}

/// Spotify's session with its event handlers, removed on drop.
struct Watched {
    session: Session,
    media: Option<i64>,
    playback: Option<i64>,
    timeline: Option<i64>,
}

impl Watched {
    fn new(session: Session, sender: &Sender<Signal>) -> Result<Self> {
        let mut watched = Self {
            session,
            media: None,
            playback: None,
            timeline: None,
        };
        let session = &watched.session;
        watched.media = Some(session.MediaPropertiesChanged(&handler(sender, || Signal::Media))?);
        watched.playback =
            Some(session.PlaybackInfoChanged(&handler(sender, || Signal::Playback))?);
        watched.timeline =
            Some(session.TimelinePropertiesChanged(&handler(sender, || Signal::Playback))?);
        Ok(watched)
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        // Fails if the player has closed, and then there is nothing to remove.
        if let Some(token) = self.media {
            let _ = self.session.RemoveMediaPropertiesChanged(token);
        }
        if let Some(token) = self.playback {
            let _ = self.session.RemovePlaybackInfoChanged(token);
        }
        if let Some(token) = self.timeline {
            let _ = self.session.RemoveTimelinePropertiesChanged(token);
        }
    }
}

fn is_playing(session: &Session) -> bool {
    let status = session.GetPlaybackInfo().and_then(|i| i.PlaybackStatus());
    status.is_ok_and(|status| status == Status::Playing)
}

fn find(manager: &Manager) -> Result<Option<Session>> {
    let sessions: Vec<Session> = manager.GetSessions()?.into_iter().collect();
    let known: Vec<(String, bool)> = sessions
        .iter()
        .map(|session| {
            let id = session.SourceAppUserModelId();
            let id = id.map(|id| id.to_string_lossy()).unwrap_or_default();
            (id, is_playing(session))
        })
        .collect();
    let chosen = choose(known.iter().map(|(id, playing)| (id.as_str(), *playing)));
    Ok(chosen.and_then(|index| sessions.into_iter().nth(index)))
}

/// Reports until told to stop. An error means that the media sessions cannot be
/// watched at all.
fn watch<F: FnMut(MediaEvent)>(
    signals: &Receiver<Signal>,
    sender: &Sender<Signal>,
    publisher: &mut Publisher<F>,
) -> Result<()> {
    let manager = wait!(Manager::RequestAsync()?)?;
    let changed = manager.SessionsChanged(&handler(sender, || Signal::Sessions))?;
    let sessions = Sessions { manager, changed };
    let mut watched: Option<Watched> = None;
    // Titles and the cover are only read when they may be new.
    let mut names = (String::new(), String::new(), String::new());
    let (mut look_again, mut new_media) = (true, true);
    loop {
        if look_again {
            watched = None;
            if let Some(session) = find(&sessions.manager)? {
                watched = Some(Watched::new(session, sender)?);
                new_media = true;
            }
        }
        match &watched {
            None => {
                publisher.state(MediaState::NotRunning);
                publisher.cover(None);
            }
            Some(watched) => {
                let read = (|| {
                    if new_media {
                        let (new_names, cover) = read_media(&watched.session)?;
                        names = new_names;
                        publisher.cover(cover);
                    }
                    read_playback(&watched.session, &names)
                })();
                publisher.state(match read {
                    Ok(track) => MediaState::Track(track),
                    Err(error) => MediaState::Failed(error.message()),
                });
            }
        }

        (look_again, new_media) = (false, false);
        let Ok(first) = signals.recv() else {
            return Ok(());
        };
        for signal in std::iter::once(first).chain(signals.try_iter()) {
            match signal {
                Signal::Sessions => look_again = true,
                Signal::Media => new_media = true,
                Signal::Playback => {}
                Signal::Stop => return Ok(()),
            }
        }
    }
}

/// Title, artist, album and cover.
fn read_media(session: &Session) -> Result<((String, String, String), Option<Cover>)> {
    let media = wait!(session.TryGetMediaPropertiesAsync()?)?;
    let names = (
        media.Title()?.to_string_lossy(),
        media.Artist()?.to_string_lossy(),
        media.AlbumTitle()?.to_string_lossy(),
    );
    // A track without a picture is no failure.
    let cover = (|| -> Result<Option<Cover>> {
        let stream = wait!(media.Thumbnail()?.OpenReadAsync()?)?;
        let Some(length) = cover_length(stream.Size()?) else {
            return Ok(None);
        };
        let reader = DataReader::CreateDataReader(&stream)?;
        let read = wait!(reader.LoadAsync(length)?)?;
        let mut bytes = vec![0; read.min(length) as usize];
        reader.ReadBytes(&mut bytes)?;
        Ok((read == length).then(|| Cover(bytes.into())))
    })();
    Ok((names, cover.unwrap_or_default()))
}

fn read_playback(session: &Session, names: &(String, String, String)) -> Result<NowPlaying> {
    let state = if is_playing(session) {
        PlayState::Playing
    } else {
        PlayState::Paused
    };
    let timeline = session.GetTimelineProperties()?;
    let start = timeline.StartTime()?.Duration;
    let since_start = |ticks: i64| from_ticks(ticks.saturating_sub(start));
    let length = since_start(timeline.EndTime()?.Duration);
    let reported = since_start(timeline.Position()?.Duration);
    let updated = from_ticks(timeline.LastUpdatedTime()?.UniversalTime);
    Ok(NowPlaying {
        title: names.0.clone(),
        artist: names.1.clone(),
        album: names.2.clone(),
        state,
        position: advance(reported, age(updated, SystemTime::now()), state, length),
        read_at: Instant::now(),
        length,
    })
}

/// A time of Windows, in steps of 100 ns. Nothing below zero.
fn from_ticks(ticks: i64) -> Duration {
    let ticks = u64::try_from(ticks).unwrap_or(0);
    Duration::from_secs(ticks / 10_000_000) + Duration::from_nanos((ticks % 10_000_000) * 100)
}

/// How long ago Spotify reported the position, from Windows' time of it. Zero
/// if it has none.
fn age(updated_since_1601: Duration, now: SystemTime) -> Duration {
    if updated_since_1601.is_zero() {
        return Duration::ZERO;
    }
    let now = now.duration_since(UNIX_EPOCH).unwrap_or_default() + EPOCHS_APART;
    now.saturating_sub(updated_since_1601)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn track(state: PlayState, position: u64, length: u64) -> NowPlaying {
        NowPlaying {
            title: "secret title".into(),
            artist: "secret artist".into(),
            album: "secret album".into(),
            state,
            position: secs(position),
            read_at: Instant::now(),
            length: secs(length),
        }
    }

    #[test]
    fn only_spotify_is_chosen_and_a_playing_one_first() {
        let store = "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify";
        assert_eq!(choose([("Brave", true)]), None);
        assert_eq!(choose([("NotSpotify.exe", true), ("Spotify", true)]), None);
        assert_eq!(choose([("Brave", true), ("Spotify.exe", false)]), Some(1));
        assert_eq!(choose([("spotify.exe", false), (store, true)]), Some(1));
        assert_eq!(choose([(store, false), ("Spotify.exe", false)]), Some(0));
    }

    #[test]
    fn the_position_moves_only_while_playing_and_stops_at_the_end() {
        let playing = track(PlayState::Playing, 10, 60);
        let at = |t: &NowPlaying, after| t.position_at(t.read_at + secs(after));
        assert_eq!(at(&playing, 5), secs(15));
        assert_eq!(at(&playing, 500), secs(60));
        assert_eq!(at(&track(PlayState::Paused, 10, 60), 5), secs(10));
        assert_eq!(at(&track(PlayState::Paused, 90, 60), 5), secs(60));
        // Without a length there is no end.
        assert_eq!(at(&track(PlayState::Playing, 10, 0), 500), secs(510));
        // Read later than asked about.
        let before = playing.read_at - secs(3);
        assert_eq!(playing.position_at(before), secs(10));
    }

    #[test]
    fn times_of_windows_are_read() {
        assert_eq!(from_ticks(15_000_001), Duration::from_nanos(1_500_000_100));
        assert_eq!(from_ticks(-1), Duration::ZERO);
        let now = UNIX_EPOCH + secs(100);
        assert_eq!(age(EPOCHS_APART + secs(93), now), secs(7));
        assert_eq!(age(EPOCHS_APART + secs(200), now), Duration::ZERO);
        assert_eq!(age(Duration::ZERO, now), Duration::ZERO);
    }

    #[test]
    fn large_and_empty_covers_are_left_out() {
        let most = MAX_COVER_BYTES as u64;
        assert_eq!(cover_length(0), None);
        assert_eq!(cover_length(1), Some(1));
        assert_eq!(cover_length(most), Some(MAX_COVER_BYTES as u32));
        assert_eq!(cover_length(most + 1), None);
        assert_eq!(cover_length(u64::MAX), None);
    }

    #[test]
    fn debug_output_has_no_names_and_no_picture() {
        let state = MediaState::Track(track(PlayState::Playing, 1, 2));
        let cover = MediaEvent::Cover(Some(Cover(vec![7; 3].into())));
        let text = format!("{:?} {cover:?}", MediaEvent::State(state));
        assert!(!text.contains("secret"), "{text}");
        assert!(text.contains("Playing") && text.contains("Cover(3 bytes)"));
        assert!(!text.contains('7'), "{text}");
    }

    #[test]
    fn only_changes_are_handed_on() {
        let mut events = Vec::new();
        let mut publisher = Publisher::new(|event| events.push(event));
        let cover = |byte| Some(Cover(vec![byte].into()));
        publisher.cover(None);
        publisher.state(MediaState::NotRunning);
        publisher.state(MediaState::NotRunning);
        publisher.cover(cover(1));
        publisher.cover(cover(1));
        publisher.cover(cover(2));
        publisher.cover(None);
        assert_eq!(
            events,
            [
                MediaEvent::State(MediaState::NotRunning),
                MediaEvent::Cover(cover(1)),
                MediaEvent::Cover(cover(2)),
                MediaEvent::Cover(None),
            ]
        );
    }
}
