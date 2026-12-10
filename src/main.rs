mod config;
mod capture;
mod dpi;
mod editor;
mod image;
mod preview;
mod shell;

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
    if let Some(pos) = args.iter().position(|a| a == "--preview-test") {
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
        // No Draw page here: this mode measures the Win32 preview only.
        let preview = crate::preview::Preview::new(settings.clone(), None);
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
        if create_us > 100_000 {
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
        println!("preview-test OK");
        return;
    }

    if let Err(e) = shell::run(settings) {
        eprintln!("shell failed: {e}");
        std::process::exit(1);
    }
}
