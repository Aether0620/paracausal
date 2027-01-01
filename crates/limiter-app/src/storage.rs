//! The app's own files, all in one folder on this PC.

use std::backtrace::Backtrace;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossbeam_channel::Sender;
use limiter_bungie::GUN_LOOKS;
use limiter_model::{CrashLog, Gun, GunPicture, Secret, Settings, GUN_PICTURE_SIZE};
use limiter_platform::backup::BackupFolder;
use limiter_platform::config::{self, AutoSaver, ConfigError, Source};
use limiter_platform::secret;
use limiter_platform::system::local_time;
use serde::de::DeserializeOwned;

use crate::world::{Bests, GunPictures, Message};

const SAVE_DELAY: Duration = Duration::from_millis(500);
/// The newest crash logs shown, and how much of each.
const CRASH_LOGS: usize = 20;
const CRASH_LOG_SIZE: u64 = 64 * 1024;

/// Reads and writes the files in one folder.
pub struct Storage {
    folder: PathBuf,
    /// `None` if saving could destroy settings that could not be read.
    saver: Option<AutoSaver<Settings>>,
    keep_bests: bool,
    backups: BackupFolder,
}

/// What was read at startup.
pub struct Loaded {
    pub settings: Settings,
    pub bests: Bests,
    /// Text for the user.
    pub problems: Vec<String>,
}

impl Storage {
    /// Loads everything from the folder. Always returns something usable.
    pub fn open(folder: PathBuf, messages: Sender<Message>) -> (Self, Loaded) {
        let mut problems = Vec::new();
        let path = folder.join("settings.json");
        let (settings, saver) = match load::<Settings>(&path, "The settings", &mut problems) {
            Some(settings) => {
                let failed = move |error: ConfigError| {
                    let _ = messages.send(Message::Problem(format!("Not saved: {error}.")));
                };
                match AutoSaver::start(path, SAVE_DELAY, failed) {
                    Ok(saver) => (settings, Some(saver)),
                    Err(error) => {
                        problems.push(format!("Settings will not be saved: {error}."));
                        (settings, None)
                    }
                }
            }
            None => (Settings::default(), None),
        };
        let bests = load::<Bests>(&bests_path(&folder), "The run times", &mut problems);
        let storage = Self {
            saver,
            keep_bests: bests.is_some(),
            backups: BackupFolder::new(folder.join("Backups")),
            folder,
        };
        let loaded = Loaded {
            settings,
            bests: bests.unwrap_or_default(),
            problems,
        };
        (storage, loaded)
    }

    pub fn save_settings(&self, settings: &Settings) {
        if let Some(saver) = &self.saver {
            saver.save(settings.clone());
        }
    }

    /// Writes what has not been saved yet. Nothing is saved after this.
    pub fn finish(&mut self) {
        self.saver = None;
    }

    pub fn save_bests(&self, bests: &Bests) -> Result<(), ConfigError> {
        if self.keep_bests {
            config::save(&bests_path(&self.folder), bests)?;
        }
        Ok(())
    }

    pub fn backups(&self) -> &BackupFolder {
        &self.backups
    }

    /// `None` if there is none. The error does not say more than that.
    pub fn bungie_key(&self) -> Result<Option<Secret>, String> {
        let encrypted = match fs::read(key_path(&self.folder)) {
            Ok(encrypted) => encrypted,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("The Bungie API key could not be read.".into()),
        };
        let key = secret::decrypt(&encrypted).ok();
        let key = key.and_then(|key| limiter_bungie::parse_key(&String::from_utf8(key).ok()?));
        key.map(Some)
            .ok_or_else(|| "The saved Bungie API key cannot be used. Enter it again.".into())
    }

