//! In-app auto-update support.
//!
//! * Release versions are UTC+8 build timestamps (`yyyy.MMdd.HHmmss`) injected
//!   through `FSC_RS_RELEASE_VERSION`.
//! * Update discovery uses the signed `update.json` release asset with an
//!   embedded Ed25519 public key; the GitHub API is only a fallback and still
//!   requires a signed `SHA256SUMS` pair.
//! * Installers are downloaded through WinHTTP (following the Windows system
//!   proxy/PAC), verified by size + SHA-256, then installed silently through
//!   Inno Setup.

pub mod download;
pub mod feed;
pub mod http;
pub mod service;
pub mod state;
pub mod types;

#[cfg(test)]
mod test_support;

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, OnceLock};

pub use service::{releases_page, run_cli_check, UpdateService};
pub use state::{unix_now, STARTUP_CHECK_DELAY_SECS};
#[cfg(test)]
pub use types::UpdateInfo;
pub use types::{
    current_version, download_percentage, format_bytes, CheckTrigger, UpdateError, UpdateErrorKind,
    UpdateState,
};

static GLOBAL_SERVICE: OnceLock<Arc<UpdateService>> = OnceLock::new();

/// Initializes the process-wide production update service (idempotent).
pub fn init_global_service() -> Option<Arc<UpdateService>> {
    if let Some(service) = GLOBAL_SERVICE.get() {
        return Some(Arc::clone(service));
    }
    match UpdateService::production() {
        Ok(service) => {
            let service = Arc::new(service);
            match GLOBAL_SERVICE.set(Arc::clone(&service)) {
                Ok(()) => Some(service),
                Err(_) => GLOBAL_SERVICE.get().cloned(),
            }
        }
        Err(err) => {
            eprintln!("[updater] failed to initialize update service: {err:#}");
            None
        }
    }
}

/// Process-wide update service, if initialized.
pub fn global_service() -> Option<Arc<UpdateService>> {
    GLOBAL_SERVICE.get().cloned()
}

/// Snapshot of the process-wide update state, or `UpdateState::Idle` if the
/// service has not been initialized.
pub fn current_state() -> UpdateState {
    GLOBAL_SERVICE
        .get()
        .map(|service| service.current_state())
        .unwrap_or(UpdateState::Idle)
}

/// Launches the Inno Setup installer silently. The caller exits the app right
/// afterwards so files can be replaced and Inno Setup restarts the new build.
pub fn launch_installer(installer: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        installer.is_file(),
        "installer not found: {}",
        installer.display()
    );
    Command::new(installer)
        .args([
            "/VERYSILENT",
            "/SP-",
            "/CLOSEAPPLICATIONS",
            "/RESTARTAPPLICATIONS",
            "/NORESTART",
        ])
        .spawn()
        .map_err(|e| anyhow::anyhow!("failed to launch installer {}: {e}", installer.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_installer_rejects_missing_file() {
        let err = launch_installer(Path::new("definitely-not-a-real-installer.exe"))
            .expect_err("missing installer must fail");
        assert!(err.to_string().contains("installer not found"), "{err}");
    }

    #[test]
    fn releases_page_points_at_repo() {
        assert_eq!(
            releases_page(),
            "https://github.com/ID-VerNe/fsc-rs/releases"
        );
    }
}
