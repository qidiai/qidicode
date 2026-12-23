//! Vault paths, cross-process file locking, and atomic writes.

use crate::{Result, VaultError};
use fs2::FileExt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Serializes vault writers inside one process (Windows file locks are not
/// reliably exclusive between handles of the same process).
static PROCESS_VAULT_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone)]
pub struct VaultPaths {
    pub root_dir: PathBuf,
    pub vault_file: PathBuf,
    pub lock_file: PathBuf,
    pub audit_file: PathBuf,
}

impl VaultPaths {
    pub fn new(root_dir: impl Into<PathBuf>) -> Self {
        let root_dir = root_dir.into();
        Self {
            vault_file: root_dir.join("vault.json"),
            lock_file: root_dir.join("vault.lock"),
            audit_file: root_dir.join("audit.jsonl"),
            root_dir,
        }
    }

    pub fn for_qidi_home(qidi_home: &Path) -> Self {
        Self::new(qidi_home.join("vault"))
    }

    pub fn ensure_root(&self) -> Result<()> {
        fs::create_dir_all(&self.root_dir)?;
        restrict_dir_permissions(&self.root_dir);
        Ok(())
    }
}

/// Cross-process advisory lock (also serializes separate handles in the same
/// process on Windows). The OS releases the lock if the process dies, so a
/// stale lock can never wedge future runs.
pub struct FileLock {
    file: fs::File,
    _process_guard: MutexGuard<'static, ()>,
}

impl FileLock {
    pub fn acquire(path: &Path) -> Result<Self> {
        let process_guard = PROCESS_VAULT_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(path)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            match file.try_lock_exclusive() {
                Ok(()) => {
                    return Ok(Self {
                        file,
                        _process_guard: process_guard,
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        return Err(VaultError::LockBusy(format!(
                            "another process is writing the vault (lock: {})",
                            path.display()
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(err) => return Err(VaultError::Io(err)),
            }
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Write bytes atomically: same-directory temp file -> write -> fsync -> rename.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        restrict_dir_permissions(parent);
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("vault.json");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp_path = path.with_file_name(format!(
        ".{file_name}.tmp-{}-{nanos}",
        std::process::id()
    ));
    {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)?;
        restrict_file_permissions(&tmp_path);
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    // Never remove the destination first: an interrupted remove would lose
    // the vault. Retry rename in place; the old file stays intact if all
    // attempts fail.
    let mut last_err = None;
    for attempt in 0..5 {
        match fs::rename(&tmp_path, path) {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(err) => {
                last_err = Some(err);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
    if let Some(err) = last_err {
        let _ = fs::remove_file(&tmp_path);
        return Err(VaultError::Io(err));
    }
    Ok(())
}

pub fn restrict_file_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

fn restrict_dir_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}
