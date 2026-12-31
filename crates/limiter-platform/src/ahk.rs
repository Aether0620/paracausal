//! Running the user's AutoHotkey scripts.
//!
//! Scripts are the `.ahk` files in one folder that the user fills. They run
//! with the same rights as this app, so as administrator if it does.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use thiserror::Error;

/// Why a script could not be started or stopped.
#[derive(Debug, Error)]
pub enum AhkError {
    /// There is no such script in the folder.
    #[error("there is no script named {0}")]
    NotFound(String),
    /// It was started here and still runs.
    #[error("{0} is already running")]
    AlreadyRunning(String),
    /// It was not started here, or has ended.
    #[error("{0} is not running")]
    NotRunning(String),
    /// AutoHotkey, or the version the script needs, is missing.
    #[error("{0} is not installed")]
    NotInstalled(&'static str),
    /// The folder already has a script with this name.
    #[error("there is already a script named {0}")]
    Exists(String),
    /// Not an `.ahk` file.
    #[error("{0} is not an .ahk file")]
    NotAScript(PathBuf),
    /// Reading the folder or starting the program failed.
    #[error("AutoHotkey script error: {0}")]
    Io(#[from] io::Error),
}

/// A script in the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// File name, such as `reload.ahk`.
    pub name: String,
    /// Whether it was started here and still runs.
    pub running: bool,
}

/// The script folder and the scripts started from it. Dropping this leaves
/// them running; call [`Self::stop_all`] to end them.
pub struct ScriptFolder {
    folder: PathBuf,
    /// Only processes started here. An open handle keeps each process id from
    /// being reused, so stopping can never hit another process.
    running: BTreeMap<String, Child>,
}

impl ScriptFolder {
    /// Uses a folder, and creates it if needed.
    pub fn new(folder: PathBuf) -> Result<Self, AhkError> {
        std::fs::create_dir_all(&folder)?;
        Ok(Self {
            folder,
            running: BTreeMap::new(),
        })
    }

