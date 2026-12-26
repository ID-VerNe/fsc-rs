//! Persistent updater scheduling state and staged-installer cleanup.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::types::parse_version;

/// Delay after app launch before the automatic startup update check runs.
pub const STARTUP_CHECK_DELAY_SECS: u64 = 8;
/// Minimum time between automatic update downloads.
pub const DOWNLOAD_THROTTLE_SECS: u64 = 24 * 60 * 60;
/// Delay before the single automatic retry of a failed update download.
pub const RETRY_DELAY_SECS: u64 = 30 * 60;
/// Interval between automatic background checks.
pub const CHECK_INTERVAL_SECS: u64 = 6 * 60 * 60;

/// Current Unix time in seconds (saturating on pre-epoch clocks).
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetryState {
    pub version: String,
    pub due_at: u64,
    #[serde(default)]
    pub attempted: bool,
}

/// Contents of `%LOCALAPPDATA%\fsc-rs\update-state.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PersistedUpdateState {
    pub last_checked_at: Option<u64>,
    pub last_download_at: Option<u64>,
    pub retry: Option<RetryState>,
}

impl PersistedUpdateState {
    /// Loads persisted state; missing or corrupt files fall back to defaults.
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(state) => state,
                Err(err) => {
                    eprintln!("[updater] ignoring corrupt update-state file: {err}");
                    Self::default()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(err) => {
                eprintln!("[updater] failed to read update-state file: {err}");
                Self::default()
            }
        }
    }

    /// Atomically writes the state file (temp file + rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_vec_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }

    pub fn record_check(&mut self, now: u64) {
        self.last_checked_at = Some(now);
    }

    pub fn download_allowed_with(&self, now: u64, throttle_secs: u64) -> bool {
        self.last_download_at
            .is_none_or(|last| now.saturating_sub(last) >= throttle_secs.max(1))
    }

    pub fn record_download(&mut self, now: u64) {
        self.last_download_at = Some(now);
    }

    /// Schedules one automatic download retry 30 minutes after a failure.
    pub fn schedule_retry(&mut self, version: &str, now: u64) {
        if let Some(existing) = &self.retry {
            if existing.version == version && existing.attempted {
                return;
            }
        }
        self.retry = Some(RetryState {
            version: version.to_string(),
            due_at: now.saturating_add(RETRY_DELAY_SECS),
            attempted: false,
        });
    }

    pub fn clear_retry(&mut self) {
        self.retry = None;
    }

    /// Returns the retry version when due, marking it attempted so it runs at most once.
    pub fn take_due_retry(&mut self, now: u64) -> Option<String> {
        let retry = self.retry.as_mut()?;
        if retry.attempted || now < retry.due_at {
            return None;
        }
        retry.attempted = true;
        Some(retry.version.clone())
    }

    pub fn periodic_check_due_with(&self, now: u64, interval_secs: u64) -> bool {
        self.last_checked_at
            .is_some_and(|last| now.saturating_sub(last) >= interval_secs.max(1))
    }
}

/// Removes stale `.part` files and installers no newer than `current_version`.
/// `keep` protects an installer that is currently staged.
pub fn cleanup_old_installers(dir: &Path, current_version: &str, keep: Option<&Path>) -> usize {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "[updater] failed to read updates directory {} during cleanup: {e}",
                    dir.display()
                );
            }
            return 0;
        }
    };
    let current = parse_version(current_version);
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || keep.is_some_and(|k| k == path) {
            continue;
        }
        let is_part = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("part"));
        let stale_installer = if is_part {
            true
        } else {
            path.file_name()
                .and_then(|n| n.to_str())
                .and_then(|name| name.strip_prefix("fsc-rs-"))
                .and_then(|rest| rest.strip_suffix("-setup.exe"))
                .and_then(parse_version)
                .zip(current)
                .is_some_and(|(candidate, current)| candidate <= current)
        };
        if stale_installer {
            match std::fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => eprintln!(
                    "[updater] failed to remove stale updater file {}: {e}",
                    path.display()
                ),
            }
        }
    }
    removed
}

/// Directory where downloaded installers are staged.
pub fn updates_dir() -> PathBuf {
    crate::config::state::default_data_dir().join("updates")
}

/// Default path of the persisted updater state file.
pub fn default_state_path() -> PathBuf {
    crate::config::state::default_data_dir().join("update-state.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_state_roundtrips_and_ignores_corrupt() {
        let dir = std::env::temp_dir().join(format!("fsc_rs_upd_state_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("update-state.json");
        assert_eq!(
            PersistedUpdateState::load(&path),
            PersistedUpdateState::default()
        );

        let mut state = PersistedUpdateState::default();
        state.record_check(1_000);
        state.record_download(2_000);
        state.schedule_retry("2026.1225.190000", 2_000);
        state.save(&path).expect("save state");
        let loaded = PersistedUpdateState::load(&path);
        assert_eq!(loaded, state);
        assert!(loaded.last_checked_at == Some(1_000));
        assert!(loaded.last_download_at == Some(2_000));
        assert_eq!(
            loaded.retry.as_ref().map(|r| r.version.as_str()),
            Some("2026.1225.190000")
        );

        std::fs::write(&path, "not json").unwrap();
        assert_eq!(
            PersistedUpdateState::load(&path),
            PersistedUpdateState::default()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn throttle_retry_and_periodic_due() {
        let mut state = PersistedUpdateState::default();
        assert!(state.download_allowed_with(100, 3600));
        state.record_download(1_000);
        assert!(!state.download_allowed_with(1_100, 3600));
        assert!(state.download_allowed_with(4_600, 3600));

        assert!(!state.periodic_check_due_with(1_000, 600));
        state.record_check(1_000);
        assert!(!state.periodic_check_due_with(1_599, 600));
        assert!(state.periodic_check_due_with(1_600, 600));

        state.schedule_retry("1.2.3", 1_000);
        assert_eq!(state.take_due_retry(1_000 + RETRY_DELAY_SECS - 1), None);
        assert_eq!(
            state.take_due_retry(1_000 + RETRY_DELAY_SECS),
            Some("1.2.3".to_string())
        );
        // At most one automatic retry per version.
        assert_eq!(state.take_due_retry(9_999_999), None);
        state.clear_retry();
        assert!(state.retry.is_none());
    }

    #[test]
    fn cleanup_removes_old_installers_and_parts_but_keeps_current() {
        let dir = std::env::temp_dir().join(format!("fsc_rs_upd_clean_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("fsc-rs-2026.1224.100000-setup.exe");
        let current = dir.join("fsc-rs-2026.1225.100000-setup.exe");
        let newer = dir.join("fsc-rs-2026.1226.100000-setup.exe");
        let part = dir.join("fsc-rs-2026.1226.100000-setup.exe.part");
        for p in [&old, &current, &newer, &part] {
            std::fs::write(p, b"x").unwrap();
        }
        let removed = cleanup_old_installers(&dir, "2026.1225.100000", Some(&current));
        assert_eq!(removed, 2);
        assert!(!old.exists());
        assert!(!part.exists());
        assert!(current.exists());
        assert!(newer.exists());

        // Missing directory is a no-op.
        assert_eq!(
            cleanup_old_installers(&dir.join("missing"), "2026.1225.100000", None),
            0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
