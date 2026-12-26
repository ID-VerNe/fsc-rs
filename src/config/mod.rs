//! Configuration persistence (`fsc.db` Delphi `TPF0` codec, typed
//! [`ProgramSettings`], local app state) and cross-platform atomic file
//! replacement ([`atomic_write_with`] / [`atomic_write_bytes`], backed by
//! `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH` on
//! Windows).

pub mod settings;
pub mod state;
pub mod tpf0;

pub use settings::{IconSize, ProgramSettings, SingleKeyShortcutMode};
pub use tpf0::Root;

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// RAII guard that removes a temporary file on drop unless disarmed after a
/// successful atomic replace.
struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(windows)]
fn atomic_replace(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(
            lpExistingFileName: *const u16,
            lpNewFileName: *const u16,
            dwFlags: u32,
        ) -> i32;
    }

    let src_w: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let ok = unsafe {
        MoveFileExW(
            src_w.as_ptr(),
            dst_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn atomic_replace(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::rename(src, dst)
}

/// Atomically write to `path` by creating a unique temp file in the same
/// directory, invoking `write_fn`, flushing & syncing to disk (`sync_all`),
/// closing the handle, and atomically replacing `path` without ever deleting
/// the existing target first.
pub fn atomic_write_with<F>(path: &Path, write_fn: F) -> std::io::Result<()>
where
    F: FnOnce(&mut File) -> std::io::Result<()>,
{
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let base_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("fsc");
    let pid = std::process::id();

    let (mut file, tmp_path) = {
        let mut last_err = None;
        let mut created = None;
        for _ in 0..64 {
            let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".{base_name}.tmp.{pid}.{seq}"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(f) => {
                    created = Some((f, candidate));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_err = Some(e);
                }
                Err(e) => return Err(e),
            }
        }
        match created {
            Some(pair) => pair,
            None => {
                return Err(last_err.unwrap_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "failed to allocate unique temp file",
                    )
                }));
            }
        }
    };

    let mut guard = TempFileGuard::new(tmp_path.clone());
    write_fn(&mut file)?;
    file.flush()?;
    file.sync_all()?;
    // Close the file handle before replacing (required on Windows).
    drop(file);

    atomic_replace(&tmp_path, path)?;
    guard.disarm();
    Ok(())
}

/// Atomically write `bytes` to `path` using [`atomic_write_with`].
pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atomic_write_with(path, |file| file.write_all(bytes))
}

#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    Codec(tpf0::Error),
    WrongClass(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(e) => write!(f, "{e}"),
            LoadError::Codec(e) => write!(f, "fsc.db: {e}"),
            LoadError::WrongClass(c) => write!(f, "fsc.db: unexpected root class {c:?}"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<std::io::Error> for LoadError {
    fn from(e: std::io::Error) -> Self {
        LoadError::Io(e)
    }
}

impl From<tpf0::Error> for LoadError {
    fn from(e: tpf0::Error) -> Self {
        LoadError::Codec(e)
    }
}

/// Reads `fsc.db` and decodes it into the typed settings struct.
pub fn load(path: &Path) -> Result<ProgramSettings, LoadError> {
    let bytes = std::fs::read(path)?;
    let root = tpf0::parse(&bytes)?;
    if root.class != b"TProgramSettings" {
        return Err(LoadError::WrongClass(
            String::from_utf8_lossy(&root.class).into_owned(),
        ));
    }
    Ok(ProgramSettings::from_props(root.props))
}

/// Encodes settings back to the exact `fsc.db` byte layout.
pub fn to_bytes(s: &ProgramSettings) -> Vec<u8> {
    tpf0::encode(&Root {
        class: b"TProgramSettings".to_vec(),
        name: Vec::new(),
        props: s.to_props(),
    })
}

pub fn save(path: &Path, s: &ProgramSettings) -> Result<(), LoadError> {
    atomic_write_bytes(path, &to_bytes(s))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_creates_overwrites_and_preserves_original_on_error() {
        let dir = std::env::temp_dir().join(format!("fsc_rs_atomic_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("sample.bin");

        atomic_write_bytes(&path, b"first-version").expect("initial atomic write");
        assert_eq!(std::fs::read(&path).unwrap(), b"first-version");

        atomic_write_bytes(&path, b"second-version").expect("overwrite atomic write");
        assert_eq!(std::fs::read(&path).unwrap(), b"second-version");

        // If the writer fails mid-way, the existing file must remain untouched
        // and no temporary file may be left behind.
        let err = atomic_write_with(&path, |f| {
            f.write_all(b"partial-corrupt")?;
            Err(std::io::Error::other("simulated write failure"))
        });
        assert!(err.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"second-version");

        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .collect();
        assert_eq!(entries.len(), 1, "no leftover temp files: {entries:?}");

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
