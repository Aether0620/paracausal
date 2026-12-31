//! Loading and saving settings files.
//!
//! A save writes a new file next to the old one and then swaps it in, so a
//! crash leaves either the old or the new settings. The previous version is
//! kept as `<name>.bak`. A damaged file is always copied to
//! `<name>.corrupt-<time>` before it is replaced.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use crossbeam_channel::{unbounded, Receiver, Sender};
use serde::{de::DeserializeOwned, Serialize};
use thiserror::Error;

/// Why settings could not be loaded or saved.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// A file could not be read or written. After a failed load, do not save:
    /// the settings may still be fine.
    #[error("could not access the settings: {0}")]
    Io(#[from] io::Error),
    /// The settings cannot be written as JSON.
    #[error("could not save the settings: {0}")]
    Json(#[from] serde_json::Error),
}

/// Where loaded settings came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The file itself.
    File,
    /// There is no file yet, so these are the defaults.
    Defaults,
    /// The file was damaged. Tell the user.
    Recovered {
        /// Copy of the damaged file.
        copy: PathBuf,
        /// Whether these are the previous settings, or else the defaults.
        from_backup: bool,
    },
}

/// `%APPDATA%\<app>\<file>`. `None` if Windows does not define that folder.
pub fn default_path(app: &str, file: &str) -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("APPDATA")?);
    Some(folder.join(app).join(file))
}

