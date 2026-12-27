//! Core updater data types and timestamp-version helpers.
//!
//! Release versions use China Standard Time (UTC+8) build timestamps in
//! `<yyyy>.<MMdd>.<HHmmss>` form (for example `2026.1225.181601`), with release
//! tags `v<version>`. The release workflow injects the version through
//! `FSC_RS_RELEASE_VERSION`; local builds fall back to the `Cargo.toml` baseline.

use std::path::PathBuf;

/// Version compiled into this binary.
pub fn current_version() -> &'static str {
    option_env!("FSC_RS_RELEASE_VERSION")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// Numeric three-part version. Zero-padded timestamp fields make [`Ord`]
/// match chronological order across seconds, days and years.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

/// Parses `v2026.1225.181601`, `v1.2.3`, `1.2.3-beta`, or `1.2` into a
/// comparable [`Version`]. Non-numeric or negative fields are rejected.
pub fn parse_version(raw: &str) -> Option<Version> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parse_part(parts.next()?)?;
    let minor = match parts.next() {
        Some(part) => parse_part(part)?,
        None => 0,
    };
    let patch = match parts.next() {
        Some(part) => parse_part(part)?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(Version {
        major,
        minor,
        patch,
    })
}

fn parse_part(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

/// Returns `true` when `candidate` is strictly newer than `current`.
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    matches!(
        (parse_version(candidate), parse_version(current)),
        (Some(candidate), Some(current)) if candidate > current
    )
}

/// Information about an available newer release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    /// Version without the leading `v`, e.g. `2026.1225.181601`.
    pub version: String,
    pub html_url: String,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    /// Lower-case hex SHA-256 from the signed manifest / signed SHA256SUMS.
    pub sha256: Option<String>,
    /// Release notes (Markdown) from the manifest or GitHub release body.
    pub notes: String,
}

/// Typed category for an update failure so the UI can show plain-language
/// localized messages while keeping raw diagnostics for logs and Details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateErrorKind {
    Network,
    Verification,
    InstallerLaunch,
    ServiceUnavailable,
}

/// Structured update error separating the user-facing category from raw
/// technical diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateError {
    pub kind: UpdateErrorKind,
    pub details: String,
}

impl UpdateError {
    pub fn new(kind: UpdateErrorKind, details: impl Into<String>) -> Self {
        Self {
            kind,
            details: details.into(),
        }
    }

    pub fn from_details(details: impl Into<String>) -> Self {
        let details = details.into();
        let kind = classify_error_details(&details);
        Self { kind, details }
    }

    pub fn installer_launch(details: impl Into<String>) -> Self {
        Self::new(UpdateErrorKind::InstallerLaunch, details)
    }

    pub fn service_unavailable(details: impl Into<String>) -> Self {
        Self::new(UpdateErrorKind::ServiceUnavailable, details)
    }
}

/// Classifies raw updater error diagnostics into a user-facing category.
pub fn classify_error_details(details: &str) -> UpdateErrorKind {
    let lower = details.to_ascii_lowercase();
    if lower.contains("service unavailable")
        || lower.contains("lock poisoned")
        || lower.contains("failed to initialize update service")
        || lower.contains("failed to start manual check thread")
    {
        return UpdateErrorKind::ServiceUnavailable;
    }
    if lower.contains("launch installer") || lower.contains("installer not found") {
        return UpdateErrorKind::InstallerLaunch;
    }
    if lower.contains("signature")
        || lower.contains("ed25519")
        || lower.contains("sha-256")
        || lower.contains("sha256")
        || lower.contains("checksum")
        || lower.contains("signed")
        || lower.contains("size mismatch")
        || lower.contains("public key")
        || lower.contains("installer entry is incomplete")
    {
        return UpdateErrorKind::Verification;
    }
    UpdateErrorKind::Network
}

/// Runtime update lifecycle shared between the shell and the worker thread.
#[derive(Debug, Clone, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(UpdateInfo),
    Downloading {
        info: UpdateInfo,
        downloaded: u64,
        total: Option<u64>,
        speed_bps: u64,
    },
    Ready {
        info: UpdateInfo,
        installer: PathBuf,
    },
    Failed(UpdateError),
}

impl UpdateState {
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Downloading { .. })
    }
}

