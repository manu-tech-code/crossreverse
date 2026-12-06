//! Per-bottle advisory lock (CrossOver serialises bottle setup the same way,
//! via `CXBottle::lock_bottle`).

use std::fs::{File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::Path;

use crate::error::{IoContext, Result};

pub const LOCK_FILE: &str = ".crossreverse.lock";

#[derive(Debug)]
pub struct BottleLock {
    file: File,
}

impl BottleLock {
    /// Blocks until the bottle at `bottle_dir` is exclusively locked.
    pub fn acquire(bottle_dir: &Path) -> Result<Self> {
        Self::lock(bottle_dir, libc::LOCK_EX).map(|o| o.expect("blocking lock always succeeds"))
    }

    /// Returns `None` if another process holds the lock.
    pub fn try_acquire(bottle_dir: &Path) -> Result<Option<Self>> {
        Self::lock(bottle_dir, libc::LOCK_EX | libc::LOCK_NB)
    }

    fn lock(bottle_dir: &Path, op: libc::c_int) -> Result<Option<Self>> {
        let path = bottle_dir.join(LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .at(&path)?;
        // SAFETY: flock on a valid, owned file descriptor.
        let rc = unsafe { libc::flock(file.as_raw_fd(), op) };
        if rc == 0 {
            return Ok(Some(BottleLock { file }));
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::WouldBlock {
            return Ok(None);
        }
        Err(err).at(&path)
    }
}

impl Drop for BottleLock {
    fn drop(&mut self) {
        // SAFETY: unlocking our own descriptor; closing would also release it.
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_lock_fails_until_first_is_dropped() {
        let t = tempfile::tempdir().unwrap();
        let first = BottleLock::acquire(t.path()).unwrap();
        assert!(BottleLock::try_acquire(t.path()).unwrap().is_none());
        drop(first);
        assert!(BottleLock::try_acquire(t.path()).unwrap().is_some());
    }
}
