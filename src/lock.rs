use std::future::Future;
use std::io;
use std::time::{Duration, SystemTime};

use camino::{Utf8Path, Utf8PathBuf};
use tracing::debug;

use crate::error::Error;
use crate::repo::Repo;
use crate::store::check_id;

const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_POLL: Duration = Duration::from_millis(25);
const LOCK_MAX_AGE: Duration = Duration::from_secs(120);
const PID_GRACE: Duration = Duration::from_secs(10);
const PID_FILE: &str = "pid";
const LOCK_PARENT: &str = "backlog";
const LOCK_DIR: &str = "locks";

async fn lock_path(repo: &Repo, id: &str) -> Result<Utf8PathBuf, Error> {
    let common = repo.git.common_dir().await?;
    Ok(common
        .join(LOCK_PARENT)
        .join(LOCK_DIR)
        .join(format!("{id}.lock")))
}

async fn holder(lock: &Utf8Path) -> Option<u32> {
    tokio::fs::read_to_string(lock.join(PID_FILE))
        .await
        .ok()?
        .trim()
        .parse()
        .ok()
}

async fn age(lock: &Utf8Path) -> Option<Duration> {
    let modified = tokio::fs::metadata(lock).await.ok()?.modified().ok()?;
    SystemTime::now().duration_since(modified).ok()
}

async fn try_acquire(lock: &Utf8Path) -> bool {
    match tokio::fs::create_dir(lock).await {
        Ok(()) => {
            let _ = tokio::fs::write(lock.join(PID_FILE), std::process::id().to_string()).await;
            true
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
        Err(error) => {
            debug!(%error, %lock, "lock directory creation failed");
            false
        }
    }
}

#[cfg(unix)]
async fn process_alive(pid: u32) -> bool {
    tokio::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .is_ok_and(|status| status.success())
}

#[cfg(windows)]
async fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: the handle is checked for null before use and closed exactly once.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return std::io::Error::last_os_error().raw_os_error()
                != i32::try_from(ERROR_INVALID_PARAMETER).ok();
        }
        let mut code = 0_u32;
        let queried = GetExitCodeProcess(handle, &mut code) != 0;
        CloseHandle(handle);
        !queried || i64::from(code) == i64::from(STILL_ACTIVE)
    }
}

#[cfg(not(any(unix, windows)))]
async fn process_alive(_pid: u32) -> bool {
    true
}

async fn holder_alive(lock: &Utf8Path) -> bool {
    let lock_age = age(lock).await;
    let Some(pid) = holder(lock).await else {
        return lock_age.is_none_or(|a| a < PID_GRACE);
    };
    if lock_age.is_some_and(|a| a > LOCK_MAX_AGE) {
        return false;
    }
    process_alive(pid).await
}

async fn break_stale(lock: &Utf8Path) {
    let parked = Utf8PathBuf::from(format!("{lock}.stale-{}", std::process::id()));
    if tokio::fs::rename(lock, &parked).await.is_ok() {
        let _ = tokio::fs::remove_dir_all(&parked).await;
    }
}

pub async fn with_entry_lock<T, F>(repo: &Repo, id: &str, body: F) -> Result<T, Error>
where
    F: Future<Output = Result<T, Error>>,
{
    check_id(id)?;
    let lock = lock_path(repo, id).await?;
    if let Some(parent) = lock.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|source| Error::Io {
                path: parent.to_owned(),
                source,
            })?;
    }
    let deadline = tokio::time::Instant::now() + LOCK_WAIT;
    loop {
        if try_acquire(&lock).await {
            break;
        }
        if !holder_alive(&lock).await {
            break_stale(&lock).await;
        } else if tokio::time::Instant::now() > deadline {
            let holder = holder(&lock)
                .await
                .map_or_else(|| "unknown".to_owned(), |pid| pid.to_string());
            return Err(Error::Locked {
                id: id.to_owned(),
                holder,
                lock,
            });
        } else {
            tokio::time::sleep(LOCK_POLL).await;
        }
    }
    let outcome = body.await;
    let _ = tokio::fs::remove_dir_all(&lock).await;
    outcome
}