/// What caused an update check; controls throttling and UI notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckTrigger {
    /// User clicked "Check for Updates...".
    Manual,
    /// Delayed automatic check shortly after app launch.
    Startup,
    /// Periodic 6-hour background check.
    Scheduled,
    /// Single automatic retry 30 minutes after a failed download.
    Retry,
}

impl CheckTrigger {
    pub fn as_usize(self) -> usize {
        match self {
            Self::Manual => 0,
            Self::Startup => 1,
            Self::Scheduled => 2,
            Self::Retry => 3,
        }
    }

    pub fn from_usize(value: usize) -> Self {
        match value {
            0 => Self::Manual,
            1 => Self::Startup,
            2 => Self::Scheduled,
            _ => Self::Retry,
        }
    }
}

/// Human-readable byte count used in status/log messages.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Default minimum interval between progress UI notifications.
pub const PROGRESS_THROTTLE_MS: u64 = 100;

/// Time-based progress notification throttle that always emits on the first
/// sample and on completion (`downloaded >= total`).
#[derive(Debug, Clone)]
pub struct ProgressThrottle {
    min_interval_ms: u64,
    last_emit_ms: Option<u64>,
}

impl ProgressThrottle {
    pub fn new(min_interval_ms: u64) -> Self {
        Self {
            min_interval_ms,
            last_emit_ms: None,
        }
    }

    /// Returns `true` when a progress sample at `elapsed_ms` should be emitted.
    pub fn should_emit(&mut self, elapsed_ms: u64, downloaded: u64, total: Option<u64>) -> bool {
        let is_complete = total.is_some_and(|t| t > 0 && downloaded >= t);
        let due = match self.last_emit_ms {
            None => true,
            Some(prev) => elapsed_ms.saturating_sub(prev) >= self.min_interval_ms,
        };
        if due || is_complete {
            self.last_emit_ms = Some(elapsed_ms);
            true
        } else {
            false
        }
    }
}

