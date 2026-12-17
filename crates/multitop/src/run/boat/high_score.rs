use std::fs::{self, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::PathBuf;

use crate::boat::Sandbox;

pub(super) struct HighScore {
    path: PathBuf,
    best: usize,
    observed: usize,
}

impl HighScore {
    pub(super) const fn new(path: PathBuf) -> Self {
        Self {
            path,
            best: 0,
            observed: 0,
        }
    }

    pub(super) fn observe(&mut self, inventory: &[Sandbox]) -> Result<Option<usize>, String> {
        let running = inventory.iter().filter(|boat| boat.is_running()).count();
        self.observed = self.observed.max(running);
        if self.observed <= self.best {
            return Ok(None);
        }

        if let Some(parent) = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        // Lock a sibling file so the lock survives atomic replacement of the
        // score. Contention leaves the peak pending for the next discovery.
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_extension("lock"))
            .map_err(|error| error.to_string())?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error.to_string()),
        }
        self.best = match fs::read_to_string(&self.path) {
            Ok(value) => value
                .trim()
                .parse::<usize>()
                .map_err(|error| error.to_string())?,
            Err(error) if error.kind() == ErrorKind::NotFound => 0,
            Err(error) => return Err(error.to_string()),
        };
        if self.observed <= self.best {
            return Ok(None);
        }

        crate::state::write_atomic(&self.path, &format!("{}\n", self.observed))?;
        self.best = self.observed;
        Ok(Some(self.best))
    }
}
