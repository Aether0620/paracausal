//! What the UI shows of the track that is playing.
//!
//! Titles, artists, albums and covers are private: `Debug` leaves them out, and
//! they must not be logged or saved.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Playing or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Playing,
    Paused,
}

/// The track in the player.
#[derive(Clone, PartialEq, Eq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    /// Often empty.
    pub album: String,
    pub state: PlayState,
    /// Position in the track at `read_at`.
    pub position: Duration,
    /// When `position` was true.
    pub read_at: Instant,
    /// Zero if unknown.
    pub length: Duration,
    /// The cover picture as a PNG or JPEG file, if there is one. The same
    /// allocation for as long as the cover stays.
    pub cover: Option<Arc<[u8]>>,
}

impl Track {
    /// The position at `now`: it moves on while playing, up to the length.
    pub fn position_at(&self, now: Instant) -> Duration {
        let moved = match self.state {
            PlayState::Playing => self
                .position
                .saturating_add(now.saturating_duration_since(self.read_at)),
            PlayState::Paused => self.position,
        };
        if self.length.is_zero() {
            moved
        } else {
            moved.min(self.length)
        }
    }
}

impl fmt::Debug for Track {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Track")
            .field("state", &self.state)
            .field("position", &self.position)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

/// What there is to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum NowPlaying {
    /// The player is closed, or has not played yet.
    #[default]
    NotRunning,
    Track(Track),
    /// It could not be asked, with why.
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn track(state: PlayState, length: u64) -> Track {
        Track {
            title: "secret title".into(),
            artist: "secret artist".into(),
            album: "secret album".into(),
            state,
            position: secs(10),
            read_at: Instant::now(),
            length: secs(length),
            cover: Some(vec![77; 3].into()),
        }
    }

    #[test]
    fn the_position_moves_only_while_playing_and_stops_at_the_end() {
        let at = |t: Track, after| t.position_at(t.read_at + secs(after));
        assert_eq!(at(track(PlayState::Playing, 60), 5), secs(15));
        assert_eq!(at(track(PlayState::Playing, 60), 500), secs(60));
        assert_eq!(at(track(PlayState::Playing, 0), 500), secs(510));
        assert_eq!(at(track(PlayState::Paused, 60), 5), secs(10));
    }

    #[test]
    fn debug_output_has_no_names_and_no_picture() {
        let text = format!("{:?}", NowPlaying::Track(track(PlayState::Playing, 60)));
        assert!(!text.contains("secret") && !text.contains("77"), "{text}");
        assert!(text.contains("Playing"));
    }
}
