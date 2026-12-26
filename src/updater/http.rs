//! Minimal blocking HTTP client for the updater, backed by Windows WinHTTP.
//!
//! WinHTTP is used instead of a bundled TLS stack so update traffic follows the
//! user's Windows system proxy (including static proxy and PAC / auto-detect),
//! uses the system certificate store, and adds no extra network crates. The
//! proxy configuration is resolved per request so proxy-setting changes take
//! effect without restarting the app.

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Write};
use std::mem::{size_of, zeroed};
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{GetLastError, GlobalFree};
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpGetIEProxyConfigForCurrentUser,
    WinHttpGetProxyForUrl, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, URL_COMPONENTS, WINHTTP_ACCESS_TYPE_NAMED_PROXY,
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_AUTOPROXY_AUTO_DETECT, WINHTTP_AUTOPROXY_CONFIG_URL,
    WINHTTP_AUTOPROXY_OPTIONS, WINHTTP_AUTO_DETECT_TYPE_DHCP, WINHTTP_AUTO_DETECT_TYPE_DNS_A,
    WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WINHTTP_FLAG_REFRESH, WINHTTP_FLAG_SECURE,
    WINHTTP_INTERNET_SCHEME_HTTPS, WINHTTP_OPTION_PROXY, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_DEFAULT, WINHTTP_PROXY_INFO, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_FLAG_NUMBER64, WINHTTP_QUERY_STATUS_CODE,
};

const MAX_TEXT_BODY_BYTES: usize = 4 * 1024 * 1024;
const READ_CHUNK: usize = 64 * 1024;

/// Which proxy route a request should take. Production uses the system route;
/// loopback unit tests opt out to avoid depending on the host's proxy rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyMode {
    System,
    Direct,
}

#[derive(Debug, Clone)]
pub struct HttpClient {
    user_agent: String,
    proxy_mode: ProxyMode,
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

struct OpenedResponse {
    // Kept alive for the lifetime of `request`; WinHTTP requires both handles.
    _session: Handle,
    _connect: Handle,
    request: Handle,
    status: u16,
    content_length: Option<u64>,
}

impl HttpClient {
    pub fn system(user_agent: impl Into<String>) -> Self {
        Self {
            user_agent: user_agent.into(),
            proxy_mode: ProxyMode::System,
        }
    }

    #[cfg(test)]
    pub(crate) fn direct(user_agent: impl Into<String>) -> Self {
        Self {
            user_agent: user_agent.into(),
            proxy_mode: ProxyMode::Direct,
        }
    }

    /// Performs `GET url` and returns `(status, body)`. Non-2xx responses are
    /// returned normally so callers can implement fallbacks.
    pub fn get_text(&self, url: &str, accept: &str) -> anyhow::Result<(u16, String)> {
        anyhow::ensure!(
            url.starts_with("https://") || url.starts_with("http://"),
            "update URL must use http(s)"
        );
        let mut response = self.open_get(url, accept)?;
        let mut body = Vec::new();
        read_body(&mut response.request, |chunk| {
            if body.len() + chunk.len() > MAX_TEXT_BODY_BYTES {
                anyhow::bail!("update response exceeds {MAX_TEXT_BODY_BYTES} bytes");
            }
            body.extend_from_slice(chunk);
            Ok(())
        })?;
        let text = String::from_utf8(body)
            .map_err(|e| anyhow::anyhow!("update response is not valid UTF-8: {e}"))?;
        Ok((response.status, text))
    }

    /// Streams `GET url` into `part_path` (truncating any previous partial
    /// file), reporting `(downloaded, total)` after each chunk. The caller
    /// verifies size and SHA-256 before renaming the file into place.
    pub fn download(
        &self,
        url: &str,
        part_path: &Path,
        mut on_progress: impl FnMut(u64, Option<u64>),
    ) -> anyhow::Result<u64> {
        anyhow::ensure!(
            url.starts_with("https://") || url.starts_with("http://"),
            "update URL must use http(s)"
        );
        let mut response = self.open_get(url, "*/*")?;
        if !(200..300).contains(&response.status) {
            anyhow::bail!("update download returned HTTP {}", response.status);
        }
        let mut file = File::create(part_path)
            .map_err(|e| anyhow::anyhow!("failed to create {}: {e}", part_path.display()))?;
        let total = response.content_length;
        let mut downloaded = 0u64;
        on_progress(0, total);
        read_body(&mut response.request, |chunk| {
            file.write_all(chunk)?;
            downloaded += chunk.len() as u64;
            on_progress(downloaded, total);
            Ok(())
        })?;
        file.flush()?;
        Ok(downloaded)
    }

