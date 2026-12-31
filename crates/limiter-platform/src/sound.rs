//! Short sound effects from WAV and MP3 files.
//!
//! MP3 files are decoded once, by Windows' own Media Foundation, and then
//! treated like WAV files.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use crossbeam_channel::{unbounded, Sender};
use thiserror::Error;
use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
use windows::Win32::Media::MediaFoundation::{
    IMFSourceReader, MFAudioFormat_PCM, MFCreateMediaType, MFCreateSourceReaderFromURL,
    MFMediaType_Audio, MFShutdown, MFStartup, MFSTARTUP_LITE, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use crate::win::wide;

/// Larger files are not short effects. Also the limit after decoding, about
/// two minutes.
const MAX_BYTES: usize = 20 * 1024 * 1024;

/// Why a sound could not be loaded or played.
#[derive(Debug, Error)]
pub enum SoundError {
    /// Reading the file or starting the player failed.
    #[error("could not play the sound: {0}")]
    Io(#[from] std::io::Error),
    /// Not a sound file that can be played.
    #[error("only uncompressed WAV and MP3 files of up to 20 MB and two minutes can be played")]
    Unsupported,
}

/// A sound in memory, ready to play.
#[derive(Clone)]
pub struct Sound(Arc<[u8]>);

impl Sound {
    /// Reads a WAV or MP3 file, at full volume. An MP3 file can take a while.
    pub fn load(path: &Path) -> Result<Self, SoundError> {
        if std::fs::metadata(path)?.len() > MAX_BYTES as u64 {
            return Err(SoundError::Unsupported);
        }
        let mut wav = std::fs::read(path)?;
        if !wav.starts_with(b"RIFF") {
            wav = decode(path).ok_or(SoundError::Unsupported)?;
        }
        // Also checks the format.
        scale(&mut wav, 1.0).ok_or(SoundError::Unsupported)?;
        Ok(Self(wav.into()))
    }

    /// The same sound at 0 to 100 percent of its volume.
    pub fn with_volume(&self, volume: u32) -> Self {
        let mut wav = self.0.to_vec();
        // Cannot fail, since `load` has checked the format.
        let _ = scale(&mut wav, volume.min(100) as f32 / 100.0);
        Self(wav.into())
    }

    /// Starts the sound and returns. Cuts off one that is still playing.
    pub fn play(&self) -> Result<(), SoundError> {
        let wav = self.0.clone();
        thread::Builder::new().name("sound".into()).spawn(move || {
            // SAFETY: `scale` checked the format, and SND_SYNC returns only
            // when Windows no longer uses the data.
            let _ = unsafe {
                PlaySoundW(
                    PCWSTR(wav.as_ptr().cast()),
                    None,
                    SND_MEMORY | SND_SYNC | SND_NODEFAULT,
                )
            };
        })?;
        Ok(())
    }
}

/// Keeps one sound ready. Loads it on a thread of its own, so that nothing
/// waits for a file or a decoder.
pub struct SoundPlayer {
    requests: Sender<(Option<PathBuf>, u32)>,
    ready: Arc<Mutex<Option<Sound>>>,
}

impl SoundPlayer {
    /// Starts without a sound. `failed` is called on the loading thread.
    pub fn start(failed: impl Fn(SoundError) + Send + 'static) -> std::io::Result<Self> {
        let (requests, queue) = unbounded::<(Option<PathBuf>, u32)>();
        let ready = Arc::new(Mutex::new(None));
        let slot = ready.clone();
        thread::Builder::new()
            .name("sound loader".into())
            .spawn(move || {
                let set = |sound| *slot.lock().unwrap_or_else(PoisonError::into_inner) = sound;
                let mut loaded: Option<(PathBuf, Sound)> = None;
                while let Ok(first) = queue.recv() {
                    // Dragging the volume slider asks many times.
                    let (path, volume) = queue.try_iter().last().unwrap_or(first);
                    if loaded.as_ref().map(|(path, _)| path) != path.as_ref() {
                        loaded = None;
                        set(None);
                        if let Some(path) = path {
                            match Sound::load(&path) {
                                Ok(sound) => loaded = Some((path, sound)),
                                Err(error) => failed(error),
                            }
                        }
                    }
                    set(loaded.as_ref().map(|(_, sound)| sound.with_volume(volume)));
                }
            })?;
        Ok(Self { requests, ready })
    }

    /// Changes the sound, its volume or both. Returns at once.
    pub fn load(&self, path: Option<&Path>, volume: u32) {
        // Fails only if the thread is gone, and then there is no sound.
        let _ = self.requests.send((path.map(Path::to_owned), volume));
    }

    /// The sound, once it is loaded.
    pub fn sound(&self) -> Option<Sound> {
        let ready = self.ready.lock();
        ready.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Media Foundation, for as long as this exists.
struct MediaFoundation {
    com: bool,
}

impl MediaFoundation {
    fn start() -> Option<Self> {
        // SAFETY: ended by `drop`, on the same thread.
        unsafe {
            let started = Self {
                com: CoInitializeEx(None, COINIT_MULTITHREADED).is_ok(),
            };
            if MFStartup(MF_VERSION, MFSTARTUP_LITE).is_err() {
                if started.com {
                    CoUninitialize();
                }
                std::mem::forget(started);
                return None;
            }
            Some(started)
        }
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: both were started by `start`.
        unsafe {
            let _ = MFShutdown();
            if self.com {
                CoUninitialize();
            }
        }
    }
}

/// Decodes a sound file to a WAV file in memory. `None` if Windows cannot.
fn decode(path: &Path) -> Option<Vec<u8>> {
    let _running = MediaFoundation::start()?;
    let path = wide(path.to_str()?);
    // SAFETY: the path is null-terminated and outlives the call.
    let reader = unsafe { MFCreateSourceReaderFromURL(PCWSTR(path.as_ptr()), None) }.ok()?;
    read_all(&reader).ok()?
}

/// `None` if the sound is empty or too long.
fn read_all(reader: &IMFSourceReader) -> windows::core::Result<Option<Vec<u8>>> {
    let audio = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    let mut data = Vec::new();
    // SAFETY: all pointers are valid during each call. A buffer is only read
    // between Lock and Unlock, up to the length that Lock reports.
    unsafe {
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(audio, true)?;
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        reader.SetCurrentMediaType(audio, None, &wanted)?;
        loop {
            let (mut flags, mut sample) = (0, None);
            reader.ReadSample(audio, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            // There may be none, such as in a gap.
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut start, mut length) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut start, None, Some(&mut length))?;
                data.extend_from_slice(std::slice::from_raw_parts(start, length as usize));
                buffer.Unlock()?;
            }
            if data.len() > MAX_BYTES {
                return Ok(None);
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        // Only complete once decoding has started.
        let format = reader.GetCurrentMediaType(audio)?;
        let channels = format.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?;
        let rate = format.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
        let bits = format.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)?;
        Ok((!data.is_empty()).then(|| wav_file(channels as u16, rate, bits as u16, &data)))
    }
}

/// An uncompressed WAV file with these samples.
fn wav_file(channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
    let frame = channels * (bits / 8);
    let length = data.len() as u32;
    let mut out = Vec::with_capacity(44 + data.len());
    out.extend(b"RIFF");
    out.extend((36 + length).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0");
    out.extend(channels.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * u32::from(frame)).to_le_bytes());
    out.extend(frame.to_le_bytes());
    out.extend(bits.to_le_bytes());
    out.extend(b"data");
    out.extend(length.to_le_bytes());
    out.extend(data);
    out
}
/// Changes the volume of a WAV file. `None` if the format is not supported.
fn scale(wav: &mut [u8], factor: f32) -> Option<()> {
    if wav.get(..4)? != b"RIFF" || wav.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut format = None;
    let mut at = 12;
    loop {
        let header: [u8; 8] = wav.get(at..at + 8)?.try_into().ok()?;
        let size = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
        at += 8;
        let body = wav.get_mut(at..at.checked_add(size)?)?;
        match &header[..4] {
            b"fmt " => {
                let field = |i: usize| Some(u16::from_le_bytes([*body.get(i)?, *body.get(i + 1)?]));
                let tag = match field(0)? {
                    // Extensible: the real format is further on.
                    0xFFFE => field(24)?,
                    tag => tag,
                };
                format = Some((tag, field(14)?));
            }
            b"data" => return scale_samples(body, format?, factor),
            _ => {}
        }
        // Chunks start at even positions.
        at += size + size % 2;
    }
}

fn scale_samples(data: &mut [u8], format: (u16, u16), factor: f32) -> Option<()> {
    const PCM: u16 = 1;
    const FLOAT: u16 = 3;
    let int = |value: i32| (f64::from(value) * f64::from(factor)) as i32;
    match format {
        (PCM, 8) => data
            .iter_mut()
            .for_each(|s| *s = (int(i32::from(*s) - 128) + 128) as u8),
        (PCM, 16) => data.as_chunks_mut::<2>().0.iter_mut().for_each(|s| {
            let value = i16::from_le_bytes([s[0], s[1]]);
            s.copy_from_slice(&(int(value.into()) as i16).to_le_bytes());
        }),
        (PCM, 24) => data.as_chunks_mut::<3>().0.iter_mut().for_each(|s| {
            let value = i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8;
            s.copy_from_slice(&int(value).to_le_bytes()[..3]);
        }),
        (PCM, 32) => data.as_chunks_mut::<4>().0.iter_mut().for_each(|s| {
            let value = i32::from_le_bytes([s[0], s[1], s[2], s[3]]);
            s.copy_from_slice(&int(value).to_le_bytes());
        }),
        (FLOAT, 32) => data.as_chunks_mut::<4>().0.iter_mut().for_each(|s| {
            let value = f32::from_le_bytes([s[0], s[1], s[2], s[3]]);
            s.copy_from_slice(&(value * factor).to_le_bytes());
        }),
        _ => return None,
    }
    Some(())
}

/// Nothing is played here.
#[cfg(test)]
mod tests {
    use super::*;

    fn wav(tag: u16, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WAVELIST\x03\0\0\0abc\0fmt \x10\0\0\0".to_vec();
        out.extend(tag.to_le_bytes());
        out.extend([0; 12]);
        out.extend(bits.to_le_bytes());
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    fn halved(tag: u16, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut file = wav(tag, bits, data);
        scale(&mut file, 0.5).unwrap();
        file[file.len() - data.len()..].to_vec()
    }

    #[test]
    fn volume_scales_every_format() {
        assert_eq!(halved(1, 8, &[128, 228, 28]), [128, 178, 78]);
        assert_eq!(
            halved(1, 16, &(-1000i16).to_le_bytes()),
            (-500i16).to_le_bytes()
        );
        assert_eq!(
            halved(1, 24, &(-1000i32).to_le_bytes()[..3]),
            (-500i32).to_le_bytes()[..3]
        );
        assert_eq!(
            halved(1, 32, &(-1000i32).to_le_bytes()),
            (-500i32).to_le_bytes()
        );
        assert_eq!(halved(3, 32, &0.5f32.to_le_bytes()), 0.25f32.to_le_bytes());
    }

    #[test]
    fn damaged_and_compressed_files_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sound.wav");
        assert!(matches!(Sound::load(&path), Err(SoundError::Io(_))));
        let good = wav(1, 16, &[1, 2, 3, 4]);
        let mut bad: Vec<Vec<u8>> = (0..good.len()).map(|n| good[..n].to_vec()).collect();
        bad.push(wav(0x55, 16, &[1, 2]));
        for file in bad {
            std::fs::write(&path, file).unwrap();
            let result = Sound::load(&path);
            assert!(matches!(result, Err(SoundError::Unsupported)));
        }
        std::fs::write(&path, &good).unwrap();
        assert!(Sound::load(&path).is_ok_and(|s| s.0[..] == good[..]));
    }

    /// Silent MPEG-1 Layer III frames: 128 kbit/s, 44.1 kHz, stereo.
    fn mp3(frames: usize) -> Vec<u8> {
        let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
        frame.resize(417, 0);
        frame.repeat(frames)
    }

    #[test]
    fn mp3_files_become_wav_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sound.mp3");
        std::fs::write(&path, mp3(40)).unwrap();
        let wav = Sound::load(&path).unwrap().0;
        assert_eq!((&wav[..4], &wav[8..16]), (&b"RIFF"[..], &b"WAVEfmt "[..]));
        assert_eq!(wav[20..24], [1, 0, 2, 0], "PCM, stereo");
        assert_eq!(wav[24..28], 44_100u32.to_le_bytes());
        // One second is 38 frames, or 176400 bytes.
        let length = wav.len() - 44;
        assert!((150_000..200_000).contains(&length), "{length}");
        assert_eq!(wav[40..44], (length as u32).to_le_bytes());

        // About four minutes.
        std::fs::write(&path, mp3(9200)).unwrap();
        let result = Sound::load(&path);
        assert!(matches!(result, Err(SoundError::Unsupported)));
        std::fs::write(&path, b"ID3 but nothing more").unwrap();
        let result = Sound::load(&path);
        assert!(matches!(result, Err(SoundError::Unsupported)));
    }

    #[test]
    fn the_player_loads_elsewhere_and_reports_failures() {
        let (failures, failed) = unbounded();
        let player = SoundPlayer::start(move |error| {
            let _ = failures.send(error.to_string());
        })
        .unwrap();
        let wait = |wanted: &dyn Fn(&Option<Sound>) -> bool| {
            for _ in 0..500 {
                let sound = player.sound();
                if wanted(&sound) {
                    return sound;
                }
                thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("the sound was not loaded");
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sound.wav");
        std::fs::write(&path, wav(1, 16, &1000i16.to_le_bytes())).unwrap();
        player.load(Some(&path), 100);
        wait(&Option::is_some);
        // A new volume does not need the file.
        std::fs::remove_file(&path).unwrap();
        player.load(Some(&path), 50);
        let half = 500i16.to_le_bytes();
        wait(&|sound| sound.as_ref().is_some_and(|s| s.0.ends_with(&half)));
        player.load(None, 50);
        wait(&Option::is_none);
        player.load(Some(&path), 50);
        let error = failed.recv_timeout(std::time::Duration::from_secs(5));
        assert!(error.unwrap().contains("could not play the sound"));
        assert!(player.sound().is_none());
    }
}
