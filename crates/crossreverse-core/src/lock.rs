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

    /// Waits up to `wait` for the lock, then fails with a message that says
    /// the bottle is busy instead of waiting forever behind a stuck process.
    pub fn acquire_within(bottle_dir: &Path, wait: std::time::Duration) -> Result<Self> {
        let began = std::time::Instant::now();
        loop {
            if let Some(l) = Self::try_acquire(bottle_dir)? {
                return Ok(l);
            }
            if began.elapsed() >= wait {
                return Err(crate::error::Error::Unsupported(format!(
                    "the bottle at {} is busy: another CrossReverse process has been setting it up for over {} seconds. Quit it, or run `crossreverse quit` for this bottle, and try again",
                    bottle_dir.display(),
                    wait.as_secs()
                )));
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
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

    #[test]
    fn waiting_for_a_held_lock_gives_up_with_a_busy_message() {
        let t = tempfile::tempdir().unwrap();
        let _held = BottleLock::acquire(t.path()).unwrap();
        let e = BottleLock::acquire_within(t.path(), std::time::Duration::from_millis(300))
            .unwrap_err()
            .to_string();
        assert!(e.contains("busy"), "{e}");
    }
}