/// Loads settings, falling back to the backup and then to the defaults if the
/// file is damaged.
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> Result<(T, Source), ConfigError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok((T::default(), Source::Defaults));
        }
        Err(e) => return Err(e.into()),
    };
    if let Ok(settings) = serde_json::from_slice(&bytes) {
        return Ok((settings, Source::File));
    }
    let copy = keep_corrupt(path, &bytes)?;
    let backup: Option<T> = fs::read(with_suffix(path, ".bak"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let from_backup = backup.is_some();
    Ok((
        backup.unwrap_or_default(),
        Source::Recovered { copy, from_backup },
    ))
}

/// Saves settings. Use only one thread per file, such as [`AutoSaver`].
pub fn save<T: Serialize + DeserializeOwned>(path: &Path, settings: &T) -> Result<(), ConfigError> {
    let json = serde_json::to_vec_pretty(settings)?;
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    match fs::read(path) {
        Ok(old) if old == json => return Ok(()),
        // Only a good file may replace the backup.
        Ok(old) if serde_json::from_slice::<T>(&old).is_ok() => {
            fs::write(with_suffix(path, ".bak"), old)?;
        }
        Ok(old) => {
            keep_corrupt(path, &old)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let temp = with_suffix(path, ".tmp");
    let mut file = File::create(&temp)?;
    file.write_all(&json)?;
    // Otherwise a power cut could leave the new name with no content.
    file.sync_all()?;
    drop(file);
    fs::rename(&temp, path)?;
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Copies a damaged file under a new name, unless there is a copy already.
fn keep_corrupt(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut number = 0;
    loop {
        let copy = match number {
            0 => with_suffix(path, &format!(".corrupt-{time}")),
            n => with_suffix(path, &format!(".corrupt-{time}-{n}")),
        };
        match OpenOptions::new().write(true).create_new(true).open(&copy) {
            Ok(mut file) => {
                file.write_all(bytes)?;
                file.sync_all()?;
                return Ok(copy);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read(&copy).is_ok_and(|old| old == bytes) {
                    return Ok(copy);
                }
                number += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Saves in the background, so that dragging a slider does not write the file
/// for every step. Dropping it saves what is left.
pub struct AutoSaver<T> {
    changes: Option<Sender<T>>,
    thread: Option<JoinHandle<()>>,
}

impl<T: Serialize + DeserializeOwned + Send + 'static> AutoSaver<T> {
    /// Saves at most once per `delay`. `on_error` runs on another thread.
    pub fn start(
        path: PathBuf,
        delay: Duration,
        on_error: impl Fn(ConfigError) + Send + 'static,
    ) -> io::Result<Self> {
        let (changes, queue) = unbounded();
        let thread = thread::Builder::new()
            .name("settings".into())
            .spawn(move || run_saver(&queue, &path, delay, &on_error))?;
        Ok(Self {
            changes: Some(changes),
            thread: Some(thread),
        })
    }

    /// Saves these settings within the delay, unless newer ones follow.
    pub fn save(&self, settings: T) {
        if let Some(changes) = &self.changes {
            let _ = changes.send(settings);
        }
    }
}

impl<T> Drop for AutoSaver<T> {
    fn drop(&mut self) {
        self.changes = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_saver<T: Serialize + DeserializeOwned>(
    queue: &Receiver<T>,
    path: &Path,
    delay: Duration,
    on_error: &dyn Fn(ConfigError),
) {
    while let Ok(mut latest) = queue.recv() {
        let deadline = Instant::now() + delay;
        // Ends when the time is up, or at once when the saver is dropped.
        while let Ok(newer) = queue.recv_deadline(deadline) {
            latest = newer;
        }
        if let Err(error) = save(path, &latest) {
            on_error(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use tempfile::{tempdir, TempDir};

    use super::*;

    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    struct Test {
        value: i32,
    }

    fn folder() -> (TempDir, PathBuf) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("new folder").join("settings.json");
        (dir, path)
    }

    fn files(path: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn backup_value(path: &Path) -> i32 {
        let bytes = fs::read(with_suffix(path, ".bak")).unwrap();
        serde_json::from_slice::<Test>(&bytes).unwrap().value
    }

    #[test]
    fn saves_with_a_backup_and_no_leftovers() {
        let (_dir, path) = folder();
        let new = load::<Test>(&path).unwrap();
        assert_eq!(new, (Test::default(), Source::Defaults));
        save(&path, &Test { value: 1 }).unwrap();
        save(&path, &Test { value: 2 }).unwrap();
        // Saving the same again must not push the older version out.
        save(&path, &Test { value: 2 }).unwrap();
        assert_eq!(load(&path).unwrap(), (Test { value: 2 }, Source::File));
        assert_eq!(files(&path), ["settings.json", "settings.json.bak"]);
        assert_eq!(backup_value(&path), 1);
    }

    #[test]
    fn a_damaged_file_is_copied_and_the_backup_used() {
        let (_dir, path) = folder();
        save(&path, &Test { value: 1 }).unwrap();
        save(&path, &Test { value: 2 }).unwrap();
        fs::write(&path, b"{ \xFF broken").unwrap();
        let (settings, source) = load::<Test>(&path).unwrap();
        assert_eq!(settings.value, 1);
        let Source::Recovered { copy, from_backup } = source else {
            panic!("{source:?}");
        };
        assert!(from_backup);
        assert_eq!(fs::read(&copy).unwrap(), b"{ \xFF broken");

        // The damaged file must not replace the good backup.
        save(&path, &Test { value: 3 }).unwrap();
        assert_eq!(backup_value(&path), 1);
        assert_eq!(fs::read(&copy).unwrap(), b"{ \xFF broken");
    }

    #[test]
    fn saving_over_a_file_damaged_later_keeps_a_copy() {
        let (_dir, path) = folder();
        save(&path, &Test { value: 1 }).unwrap();
        fs::write(&path, "broken").unwrap();
        save(&path, &Test { value: 2 }).unwrap();
        let copies: Vec<_> = files(&path)
            .into_iter()
            .filter(|n| n.contains("corrupt"))
            .collect();
        assert_eq!(copies.len(), 1);
        let copy = fs::read(path.with_file_name(&copies[0])).unwrap();
        assert_eq!(copy, b"broken");
    }

    #[test]
    fn an_unreadable_file_is_an_error_not_defaults() {
        let (_dir, path) = folder();
        // A folder with that name cannot be read as a file.
        fs::create_dir_all(&path).unwrap();
        assert!(load::<Test>(&path).is_err());
        assert!(save(&path, &Test::default()).is_err());
    }

    #[test]
    fn auto_saver_writes_the_latest_on_drop() {
        let (_dir, path) = folder();
        let delay = Duration::from_secs(60);
        let saver = AutoSaver::start(path.clone(), delay, |e| panic!("{e}")).unwrap();
        for value in 1..=100 {
            saver.save(Test { value });
        }
        drop(saver);
        assert_eq!(load(&path).unwrap(), (Test { value: 100 }, Source::File));
        // One write, so no older version.
        assert_eq!(files(&path), ["settings.json"]);
    }

    #[test]
    fn real_settings_survive() {
        let (_dir, path) = folder();
        let mut settings = limiter_model::Settings::default();
        settings.general.volume = 55;
        save(&path, &settings).unwrap();
        assert_eq!(load(&path).unwrap(), (settings, Source::File));
    }

    #[test]
    fn real_settings_defaults_round_trip() {
        let (_dir, path) = folder();
        let defaults = limiter_model::Settings::default();
        assert_eq!(
            load::<limiter_model::Settings>(&path).unwrap(),
            (defaults.clone(), Source::Defaults)
        );
        save(&path, &defaults).unwrap();
        assert_eq!(
            load::<limiter_model::Settings>(&path).unwrap(),
            (defaults.clone(), Source::File)
        );
        // Saving the same settings again changes nothing and keeps no backup.
        save(&path, &defaults).unwrap();
        assert_eq!(files(&path), ["settings.json"]);
        assert_eq!(
            load::<limiter_model::Settings>(&path).unwrap(),
            (defaults, Source::File)
        );
    }

    #[test]
    fn real_settings_partial_unknown_and_out_of_range_are_clamped_and_kept() {
        let (_dir, path) = folder();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = br#"{
    "modules": {
        "ron_30k": { "trigger_size": 900, "tolerance": 999999 },
        "p30k": { "slow_delay_secs": -5, "rate_limit_bps": 12, "unknown": true },
        "unknown_module": { "x": 1 }
    },
    "general": { "volume": 999, "traffic_log": false, "background": 5 },
    "from_a_newer_version": { "a": [1, 2, 3] },
    "overlay": "not an object",
    "keybinds": null
}"#;
        fs::write(&path, original).unwrap();

        let (settings, source) = load::<limiter_model::Settings>(&path).unwrap();
        assert_eq!(source, Source::File);
        // Nothing was overwritten or copied: the user's file is kept as it is.
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(files(&path), ["settings.json"]);

        let mut expected = limiter_model::Settings::default();
        expected.modules.ron_30k.trigger_size = 900;
        expected.modules.ron_30k.tolerance = 2_000;
        expected.modules.p30k.slow_delay_secs = 0.1;
        expected.modules.p30k.rate_limit_bps = 1_000;
        expected.general.volume = 100;
        expected.general.traffic_log = false;
        assert_eq!(settings, expected, "unknown fields ignored, rest clamped");

        // The loaded settings save as a clean file that loads back the same.
        save(&path, &settings).unwrap();
        assert_eq!(
            load::<limiter_model::Settings>(&path).unwrap(),
            (expected.clone(), Source::File)
        );
        let written = fs::read_to_string(&path).unwrap();
        assert!(!written.contains("from_a_newer_version"));
        assert!(!written.contains("unknown_module"));
        // The original hand-edited file is the previous version, since it
        // parsed.
        assert_eq!(fs::read(with_suffix(&path, ".bak")).unwrap(), original);
    }

    #[test]
    fn damaged_real_settings_fall_back_to_defaults_without_a_backup() {
        let (_dir, path) = folder();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let damaged = b"{ \"modules\": { \"ron_30k\": ";
        fs::write(&path, damaged).unwrap();

        let (settings, source) = load::<limiter_model::Settings>(&path).unwrap();
        assert_eq!(settings, limiter_model::Settings::default());
        let Source::Recovered { copy, from_backup } = source else {
            panic!("{source:?}");
        };
        assert!(!from_backup);
        assert_eq!(fs::read(&copy).unwrap(), damaged);
        assert_eq!(fs::read(&path).unwrap(), damaged, "the file is left alone");
        assert!(!with_suffix(&path, ".bak").exists());

        // Saving defaults replaces the damaged file but keeps a copy.
        save(&path, &settings).unwrap();
        assert_eq!(
            load::<limiter_model::Settings>(&path).unwrap(),
            (settings.clone(), Source::File)
        );
        let copies: Vec<_> = files(&path)
            .into_iter()
            .filter(|name| name.contains("corrupt"))
            .collect();
        assert!(!copies.is_empty());
        assert_eq!(fs::read(path.with_file_name(&copies[0])).unwrap(), damaged);
        assert!(!with_suffix(&path, ".bak").exists());
    }

    #[test]
    fn damaged_real_settings_fall_back_to_the_backup() {
        let (_dir, path) = folder();
        let mut older = limiter_model::Settings::default();
        older.general.volume = 42;
        older.modules.ron_30k.trigger_size = 700;
        save(&path, &older).unwrap();
        let mut newer = older.clone();
        newer.general.volume = 55;
        save(&path, &newer).unwrap();
        assert_eq!(
            load::<limiter_model::Settings>(&path).unwrap(),
            (newer.clone(), Source::File)
        );

        let damaged = b"{ not json at all";
        fs::write(&path, damaged).unwrap();
        let (settings, source) = load::<limiter_model::Settings>(&path).unwrap();
        assert_eq!(settings, older);
        let Source::Recovered { copy, from_backup } = source else {
            panic!("{source:?}");
        };
        assert!(from_backup);
        assert_eq!(fs::read(&copy).unwrap(), damaged);
        assert_eq!(fs::read(&path).unwrap(), damaged);

        // Saving over the damaged file must not push the good backup out.
        save(&path, &newer).unwrap();
        assert_eq!(
            load::<limiter_model::Settings>(&path).unwrap(),
            (newer.clone(), Source::File)
        );
        let (backup, _) = load::<limiter_model::Settings>(&with_suffix(&path, ".bak")).unwrap();
        assert_eq!(backup, older);
    }
}
