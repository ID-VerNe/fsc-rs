//! Signed release manifest parsing, Ed25519 verification, and GitHub API fallback.
//!
//! Trust model:
//! 1. Prefer `releases/latest/download/update.json`, signed over
//!    `"fsc-rs release {version}\n{sums}"` with the embedded Ed25519 key.
//! 2. Only when that manifest is unavailable (network/HTTP error, not a
//!    signature/security error) fall back to the GitHub "latest release" API,
//!    but still download and verify `SHA256SUMS` + `SHA256SUMS.sig` before
//!    trusting any installer URL or SHA-256.
//! 3. Signature or manifest integrity failures are terminal errors and never
//!    fall back to unsigned data.

use std::collections::HashMap;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::Deserialize;

use super::http::HttpClient;
use super::types::{is_newer_version, UpdateInfo};

/// GitHub repository that hosts releases for this app.
pub const GITHUB_REPO: &str = "ID-VerNe/fsc-rs";
/// Context string signed together with the version and `SHA256SUMS`.
pub const SIGNING_CONTEXT: &str = "fsc-rs release ";

/// Embedded Ed25519 public key matching the `UPDATE_SIGNING_KEY` repository secret.
/// Rotate both together (repository secret + this constant).
pub const EMBEDDED_PUBLIC_KEY_B64: &str = "zcE4hqBfvW8I991aiNyC1WzFhvMpd4ghjuRbWU0/jhw=";

/// URLs used for update discovery. Tests override these with a local mock server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateEndpoints {
    pub manifest_url: String,
    pub api_url: String,
    pub releases_page: String,
}

impl Default for UpdateEndpoints {
    fn default() -> Self {
        Self {
            manifest_url: format!(
                "https://github.com/{GITHUB_REPO}/releases/latest/download/update.json"
            ),
            api_url: format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest"),
            releases_page: format!("https://github.com/{GITHUB_REPO}/releases"),
        }
    }
}

#[derive(Debug, Deserialize)]
struct UpdateManifest {
    version: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    installer: Option<ManifestAsset>,
    #[serde(default)]
    signed: Option<SignedBlock>,
}

#[derive(Debug, Deserialize)]
struct ManifestAsset {
    name: String,
    url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct SignedBlock {
    sums: String,
    sig: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct GithubRelease {
    pub(crate) tag_name: String,
    #[serde(default)]
    pub(crate) html_url: Option<String>,
    #[serde(default)]
    pub(crate) body: String,
    #[serde(default)]
    pub(crate) assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct GithubAsset {
    pub(crate) name: String,
    pub(crate) browser_download_url: String,
    #[serde(default)]
    pub(crate) size: u64,
}

enum FeedError {
    Unavailable(anyhow::Error),
    Security(anyhow::Error),
}

/// Decodes the embedded Ed25519 public key.
pub fn embedded_public_key() -> anyhow::Result<[u8; 32]> {
    decode_public_key(EMBEDDED_PUBLIC_KEY_B64)
}

pub(crate) fn decode_public_key(b64: &str) -> anyhow::Result<[u8; 32]> {
    let bytes = BASE64
        .decode(b64.trim())
        .map_err(|e| anyhow::anyhow!("invalid update public key base64: {e}"))?;
    bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("update public key must be 32 bytes"))
}

/// Verifies an Ed25519 signature over `"fsc-rs release {version}\n{sums}"`.
pub fn verify_signed_sums(
    version: &str,
    sums: &str,
    signature_b64: &str,
    public_key: &[u8; 32],
) -> anyhow::Result<()> {
    let signature_bytes = BASE64
        .decode(signature_b64.trim())
        .map_err(|e| anyhow::anyhow!("invalid SHA256SUMS signature base64: {e}"))?;
    let signature = Signature::from_slice(&signature_bytes)
        .map_err(|e| anyhow::anyhow!("invalid Ed25519 signature length: {e}"))?;
    let key = VerifyingKey::from_bytes(public_key)
        .map_err(|e| anyhow::anyhow!("invalid Ed25519 public key: {e}"))?;
    let message = format!("{SIGNING_CONTEXT}{version}\n{sums}");
    key.verify(message.as_bytes(), &signature)
        .map_err(|_| anyhow::anyhow!("update signature verification failed"))
}

/// Parses `SHA256SUMS` (`<64-hex>  <filename>` per line) into a filename -> hash map.
pub fn parse_sha256sums(sums: &str) -> anyhow::Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    for (index, raw_line) in sums.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
            anyhow::bail!("malformed SHA256SUMS line {}", index + 1);
        };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            anyhow::bail!("invalid SHA-256 digest on SHA256SUMS line {}", index + 1);
        }
        let name = name.trim_start_matches('*');
        if name.is_empty() {
            anyhow::bail!("missing filename on SHA256SUMS line {}", index + 1);
        }
        map.insert(name.to_string(), hash.to_ascii_lowercase());
    }
    if map.is_empty() {
        anyhow::bail!("SHA256SUMS is empty");
    }
    Ok(map)
}