    fn open_get(&self, url: &str, accept: &str) -> anyhow::Result<OpenedResponse> {
        let wide_url = wide_nul(url);
        let mut components: URL_COMPONENTS = unsafe { zeroed() };
        components.dwStructSize = size_of::<URL_COMPONENTS>() as u32;
        components.dwSchemeLength = u32::MAX;
        components.dwHostNameLength = u32::MAX;
        components.dwUrlPathLength = u32::MAX;
        components.dwExtraInfoLength = u32::MAX;
        let cracked = unsafe {
            WinHttpCrackUrl(
                wide_url.as_ptr(),
                0,
                0,
                &mut components as *mut URL_COMPONENTS,
            )
        };
        if cracked == 0 {
            return Err(last_error("WinHttpCrackUrl"));
        }
        let host = wide_field(components.lpszHostName, components.dwHostNameLength);
        let mut path = wide_field(components.lpszUrlPath, components.dwUrlPathLength);
        let extra = wide_field(components.lpszExtraInfo, components.dwExtraInfoLength);
        path.push_str(&extra);
        if path.is_empty() {
            path.push('/');
        }
        if host.is_empty() {
            return Err(anyhow::anyhow!("update URL has no host"));
        }
        let secure = components.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS;

        let agent = wide_nul(&self.user_agent);
        let session_raw = unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            )
        };
        if session_raw.is_null() {
            return Err(last_error("WinHttpOpen"));
        }
        let session = Handle(session_raw);
        let timeouts_ok = unsafe { WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 30_000) };
        if timeouts_ok == 0 {
            return Err(last_error("WinHttpSetTimeouts"));
        }
        configure_proxy(session.0, &wide_url, self.proxy_mode)?;

        let wide_host = wide_nul(&host);
        let connect_raw =
            unsafe { WinHttpConnect(session.0, wide_host.as_ptr(), components.nPort, 0) };
        if connect_raw.is_null() {
            return Err(last_error("WinHttpConnect"));
        }
        let connect = Handle(connect_raw);

        let wide_path = wide_nul(&path);
        let verb = wide_nul("GET");
        let mut flags = WINHTTP_FLAG_REFRESH;
        if secure {
            flags |= WINHTTP_FLAG_SECURE;
        }
        let request_raw = unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                wide_path.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                flags,
            )
        };
        if request_raw.is_null() {
            return Err(last_error("WinHttpOpenRequest"));
        }
        let request = Handle(request_raw);
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_DEFAULT;
        unsafe {
            WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                &policy as *const u32 as *const c_void,
                size_of::<u32>() as u32,
            );
        }

        let headers = wide_nul(&format!("Accept: {accept}\r\n"));
        let sent = unsafe {
            WinHttpSendRequest(
                request.0,
                headers.as_ptr(),
                headers.len().saturating_sub(1) as u32,
                ptr::null(),
                0,
                0,
                0,
            )
        };
        if sent == 0 {
            return Err(last_error("WinHttpSendRequest"));
        }
        let received = unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) };
        if received == 0 {
            return Err(last_error("WinHttpReceiveResponse"));
        }

        let status = query_u32(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        )
        .ok_or_else(|| last_error("WinHttpQueryHeaders(status)"))? as u16;
        let content_length = query_u64(
            request.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
        )
        .filter(|len| *len > 0);

        Ok(OpenedResponse {
            _session: session,
            _connect: connect,
            request,
            status,
            content_length,
        })
    }
}

fn query_u32(request: *mut c_void, info_level: u32) -> Option<u32> {
    let mut value: u32 = 0;
    let mut len = size_of::<u32>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            info_level,
            ptr::null(),
            &mut value as *mut u32 as *mut c_void,
            &mut len,
            ptr::null_mut(),
        )
    };
    (ok != 0).then_some(value)
}

