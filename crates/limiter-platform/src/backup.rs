//! Named copies of the settings, made when the user asks for one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{de::DeserializeOwned, Serialize};
use thiserror::Error;

use crate::config::{self, ConfigError};
use crate::system::local_time;

/// Why a backup could not be made or restored.
#[derive(Debug, Error)]
pub enum BackupError {
    /// There is no such backup.
    #[error("there is no backup named {0}")]
    NotFound(String),
    /// The backup is not a readable settings file.
    #[error("the backup {0} is damaged")]
    Damaged(String),
    /// Reading or writing failed.
    #[error("backup error: {0}")]
    Io(#[from] io::Error),
    /// The new backup could not be written.
    #[error(transparent)]
    Save(#[from] ConfigError),
}

/// The folder with the backups.
#[derive(Debug, Clone)]
pub struct BackupFolder(PathBuf);

impl BackupFolder {
    /// Uses a folder. It is created with the first backup.
    pub fn new(folder: PathBuf) -> Self {
        Self(folder)
    }

    /// The folder, for opening it in Explorer.
    pub fn folder(&self) -> &Path {
        &self.0
    }

    /// Saves a backup named after the current time, and returns the name.
    pub fn create<T: Serialize + DeserializeOwned>(
        &self,
        settings: &T,
    ) -> Result<String, BackupError> {
        let time = local_time().file_name();
        let taken = self.list()?;
        let name = (1..)
            .map(|n| match n {
                1 => time.clone(),
                n => format!("{time} ({n})"),
            })
            .find(|name| !taken.contains(name))
            .unwrap_or(time);
        config::save(&self.path(&name), settings)?;
        Ok(name)
    }

    /// Names of all backups, newest first.
    pub fn list(&self) -> Result<Vec<String>, BackupError> {
        let entries = match fs::read_dir(&self.0) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut names = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json") && path.is_file() {
                names.extend(path.file_stem().and_then(|n| n.to_str()).map(str::to_owned));
            }
        }
        names.sort();
        names.reverse();
        Ok(names)
    }

    /// Reads a backup. The file stays, and nothing is saved.
    pub fn restore<T: DeserializeOwned>(&self, name: &str) -> Result<T, BackupError> {
        // Only listed names, so that a name cannot lead to another folder.
        if !self.list()?.iter().any(|n| n == name) {
            return Err(BackupError::NotFound(name.to_owned()));
        }
        let bytes = fs::read(self.path(name))?;
        serde_json::from_slice(&bytes).map_err(|_| BackupError::Damaged(name.to_owned()))
    }

    fn path(&self, name: &str) -> PathBuf {
        // The name contains dots, so `with_extension` would cut it.
        self.0.join(format!("{name}.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backups_are_listed_newest_first_and_restored() {
        let dir = tempfile::tempdir().unwrap();
        let folder = BackupFolder::new(dir.path().join("Backups"));
        assert_eq!(folder.list().unwrap(), Vec::<String>::new());
        // Within the same second, so the second one needs another name.
        let first = folder.create(&1).unwrap();
        let second = folder.create(&2).unwrap();
        assert_ne!(first, second);
        assert_eq!(folder.restore::<i32>(&first).unwrap(), 1);
        assert_eq!(folder.restore::<i32>(&second).unwrap(), 2);

        fs::write(folder.path("0000 old"), "3").unwrap();
        fs::write(folder.path("9999 broken"), "{").unwrap();
        fs::write(folder.0.join("notes.txt"), "4").unwrap();
        let names = folder.list().unwrap();
        assert_eq!(names.len(), 4);
        assert_eq!((&*names[0], &*names[3]), ("9999 broken", "0000 old"));
        assert!(matches!(
            folder.restore::<i32>("9999 broken"),
            Err(BackupError::Damaged(_))
        ));
    }

    #[test]
    fn names_cannot_leave_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("secret.json"), "1").unwrap();
        let folder = BackupFolder::new(dir.path().join("Backups"));
        folder.create(&1).unwrap();
        for name in ["..\\secret", "../secret", "missing", ""] {
            let result = folder.restore::<i32>(name);
            assert!(matches!(result, Err(BackupError::NotFound(_))), "{name}");
        }
    }
}