    /// The folder, for opening it in Explorer.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Copies a script into the folder and returns its name. Never replaces one
    /// that is there.
    pub fn add(&mut self, script: &Path) -> Result<String, AhkError> {
        let name = script
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| n.to_lowercase().ends_with(".ahk"))
            .ok_or_else(|| AhkError::NotAScript(script.to_owned()))?;
        let mut from = std::fs::File::open(script)?;
        let target = self.folder.join(name);
        let mut to = match std::fs::File::create_new(&target) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                return Err(AhkError::Exists(name.to_owned()));
            }
            file => file?,
        };
        if let Err(error) = io::copy(&mut from, &mut to) {
            drop(to);
            // Half a script must not stay. It is our own new file.
            let _ = std::fs::remove_file(target);
            return Err(error.into());
        }
        Ok(name.to_owned())
    }

    /// Reads the folder. Sorted by name.
    pub fn list(&mut self) -> Result<Vec<Script>, AhkError> {
        self.forget_ended();
        let mut scripts = Vec::new();
        for entry in std::fs::read_dir(&self.folder)? {
            let path = entry?.path();
            let is_script = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("ahk"));
            if !is_script || !path.is_file() {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                scripts.push(Script {
                    name: name.to_owned(),
                    running: self.running.contains_key(name),
                });
            }
        }
        scripts.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(scripts)
    }

    /// Starts a script with the installed AutoHotkey version it asks for.
    pub fn start(&mut self, name: &str) -> Result<(), AhkError> {
        let path = self.startable(name)?;
        let version = required_version(&String::from_utf8_lossy(&std::fs::read(path)?));
        let program = find_program(&install_folders(), version).ok_or(AhkError::NotInstalled(
            match version {
                Some(1) => "AutoHotkey v1",
                Some(_) => "AutoHotkey v2",
                None => "AutoHotkey",
            },
        ))?;
        self.start_with(name, &program)
    }

    /// Starts a script with the given AutoHotkey program.
    pub fn start_with(&mut self, name: &str, program: &Path) -> Result<(), AhkError> {
        let path = self.startable(name)?;
        let child = Command::new(program)
            .arg(path)
            .current_dir(&self.folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        self.running.insert(name.to_owned(), child);
        Ok(())
    }

    /// Ends a script that was started here.
    pub fn stop(&mut self, name: &str) -> Result<(), AhkError> {
        self.forget_ended();
        let not_running = || AhkError::NotRunning(name.to_owned());
        let child = self.running.get_mut(name).ok_or_else(not_running)?;
        child.kill()?;
        child.wait()?;
        self.running.remove(name);
        Ok(())
    }

    /// Ends every script that was started here.
    pub fn stop_all(&mut self) {
        for (_, mut child) in std::mem::take(&mut self.running) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Path of a script, if it is in the folder and not running. Only listed
    /// names are accepted, so a name cannot lead to another folder.
    fn startable(&mut self, name: &str) -> Result<PathBuf, AhkError> {
        let scripts = self.list()?;
        match scripts.iter().find(|s| s.name == name) {
            None => Err(AhkError::NotFound(name.to_owned())),
            Some(script) if script.running => Err(AhkError::AlreadyRunning(name.to_owned())),
            Some(_) => Ok(self.folder.join(name)),
        }
    }

    fn forget_ended(&mut self) {
        self.running
            .retain(|_, child| !matches!(child.try_wait(), Ok(Some(_))));
    }
}

/// Reads the `#Requires AutoHotkey v2.0` line.
fn required_version(script: &str) -> Option<u8> {
    script.lines().find_map(|line| {
        let line = line.trim_start_matches('\u{feff}').trim().to_lowercase();
        let version = line
            .strip_prefix("#requires")?
            .trim()
            .strip_prefix("autohotkey")?
            .trim_start_matches([' ', '\t', '>', '=', 'v']);
        match version.chars().next()? {
            '1' => Some(1),
            '2' => Some(2),
            _ => None,
        }
    })
}

fn install_folders() -> Vec<PathBuf> {
    [("ProgramFiles", ""), ("LOCALAPPDATA", "Programs")]
        .into_iter()
        .filter_map(|(variable, sub)| Some(PathBuf::from(std::env::var_os(variable)?).join(sub)))
        .map(|folder| folder.join("AutoHotkey"))
        .collect()
}

/// Finds AutoHotkey itself rather than its launcher, which would start the
/// script as another process that we could not stop. Without a version, takes
/// v1 first: v2 scripts normally say what they need, old v1 scripts do not.
fn find_program(installs: &[PathBuf], version: Option<u8>) -> Option<PathBuf> {
    let versions = version.map_or(vec![1, 2], |v| vec![v]);
    for version in versions {
        for install in installs {
            let prefix = format!("v{version}");
            let mut folders: Vec<PathBuf> = std::fs::read_dir(install)
                .into_iter()
                .flatten()
                .filter_map(|entry| Some(entry.ok()?.path()))
                .filter(|path| {
                    path.file_name()
                        .is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with(&prefix))
                })
                .collect();
            // Newest first.
            folders.sort();
            folders.reverse();
            if version == 1 {
                // Where v1 installs itself when it is alone.
                folders.push(install.clone());
            }
            let names = ["AutoHotkey64.exe", "AutoHotkeyU64.exe", "AutoHotkey.exe"];
            let found = folders
                .iter()
                .flat_map(|folder| names.map(|name| folder.join(name)))
                .find(|path| path.is_file());
            if found.is_some() {
                return found;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_required_version() {
        let version = required_version;
        assert_eq!(version("\u{feff}#Requires AutoHotkey v2.0\n"), Some(2));
        assert_eq!(version("; hi\r\n  #requires autohotkey >=1.1.33"), Some(1));
        assert_eq!(version("MsgBox v2"), None);
    }

    #[test]
    fn adding_a_script_never_replaces_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut folder = ScriptFolder::new(dir.path().join("Ahk")).unwrap();
        let script = dir.path().join("Jump.AHK");
        std::fs::write(&script, "one").unwrap();
        assert_eq!(folder.add(&script).unwrap(), "Jump.AHK");
        std::fs::write(&script, "two").unwrap();
        assert!(matches!(folder.add(&script), Err(AhkError::Exists(_))));
        let copy = std::fs::read(folder.folder().join("Jump.AHK")).unwrap();
        assert_eq!(copy, b"one");
        let other = dir.path().join("notes.txt");
        std::fs::write(&other, "").unwrap();
        assert!(matches!(folder.add(&other), Err(AhkError::NotAScript(_))));
        assert_eq!(folder.list().unwrap().len(), 1);
    }

    #[test]
    fn finds_the_right_program() {
        let dir = tempfile::tempdir().unwrap();
        let installs = [dir.path().join("missing"), dir.path().to_path_buf()];
        assert_eq!(find_program(&installs, None), None);
        for file in [
            "UX/AutoHotkeyUX.exe",
            "v1.1.37.02/AutoHotkeyU64.exe",
            "v2/AutoHotkey.exe",
            "v2/AutoHotkey64.exe",
        ] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let v1 = Some(dir.path().join("v1.1.37.02").join("AutoHotkeyU64.exe"));
        let v2 = Some(dir.path().join("v2").join("AutoHotkey64.exe"));
        assert_eq!(find_program(&installs, None), v1);
        assert_eq!(find_program(&installs, Some(1)), v1);
        assert_eq!(find_program(&installs, Some(2)), v2);
    }
}
