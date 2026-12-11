mod config;
mod capture;
mod dpi;
mod editor;
mod i18n;
mod image;
mod main_panel;
mod preview;
mod probe;
mod shell;
mod winvis;

use std::path::PathBuf;

fn main() {
    // Must precede every window/DC creation: see src/dpi.rs.
    let (awareness, dpi) = dpi::declare_per_monitor_v2();
    eprintln!("[dpi] awareness={awareness} dpi={dpi}");

    let args: Vec<String> = std::env::args().collect();
    let verify = args.iter().any(|a| a == "--verify");

    let path: PathBuf = args
        .iter()
        .rev()
        .find(|a| a.ends_with(".db"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\VerNe\Desktop\FSCapture\fsc.db"));

    let settings = match config::load(&path) {
        Ok(s) => s,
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
                println!("capture-test OK: {}x{} at ({},{}) -> {}", w, h, left, top, out.display());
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
        let x: i32 = args
            .get(pos + 1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(-1);
        let y: i32 = args
            .get(pos + 2)
            .and_then(|s| s.parse().ok())
            .unwrap_or(-1);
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
                for px in rgb.chunks_exact_mut(3) {
                    px.swap(0, 2);
                }
                let mut rgba = Vec::with_capacity((r.width * r.height * 4) as usize);
                for p in rgb.chunks_exact(3) {
                    rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
                let img = crate::image::RgbaImage::from_raw(r.width as usize, r.height as usize, rgba);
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
                println!("pixel-consistency: {}x{} region, {} differing pixels", w, h, diff);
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