/// Computes integer percentage `0..=100` when `total` is known and positive.
pub fn download_percentage(downloaded: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|t| *t > 0)?;
    let pct = ((downloaded as f64 / total as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8;
    Some(pct)
}

/// One-line status summary for logs and CLI output.
pub fn describe_state(state: &UpdateState) -> String {
    match state {
        UpdateState::Idle => "idle".to_string(),
        UpdateState::Checking => "checking for updates".to_string(),
        UpdateState::UpToDate => format!("up to date (v{})", current_version()),
        UpdateState::Available(info) => format!("update v{} available", info.version),
        UpdateState::Downloading {
            info,
            downloaded,
            total,
            speed_bps,
        } => {
            let mut text = format!(
                "downloading v{} ({}",
                info.version,
                format_bytes(*downloaded)
            );
            if let Some(total) = total {
                let pct = if *total > 0 {
                    ((*downloaded as f64 / *total as f64) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                };
                text.push_str(&format!(" / {}, {pct:.0}%", format_bytes(*total)));
            }
            if *speed_bps > 0 {
                text.push_str(&format!(", {}/s", format_bytes(*speed_bps)));
            }
            text.push(')');
            text
        }
        UpdateState::Ready { info, installer } => {
            format!("update v{} ready at {}", info.version, installer.display())
        }
        UpdateState::Failed(err) => format!("failed: {}", err.details),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timestamp_and_legacy_versions() {
        assert_eq!(
            parse_version("v2026.1225.181601"),
            Some(Version {
                major: 2026,
                minor: 1225,
                patch: 181601,
            })
        );
        assert_eq!(
            parse_version("1.2.3-beta"),
            Some(Version {
                major: 1,
                minor: 2,
                patch: 3,
            })
        );
        assert_eq!(
            parse_version("v1.2"),
            Some(Version {
                major: 1,
                minor: 2,
                patch: 0,
            })
        );
        assert_eq!(
            parse_version("V7"),
            Some(Version {
                major: 7,
                minor: 0,
                patch: 0
            })
        );
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("v"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("1..3"), None);
        assert_eq!(parse_version("1.-2.3"), None);
        assert_eq!(parse_version("abc"), None);
    }

    #[test]
    fn timestamp_versions_order_chronologically() {
        assert!(is_newer_version("2026.1225.181601", "2026.1225.181600"));
        assert!(is_newer_version("2026.1226.000001", "2026.1225.235959"));
        assert!(is_newer_version("v2027.0101.000000", "v2026.1231.235959"));
        assert!(!is_newer_version("2026.1225.181601", "2026.1225.181601"));
        assert!(!is_newer_version("2026.1225.181559", "2026.1225.181601"));
        assert!(!is_newer_version("garbage", "2026.1225.181601"));
        assert!(!is_newer_version("2026.1225.181602", "garbage"));
    }

    #[test]
    fn current_version_is_non_empty_and_parseable() {
        let version = current_version();
        assert!(!version.trim().is_empty());
        assert!(parse_version(version).is_some(), "version: {version}");
    }

    #[test]
    fn trigger_roundtrips_usize() {
        for trigger in [
            CheckTrigger::Manual,
            CheckTrigger::Startup,
            CheckTrigger::Scheduled,
            CheckTrigger::Retry,
        ] {
            assert_eq!(CheckTrigger::from_usize(trigger.as_usize()), trigger);
        }
    }

    #[test]
    fn formats_bytes_and_state_descriptions() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert!(describe_state(&UpdateState::Idle).contains("idle"));
        assert!(describe_state(&UpdateState::UpToDate).starts_with("up to date"));
        assert!(
            describe_state(&UpdateState::Failed(UpdateError::from_details("boom")))
                .contains("boom")
        );
        let info = UpdateInfo {
            version: "2026.1225.190000".into(),
            html_url: String::new(),
            download_url: None,
            asset_name: None,
            asset_size: Some(2048),
            sha256: None,
            notes: String::new(),
        };
        let downloading = UpdateState::Downloading {
            info,
            downloaded: 1024,
            total: Some(2048),
            speed_bps: 4096,
        };
        let text = describe_state(&downloading);
        assert!(text.contains("50%"));
        assert!(text.contains("KB/s"));
    }

    #[test]
    fn classifies_updater_error_categories() {
        assert_eq!(
            classify_error_details("WinHttpSendRequest failed: timed out"),
            UpdateErrorKind::Network
        );
        assert_eq!(
            classify_error_details("GitHub release API returned HTTP 503"),
            UpdateErrorKind::Network
        );
        assert_eq!(
            classify_error_details("update signature verification failed"),
            UpdateErrorKind::Verification
        );
        assert_eq!(
            classify_error_details("downloaded installer checksum mismatch: expected a, got b"),
            UpdateErrorKind::Verification
        );
        assert_eq!(
            classify_error_details("downloaded installer size mismatch: expected 10, got 5"),
            UpdateErrorKind::Verification
        );
        assert_eq!(
            classify_error_details("invalid Ed25519 signature length"),
            UpdateErrorKind::Verification
        );
        assert_eq!(
            classify_error_details("update manifest is missing signed checksums"),
            UpdateErrorKind::Verification
        );
        assert_eq!(
            classify_error_details("failed to launch installer setup.exe: access denied"),
            UpdateErrorKind::InstallerLaunch
        );
        assert_eq!(
            classify_error_details("installer not found: C:\\tmp\\setup.exe"),
            UpdateErrorKind::InstallerLaunch
        );
        assert_eq!(
            classify_error_details("update service unavailable"),
            UpdateErrorKind::ServiceUnavailable
        );
        assert_eq!(
            classify_error_details("update state lock poisoned"),
            UpdateErrorKind::ServiceUnavailable
        );
    }

    #[test]
    fn progress_throttle_emits_first_interval_and_completion() {
        let mut throttle = ProgressThrottle::new(100);
        assert!(throttle.should_emit(0, 0, Some(1000)));
        assert!(!throttle.should_emit(50, 200, Some(1000)));
        assert!(!throttle.should_emit(99, 400, Some(1000)));
        assert!(throttle.should_emit(100, 500, Some(1000)));
        assert!(!throttle.should_emit(140, 800, Some(1000)));
        // Completion always emits even inside the throttle window.
        assert!(throttle.should_emit(150, 1000, Some(1000)));
    }

    #[test]
    fn download_percentage_handles_known_and_unknown_totals() {
        assert_eq!(download_percentage(500, None), None);
        assert_eq!(download_percentage(500, Some(0)), None);
        assert_eq!(download_percentage(0, Some(1000)), Some(0));
        assert_eq!(download_percentage(500, Some(1000)), Some(50));
        assert_eq!(download_percentage(1200, Some(1000)), Some(100));
    }
}