/// Evaluates a signed `update.json` payload against `current`.
pub fn evaluate_update_manifest(
    json: &str,
    current: &str,
    public_key: &[u8; 32],
) -> anyhow::Result<Option<UpdateInfo>> {
    let manifest: UpdateManifest = serde_json::from_str(json)?;
    let version = manifest
        .version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if version.is_empty() || !is_newer_version(&version, current) {
        return Ok(None);
    }
    let signed = manifest
        .signed
        .ok_or_else(|| anyhow::anyhow!("update manifest is missing signed checksums"))?;
    verify_signed_sums(&version, &signed.sums, &signed.sig, public_key)?;
    let sums = parse_sha256sums(&signed.sums)?;

    let (download_url, asset_name, asset_size, sha256) = match manifest.installer {
        None => (None, None, None, None),
        Some(asset) => {
            let name = asset.name.trim().to_string();
            let url = asset.url.trim().to_string();
            if name.is_empty() || url.is_empty() {
                anyhow::bail!("update manifest installer entry is incomplete");
            }
            let hash = sums.get(&name).cloned().ok_or_else(|| {
                anyhow::anyhow!("installer {name} is missing from signed SHA256SUMS")
            })?;
            if !asset.sha256.trim().is_empty() && !asset.sha256.trim().eq_ignore_ascii_case(&hash) {
                anyhow::bail!("manifest installer sha256 does not match signed SHA256SUMS");
            }
            (
                Some(url),
                Some(sanitize_asset_name(&name)),
                (asset.size > 0).then_some(asset.size),
                Some(hash),
            )
        }
    };
    let html_url = non_empty(manifest.html_url).unwrap_or_else(|| {
        format!(
            "{}/tag/v{version}",
            UpdateEndpoints::default().releases_page
        )
    });
    Ok(Some(UpdateInfo {
        version,
        html_url,
        download_url,
        asset_name,
        asset_size,
        sha256,
        notes: manifest.notes,
    }))
}

#[cfg(test)]
pub fn evaluate_latest_release(json: &str, current: &str) -> anyhow::Result<Option<UpdateInfo>> {
    let release: GithubRelease = serde_json::from_str(json)?;
    Ok(evaluate_release(release, current))
}

pub(crate) fn evaluate_release(release: GithubRelease, current: &str) -> Option<UpdateInfo> {
    let tag = release.tag_name.trim().to_string();
    if tag.is_empty() || !is_newer_version(&tag, current) {
        return None;
    }
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let asset = select_installer_asset(&release.assets);
    let html_url = non_empty(release.html_url.unwrap_or_default())
        .unwrap_or_else(|| format!("{}/tag/{tag}", UpdateEndpoints::default().releases_page));
    Some(UpdateInfo {
        version,
        html_url,
        download_url: asset.map(|a| a.browser_download_url.clone()),
        asset_name: asset.map(|a| sanitize_asset_name(&a.name)),
        asset_size: asset.and_then(|a| (a.size > 0).then_some(a.size)),
        sha256: None,
        notes: release.body,
    })
}

