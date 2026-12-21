//! An exclusive `flock` on a file, released when it drops or when the process ends (also on a kill). The file is
//! opened with `O_NOFOLLOW` and mode 0600, and is not inherited by child processes (`O_CLOEXEC`, as Rust opens files).

use larch_core::Error;
use std::path::Path;

pub struct Lock(#[allow(dead_code)] std::fs::File);

impl Lock {
    /// Waits for the lock.
    pub fn take(path: &Path) -> Result<Lock, Error> {
        Self::flock(path, true).map(|lock| lock.expect("a lock that waits is taken"))
    }

    /// The lock, or None when another process holds it.
    pub fn try_take(path: &Path) -> Result<Option<Lock>, Error> {
        Self::flock(path, false)
    }

    fn flock(path: &Path, wait: bool) -> Result<Option<Lock>, Error> {
        let mut options = std::fs::OpenOptions::new();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW).mode(0o600);
        }
        let file = options.open(path).map_err(|e| format!("cannot open the lock {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let operation = if wait { libc::LOCK_EX } else { libc::LOCK_EX | libc::LOCK_NB };
            // SAFETY: the descriptor belongs to `file`, which lives as long as the lock.
            if unsafe { libc::flock(file.as_raw_fd(), operation) } != 0 {
                let error = std::io::Error::last_os_error();
                if !wait && error.raw_os_error() == Some(libc::EWOULDBLOCK) {
                    return Ok(None);
                }
                return Err(format!("cannot lock {}: {error}", path.display()).into());
            }
        }
        #[cfg(not(unix))]
        let _ = wait;
        Ok(Some(Lock(file)))
    }
}
