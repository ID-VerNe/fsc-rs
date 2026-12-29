//! Blocking update service used by the background scheduler and tray commands.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use super::download::download_installer;
use super::feed::{embedded_public_key, fetch_latest_update_with, UpdateEndpoints, GITHUB_REPO};
use super::http::HttpClient;
use super::state::{
    cleanup_old_installers, default_state_path, unix_now, updates_dir, PersistedUpdateState,
    CHECK_INTERVAL_SECS, DOWNLOAD_THROTTLE_SECS,
};
use super::types::{
    current_version, describe_state, CheckTrigger, ProgressThrottle, UpdateError, UpdateInfo,
    UpdateState, PROGRESS_THROTTLE_MS,
};

pub struct UpdateService {
    client: HttpClient,
    endpoints: UpdateEndpoints,
    public_key: [u8; 32],
    current_version: String,
    state_path: PathBuf,
    updates_dir: PathBuf,
    state: Mutex<UpdateState>,
    persisted: Mutex<PersistedUpdateState>,
    op_lock: Mutex<()>,
    download_throttle_secs: u64,
    check_interval_secs: u64,
}

impl UpdateService {
    /// Production service wired to the embedded key, default paths and WinHTTP
    /// system-proxy client.
    pub fn production() -> anyhow::Result<Self> {
        let version = current_version();
        let public_key = embedded_public_key()?;
        Ok(Self {
            client: HttpClient::system(format!("FSC-rs/{version}")),
            endpoints: UpdateEndpoints::default(),
            public_key,
            current_version: version.to_string(),
            state_path: default_state_path(),
            updates_dir: updates_dir(),
            state: Mutex::new(UpdateState::Idle),
            persisted: Mutex::new(PersistedUpdateState::load(&default_state_path())),
            op_lock: Mutex::new(()),
            download_throttle_secs: DOWNLOAD_THROTTLE_SECS,
            check_interval_secs: CHECK_INTERVAL_SECS,
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        client: HttpClient,
        endpoints: UpdateEndpoints,
        public_key: [u8; 32],
        current_version: &str,
        state_path: PathBuf,
        updates_dir: PathBuf,
    ) -> Self {
        let persisted = PersistedUpdateState::load(&state_path);
        Self {
            client,
            endpoints,
            public_key,
            current_version: current_version.to_string(),
            state_path,
            updates_dir,
            state: Mutex::new(UpdateState::Idle),
            persisted: Mutex::new(persisted),
            op_lock: Mutex::new(()),
            download_throttle_secs: 60,
            check_interval_secs: 300,
        }
    }

    pub fn current_state(&self) -> UpdateState {
        self.state
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| {
                UpdateState::Failed(UpdateError::service_unavailable(
                    "update state lock poisoned",
                ))
            })
    }

    pub fn is_busy(&self) -> bool {
        self.current_state().is_busy()
    }

    pub fn ready_installer(&self) -> Option<(UpdateInfo, PathBuf)> {
        match self.current_state() {
            UpdateState::Ready { info, installer } => Some((info, installer)),
            _ => None,
        }
    }

    /// True when a background periodic check should run. Stays quiet while an
    /// installer is already staged; retries and startup checks are handled
    /// separately.
    pub fn periodic_check_due(&self, now: u64) -> bool {
        if matches!(
            self.current_state(),
            UpdateState::Ready { .. } | UpdateState::Checking | UpdateState::Downloading { .. }
        ) {
            return false;
        }
        self.persisted
            .lock()
            .map(|state| state.periodic_check_due_with(now, self.check_interval_secs))
            .unwrap_or(false)
    }

    /// Returns the version for a due automatic retry, marking it attempted.
    pub fn take_due_retry(&self, now: u64) -> Option<String> {
        let mut guard = self.persisted.lock().ok()?;
        let version = guard.take_due_retry(now)?;
        if let Err(err) = guard.save(&self.state_path) {
            eprintln!("[updater] failed to persist retry state: {err}");
        }
        Some(version)
    }

    /// Performs a check using the current clock. Returns `None` when another
    /// update operation is already running.
    pub fn check(&self, trigger: CheckTrigger, auto_download: bool) -> Option<UpdateState> {
        self.check_at_with_progress(trigger, auto_download, unix_now(), |_| {})
    }

    /// Performs a check using the current clock, invoking `on_progress` on
    /// `Checking` and throttled `Downloading` state transitions.
    pub fn check_with_progress<F>(
        &self,
        trigger: CheckTrigger,
        auto_download: bool,
        on_progress: F,
    ) -> Option<UpdateState>
    where
        F: FnMut(&UpdateState),
    {
        self.check_at_with_progress(trigger, auto_download, unix_now(), on_progress)
    }

    #[cfg(test)]
    pub(crate) fn check_at(
        &self,
        trigger: CheckTrigger,
        auto_download: bool,
        now: u64,
    ) -> Option<UpdateState> {
        self.check_at_with_progress(trigger, auto_download, now, |_| {})
    }

    pub(crate) fn check_at_with_progress<F>(
        &self,
        trigger: CheckTrigger,
        auto_download: bool,
        now: u64,
        mut on_progress: F,
    ) -> Option<UpdateState>
    where
        F: FnMut(&UpdateState),
    {
        let _guard = self.op_lock.try_lock().ok()?;
        let previous_ready = match self.current_state() {
            UpdateState::Ready { info, installer } => Some((info, installer)),
            _ => None,
        };
        let checking = UpdateState::Checking;
        self.set_state(checking.clone());
        on_progress(&checking);

        let fetched = fetch_latest_update_with(
            &self.client,
            &self.endpoints,
            &self.public_key,
            &self.current_version,
        );
        if let Ok(mut persisted) = self.persisted.lock() {
            persisted.record_check(now);
            if let Err(err) = persisted.save(&self.state_path) {
                eprintln!("[updater] failed to persist check timestamp: {err}");
            }
        }

        let info = match fetched {
            Ok(info) => info,
            Err(err) => {
                let message = format!("{err:#}");
                eprintln!("[updater] update check failed: {message}");
                self.set_state(UpdateState::Failed(UpdateError::from_details(message)));
                return Some(self.current_state());
            }
        };
        let Some(info) = info else {
            self.clear_retry();
            self.set_state(UpdateState::UpToDate);
            return Some(self.current_state());
        };

        // Keep an already verified staged installer for the same version rather
        // than regressing to "download" on a later manual/background check.
        if let Some((ready_info, installer)) = previous_ready {
            if ready_info.version == info.version
                && ready_info.sha256 == info.sha256
                && installer.is_file()
            {
                self.set_state(UpdateState::Ready { info, installer });
                return Some(self.current_state());
            }
        }

        if info.download_url.is_none() {
            eprintln!(
                "[updater] update v{} available (no installer asset)",
                info.version
            );
            self.set_state(UpdateState::Available(info));
            return Some(self.current_state());
        }

        if !auto_download {
            eprintln!(
                "[updater] update v{} available (not downloading)",
                info.version
            );
            self.set_state(UpdateState::Available(info));
            return Some(self.current_state());
        }

        let allowed = trigger == CheckTrigger::Manual
            || self
                .persisted
                .lock()
                .map(|p| p.download_allowed_with(now, self.download_throttle_secs))
                .unwrap_or(true);
        if !allowed {
            eprintln!(
                "[updater] update v{} available (auto-download throttled)",
                info.version
            );
            self.set_state(UpdateState::Available(info));
            return Some(self.current_state());
        }

        let initial_download = UpdateState::Downloading {
            info: info.clone(),
            downloaded: 0,
            total: info.asset_size,
            speed_bps: 0,
        };
        self.set_state(initial_download.clone());
        on_progress(&initial_download);
        eprintln!(
            "[updater] downloading update v{} ({})",
            info.version,
            describe_state(&self.current_state())
        );
        let started = Instant::now();
        let mut throttle = ProgressThrottle::new(PROGRESS_THROTTLE_MS);
        let download_client = self.client.clone();
        let updates_dir = self.updates_dir.clone();
        let progress_state = &self.state;
        let progress_info = info.clone();
        let result = download_installer(
            &download_client,
            &info,
            &updates_dir,
            |downloaded, total| {
                let elapsed_secs = started.elapsed().as_secs_f64().max(0.001);
                let elapsed_ms = started.elapsed().as_millis() as u64;
                let speed = (downloaded as f64 / elapsed_secs) as u64;
                let next_state = UpdateState::Downloading {
                    info: progress_info.clone(),
                    downloaded,
                    total: total.or(progress_info.asset_size),
                    speed_bps: speed,
                };
                if let Ok(mut state) = progress_state.lock() {
                    *state = next_state.clone();
                }
                if throttle.should_emit(elapsed_ms, downloaded, total.or(progress_info.asset_size))
                {
                    on_progress(&next_state);
                }
            },
        );

        match result {
            Ok(installer) => {
                if let Ok(mut persisted) = self.persisted.lock() {
                    persisted.record_download(now);
                    persisted.clear_retry();
                    if let Err(err) = persisted.save(&self.state_path) {
                        eprintln!("[updater] failed to persist download timestamp: {err}");
                    }
                }
                cleanup_old_installers(
                    &self.updates_dir,
                    &self.current_version,
                    Some(installer.as_path()),
                );
                eprintln!(
                    "[updater] update v{} ready: {}",
                    info.version,
                    installer.display()
                );
                self.set_state(UpdateState::Ready { info, installer });
            }
            Err(err) => {
                let message = format!("{err:#}");
                eprintln!(
                    "[updater] update v{} download failed: {message}",
                    info.version
                );
                if let Ok(mut persisted) = self.persisted.lock() {
                    persisted.schedule_retry(&info.version, now);
                    if let Err(err) = persisted.save(&self.state_path) {
                        eprintln!("[updater] failed to persist retry schedule: {err}");
                    }
                }
                self.set_state(UpdateState::Failed(UpdateError::from_details(message)));
            }
        }
        Some(self.current_state())
    }

    fn clear_retry(&self) {
        if let Ok(mut persisted) = self.persisted.lock() {
            if persisted.retry.is_some() {
                persisted.clear_retry();
                if let Err(err) = persisted.save(&self.state_path) {
                    eprintln!("[updater] failed to persist cleared retry state: {err}");
                }
            }
        }
    }

    fn set_state(&self, state: UpdateState) {
        if let Ok(mut guard) = self.state.lock() {
            *guard = state;
        }
    }
}

/// Production service using the real clock and paths.
pub fn run_cli_check() -> i32 {
    let service = match UpdateService::production() {
        Ok(service) => service,
        Err(err) => {
            eprintln!("update service unavailable: {err:#}");
            return 2;
        }
    };
    let Some(state) = service.check(CheckTrigger::Manual, false) else {
        eprintln!("another update operation is already in progress");
        return 2;
    };
    println!("fsc-rs {} — {}", current_version(), describe_state(&state));
    match state {
        UpdateState::UpToDate | UpdateState::Available(_) | UpdateState::Ready { .. } => 0,
        UpdateState::Failed(_) => 2,
        _ => 1,
    }
}

/// Returns the release page URL (used by CLI/tests or fallback messages).
pub fn releases_page() -> String {
    format!("https://github.com/{GITHUB_REPO}/releases")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::feed::SIGNING_CONTEXT;
    use crate::updater::test_support::{MockResponse, MockServer};
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine as _;
    use ed25519_dalek::{Signer, SigningKey};
    use std::collections::HashMap;

    const KEY: [u8; 32] = [11u8; 32];

    fn public_key() -> [u8; 32] {
        SigningKey::from_bytes(&KEY).verifying_key().to_bytes()
    }

    fn signed_manifest(version: &str, name: &str, sha: &str) -> String {
        let key = SigningKey::from_bytes(&KEY);
        let sums = format!("{sha}  {name}\n");
        let message = format!("{SIGNING_CONTEXT}{version}\n{sums}");
        let sig = BASE64.encode(key.sign(message.as_bytes()).to_bytes());
        serde_json::json!({
            "schema": 1,
            "version": version,
            "notes": "notes",
            "html_url": "https://github.com/ID-VerNe/fsc-rs/releases/tag/v0",
            "installer": {
                "name": name,
                "size": 12,
                "sha256": sha,
                "url": "{{BASE}}/setup.exe",
            },
            "signed": { "sums": sums, "sig": sig },
        })
        .to_string()
    }

    fn test_paths(tag: &str) -> (PathBuf, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("fsc_rs_service_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let state = root.join("update-state.json");
        let updates = root.join("updates");
        (state, updates)
    }

    #[test]
    fn full_check_downloads_verifies_and_preserves_ready() {
        let payload = b"hello-setup!".to_vec();
        let sha = crate::updater::download::sha256_file_bytes_for_test(&payload);
        let name = "fsc-rs-2026.1225.190000-setup.exe";
        let version = "2026.1225.190000";
        let (state_path, updates) = test_paths("flow");
        let mut routes = HashMap::new();
        routes.insert(
            "/update.json".to_string(),
            MockResponse::json(signed_manifest(version, name, &sha)),
        );
        routes.insert(
            "/setup.exe".to_string(),
            MockResponse::bytes(payload.clone()),
        );
        let server = MockServer::start(routes);

        let endpoints = UpdateEndpoints {
            manifest_url: server.url("/update.json"),
            api_url: server.url("/api"),
            releases_page: server.url("/releases"),
        };
        let service = UpdateService::for_test(
            HttpClient::direct("fsc-rs-test/1.0"),
            endpoints,
            public_key(),
            "2026.1225.181601",
            state_path.clone(),
            updates.clone(),
        );
        let state = service
            .check_at(CheckTrigger::Manual, true, 1_000)
            .expect("check");
        match state {
            UpdateState::Ready { info, installer } => {
                assert_eq!(info.version, version);
                assert!(installer.is_file());
                assert_eq!(std::fs::read(installer).unwrap(), payload);
            }
            other => panic!("expected Ready, got {other:?}"),
        }
        assert_eq!(
            server.requested(),
            vec!["/update.json".to_string(), "/setup.exe".to_string()]
        );
        let persisted = PersistedUpdateState::load(&state_path);
        assert_eq!(persisted.last_checked_at, Some(1_000));
        assert_eq!(persisted.last_download_at, Some(1_000));

        // Later check of the same staged version stays Ready and reuses file.
        let state = service
            .check_at(CheckTrigger::Manual, true, 2_000)
            .expect("second check");
        assert!(matches!(state, UpdateState::Ready { .. }));
        assert_eq!(
            server
                .requested()
                .iter()
                .filter(|p| *p == "/setup.exe")
                .count(),
            1
        );
        assert!(!service.periodic_check_due(9_999_999));
        let _ = std::fs::remove_dir_all(state_path.parent().unwrap());
    }

    #[test]
    fn up_to_date_and_failed_download_retry_flow() {
        let (state_path, updates) = test_paths("retry");
        let version = "2026.1225.190000";
        let name = "fsc-rs-2026.1225.190000-setup.exe";
        let wrong_sha = "0".repeat(64);
        let mut routes = HashMap::new();
        routes.insert(
            "/update.json".to_string(),
            MockResponse::json(signed_manifest(version, name, &wrong_sha)),
        );
        routes.insert(
            "/setup.exe".to_string(),
            MockResponse::bytes(b"wrong-body!!".to_vec()),
        );
        let server = MockServer::start(routes);
        let endpoints = UpdateEndpoints {
            manifest_url: server.url("/update.json"),
            api_url: server.url("/api"),
            releases_page: server.url("/releases"),
        };
        let service = UpdateService::for_test(
            HttpClient::direct("fsc-rs-test/1.0"),
            endpoints.clone(),
            public_key(),
            "2026.1225.181601",
            state_path.clone(),
            updates.clone(),
        );
        let state = service
            .check_at(CheckTrigger::Manual, true, 1_000)
            .expect("check");
        assert!(matches!(state, UpdateState::Failed(_)), "{state:?}");
        let persisted = PersistedUpdateState::load(&state_path);
        let retry = persisted.retry.expect("retry scheduled");
        assert_eq!(retry.version, version);
        assert_eq!(
            retry.due_at,
            1_000 + crate::updater::state::RETRY_DELAY_SECS
        );
        assert_eq!(service.take_due_retry(1_000), None);
        assert_eq!(
            service.take_due_retry(1_000 + crate::updater::state::RETRY_DELAY_SECS),
            Some(version.to_string())
        );
        assert_eq!(service.take_due_retry(99_999), None);

        // Same/older version manifest -> UpToDate regardless of current failures.
        let mut routes = HashMap::new();
        routes.insert(
            "/update.json".to_string(),
            MockResponse::status(404, "no release"),
        );
        routes.insert("/api".to_string(), MockResponse::status(404, "no release"));
        let server = MockServer::start(routes);
        let endpoints = UpdateEndpoints {
            manifest_url: server.url("/update.json"),
            api_url: server.url("/api"),
            releases_page: server.url("/releases"),
        };
        let service = UpdateService::for_test(
            HttpClient::direct("fsc-rs-test/1.0"),
            endpoints,
            public_key(),
            "2026.1225.181601",
            state_path.clone(),
            updates.clone(),
        );
        let state = service
            .check_at(CheckTrigger::Scheduled, true, 5_000)
            .expect("check");
        assert!(matches!(state, UpdateState::UpToDate), "{state:?}");
        assert!(service.periodic_check_due(5_000 + 300));
        assert!(!service.periodic_check_due(5_000 + 299));
        let _ = std::fs::remove_dir_all(state_path.parent().unwrap());
    }

    #[test]
    fn check_with_progress_emits_checking_and_downloading_and_handles_no_installer() {
        let payload = b"hello-setup!".to_vec();
        let sha = crate::updater::download::sha256_file_bytes_for_test(&payload);
        let name = "fsc-rs-2026.1225.190000-setup.exe";
        let version = "2026.1225.190000";
        let (state_path, updates) = test_paths("progress");
        let mut routes = HashMap::new();
        routes.insert(
            "/update.json".to_string(),
            MockResponse::json(signed_manifest(version, name, &sha)),
        );
        routes.insert(
            "/setup.exe".to_string(),
            MockResponse::bytes(payload.clone()),
        );
        let server = MockServer::start(routes);
        let endpoints = UpdateEndpoints {
            manifest_url: server.url("/update.json"),
            api_url: server.url("/api"),
            releases_page: server.url("/releases"),
        };
        let service = UpdateService::for_test(
            HttpClient::direct("fsc-rs-test/1.0"),
            endpoints,
            public_key(),
            "2026.1225.181601",
            state_path.clone(),
            updates.clone(),
        );
        let mut observed = Vec::new();
        let state = service
            .check_at_with_progress(CheckTrigger::Manual, true, 1_000, |s| {
                observed.push(s.clone());
            })
            .expect("check");
        assert!(matches!(state, UpdateState::Ready { .. }));
        assert!(observed.iter().any(|s| matches!(s, UpdateState::Checking)));
        assert!(observed
            .iter()
            .any(|s| matches!(s, UpdateState::Downloading { .. })));

        // A signed manifest without an installer transitions to Available instead of Failed.
        let key = SigningKey::from_bytes(&KEY);
        let sums = format!("{}  portable.zip\n", "a".repeat(64));
        let message = format!("{SIGNING_CONTEXT}{version}\n{sums}");
        let sig = BASE64.encode(key.sign(message.as_bytes()).to_bytes());
        let no_installer_manifest = serde_json::json!({
            "schema": 1,
            "version": version,
            "notes": "Portable only",
            "html_url": "https://github.com/ID-VerNe/fsc-rs/releases/tag/v2026.1225.190000",
            "signed": { "sums": sums, "sig": sig },
        })
        .to_string();
        let mut routes = HashMap::new();
        routes.insert(
            "/update.json".to_string(),
            MockResponse::json(no_installer_manifest),
        );
        let server = MockServer::start(routes);
        let endpoints = UpdateEndpoints {
            manifest_url: server.url("/update.json"),
            api_url: server.url("/api"),
            releases_page: server.url("/releases"),
        };
        let service = UpdateService::for_test(
            HttpClient::direct("fsc-rs-test/1.0"),
            endpoints,
            public_key(),
            "2026.1225.181601",
            state_path.clone(),
            updates.clone(),
        );
        let state = service
            .check_at(CheckTrigger::Manual, true, 2_000)
            .expect("no-installer check");
        match state {
            UpdateState::Available(info) => {
                assert_eq!(info.version, version);
                assert_eq!(info.notes, "Portable only");
                assert!(info.download_url.is_none());
            }
            other => panic!("expected Available, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(state_path.parent().unwrap());
    }
}