fn non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Prefers the Inno Setup installer (`*setup*.exe`), then any `.exe` asset.
pub(crate) fn select_installer_asset(assets: &[GithubAsset]) -> Option<&GithubAsset> {
    assets
        .iter()
        .find(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.ends_with(".exe") && lower.contains("setup")
        })
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        })
}

fn find_asset<'a>(assets: &'a [GithubAsset], name: &str) -> Option<&'a GithubAsset> {
    assets.iter().find(|a| a.name.eq_ignore_ascii_case(name))
}

/// Restricts asset names to a safe single path segment ending in `.exe`.
pub fn sanitize_asset_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.len() >= 5 && trimmed.to_ascii_lowercase().ends_with(".exe") {
        trimmed.to_string()
    } else {
        "fsc-rs-setup.exe".to_string()
    }
}

fn get_text(client: &HttpClient, url: &str, accept: &str) -> anyhow::Result<(u16, String)> {
    client.get_text(url, accept)
}

fn fetch_from_manifest(
    client: &HttpClient,
    endpoints: &UpdateEndpoints,
    public_key: &[u8; 32],
    current: &str,
) -> Result<Option<UpdateInfo>, FeedError> {
    let (status, body) = get_text(client, &endpoints.manifest_url, "application/json")
        .map_err(FeedError::Unavailable)?;
    if !(200..300).contains(&status) {
        return Err(FeedError::Unavailable(anyhow::anyhow!(
            "update manifest returned HTTP {status}"
        )));
    }
    evaluate_update_manifest(&body, current, public_key).map_err(FeedError::Security)
}

fn fetch_from_github_api(
    client: &HttpClient,
    endpoints: &UpdateEndpoints,
    public_key: &[u8; 32],
    current: &str,
) -> anyhow::Result<Option<UpdateInfo>> {
    let (status, body) = get_text(client, &endpoints.api_url, "application/vnd.github+json")?;
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        anyhow::bail!("GitHub release API returned HTTP {status}");
    }
    let release: GithubRelease = serde_json::from_str(&body)?;
    let mut info = match evaluate_release(release, current) {
        Some(info) => info,
        None => return Ok(None),
    };

    let release: GithubRelease = serde_json::from_str(&body)?;
    let Some(installer) = select_installer_asset(&release.assets) else {
        return Ok(Some(info));
    };
    let (Some(sums_asset), Some(sig_asset)) = (
        find_asset(&release.assets, "SHA256SUMS"),
        find_asset(&release.assets, "SHA256SUMS.sig"),
    ) else {
        anyhow::bail!(
            "release v{} is missing signed SHA256SUMS assets",
            info.version
        );
    };
    let sums = fetch_asset_text(client, &sums_asset.browser_download_url)?;
    let sig = fetch_asset_text(client, &sig_asset.browser_download_url)?;
    verify_signed_sums(&info.version, &sums, &sig, public_key)?;
    let hashes = parse_sha256sums(&sums)?;
    let hash = hashes.get(&installer.name).cloned().ok_or_else(|| {
        anyhow::anyhow!("installer {} is missing from SHA256SUMS", installer.name)
    })?;
    info.sha256 = Some(hash);
    Ok(Some(info))
}

fn fetch_asset_text(client: &HttpClient, url: &str) -> anyhow::Result<String> {
    let (status, body) = get_text(client, url, "*/*")?;
    if !(200..300).contains(&status) {
        anyhow::bail!("update asset request returned HTTP {status}");
    }
    Ok(body)
}

