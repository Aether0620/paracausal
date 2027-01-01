//! Where the app keeps its files: the folder `Data` beside the program. At the
//! first start, what earlier versions kept in `%APPDATA%` is copied there.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

const NAME: &str = "Data";
/// Only complete copies are renamed to [`NAME`].
const UNFINISHED: &str = "Data.importing";
/// What is copied. Not the crash and test logs, nor the old saved Bungie key.
const IMPORTED: [&str; 7] = [
    "settings.json",
    "settings.json.bak",
    "run-times.json",
    "run-times.json.bak",
    "Backups",
    "Ahk",
    "Guns",
];
/// Most folders inside each other. Links could make it endless.
const DEPTH: u32 = 16;
/// A virus scanner can keep new files open for a moment.
const RENAME_TRIES: u32 = 20;
const RENAME_GAP: Duration = Duration::from_millis(100);
const ERROR_SHARING_VIOLATION: i32 = 32;

enum Failed {
    /// The folder of the program cannot be written.
    Write(io::Error),
    Import(io::Error),
}

/// The folder to use, and what the user should know. `app` is the folder of the
/// program and `old` the one of earlier versions, which is never changed here.
///
/// If `Data` cannot be used, `old` is, as before. Then `Data` is not created, so
/// that the next start tries again.
pub fn choose(app: &Path, old: Option<&Path>) -> Result<(PathBuf, Option<String>), String> {
    let data = app.join(NAME);
    let failed = match prepare(&data, &app.join(UNFINISHED), old) {
        Ok(()) => return Ok((data, None)),
        Err(failed) => failed,
    };
    let (data, problem) = (
        data.display(),
        match failed {
            Failed::Write(error) => format!("cannot be written: {error}."),
            Failed::Import(error) => format!(
            "was not made, because your earlier settings could not be copied: {error}. The next \
             start tries again."
        ),
        },
    );
    let problem = format!("The folder {data} {problem}");
    match old {
        Some(old) => {
            let text = format!("{problem} This time, {} is used.", old.display());
            Ok((old.to_owned(), Some(text)))
        }
        None => Err(problem),
    }
}

fn prepare(data: &Path, unfinished: &Path, old: Option<&Path>) -> Result<(), Failed> {
    if data.try_exists().map_err(Failed::Write)? {
        return check_writing(data).map_err(Failed::Write);
    }
    // From a start that was interrupted.
    match fs::remove_dir_all(unfinished) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(Failed::Write(error)),
        _ => {}
    }
    fs::create_dir(unfinished).map_err(Failed::Write)?;
    let filled = check_writing(unfinished)
        .map_err(Failed::Write)
        .and_then(|()| import(old, unfinished).map_err(Failed::Import))
        .and_then(|()| rename(unfinished, data).map_err(Failed::Write));
    if filled.is_err() {
        // If this fails, the next start does it.
        let _ = fs::remove_dir_all(unfinished);
    }
    filled
}

fn check_writing(folder: &Path) -> io::Result<()> {
    let file = folder.join("write-test.tmp");
    fs::write(&file, b"test")?;
    fs::remove_file(file)
}

fn import(old: Option<&Path>, to: &Path) -> io::Result<()> {
    let Some(old) = old else {
        return Ok(());
    };
    for name in IMPORTED {
        copy(&old.join(name), &to.join(name), DEPTH)?;
    }
    Ok(())
}

