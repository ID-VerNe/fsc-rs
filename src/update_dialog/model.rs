//! Pure-Rust view model and formatting helpers for the modeless update dialog.

use crate::updater::{
    current_version, download_percentage, format_bytes, UpdateErrorKind, UpdateState,
};

/// Logical dialog width at 96 DPI.
pub const DIALOG_WIDTH_96: i32 = 460;
/// Logical dialog height at 96 DPI for compact views (`Checking`, `Downloading`,
/// `UpToDate`, and collapsed `Failed`).
pub const DIALOG_HEIGHT_COMPACT_96: i32 = 192;
/// Logical dialog height at 96 DPI for expanded views (`Ready`, `Available`,
/// and expanded `Failed` details).
pub const DIALOG_HEIGHT_EXPANDED_96: i32 = 348;

/// View state rendered by the modeless update dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateDialogView {
    Checking,
    Downloading {
        version: String,
        downloaded: u64,
        total: Option<u64>,
        speed_bps: u64,
    },
    Ready {
        version: String,
        notes: String,
        html_url: String,
    },
    Available {
        version: String,
        notes: String,
        html_url: String,
    },
    UpToDate {
        current_version: String,
    },
    Failed {
        kind: UpdateErrorKind,
        details: String,
    },
}

impl UpdateDialogView {
    /// Maps an [`UpdateState`] snapshot to the corresponding dialog view.
    pub fn from_state(state: &UpdateState) -> Self {
        match state {
            UpdateState::Idle | UpdateState::Checking => Self::Checking,
            UpdateState::UpToDate => Self::UpToDate {
                current_version: current_version().to_string(),
            },
            UpdateState::Available(info) => Self::Available {
                version: info.version.clone(),
                notes: info.notes.clone(),
                html_url: info.html_url.clone(),
            },
            UpdateState::Downloading {
                info,
                downloaded,
                total,
                speed_bps,
            } => Self::Downloading {
                version: info.version.clone(),
                downloaded: *downloaded,
                total: *total,
                speed_bps: *speed_bps,
            },
            UpdateState::Ready { info, .. } => Self::Ready {
                version: info.version.clone(),
                notes: info.notes.clone(),
                html_url: info.html_url.clone(),
            },
            UpdateState::Failed(err) => Self::Failed {
                kind: err.kind,
                details: err.details.clone(),
            },
        }
    }

    pub fn uses_progress_bar(&self) -> bool {
        matches!(self, Self::Checking | Self::Downloading { .. })
    }

    pub fn is_indeterminate_progress(&self) -> bool {
        match self {
            Self::Checking => true,
            Self::Downloading { total, .. } => total.is_none_or(|t| t == 0),
            _ => false,
        }
    }

    pub fn height_96(&self, details_expanded: bool) -> i32 {
        match self {
            Self::Ready { .. } | Self::Available { .. } => DIALOG_HEIGHT_EXPANDED_96,
            Self::Failed { .. } if details_expanded => DIALOG_HEIGHT_EXPANDED_96,
            _ => DIALOG_HEIGHT_COMPACT_96,
        }
    }
}

/// Returns the localization key for the plain-language error summary of `kind`.
pub const fn error_summary_key(kind: UpdateErrorKind) -> &'static str {
    match kind {
        UpdateErrorKind::Network => "update.err.network",
        UpdateErrorKind::Verification => "update.err.verification",
        UpdateErrorKind::InstallerLaunch => "update.err.installer_launch",
        UpdateErrorKind::ServiceUnavailable => "update.err.service_unavailable",
    }
}

/// Normalizes release notes or error details into plain text with CRLF line
/// endings suitable for a Win32 multi-line `EDIT` control.
pub fn normalize_release_notes(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = trimmed.replace("\r\n", "\n").replace('\r', "\n");
    normalized.replace('\n', "\r\n")
}

/// Validates that `raw` is a well-formed `https://` URL with a non-empty host
/// and no whitespace or ASCII control characters before passing to `ShellExecuteW`.
pub fn validate_https_url(raw: &str) -> Option<&str> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return None;
    }
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix("https://")?;
    if rest.is_empty() {
        return None;
    }
    let first = rest.as_bytes()[0];
    if matches!(first, b'/' | b'?' | b'#' | b':') || first <= 0x20 {
        return None;
    }
    if trimmed.bytes().any(|b| b <= 0x20 || b == 0x7F) {
        return None;
    }
    Some(trimmed)
}

/// Picks `candidate` if it is a valid `https://` URL, otherwise falls back to
/// `fallback` if valid.
pub fn resolve_release_url(candidate: &str, fallback: &str) -> Option<String> {
    validate_https_url(candidate)
        .or_else(|| validate_https_url(fallback))
        .map(str::to_string)
}

/// Returns a progress fill ratio in `0.0..=1.0` when `total` is known and positive.
pub fn progress_fraction(downloaded: u64, total: Option<u64>) -> Option<f32> {
    let total = total.filter(|t| *t > 0)?;
    Some((downloaded as f64 / total as f64).clamp(0.0, 1.0) as f32)
}