/// Queries the signed manifest first and falls back to the GitHub API with signed SHA256SUMS.
pub fn fetch_latest_update_with(
    client: &HttpClient,
    endpoints: &UpdateEndpoints,
    public_key: &[u8; 32],
    current: &str,
) -> anyhow::Result<Option<UpdateInfo>> {
    match fetch_from_manifest(client, endpoints, public_key, current) {
        Ok(info) => Ok(info),
        Err(FeedError::Unavailable(err)) => {
            eprintln!(
                "[updater] signed update manifest unavailable ({err}); falling back to GitHub API"
            );
            fetch_from_github_api(client, endpoints, public_key, current)
        }
        Err(FeedError::Security(err)) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::test_support::{MockResponse, MockServer};
    use ed25519_dalek::{Signer, SigningKey};
    use std::collections::HashMap;

    const TEST_KEY_BYTES: [u8; 32] = [7u8; 32];

    fn test_key() -> SigningKey {
        SigningKey::from_bytes(&TEST_KEY_BYTES)
    }

    fn test_public_key() -> [u8; 32] {
        test_key().verifying_key().to_bytes()
    }

    fn signed_manifest(
        version: &str,
        installer_name: &str,
        installer_sha: &str,
        signer: &SigningKey,
    ) -> String {
        let sums = format!("{installer_sha}  {installer_name}\n");
        let message = format!("{SIGNING_CONTEXT}{version}\n{sums}");
        let sig = BASE64.encode(signer.sign(message.as_bytes()).to_bytes());
        let manifest = serde_json::json!({
            "schema": 1,
            "version": version,
            "tag": format!("v{version}"),
            "html_url": format!("https://github.com/{GITHUB_REPO}/releases/tag/v{version}"),
            "notes": "## Changes\n\n- test",
            "installer": {
                "name": installer_name,
                "size": 1234,
                "sha256": installer_sha,
                "url": format!("https://github.com/{GITHUB_REPO}/releases/download/v{version}/{installer_name}"),
            },
            "signed": { "sums": sums, "sig": sig },
        });
        manifest.to_string()
    }

    #[test]
    fn embedded_public_key_is_valid_32_bytes() {
        let key = embedded_public_key().expect("embedded key must decode");
        assert_eq!(key.len(), 32);
        assert!(VerifyingKey::from_bytes(&key).is_ok());
    }

    #[test]
    fn evaluates_signed_manifest_and_rejects_tampering() {
        let sha = "a".repeat(64);
        let name = "fsc-rs-2026.1225.190000-setup.exe";
        let json = signed_manifest("2026.1225.190000", name, &sha, &test_key());
        let info = evaluate_update_manifest(&json, "2026.1225.181601", &test_public_key())
            .expect("valid manifest")
            .expect("newer version");
        assert_eq!(info.version, "2026.1225.190000");
        assert_eq!(info.asset_name.as_deref(), Some(name));
        assert_eq!(info.sha256.as_deref(), Some(sha.as_str()));
        assert_eq!(info.asset_size, Some(1234));

        // Same/older version is ignored without error.
        assert!(
            evaluate_update_manifest(&json, "2026.1225.190000", &test_public_key())
                .unwrap()
                .is_none()
        );
        assert!(
            evaluate_update_manifest(&json, "2026.1226.000000", &test_public_key())
                .unwrap()
                .is_none()
        );

        // Wrong key fails.
        let other_key = [9u8; 32];
        let err = evaluate_update_manifest(&json, "2026.1225.181601", &other_key)
            .expect_err("wrong key must fail");
        assert!(err.to_string().contains("signature"), "{err}");

        // Tampering with the installer SHA-256 in the manifest (without re-signing
        // the checksum list) must be caught against signed SHA256SUMS.
        let tampered = json.replacen(&sha, &"b".repeat(64), 1);
        let err = evaluate_update_manifest(&tampered, "2026.1225.181601", &test_public_key())
            .expect_err("tampered sha must fail");
        assert!(err.to_string().contains("sha256"), "{err}");
        assert!(!tampered.contains(&format!("\"sums\":\"{}\"", sha)));
    }

    #[test]
    fn manifest_missing_signature_or_bad_installer_fails() {
        let json = r#"{"version":"2026.1225.190000","installer":{"name":"x.exe","url":"https://github.com/x.exe"}}"#;
        let err = evaluate_update_manifest(json, "2026.1225.181601", &test_public_key())
            .expect_err("unsigned manifest must fail");
        assert!(err.to_string().contains("signed checksums"), "{err}");

        let key = test_key();
        let sha = "c".repeat(64);
        let good = signed_manifest("2026.1225.190000", "fsc-rs-setup.exe", &sha, &key);
        // Replace only installer.name; signed.sums still lists fsc-rs-setup.exe.
        let bad_name = good.replacen("fsc-rs-setup.exe", "other.exe", 1);
        let err = evaluate_update_manifest(&bad_name, "2026.1225.181601", &test_public_key())
            .expect_err("installer missing from signed sums must fail");
        assert!(
            err.to_string().contains("missing from signed SHA256SUMS"),
            "{err}"
        );
    }

    #[test]
    fn parses_sha256sums_and_sanitizes_names() {
        let sha1 = "A".repeat(64);
        let sha2 = "b".repeat(64);
        let sums = format!("{sha1}  setup.exe\n{sha2} *portable.zip\n\n");
        let parsed = parse_sha256sums(&sums).expect("valid sums");
        assert_eq!(parsed.get("setup.exe"), Some(&sha1.to_ascii_lowercase()));
        assert_eq!(parsed.get("portable.zip"), Some(&sha2));

        assert!(parse_sha256sums("").is_err());
        assert!(parse_sha256sums("nothex  setup.exe").is_err());
        assert!(parse_sha256sums(&format!("{sha1}  a b")).is_err());

        assert_eq!(
            sanitize_asset_name("fsc-rs-1.0-setup.exe"),
            "fsc-rs-1.0-setup.exe"
        );
        assert_eq!(sanitize_asset_name("..\\evil/../x.exe"), "evil..x.exe");
        assert_eq!(sanitize_asset_name("readme.txt"), "fsc-rs-setup.exe");
        assert_eq!(sanitize_asset_name("....exe"), "fsc-rs-setup.exe");
    }

    #[test]
    fn selects_setup_exe_before_other_exe() {
        let assets = vec![
            GithubAsset {
                name: "portable.exe".into(),
                browser_download_url: "https://github.com/p.exe".into(),
                size: 1,
            },
            GithubAsset {
                name: "fsc-rs-1-setup.exe".into(),
                browser_download_url: "https://github.com/s.exe".into(),
                size: 2,
            },
            GithubAsset {
                name: "SHA256SUMS".into(),
                browser_download_url: "https://github.com/sums".into(),
                size: 3,
            },
        ];
        assert_eq!(
            select_installer_asset(&assets).unwrap().name,
            "fsc-rs-1-setup.exe"
        );
        let only_other = vec![GithubAsset {
            name: "xxx.EXE".into(),
            browser_download_url: "https://github.com/xxx.exe".into(),
            size: 1,
        }];
        assert_eq!(select_installer_asset(&only_other).unwrap().name, "xxx.EXE");
        assert!(select_installer_asset(&assets[2..]).is_none());
    }

    #[test]
    fn evaluates_github_release_json() {
        let json = r#"{
            "tag_name": "v2026.1225.190000",
            "html_url": "https://github.com/ID-VerNe/fsc-rs/releases/tag/v2026.1225.190000",
            "body": "notes",
            "assets": [
                {"name":"fsc-rs-2026.1225.190000-setup.exe","browser_download_url":"https://github.com/fsc-rs-setup.exe","size":42}
            ]
        }"#;
        let info = evaluate_latest_release(json, "2026.1225.181601")
            .unwrap()
            .unwrap();
        assert_eq!(info.version, "2026.1225.190000");
        assert_eq!(info.notes, "notes");
        assert_eq!(
            info.download_url.as_deref(),
            Some("https://github.com/fsc-rs-setup.exe")
        );
        assert_eq!(info.asset_size, Some(42));
        assert!(info.sha256.is_none());
        assert!(evaluate_latest_release(json, "2026.1225.190000")
            .unwrap()
            .is_none());
    }

    #[test]
    fn feed_prefers_signed_manifest_and_falls_back_to_api_with_signed_sums() {
        let key = test_key();
        let public_key = test_public_key();
        let sha = "d".repeat(64);
        let installer_name = "fsc-rs-2026.1225.190000-setup.exe";
        let manifest = signed_manifest("2026.1225.190000", installer_name, &sha, &key);
        let mut routes = HashMap::new();
        routes.insert(
            "/manifest".to_string(),
            MockResponse::json(manifest.clone()),
        );
        let server = MockServer::start(routes);
        let endpoints = UpdateEndpoints {
            manifest_url: server.url("/manifest"),
            api_url: server.url("/api"),
            releases_page: server.url("/releases"),
        };
        let client = HttpClient::direct("fsc-rs-test/1.0");
        let info = fetch_latest_update_with(&client, &endpoints, &public_key, "2026.1225.181601")
            .expect("manifest fetch")
            .expect("update info");
        assert_eq!(info.version, "2026.1225.190000");
        assert_eq!(info.sha256.as_deref(), Some(sha.as_str()));
        assert_eq!(server.requested(), vec!["/manifest".to_string()]);

        // Manifest returns 404 -> fallback to API and signed SHA256SUMS.
        let sums = format!("{sha}  {installer_name}\n");
        let message = format!("{SIGNING_CONTEXT}2026.1225.190000\n{sums}");
        let sig = BASE64.encode(key.sign(message.as_bytes()).to_bytes());
        let api = serde_json::json!({
            "tag_name": "v2026.1225.190000",
            "html_url": "https://github.com/ID-VerNe/fsc-rs/releases/tag/v2026.1225.190000",
            "body": "api notes",
            "assets": [
                {"name": installer_name, "browser_download_url": format!("https://github.com/{installer_name}"), "size": 1234},
                {"name": "SHA256SUMS", "browser_download_url": "{{BASE}}/sums", "size": sums.len()},
                {"name": "SHA256SUMS.sig", "browser_download_url": "{{BASE}}/sig", "size": sig.len()}
            ]
        })
        .to_string();
        let mut routes = HashMap::new();
        routes.insert(
            "/manifest".to_string(),
            MockResponse::status(404, "missing"),
        );
        routes.insert("/api".to_string(), MockResponse::json(api));
        routes.insert("/sums".to_string(), MockResponse::bytes(sums.clone()));
        routes.insert("/sig".to_string(), MockResponse::bytes(sig));
        let server = MockServer::start(routes);
        let endpoints = UpdateEndpoints {
            manifest_url: server.url("/manifest"),
            api_url: server.url("/api"),
            releases_page: server.url("/releases"),
        };
        let info = fetch_latest_update_with(&client, &endpoints, &public_key, "2026.1225.181601")
            .expect("api fallback")
            .expect("update info");
        assert_eq!(info.version, "2026.1225.190000");
        assert_eq!(info.notes, "api notes");
        assert_eq!(info.sha256.as_deref(), Some(sha.as_str()));
        assert_eq!(info.asset_name.as_deref(), Some(installer_name));
        assert_eq!(
            server.requested(),
            vec![
                "/manifest".to_string(),
                "/api".to_string(),
                "/sums".to_string(),
                "/sig".to_string()
            ]
        );
    }

    #[test]
    fn invalid_manifest_signature_does_not_fall_back_to_api() {
        let sha = "e".repeat(64);
        let name = "fsc-rs-2026.1225.190000-setup.exe";
        let manifest = signed_manifest("2026.1225.190000", name, &sha, &test_key());
        // Tamper only the checksum list; the detached signature no longer matches.
        let tampered = manifest.replacen(
            &format!("{sha}  {name}"),
            &format!("{}  {name}", "f".repeat(64)),
            1,
        );
        let mut routes = HashMap::new();
        routes.insert("/manifest".to_string(), MockResponse::json(tampered));
        routes.insert("/api".to_string(), MockResponse::json("{}"));
        let server = MockServer::start(routes);
        let endpoints = UpdateEndpoints {
            manifest_url: server.url("/manifest"),
            api_url: server.url("/api"),
            releases_page: server.url("/releases"),
        };
        let client = HttpClient::direct("fsc-rs-test/1.0");
        let err =
            fetch_latest_update_with(&client, &endpoints, &test_public_key(), "2026.1225.181601")
                .expect_err("security errors must not fall back");
        assert!(err.to_string().contains("signature"), "{err}");
        assert_eq!(server.requested(), vec!["/manifest".to_string()]);
    }
}