fn query_u64(request: *mut c_void, info_level: u32) -> Option<u64> {
    let mut value: u64 = 0;
    let mut len = size_of::<u64>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            info_level,
            ptr::null(),
            &mut value as *mut u64 as *mut c_void,
            &mut len,
            ptr::null_mut(),
        )
    };
    (ok != 0).then_some(value)
}

fn read_body(
    request: &mut Handle,
    mut on_chunk: impl FnMut(&[u8]) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    loop {
        let mut available: u32 = 0;
        let queried = unsafe { WinHttpQueryDataAvailable(request.0, &mut available) };
        if queried == 0 {
            return Err(last_error("WinHttpQueryDataAvailable"));
        }
        if available == 0 {
            return Ok(());
        }
        let to_read = (available as usize).min(READ_CHUNK);
        let mut chunk = vec![0u8; to_read];
        let mut read: u32 = 0;
        let ok = unsafe {
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr() as *mut c_void,
                to_read as u32,
                &mut read,
            )
        };
        if ok == 0 {
            return Err(last_error("WinHttpReadData"));
        }
        if read == 0 {
            return Ok(());
        }
        chunk.truncate(read as usize);
        on_chunk(&chunk)?;
    }
}

fn configure_proxy(session: *mut c_void, wide_url: &[u16], mode: ProxyMode) -> anyhow::Result<()> {
    if mode == ProxyMode::Direct {
        return set_proxy_info(session, WINHTTP_ACCESS_TYPE_NO_PROXY, None, None);
    }

    let mut config: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = unsafe { zeroed() };
    let has_config = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut config) } != 0;
    if !has_config {
        return set_proxy_info(session, WINHTTP_ACCESS_TYPE_NO_PROXY, None, None);
    }
    let auto_detect = config.fAutoDetect != 0;
    let pac_url = pwstr_to_string(config.lpszAutoConfigUrl);
    let static_proxy = pwstr_to_string(config.lpszProxy);
    let static_bypass = pwstr_to_string(config.lpszProxyBypass);
    free_pwstr(config.lpszAutoConfigUrl);
    free_pwstr(config.lpszProxy);
    free_pwstr(config.lpszProxyBypass);

    let mut auto_flags = 0u32;
    if auto_detect {
        auto_flags |= WINHTTP_AUTOPROXY_AUTO_DETECT;
    }
    if !pac_url.is_empty() {
        auto_flags |= WINHTTP_AUTOPROXY_CONFIG_URL;
    }
    if auto_flags != 0 {
        let pac_wide = if pac_url.is_empty() {
            None
        } else {
            Some(wide_nul(&pac_url))
        };
        let mut options: WINHTTP_AUTOPROXY_OPTIONS = unsafe { zeroed() };
        options.dwFlags = auto_flags;
        options.dwAutoDetectFlags = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
        options.lpszAutoConfigUrl = pac_wide.as_ref().map_or(ptr::null(), |url| url.as_ptr());
        options.fAutoLogonIfChallenged = 1;
        let mut info: WINHTTP_PROXY_INFO = unsafe { zeroed() };
        let resolved =
            unsafe { WinHttpGetProxyForUrl(session, wide_url.as_ptr(), &mut options, &mut info) };
        if resolved != 0 {
            let set_ok = unsafe {
                WinHttpSetOption(
                    session,
                    WINHTTP_OPTION_PROXY,
                    &info as *const WINHTTP_PROXY_INFO as *const c_void,
                    size_of::<WINHTTP_PROXY_INFO>() as u32,
                )
            };
            free_pwstr(info.lpszProxy);
            free_pwstr(info.lpszProxyBypass);
            if set_ok != 0 {
                return Ok(());
            }
        }
    }

    if !static_proxy.is_empty() {
        return set_proxy_info(
            session,
            WINHTTP_ACCESS_TYPE_NAMED_PROXY,
            Some(&static_proxy),
            (!static_bypass.is_empty()).then_some(static_bypass.as_str()),
        );
    }
    set_proxy_info(session, WINHTTP_ACCESS_TYPE_NO_PROXY, None, None)
}

