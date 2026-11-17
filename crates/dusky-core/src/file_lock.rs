//! Advisory `flock(2)` exclusive locks shared across dusky-core.

use std::fs::File;
use std::io::{ErrorKind, Result};
use std::time::{Duration, Instant};

const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;
const LOCK_UN: i32 = 8;

/// RAII exclusive advisory lock on an open file descriptor (same inode = same lock domain).
#[derive(Debug)]
pub struct FileLockGuard {
    file: File,
}

impl FileLockGuard {
    /// Attempt a single non-blocking exclusive `flock` on `file`.
    #[cfg(unix)]
    fn try_acquire_once(file: &File) -> Result<bool> {
        use std::os::unix::io::AsRawFd;

        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }

        let fd = file.as_raw_fd();
        // SAFETY: `fd` comes from `file` and remains open for the duration of the call;
        // `LOCK_EX | LOCK_NB` is a valid non-blocking exclusive flock operation.
        let res = unsafe { flock(fd, LOCK_EX | LOCK_NB) };
        if res == 0 {
            return Ok(true);
        }
        let err = std::io::Error::last_os_error();
        match err.kind() {
            ErrorKind::WouldBlock => Ok(false),
            ErrorKind::Interrupted => Err(err),
            _ => Err(err),
        }
    }

    #[cfg(not(unix))]
    fn try_acquire_once(_file: &File) -> Result<bool> {
        Ok(true)
    }

    /// Poll until the exclusive lock is acquired or `timeout` elapses.
    pub fn acquire_exclusive(
        file: File,
        timeout: Duration,
        poll_interval: Duration,
    ) -> Result<Self> {
        let start = Instant::now();
        loop {
            match Self::try_acquire_once(&file) {
                Ok(true) => return Ok(Self { file }),
                Ok(false) => {
                    if start.elapsed() >= timeout {
                        return Err(std::io::Error::new(
                            ErrorKind::TimedOut,
                            "timed out acquiring advisory file lock",
                        ));
                    }
                    std::thread::sleep(poll_interval);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(unix)]
impl Drop for FileLockGuard {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;

        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }

        let fd = self.file.as_raw_fd();
        // SAFETY: `fd` is owned by `self.file` until this `drop` returns; `LOCK_UN` releases the lock.
        unsafe {
            let _ = flock(fd, LOCK_UN);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::sync::{Arc, Barrier};
    use std::thread;

    #[test]
    #[cfg(unix)]
    fn contention_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("contention.lock");
        let file1 = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .unwrap();
        let _held = FileLockGuard::acquire_exclusive(
            file1,
            Duration::from_secs(5),
            Duration::from_millis(1),
        )
        .unwrap();

        let file2 = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let err = FileLockGuard::acquire_exclusive(
            file2,
            Duration::from_millis(80),
            Duration::from_millis(5),
        )
        .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::TimedOut);
    }

    #[test]
    #[cfg(unix)]
    fn second_acquirer_waits_then_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handoff.lock");
        let barrier = Arc::new(Barrier::new(2));

        let path_clone = path.clone();
        let barrier_clone = barrier.clone();
        let t = thread::spawn(move || {
            let file = OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .truncate(false)
                .open(&path_clone)
                .unwrap();
            let _guard = FileLockGuard::acquire_exclusive(
                file,
                Duration::from_secs(2),
                Duration::from_millis(2),
            )
            .unwrap();
            barrier_clone.wait();
            std::thread::sleep(Duration::from_millis(30));
        });

        barrier.wait();
        let file2 = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let guard2 = FileLockGuard::acquire_exclusive(
            file2,
            Duration::from_secs(2),
            Duration::from_millis(2),
        )
        .unwrap();
        drop(guard2);
        t.join().unwrap();
    }
}
