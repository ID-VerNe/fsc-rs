// Release 链接为 Windows GUI 子系统：启动不再附带黑色控制台窗口（issue #77）。
// debug 构建保留 Console 子系统，便于开发时读取启动日志；该属性在非 Windows 目标上被忽略。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod a11y;
mod capture;
mod config;
mod dpi;
mod editor;
mod i18n;
mod image;
mod main_panel;
mod pin;
mod preview;
mod probe;
mod save_worker;
pub mod settings_dialog;
mod shell;
pub mod theme;
mod ui_focus;
mod update_dialog;
mod updater;
mod win32_gdi;
mod win32_tooltip;
mod winvis;

use std::panic::PanicHookInfo;
use std::path::PathBuf;

/// Directory that holds per-process crash diagnostics (issue #53).
fn crash_log_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("fsc-rs")
}

/// Append one panic record to `crash-<pid>.log`. Logging failures must not
/// abort a second time, so every IO error is swallowed.
fn write_crash_log(info: &PanicHookInfo<'_>, dir: &std::path::Path) -> Option<PathBuf> {
    let _ = std::fs::create_dir_all(dir);
    let pid = std::process::id();
    let path = dir.join(format!("crash-{pid}.log"));

    let stamp: String = unsafe {
        let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    };

    let location = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "<unknown location>".to_string());
    let payload = match info.payload().downcast_ref::<&str>() {
        Some(s) => (*s).to_string(),
        None => match info.payload().downcast_ref::<String>() {
            Some(s) => s.clone(),
            None => "non-string panic payload".to_string(),
        },
    };
    let backtrace = std::backtrace::Backtrace::force_capture();

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    use std::io::Write;
    let _ = writeln!(file, "=== panic {stamp} pid={pid} ===");
    let _ = writeln!(file, "location: {location}");
    let _ = writeln!(file, "payload: {payload}");
    let _ = writeln!(file, "backtrace:\n{backtrace}");
    Some(path)
}