fn set_proxy_info(
    session: *mut c_void,
    access_type: u32,
    proxy: Option<&str>,
    bypass: Option<&str>,
) -> anyhow::Result<()> {
    let mut proxy_wide = proxy.map(wide_nul);
    let mut bypass_wide = bypass.map(wide_nul);
    let info = WINHTTP_PROXY_INFO {
        dwAccessType: access_type,
        lpszProxy: proxy_wide
            .as_mut()
            .map_or(ptr::null_mut(), |value| value.as_mut_ptr()),
        lpszProxyBypass: bypass_wide
            .as_mut()
            .map_or(ptr::null_mut(), |value| value.as_mut_ptr()),
    };
    let ok = unsafe {
        WinHttpSetOption(
            session,
            WINHTTP_OPTION_PROXY,
            &info as *const WINHTTP_PROXY_INFO as *const c_void,
            size_of::<WINHTTP_PROXY_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(last_error("WinHttpSetOption(proxy)"));
    }
    Ok(())
}

fn pwstr_to_string(value: *mut u16) -> String {
    if value.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while *value.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(value, len))
    }
}

fn free_pwstr(value: *mut u16) {
    if !value.is_null() {
        unsafe {
            GlobalFree(value as *mut c_void);
        }
    }
}

fn wide_field(ptr: *const u16, len_u32: u32) -> String {
    if ptr.is_null() || len_u32 == 0 {
        return String::new();
    }
    let len = len_u32 as usize;
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf16_lossy(slice)
}

fn wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn last_error(context: &str) -> anyhow::Error {
    let code = unsafe { GetLastError() };
    anyhow::anyhow!(
        "{context} failed: {}",
        io::Error::from_raw_os_error(code as i32)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::test_support::{MockResponse, MockServer};
    use std::collections::HashMap;

    #[test]
    fn get_text_reads_loopback_response_direct() {
        let mut routes = HashMap::new();
        routes.insert("/hello".to_string(), MockResponse::json("{\"ok\":true}"));
        routes.insert("/missing".to_string(), MockResponse::status(404, "gone"));
        let server = MockServer::start(routes);
        let client = HttpClient::direct("fsc-rs-test/1.0");

        let (status, body) = client
            .get_text(&server.url("/hello"), "application/json")
            .expect("GET hello");
        assert_eq!(status, 200);
        assert_eq!(body, "{\"ok\":true}");

        let (status, body) = client
            .get_text(&server.url("/missing"), "application/json")
            .expect("GET missing");
        assert_eq!(status, 404);
        assert_eq!(body, "gone");
    }

    #[test]
    fn download_streams_bytes_and_reports_progress() {
        let payload: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
        let mut routes = HashMap::new();
        routes.insert(
            "/asset.bin".to_string(),
            MockResponse::bytes(payload.clone()),
        );
        let server = MockServer::start(routes);
        let client = HttpClient::direct("fsc-rs-test/1.0");
        let dir = std::env::temp_dir().join(format!("fsc_rs_http_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let part = dir.join("asset.bin.part");
        let mut updates = Vec::new();
        let written = client
            .download(&server.url("/asset.bin"), &part, |downloaded, total| {
                updates.push((downloaded, total));
            })
            .expect("download asset");
        assert_eq!(written as usize, payload.len());
        assert_eq!(std::fs::read(&part).unwrap(), payload);
        assert!(updates.len() >= 2);
        assert_eq!(updates.last().copied(), Some((70_000, Some(70_000))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_rejects_error_status_and_bad_scheme() {
        let mut routes = HashMap::new();
        routes.insert("/nope".to_string(), MockResponse::status(500, "boom"));
        let server = MockServer::start(routes);
        let client = HttpClient::direct("fsc-rs-test/1.0");
        let dir = std::env::temp_dir().join(format!("fsc_rs_http_err_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let part = dir.join("nope.part");
        let err = client
            .download(&server.url("/nope"), &part, |_, _| {})
            .expect_err("500 must fail");
        assert!(err.to_string().contains("HTTP 500"), "{err}");
        let err = client
            .get_text("ftp://example.com/update.json", "application/json")
            .expect_err("ftp must fail");
        assert!(err.to_string().contains("http(s)"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
