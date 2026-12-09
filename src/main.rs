mod config;
mod capture;
mod dpi;
mod editor;
mod image;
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

    if let Err(e) = shell::run(settings) {
        eprintln!("shell failed: {e}");
        std::process::exit(1);
    }
}
