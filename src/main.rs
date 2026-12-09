mod config;
mod capture;
mod shell;

use std::path::PathBuf;

fn main() {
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

    if let Err(e) = shell::run(settings) {
        eprintln!("shell failed: {e}");
        std::process::exit(1);
    }
}