    /// Saves the key encrypted for this Windows user, or deletes it.
    pub fn save_bungie_key(&self, key: Option<&Secret>) -> Result<(), String> {
        let path = key_path(&self.folder);
        let Some(key) = key else {
            return match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    Err(format!("The Bungie API key could not be deleted: {error}."))
                }
                _ => Ok(()),
            };
        };
        let save = || -> io::Result<()> {
            let encrypted = secret::encrypt(key.expose().as_bytes())?;
            fs::create_dir_all(&self.folder)?;
            let new = path.with_extension("new");
            fs::write(&new, encrypted)?;
            fs::rename(new, path)
        };
        save().map_err(|error| format!("The Bungie API key could not be saved: {error}."))
    }

    /// The picture the user took of a gun. `None` if there is none.
    pub fn gun_picture(&self, gun: Gun) -> Result<Option<GunPicture>, String> {
        let file = match fs::File::open(gun_path(&self.folder, gun)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                let gun = gun.label();
                return Err(format!(
                    "The picture of {gun} could not be read: {error}. Capture it again."
                ));
            }
        };
        let mut bytes = Vec::new();
        // One byte more than there may be.
        let read = file.take(BMP_SIZE as u64 + 1).read_to_end(&mut bytes);
        let picture = read.ok().and_then(|_| from_bmp(&bytes));
        picture.map(Some).ok_or_else(|| {
            let gun = gun.label();
            format!("The picture of {gun} is damaged. Capture it again.")
        })
    }

    /// Saves the picture of a gun, or deletes it.
    pub fn save_gun_picture(&self, gun: Gun, picture: Option<&GunPicture>) -> io::Result<()> {
        let path = gun_path(&self.folder, gun);
        let Some(picture) = picture else {
            return match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        };
        write_picture(&path, picture)
    }

    /// Bungie's pictures of the guns. `None` unless all are there, since then
    /// they have to be fetched again anyway.
    pub fn gun_icons(&self) -> Option<GunPictures> {
        let read = |hash| {
            let file = fs::File::open(icon_path(&self.folder, hash)).ok()?;
            let mut bytes = Vec::new();
            file.take(BMP_SIZE as u64 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            from_bmp(&bytes)
        };
        GUN_LOOKS.iter().map(|look| read(look.hash)).collect()
    }

    pub fn save_gun_icons(&self, icons: &GunPictures) -> io::Result<()> {
        for (look, picture) in GUN_LOOKS.iter().zip(icons) {
            write_picture(&icon_path(&self.folder, look.hash), picture)?;
        }
        Ok(())
    }

    pub fn scripts(&self) -> PathBuf {
        self.folder.join("Ahk")
    }

    pub fn test_logs(&self) -> PathBuf {
        self.folder.join("TestLogs")
    }

    /// Newest first.
    pub fn crash_logs(&self) -> Vec<CrashLog> {
        // Without the folder there were no crashes.
        let Ok(entries) = fs::read_dir(crash_folder(&self.folder)) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        files.retain(|path| path.extension().is_some_and(|e| e == "txt"));
        files.sort();
        files.reverse();
        files.truncate(CRASH_LOGS);
        files
            .iter()
            .filter_map(|path| read_log(path).ok())
            .collect()
    }
}

fn bests_path(folder: &Path) -> PathBuf {
    folder.join("run-times.json")
}

fn key_path(folder: &Path) -> PathBuf {
    folder.join("bungie-key.dat")
}

fn gun_path(folder: &Path, gun: Gun) -> PathBuf {
    let name = match gun {
        Gun::Duality => "duality.bmp",
        Gun::Lorentz => "lorentz-driver.bmp",
    };
    folder.join("Guns").join(name)
}

/// Bungie's picture of the item with this hash.
fn icon_path(folder: &Path, hash: u32) -> PathBuf {
    folder
        .join("Guns")
        .join("Bungie")
        .join(format!("{hash}.bmp"))
}

fn write_picture(path: &Path, picture: &GunPicture) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = path.with_extension("new");
    fs::write(&new, to_bmp(picture))?;
    fs::rename(new, path)
}

const BMP_HEADER: usize = 54;
const BMP_SIZE: usize = BMP_HEADER + GUN_PICTURE_SIZE * GUN_PICTURE_SIZE * 3;