/// Install the global panic hook: keep the default stderr dump, and in
/// parallel persist a crash record. A panic that crosses an `extern "system"`
/// callback boundary cannot unwind and aborts with `0xc0000409`; the record
/// still leaves a `file:line`, payload and backtrace for dump analysis (#53).
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let _ = write_crash_log(info, &crash_log_dir());
    }));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Release builds use the Windows GUI subsystem, so CLI flags have no
    // console of their own. Attach to the parent console (when launched from
    // one) before emitting any text so `fsc-rs.exe --version` and
    // `--check-update` print visibly in PowerShell / cmd.
    if args
        .iter()
        .any(|a| a == "--version" || a == "--check-update")
    {
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }
    // Must precede every window/DC creation: see src/dpi.rs.
    install_panic_hook();
    let (awareness, dpi) = dpi::declare_per_monitor_v2();
    eprintln!("[dpi] awareness={awareness} dpi={dpi}");

    if args.iter().any(|a| a == "--version") {
        println!("fsc-rs {}", updater::current_version());
        return;
    }
    if args.iter().any(|a| a == "--check-update") {
        std::process::exit(updater::run_cli_check());
    }
    let verify = args.iter().any(|a| a == "--verify");

    let explicit_db = args
        .iter()
        .rev()
        .find(|a| a.ends_with(".db"))
        .map(PathBuf::from);
    let path: PathBuf = match explicit_db.clone() {
        Some(p) => p,
        None => {
            config::state::migrate_legacy_db_if_needed();
            config::state::default_db_path()
        }
    };

    let settings = match config::load(&path) {
        Ok(s) => s,
        Err(config::LoadError::Io(e))
            if explicit_db.is_none() && e.kind() == std::io::ErrorKind::NotFound =>
        {
            eprintln!("no fsc.db at {}; starting with defaults", path.display());
            config::ProgramSettings::default()
        }
        Err(e) => {
            eprintln!("load failed: {e}");
            std::process::exit(1);
        }
    };

    // Resolve the UI language once up front: an explicit `LanguageNo` wins,
    // otherwise the OS default UI language (issue #13).
    i18n::set_current(settings.language());

    // Headless hotkey diagnostic (issue #30): occupancy probe + dispatch-link
    // check. Short-lived; does not register the application's real hotkeys.
    // Overlay open check is opt-out via `FSC_RS_PROBE_OPEN=0` or `--no-open-overlay`.
    if let Some(pos) = args.iter().position(|a| a == "--hotkey-probe") {
        let mode_arg = args
            .get(pos + 1)
            .map(|s| s.as_str())
            .filter(|s| !s.starts_with("--"));
        let mode = probe::parse_mode(mode_arg);
        let open_overlay = std::env::var_os("FSC_RS_PROBE_OPEN")
            .map(|v| v != "0")
            .unwrap_or(true)
            && !args.iter().any(|a| a == "--no-open-overlay");
        std::process::exit(probe::run(&settings, mode, open_overlay));
    }

    if verify {
        // Config-only verification mode (previous baseline behaviour).
        println!(
            "loaded {} known keys, {} unknown",
            498 - settings.extra.len(),
            settings.extra.len()
        );
        let original = std::fs::read(&path).expect("read");
        let reencoded = config::to_bytes(&settings);
        if original == reencoded {
            println!("round-trip OK ({} bytes)", original.len());
        } else {
            println!("round-trip MISMATCH");
            std::process::exit(2);
        }
        return;
    }

    // Environment probe: DPI awareness, virtual-screen metrics, monitor
    // layout. Used to confirm the process is NOT coordinate-virtualised
    // (the original declares PerMonitorV2; an unaware process would see
    // scaled-down logical pixels and a blurred capture).
    if args.iter().any(|a| a == "--probe") {
        capture::probe_environment();
        return;
    }

    // Headless end-to-end test: freeze + crop + PNG, no GUI.
    if let Some(pos) = args.iter().position(|a| a == "--capture-test") {
        let out = args
            .get(pos + 1)
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("fsc-rs-capture-test.png"));
        match capture::run_headless_test(&out) {
            Ok((left, top, w, h)) => {
                println!(
                    "capture-test OK: {}x{} at ({},{}) -> {}",
                    w,
                    h,
                    left,
                    top,
                    out.display()
                );
            }
            Err(e) => {
                eprintln!("capture-test FAILED: {e}");
                std::process::exit(2);
            }
        }
        return;
    }

    // Headless window capture: capture the window under a screen point
    // (or a given hwnd) and run the accept path, no overlay UI. Used by
    // the e2e harness on machines where cursor injection is unreliable.
    if let Some(pos) = args.iter().position(|a| a == "--window-test") {
        let x: i32 = args.get(pos + 1).and_then(|s| s.parse().ok()).unwrap_or(-1);
        let y: i32 = args.get(pos + 2).and_then(|s| s.parse().ok()).unwrap_or(-1);
        let out = args
            .get(pos + 3)
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("fsc-rs-window-test.png"));
        let hwnd: windows_sys::Win32::Foundation::HWND = args
            .get(pos + 4)
            .and_then(|s| usize::from_str_radix(s.trim_start_matches("0x"), 16).ok())
            .map(|v| v as *mut std::ffi::c_void)
            .unwrap_or(std::ptr::null_mut());
        if x < i32::MIN / 2 || y < i32::MIN / 2 {
            eprintln!("usage: --window-test <x> <y> [out.png] [hwnd]");
            std::process::exit(2);
        }
        match capture::run_window_headless(
            &settings,
            windows_sys::Win32::Foundation::POINT { x, y },
            hwnd,
        ) {
            Some(r) => {
                // Write the PNG (BGR -> RGB), mirroring save_debug_png.
                let mut rgb = r.pixels.clone();
                for px in rgb.as_chunks_mut::<3>().0 {
                    px.swap(0, 2);
                }
                let mut rgba = Vec::with_capacity((r.width * r.height * 4) as usize);
                for p in rgb.as_chunks::<3>().0 {
                    rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
                let img =
                    crate::image::RgbaImage::from_raw(r.width as usize, r.height as usize, rgba);
                match img {
                    Some(img) => match img.save_png(&out) {
                        Ok(_) => {
                            println!(
                                "window-test OK: {}x{} at ({},{}) -> {}",
                                r.width,
                                r.height,
                                r.left,
                                r.top,
                                out.display()
                            );
                        }
                        Err(e) => {
                            eprintln!("window-test png save failed: {e}");
                            std::process::exit(2);
                        }
                    },
                    None => {
                        eprintln!("window-test: image build failed");
                        std::process::exit(2);
                    }
                }
            }
            None => {
                eprintln!("window-test: no window under ({x},{y})");
                std::process::exit(2);
            }
        }
        return;
    }

    // Pixel-consistency test: two freezes must agree on static content.
    if args.iter().any(|a| a == "--pixel-consistency") {
        match capture::run_pixel_consistency_test() {
            Ok((w, h, diff)) => {
                println!(
                    "pixel-consistency: {}x{} region, {} differing pixels",
                    w, h, diff
                );
                if diff > 0 {
                    std::process::exit(2);
                }
            }
            Err(e) => {
                eprintln!("pixel-consistency FAILED: {e}");
                std::process::exit(2);
            }
        }
        return;
    }

    // Preview-host smoke test: open the window with a synthetic gradient,
    // let it paint, then close it. Verifies window creation, DIB setup and
    // the paint path without needing a real capture or a keyboard.
    if let Some(pos) = args
        .iter()
        .position(|a| a == "--preview-test" || a == "--preview-demo")
    {
        let strict = args[pos] == "--preview-test";
        let millis: u64 = args
            .get(pos + 1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(1500);
        let w = 640u32;
        let h = 400u32;
        let mut img = crate::image::RgbaImage::new(w as usize, h as usize);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = img.idx(x, y);
                img.data[i] = (x * 255 / w as usize) as u8;
                img.data[i + 1] = (y * 255 / h as usize) as u8;
                img.data[i + 2] = 128;
                img.data[i + 3] = 255;
            }
        }
        let t = std::time::Instant::now();
        // `--preview-demo` is the screenshot harness: use TIMGFRAME's
        // 994×450 design size instead of whatever lastWidth/lastHeight the
        // local fsc.db happens to hold, so the evidence image is comparable
        // across machines.
        let mut demo_settings = settings.clone();
        if !strict {
            demo_settings.last_x = Some(100);
            demo_settings.last_y = Some(100);
            demo_settings.last_width = Some(994);
            demo_settings.last_height = Some(450);
        }
        // No Draw page here: this mode measures the Win32 preview only.
        let preview = crate::preview::Preview::new(demo_settings, None);
        let create_us = t.elapsed().as_micros();
        let Some(mut preview) = preview else {
            eprintln!("preview-test FAILED: window creation returned null");
            std::process::exit(2);
        };
        let t = std::time::Instant::now();
        preview.open(img);
        let open_us = t.elapsed().as_micros();
        println!(
            "preview-test: window {} us, open+first-paint {} us",
            create_us, open_us
        );
        if strict && create_us > 100_000 {
            eprintln!("preview-test FAILED: window creation took {} us", create_us);
            std::process::exit(2);
        }
        // Close it from a timer thread so the test is unattended. Only the
        // HWND crosses the boundary; the Preview itself stays on this thread.
        let hwnd = preview.hwnd() as usize;
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(millis));
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageA(
                    hwnd as _,
                    windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                    windows_sys::Win32::Foundation::WPARAM::default(),
                    windows_sys::Win32::Foundation::LPARAM::default(),
                );
            }
        });
        preview.run();
        if strict {
            println!("preview-test OK");
        } else {
            println!("preview-demo OK");
        }
        return;
    }

    if let Err(e) = shell::run(settings, path) {
        eprintln!("shell failed: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod panic_hook_tests {
    use super::*;
    use std::io::Read;

    /// The installed hook must persist a panic record to `crash-<pid>.log`
    /// with `file:line`, payload and backtrace, even when the panic happens
    /// on a spawned thread (issue #53).
    #[test]
    fn hook_writes_crash_log_with_location_payload_and_backtrace() {
        let dir = std::env::temp_dir().join(format!("fsc-rs-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let previous = std::panic::take_hook();
        let hook_dir = dir.clone();
        std::panic::set_hook(Box::new(move |info| {
            let _ = write_crash_log(info, &hook_dir);
        }));

        let child = std::thread::spawn(|| panic!("hook-test-payload-42"));
        let joined = child.join();
        std::panic::set_hook(previous);

        assert!(joined.is_err(), "the spawned thread must have panicked");

        let path = dir.join(format!("crash-{}.log", std::process::id()));
        let mut text = String::new();
        std::fs::File::open(&path)
            .expect("crash log must be written by the hook")
            .read_to_string(&mut text)
            .expect("read crash log");
        assert!(
            text.contains("hook-test-payload-42"),
            "payload missing:\n{text}"
        );
        assert!(text.contains("location:"), "location missing:\n{text}");
        assert!(text.contains("backtrace:"), "backtrace missing:\n{text}");
        assert!(text.contains("main.rs"), "file:line missing:\n{text}");
    }
}
