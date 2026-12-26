//! Installer staging: reuse verified files, download through WinHTTP, verify
//! size and SHA-256, then atomically rename into place.

use std::fmt::Write as _;
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::feed::sanitize_asset_name;
use super::http::HttpClient;
use super::types::UpdateInfo;

pub(crate) fn sha256_file(path: &Path) -> anyhow::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex_digest(hasher.finalize()))
}

fn hex_digest(digest: impl AsRef<[u8]>) -> String {
    let mut hex = String::with_capacity(64);
    for byte in digest.as_ref() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[cfg(test)]
pub(crate) fn sha256_file_bytes_for_test(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_digest(hasher.finalize())
}

fn remove_if_exists(path: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!("failed to remove {}: {e}", path.display())),
    }
}

/// Downloads `info.download_url` into `dir/asset_name`, reusing a verified
/// staged installer when present. `on_progress(downloaded, total)` reports
/// progress from the HTTP layer.
pub(crate) fn download_installer(
    client: &HttpClient,
    info: &UpdateInfo,
    dir: &Path,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> anyhow::Result<PathBuf> {
    let url = info
        .download_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| anyhow::anyhow!("update has no installer download URL"))?;
    let name = info
        .asset_name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(sanitize_asset_name)
        .ok_or_else(|| anyhow::anyhow!("update has no installer asset name"))?;
    let expected_sha = info
        .sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| {
            anyhow::anyhow!("update manifest did not provide a valid SHA-256 checksum")
        })?;

    std::fs::create_dir_all(dir)?;
    let dest = dir.join(&name);
    if dest.is_file() {
        let size_ok = match (info.asset_size, std::fs::metadata(&dest)) {
            (Some(size), Ok(meta)) => size == meta.len(),
            _ => true,
        };
        if size_ok && sha256_file(&dest).is_ok_and(|actual| actual == expected_sha) {
            on_progress(
                std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0),
                info.asset_size,
            );
            return Ok(dest);
        }
        remove_if_exists(&dest)?;
    }

    let part = dir.join(format!("{name}.part"));
    let result = (|| -> anyhow::Result<()> {
        let written = client.download(url, &part, &mut on_progress)?;
        if let Some(expected) = info.asset_size {
            if written != expected {
                anyhow::bail!(
                    "downloaded installer size mismatch: expected {expected}, got {written}"
                );
            }
        }
        let actual_sha = sha256_file(&part)?;
        if actual_sha != expected_sha {
            anyhow::bail!(
                "downloaded installer checksum mismatch: expected {expected_sha}, got {actual_sha}"
            );
        }
        if dest.exists() {
            remove_if_exists(&dest)?;
        }
        std::fs::rename(&part, &dest)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = remove_if_exists(&part);
    }
    result?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::test_support::{MockResponse, MockServer};
    use std::collections::HashMap;

    fn sample_info(url: Option<String>, size: Option<u64>, sha256: Option<String>) -> UpdateInfo {
        UpdateInfo {
            version: "2026.1225.190000".into(),
            html_url: String::new(),
            download_url: url,
            asset_name: Some("fsc-rs-2026.1225.190000-setup.exe".into()),
            asset_size: size,
            sha256,
            notes: String::new(),
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fsc_rs_dl_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn downloads_verifies_and_reuses_staged_installer() {
        let payload = b"MZ fake installer payload".to_vec();
        let dir = temp_dir("ok");
        let payload_path = dir.join("payload.bin");
        std::fs::write(&payload_path, &payload).unwrap();
        let sha = sha256_file(&payload_path).unwrap();
        let mut routes = HashMap::new();
        routes.insert(
            "/setup.exe".to_string(),
            MockResponse::bytes(payload.clone()),
        );
        let server = MockServer::start(routes);
        let client = HttpClient::direct("fsc-rs-test/1.0");
        let info = sample_info(
            Some(server.url("/setup.exe")),
            Some(payload.len() as u64),
            Some(sha.clone()),
        );
        let mut progress = Vec::new();
        let staged = download_installer(&client, &info, &dir, |done, total| {
            progress.push((done, total));
        })
        .expect("download verified");
        assert_eq!(staged, dir.join("fsc-rs-2026.1225.190000-setup.exe"));
        assert_eq!(std::fs::read(&staged).unwrap(), payload);
        assert!(progress.last().copied().unwrap().0 == payload.len() as u64);
        assert_eq!(server.requested(), vec!["/setup.exe".to_string()]);

        // Second call reuses the verified file without another HTTP request.
        let staged_again =
            download_installer(&client, &info, &dir, |_, _| {}).expect("reuse staged installer");
        assert_eq!(staged_again, staged);
        assert_eq!(server.requested(), vec!["/setup.exe".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_checksum_mismatch_and_cleans_partial() {
        let payload = b"evil payload".to_vec();
        let dir = temp_dir("badsha");
        let mut routes = HashMap::new();
        routes.insert(
            "/setup.exe".to_string(),
            MockResponse::bytes(payload.clone()),
        );
        let server = MockServer::start(routes);
        let client = HttpClient::direct("fsc-rs-test/1.0");
        let info = sample_info(
            Some(server.url("/setup.exe")),
            Some(payload.len() as u64),
            Some("0".repeat(64)),
        );
        let err = download_installer(&client, &info, &dir, |_, _| {})
            .expect_err("checksum mismatch must fail");
        assert!(err.to_string().contains("checksum mismatch"), "{err}");
        assert!(!dir.join("fsc-rs-2026.1225.190000-setup.exe").exists());
        assert!(!dir.join("fsc-rs-2026.1225.190000-setup.exe.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_missing_or_invalid_metadata() {
        let dir = temp_dir("meta");
        let client = HttpClient::direct("fsc-rs-test/1.0");
        let err = download_installer(
            &client,
            &sample_info(None, None, Some("a".repeat(64))),
            &dir,
            |_, _| {},
        )
        .expect_err("missing URL must fail");
        assert!(err.to_string().contains("download URL"), "{err}");
        let err = download_installer(
            &client,
            &sample_info(
                Some("http://127.0.0.1/x.exe".into()),
                None,
                Some("short".into()),
            ),
            &dir,
            |_, _| {},
        )
        .expect_err("bad sha must fail");
        assert!(err.to_string().contains("SHA-256"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