/// Copies a file or folder, if it is there.
fn copy(from: &Path, to: &Path, depth: u32) -> io::Result<()> {
    let info = match fs::metadata(from) {
        Ok(info) => info,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !info.is_dir() {
        // Not `fs::copy`, which would keep a write protection.
        let mut file = File::create_new(to)?;
        io::copy(&mut File::open(from)?, &mut file)?;
        // On the disk before the folder gets its name.
        return file.sync_all();
    }
    if depth == 0 {
        return Err(io::Error::other("there are too many folders in each other"));
    }
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        copy(&entry.path(), &to.join(entry.file_name()), depth - 1)?;
    }
    Ok(())
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 1..RENAME_TRIES {
        match fs::rename(from, to) {
            Err(error)
                if error.kind() == io::ErrorKind::PermissionDenied
                    || error.raw_os_error() == Some(ERROR_SHARING_VIOLATION) =>
            {
                thread::sleep(RENAME_GAP);
            }
            result => return result,
        }
    }
    fs::rename(from, to)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::windows::fs::OpenOptionsExt;
    use std::process::Command;

    use super::*;

    /// A folder for the program, and an old one with something of everything.
    struct Folders {
        _dir: tempfile::TempDir,
        app: PathBuf,
        old: PathBuf,
    }

    impl Folders {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (app, old) = (dir.path().join("app"), dir.path().join("old"));
            fs::create_dir(&app).unwrap();
            for (name, text) in [
                ("settings.json", "the settings"),
                ("settings.json.bak", "the ones before"),
                ("run-times.json", "{}"),
                ("Backups/one.json", "a backup"),
                ("Ahk/mine.ahk", "a script"),
                ("Ahk/lib/more.ahk", "another"),
                ("Guns/Bungie/1.bmp", "a picture"),
                ("Crashes/crash.txt", "a crash"),
                ("TestLogs/log.jsonl", "a log"),
                ("bungie-key.dat", "encrypted"),
            ] {
                let path = old.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
            Self {
                _dir: dir,
                app,
                old,
            }
        }

        fn data(&self) -> PathBuf {
            self.app.join(NAME)
        }

        /// Checks that `Data` is used without a word.
        fn use_data(&self) {
            let chosen = choose(&self.app, Some(&self.old));
            assert_eq!(chosen, Ok((self.data(), None)));
            assert!(!self.app.join(UNFINISHED).exists());
        }

        /// Checks that the old folder is used, and returns what the user is told.
        fn use_old(&self) -> String {
            let (folder, problem) = choose(&self.app, Some(&self.old)).unwrap();
            assert_eq!(folder, self.old);
            let problem = problem.expect("the user is told");
            assert!(problem.contains(&*self.old.to_string_lossy()), "{problem}");
            problem
        }
    }

    /// Every file below the folder.
    fn files(folder: &Path) -> BTreeMap<String, String> {
        let mut files = BTreeMap::new();
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                let inside = super::tests::files(&path).into_iter();
                files.extend(inside.map(|(file, text)| (format!("{name}/{file}"), text)));
            } else {
                files.insert(name, fs::read_to_string(path).unwrap());
            }
        }
        files
    }

    #[test]
    fn the_first_start_copies_the_old_files_and_leaves_them_alone() {
        let f = Folders::new();
        let before = files(&f.old);
        f.use_data();
        assert_eq!(files(&f.old), before);
        let mut expected = before;
        for name in ["Crashes/crash.txt", "TestLogs/log.jsonl", "bungie-key.dat"] {
            assert!(expected.remove(name).is_some());
        }
        assert_eq!(files(&f.data()), expected);
    }

    #[test]
    fn the_second_start_copies_nothing() {
        let f = Folders::new();
        f.use_data();
        fs::write(f.data().join("settings.json"), "changed").unwrap();
        fs::remove_file(f.data().join("run-times.json")).unwrap();
        let before = files(&f.data());
        f.use_data();
        assert_eq!(files(&f.data()), before);
    }

    #[test]
    fn without_old_files_there_is_an_empty_folder() {
        let f = Folders::new();
        for old in [None, Some(f.app.join("nowhere"))] {
            let chosen = choose(&f.app, old.as_deref());
            assert_eq!(chosen, Ok((f.data(), None)));
            assert!(files(&f.data()).is_empty());
            fs::remove_dir(f.data()).unwrap();
        }
    }

    #[test]
    fn an_interrupted_copy_starts_again() {
        let f = Folders::new();
        let unfinished = f.app.join(UNFINISHED);
        fs::create_dir_all(unfinished.join("Ahk")).unwrap();
        fs::write(unfinished.join("settings.json"), "the se").unwrap();
        fs::write(unfinished.join("Ahk").join("gone.ahk"), "").unwrap();
        f.use_data();
        let copied = files(&f.data());
        assert_eq!(copied["settings.json"], "the settings");
        assert!(!copied.contains_key("Ahk/gone.ahk"));
    }

    #[test]
    fn a_failed_copy_is_told_and_does_not_prevent_the_next_one() {
        let f = Folders::new();
        let before = files(&f.old);
        // The last thing that is copied. Nobody else may read it.
        let file = f.old.join("Guns").join("Bungie").join("1.bmp");
        let locked = File::options().read(true).share_mode(0).open(file);
        let problem = f.use_old();
        assert!(problem.contains("could not be copied"), "{problem}");
        assert_eq!(fs::read_dir(&f.app).unwrap().count(), 0);
        drop(locked.unwrap());
        assert_eq!(files(&f.old), before);
        f.use_data();
        assert_eq!(files(&f.data()).len(), 7);
    }

    /// Such as by a virus scanner. Windows then speaks of a sharing violation.
    #[test]
    fn a_folder_that_is_open_for_a_moment_is_still_renamed() {
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        fs::create_dir(&from).unwrap();
        let open = File::options()
            .read(true)
            .share_mode(3) // reading and writing, not renaming
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&from)
            .unwrap();
        let closing = thread::spawn(move || {
            thread::sleep(3 * RENAME_GAP);
            drop(open);
        });
        rename(&from, &to).unwrap();
        assert!(to.exists() && !from.exists());
        closing.join().unwrap();
    }

    #[test]
    fn a_write_protected_file_can_be_changed_after_the_copy() {
        let f = Folders::new();
        let set = |path: &Path, on| {
            let mut permissions = fs::metadata(path).unwrap().permissions();
            permissions.set_readonly(on);
            fs::set_permissions(path, permissions).unwrap();
        };
        let old = f.old.join("settings.json");
        set(&old, true);
        f.use_data();
        fs::write(f.data().join("settings.json"), "new").unwrap();
        assert!(fs::metadata(&old).unwrap().permissions().readonly());
        set(&old, false);
    }

    #[test]
    fn a_folder_that_cannot_be_written_means_the_old_one() {
        let icacls = |folder: &Path, change: &[&str]| {
            let output = Command::new("icacls").arg(folder).args(change).output();
            assert!(output.unwrap().status.success());
        };
        for has_data in [false, true] {
            let f = Folders::new();
            if has_data {
                f.use_data();
            }
            // Nobody may make files or folders, but all can be seen.
            icacls(&f.app, &["/deny", "*S-1-1-0:(OI)(CI)(WD,AD)"]);
            let problems = [f.use_old(), f.use_old()];
            let without_old = choose(&f.app, None);
            icacls(&f.app, &["/remove:d", "*S-1-1-0"]);
            for problem in problems {
                assert!(problem.contains("cannot be written"), "{problem}");
            }
            assert!(without_old.is_err());
            assert_eq!(f.data().exists(), has_data);
            assert!(!f.app.join(UNFINISHED).exists());
            f.use_data();
        }
    }
}