/// Start of a bitmap file for a picture with 24 bits per pixel.
fn bmp_header() -> [u8; BMP_HEADER] {
    let size = GUN_PICTURE_SIZE as u32;
    let fields: [(usize, u32); 7] = [
        (2, BMP_SIZE as u32),
        (10, BMP_HEADER as u32),
        // Size of the rest of the header.
        (14, 40),
        (18, size),
        (22, size),
        // One plane, 24 bits.
        (26, 1 | 24 << 16),
        (34, 3 * size * size),
    ];
    let mut header = [0; BMP_HEADER];
    header[..2].copy_from_slice(b"BM");
    for (at, value) in fields {
        header[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    header
}

/// Swaps red and blue, and top and bottom: the way a bitmap file has them.
fn flipped(pixels: &[u8]) -> Vec<u8> {
    let rows = pixels
        .as_chunks::<{ GUN_PICTURE_SIZE * 3 }>()
        .0
        .iter()
        .rev();
    rows.flat_map(|row| row.as_chunks::<3>().0)
        .flat_map(|[r, g, b]| [*b, *g, *r])
        .collect()
}

fn to_bmp(picture: &GunPicture) -> Vec<u8> {
    let mut bytes = bmp_header().to_vec();
    bytes.extend(flipped(picture.rgb()));
    bytes
}

/// Only reads what [`to_bmp`] writes.
fn from_bmp(bytes: &[u8]) -> Option<GunPicture> {
    let pixels = bytes.strip_prefix(&bmp_header())?;
    if bytes.len() != BMP_SIZE {
        return None;
    }
    GunPicture::new(&flipped(pixels))
}

fn crash_folder(folder: &Path) -> PathBuf {
    folder.join("Crashes")
}

/// `None` if there is a file that could not be read. It must not be replaced.
fn load<T: DeserializeOwned + Default>(
    path: &Path,
    what: &str,
    problems: &mut Vec<String>,
) -> Option<T> {
    match config::load(path) {
        Ok((value, Source::File | Source::Defaults)) => Some(value),
        Ok((value, Source::Recovered { copy, from_backup })) => {
            let now = if from_backup {
                "The previous version is used"
            } else {
                "The defaults are used"
            };
            let copy = copy.display();
            problems.push(format!("{what} were damaged. {now}. A copy is in {copy}."));
            Some(value)
        }
        Err(error) => {
            problems.push(format!(
                "{what} could not be read, so changes are not saved this time: {error}."
            ));
            None
        }
    }
}

fn read_log(path: &Path) -> io::Result<CrashLog> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(CRASH_LOG_SIZE)
        .read_to_end(&mut bytes)?;
    let name = path.file_stem().unwrap_or_default();
    Ok(CrashLog {
        name: name.to_string_lossy().into_owned(),
        text: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

/// From now on, writes every panic to a file. It stays on this PC.
pub fn log_crashes(folder: &Path) {
    let folder = crash_folder(folder);
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed").to_owned();
        let trace = Backtrace::force_capture();
        // There is nothing left to do if this fails.
        let _ = write_crash(&folder, &format!("Thread: {name}\n{info}\n\n{trace}\n"));
        default(info);
    }));
}

fn write_crash(folder: &Path, text: &str) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let time = local_time().file_name();
    for number in 1..100 {
        let name = match number {
            1 => format!("{time}.txt"),
            n => format!("{time} ({n}).txt"),
        };
        match fs::File::create_new(folder.join(name)) {
            Ok(mut file) => {
                let version = env!("CARGO_PKG_VERSION");
                return io::Write::write_all(
                    &mut file,
                    format!("Limiter {version}\n{text}").as_bytes(),
                );
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::unbounded;

    fn open(folder: &Path) -> (Storage, Loaded) {
        Storage::open(folder.to_owned(), unbounded().0)
    }

    #[test]
    fn settings_and_run_times_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (mut storage, mut loaded) = open(dir.path());
        assert_eq!(loaded.problems, Vec::<String>::new());
        loaded.settings.general.volume = 77;
        storage.save_settings(&loaded.settings);
        let bests = Bests::from([(String::new(), Duration::from_secs(61))]);
        storage.save_bests(&bests).unwrap();
        storage.finish();
        let (_storage, loaded) = open(dir.path());
        assert_eq!(loaded.settings.general.volume, 77);
        assert_eq!(loaded.bests, bests);
    }

    #[test]
    fn the_bungie_key_is_only_kept_encrypted() {
        const KEY: &str = "0123456789abcdef0123456789abcdef";
        let dir = tempfile::tempdir().unwrap();
        let (mut storage, loaded) = open(dir.path());
        assert_eq!(storage.bungie_key(), Ok(None));
        let key = Secret::new(KEY);
        storage.save_bungie_key(Some(&key)).unwrap();
        storage.save_settings(&loaded.settings);
        storage.backups().create(&loaded.settings).unwrap();
        storage.finish();
        assert_eq!(open(dir.path()).0.bungie_key(), Ok(Some(key)));

        // Not in any file, the backups included.
        let mut folders = vec![dir.path().to_owned()];
        let mut files = 0;
        while let Some(folder) = folders.pop() {
            for path in fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()) {
                if path.is_dir() {
                    folders.push(path);
                } else {
                    files += 1;
                    let content = fs::read(&path).unwrap();
                    let text = String::from_utf8_lossy(&content).replace('\0', "");
                    assert!(!text.contains(KEY), "{}", path.display());
                }
            }
        }
        assert_eq!(files, 3, "settings, a backup and the key");

        fs::write(key_path(dir.path()), KEY).unwrap();
        let error = storage.bungie_key().unwrap_err();
        assert!(!error.contains(KEY), "{error}");
        storage.save_bungie_key(None).unwrap();
        storage.save_bungie_key(None).unwrap();
        assert!(!key_path(dir.path()).exists());
    }

    #[test]
    fn gun_pictures_are_kept_next_to_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let (mut storage, loaded) = open(dir.path());
        let rgb: Vec<u8> = (0..GUN_PICTURE_SIZE * GUN_PICTURE_SIZE * 3)
            .map(|i| (i % 251) as u8)
            .collect();
        let picture = GunPicture::new(&rgb).unwrap();
        for gun in Gun::ALL {
            assert_eq!(storage.gun_picture(gun), Ok(None));
        }
        storage
            .save_gun_picture(Gun::Lorentz, Some(&picture))
            .unwrap();
        storage.save_settings(&loaded.settings);
        storage.finish();
        let storage = open(dir.path()).0;
        assert_eq!(storage.gun_picture(Gun::Lorentz), Ok(Some(picture)));
        assert_eq!(storage.gun_picture(Gun::Duality), Ok(None));

        // A normal picture file: the last row comes first, blue before red.
        let path = gun_path(dir.path(), Gun::Lorentz);
        let file = fs::read(&path).unwrap();
        let last_row = (GUN_PICTURE_SIZE - 1) * GUN_PICTURE_SIZE * 3;
        assert_eq!(file.len(), BMP_SIZE);
        assert_eq!(
            file[54..57],
            [rgb[last_row + 2], rgb[last_row + 1], rgb[last_row]]
        );
        assert_eq!(&file[..2], b"BM");

        let mut long = file.clone();
        long.push(0);
        for damaged in [&file[..500], &long, &[][..], &[7; BMP_SIZE][..]] {
            fs::write(&path, damaged).unwrap();
            let error = storage.gun_picture(Gun::Lorentz).unwrap_err();
            assert!(error.contains("Lorentz Driver is damaged"), "{error}");
        }
        storage.save_gun_picture(Gun::Lorentz, None).unwrap();
        storage.save_gun_picture(Gun::Lorentz, None).unwrap();
        assert_eq!(storage.gun_picture(Gun::Lorentz), Ok(None));
    }

    #[test]
    fn bungies_pictures_are_kept_and_only_used_if_all_are_there() {
        let dir = tempfile::tempdir().unwrap();
        let (storage, _) = open(dir.path());
        assert_eq!(storage.gun_icons(), None);
        let size = GUN_PICTURE_SIZE * GUN_PICTURE_SIZE * 3;
        let icons: Vec<_> = (0..GUN_LOOKS.len())
            .map(|n| GunPicture::new(&vec![n as u8; size]).unwrap())
            .collect();
        storage.save_gun_icons(&icons).unwrap();
        assert_eq!(storage.gun_icons().as_ref(), Some(&icons));
        // The user's own ones are something else.
        for gun in Gun::ALL {
            assert_eq!(storage.gun_picture(gun), Ok(None));
        }
        let path = icon_path(dir.path(), GUN_LOOKS[4].hash);
        fs::write(&path, b"BM").unwrap();
        assert_eq!(storage.gun_icons(), None);
        storage.save_gun_icons(&icons).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(storage.gun_icons(), None);
    }

    #[test]
    fn settings_with_removed_modules_are_not_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let file = include_str!("../../limiter-model/tests/preview5.json");
        fs::write(&path, file).unwrap();
        let (mut storage, loaded) = open(dir.path());
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        assert_eq!(loaded.settings.swaps.quick_open.delay_ms, 650);
        // The first save keeps the old file as the previous version.
        storage.save_settings(&loaded.settings);
        storage.finish();
        let kept = fs::read_to_string(dir.path().join("settings.json.bak")).unwrap();
        assert_eq!(kept, file);
        assert!(!fs::read_to_string(&path).unwrap().contains("drip_flush"));
        assert_eq!(open(dir.path()).1.settings, loaded.settings);
        let names = fs::read_dir(dir.path()).unwrap();
        let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        assert!(!names.into_iter().any(|name| name.contains("corrupt")));
    }

    #[test]
    fn damaged_settings_are_reported_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("settings.json"), "{ broken").unwrap();
        let (mut storage, loaded) = open(dir.path());
        assert_eq!(loaded.problems.len(), 1);
        storage.save_settings(&Settings::default());
        storage.finish();
        let names = fs::read_dir(dir.path()).unwrap().flatten();
        let copy = names
            .map(|entry| entry.path())
            .find(|path| path.to_string_lossy().contains("corrupt"))
            .unwrap();
        assert_eq!(fs::read_to_string(copy).unwrap(), "{ broken");
    }

    #[test]
    fn partial_and_out_of_range_settings_load_without_problems() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let original = r#"{"general":{"volume":9999},"from_a_newer_version":{"x":1}}"#;
        fs::write(&path, original).unwrap();
        let (mut storage, loaded) = open(dir.path());
        assert_eq!(loaded.problems, Vec::<String>::new());
        assert_eq!(loaded.settings.general.volume, 100);
        assert!(storage.saver.is_some());
        // Reading does not touch the file.
        assert_eq!(fs::read_to_string(&path).unwrap(), original);

        storage.save_settings(&loaded.settings);
        storage.finish();
        let mut names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        names.sort();
        // The old file was readable, so it becomes the backup.
        assert_eq!(names, ["settings.json", "settings.json.bak"]);
        assert_eq!(
            fs::read_to_string(dir.path().join("settings.json.bak")).unwrap(),
            original
        );
        let (_storage, loaded) = open(dir.path());
        assert_eq!(loaded.problems, Vec::<String>::new());
        assert_eq!(loaded.settings.general.volume, 100);
    }

    #[test]
    fn unreadable_settings_are_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        // A folder with that name can be seen, but not read as a file.
        fs::create_dir(dir.path().join("settings.json")).unwrap();
        let (mut storage, loaded) = open(dir.path());
        assert_eq!(loaded.problems.len(), 1);
        assert!(storage.saver.is_none());
        storage.save_settings(&Settings::default());
        storage.finish();
        assert!(dir.path().join("settings.json").is_dir());
    }

    #[test]
    fn crash_logs_are_listed_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let (storage, _) = open(dir.path());
        assert!(storage.crash_logs().is_empty());
        let folder = crash_folder(dir.path());
        write_crash(&folder, "one").unwrap();
        write_crash(&folder, "two").unwrap();
        fs::write(folder.join("0000 old.txt"), "old").unwrap();
        fs::write(folder.join("other.dat"), "").unwrap();
        let logs = storage.crash_logs();
        assert_eq!(logs.len(), 3);
        assert_eq!(logs[2].name, "0000 old");
        assert!(logs[0].text.starts_with("Limiter "));
    }
}