/// Formats the localized download progress status line (bytes, percentage, speed).
pub fn format_progress_line(downloaded: u64, total: Option<u64>, speed_bps: u64) -> String {
    let dl = format_bytes(downloaded);
    match (
        total.filter(|t| *t > 0),
        download_percentage(downloaded, total),
    ) {
        (Some(total_bytes), Some(pct)) => {
            let tot = format_bytes(total_bytes);
            if speed_bps > 0 {
                crate::i18n::t("update.dialog.progress_known_speed")
                    .replace("{downloaded}", &dl)
                    .replace("{total}", &tot)
                    .replace("{pct}", &pct.to_string())
                    .replace("{speed}", &format_bytes(speed_bps))
            } else {
                crate::i18n::t("update.dialog.progress_known")
                    .replace("{downloaded}", &dl)
                    .replace("{total}", &tot)
                    .replace("{pct}", &pct.to_string())
            }
        }
        _ => {
            if speed_bps > 0 {
                crate::i18n::t("update.dialog.progress_unknown_speed")
                    .replace("{downloaded}", &dl)
                    .replace("{speed}", &format_bytes(speed_bps))
            } else {
                crate::i18n::t("update.dialog.progress_unknown").replace("{downloaded}", &dl)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::{UpdateError, UpdateInfo};
    use std::path::PathBuf;

    #[test]
    fn normalizes_release_notes_line_endings_and_empty_input() {
        assert_eq!(normalize_release_notes(""), "");
        assert_eq!(normalize_release_notes("   \r\n  \n\t "), "");
        assert_eq!(
            normalize_release_notes("  line 1\nline 2\r\nline 3\rline 4  "),
            "line 1\r\nline 2\r\nline 3\r\nline 4"
        );
    }

    #[test]
    fn validates_https_urls_strictly() {
        assert_eq!(
            validate_https_url("https://github.com/ID-VerNe/fsc-rs/releases"),
            Some("https://github.com/ID-VerNe/fsc-rs/releases")
        );
        assert_eq!(
            validate_https_url("  https://example.com/path?a=1  "),
            Some("https://example.com/path?a=1")
        );
        assert_eq!(validate_https_url(""), None);
        assert_eq!(validate_https_url("https://"), None);
        assert_eq!(validate_https_url(concat!("ht", "tps:///path")), None);
        assert_eq!(
            validate_https_url(concat!("ht", "tps://example.com/with space")),
            None
        );
        assert_eq!(
            validate_https_url(concat!("ht", "tps://example.com/\n")),
            None
        );
        assert_eq!(
            validate_https_url(concat!("ht", "tp://example.com/releases")),
            None
        );
        assert_eq!(validate_https_url("file:///C:/Windows/calc.exe"), None);
        assert_eq!(validate_https_url("javascript:alert(1)"), None);

        assert_eq!(
            resolve_release_url(
                concat!("ht", "tp://example.com/bad"),
                "https://github.com/ID-VerNe/fsc-rs/releases"
            ),
            Some("https://github.com/ID-VerNe/fsc-rs/releases".to_string())
        );
    }

    #[test]
    fn maps_error_kinds_to_localized_keys_in_both_languages() {
        for kind in [
            UpdateErrorKind::Network,
            UpdateErrorKind::Verification,
            UpdateErrorKind::InstallerLaunch,
            UpdateErrorKind::ServiceUnavailable,
        ] {
            let key = error_summary_key(kind);
            for lang in crate::i18n::Lang::ALL {
                let text = crate::i18n::tr(lang, key);
                assert!(!text.is_empty());
                assert_ne!(text, key);
            }
        }
    }

    #[test]
    fn formats_progress_line_and_fraction() {
        assert_eq!(progress_fraction(0, None), None);
        assert_eq!(progress_fraction(10, Some(0)), None);
        assert_eq!(progress_fraction(512, Some(1024)), Some(0.5));
        assert_eq!(progress_fraction(2048, Some(1024)), Some(1.0));

        let known_speed = format_progress_line(1024 * 1024, Some(4 * 1024 * 1024), 512 * 1024);
        assert!(known_speed.contains("1.0 MB"), "{known_speed}");
        assert!(known_speed.contains("4.0 MB"), "{known_speed}");
        assert!(known_speed.contains("25%"), "{known_speed}");
        assert!(known_speed.contains("512.0 KB/s"), "{known_speed}");

        let unknown = format_progress_line(2048, None, 0);
        assert!(unknown.contains("2.0 KB"), "{unknown}");
    }

    #[test]
    fn maps_update_states_to_dialog_views_and_heights() {
        let info = UpdateInfo {
            version: "2026.1226.120000".into(),
            html_url: "https://github.com/ID-VerNe/fsc-rs/releases/tag/v2026.1226.120000".into(),
            download_url: None,
            asset_name: None,
            asset_size: Some(1000),
            sha256: None,
            notes: "- Fix bug".into(),
        };

        let checking = UpdateDialogView::from_state(&UpdateState::Checking);
        assert!(checking.uses_progress_bar());
        assert!(checking.is_indeterminate_progress());
        assert_eq!(checking.height_96(false), DIALOG_HEIGHT_COMPACT_96);

        let dl = UpdateDialogView::from_state(&UpdateState::Downloading {
            info: info.clone(),
            downloaded: 500,
            total: Some(1000),
            speed_bps: 100,
        });
        assert!(dl.uses_progress_bar());
        assert!(!dl.is_indeterminate_progress());

        let ready = UpdateDialogView::from_state(&UpdateState::Ready {
            info: info.clone(),
            installer: PathBuf::from("setup.exe"),
        });
        assert_eq!(ready.height_96(false), DIALOG_HEIGHT_EXPANDED_96);

        let failed = UpdateDialogView::from_state(&UpdateState::Failed(
            UpdateError::service_unavailable("unavailable"),
        ));
        assert_eq!(failed.height_96(false), DIALOG_HEIGHT_COMPACT_96);
        assert_eq!(failed.height_96(true), DIALOG_HEIGHT_EXPANDED_96);
    }
}
