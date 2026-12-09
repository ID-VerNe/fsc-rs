mod config;

use std::path::PathBuf;

fn main() {
    let path: PathBuf = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\VerNe\Desktop\FSCapture\fsc.db"));

    let settings = match config::load(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("load failed: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "loaded {} known keys, {} unknown",
        498 - settings.extra.len(),
        settings.extra.len()
    );

    // Round-trip check: re-encoding must reproduce the original file exactly.
    let original = std::fs::read(&path).expect("read");
    let reencoded = config::to_bytes(&settings);

    if original == reencoded {
        println!("round-trip OK ({} bytes)", original.len());
    } else {
        println!(
            "round-trip MISMATCH: original {} bytes, reencoded {} bytes",
            original.len(),
            reencoded.len()
        );
        let n = original.len().min(reencoded.len());
        let at = (0..n).find(|i| original[*i] != reencoded[*i]).unwrap_or(n);
        println!("first difference at 0x{at:x}");
        std::process::exit(2);
    }

    println!(
        "hotkeys: Alt+A={:?} Alt+Shift+A={:?} Ctrl+Alt+Shift+A={:?}",
        settings.hotkey_ctrl3.zip(settings.hotkey_code3),
        settings.hotkey_ctrl2.zip(settings.hotkey_code2),
        settings.hotkey_ctrl6.zip(settings.hotkey_code6),
    );
}
