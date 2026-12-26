//! Embeds Windows VERSIONINFO into the executable so Explorer / file properties
//! show the same timestamp version as releases. Release builds receive the
//! version via `FSC_RS_RELEASE_VERSION`; local builds use the Cargo baseline.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=FSC_RS_RELEASE_VERSION");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env("OUT_DIR"));
    let version = std::env::var("FSC_RS_RELEASE_VERSION")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| env("CARGO_PKG_VERSION"));
    let [v0, v1, v2, v3] = file_version(&version);
    let rc_path = out_dir.join("fsc-rs-version.rc");
    let res_path = out_dir.join("fsc-rs-version.res");
    let rc = format!(
        r#"1 VERSIONINFO
FILEVERSION {v0},{v1},{v2},{v3}
PRODUCTVERSION {v0},{v1},{v2},{v3}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "ID-VerNe"
            VALUE "FileDescription", "FSC-rs"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "fsc-rs"
            VALUE "OriginalFilename", "fsc-rs.exe"
            VALUE "ProductName", "FSC-rs"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );
    if let Err(err) = std::fs::write(&rc_path, rc) {
        println!("cargo:warning=failed to write {}: {err}", rc_path.display());
        return;
    }

    let Some(rc_exe) = find_rc() else {
        println!(
            "cargo:warning=rc.exe was not found (install the Windows SDK); \
             the executable will not embed version information"
        );
        return;
    };

    match Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status()
    {
        Ok(status) if status.success() && res_path.is_file() => {
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
        }
        Ok(status) => println!(
            "cargo:warning={} failed with {status}; \
             the executable will not embed version information",
            rc_exe.display()
        ),
        Err(err) => println!(
            "cargo:warning=failed to run {}: {err}; \
             the executable will not embed version information",
            rc_exe.display()
        ),
    }
}

fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_default()
}

/// Converts the timestamp version (`yyyy.MMdd.HHmmss`) into the four 16-bit
/// fields required by `FILEVERSION` (seconds are dropped so every field fits).
fn file_version(version: &str) -> [u32; 4] {
    // Timestamp releases (`yyyy.MMdd.HHmmss`, 6-digit seconds) shorten to
    // `yyyy.MMdd.HHmm.0` so every PE field fits in 16 bits — same as the
    // installer's WinVersion define.
    let pieces: Vec<&str> = version.split('.').collect();
    if pieces.len() == 3
        && pieces[2].len() == 6
        && pieces.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()))
    {
        let parse_slice = |s: &str| s.parse::<u32>().unwrap_or(0);
        return [
            parse_slice(pieces[0]).min(u32::from(u16::MAX)),
            parse_slice(pieces[1]).min(u32::from(u16::MAX)),
            parse_slice(&pieces[2][..4]).min(u32::from(u16::MAX)),
            0,
        ];
    }
    let mut parts = [0u32; 4];
    for (slot, piece) in parts.iter_mut().zip(version.split('.')) {
        let digits: String = piece.chars().take_while(char::is_ascii_digit).collect();
        *slot = digits.parse().unwrap_or(0);
    }
    for part in &mut parts {
        *part = (*part).min(u32::from(u16::MAX));
    }
    parts
}

fn find_rc() -> Option<PathBuf> {
    let arch = match env("CARGO_CFG_TARGET_ARCH").as_str() {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };

    if let Ok(rc) = std::env::var("RC") {
        let candidate = PathBuf::from(rc);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    // Variables exported by a Visual Studio developer prompt.
    for key in ["WindowsSdkVerBinPath", "WindowsSdkBinPath"] {
        let base = env(key);
        if base.is_empty() {
            continue;
        }
        for rel in [format!("{arch}\\rc.exe"), "rc.exe".to_owned()] {
            let candidate = Path::new(&base).join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Standard Windows SDK install location; scan versions newest first.
    for base in [
        env("WindowsSdkDir"),
        r"C:\Program Files (x86)\Windows Kits\10".to_owned(),
    ] {
        if base.is_empty() {
            continue;
        }
        let bin = Path::new(&base).join("bin");
        if let Some(candidate) = newest_in(&bin, arch) {
            return Some(candidate);
        }
    }

    // Last resort: whatever `rc.exe` is on PATH.
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join("rc.exe"))
            .find(|candidate| candidate.is_file())
    })
}

/// Picks `rc.exe` from the highest SDK version directory that provides it.
fn newest_in(bin: &Path, arch: &str) -> Option<PathBuf> {
    let mut versions: Vec<PathBuf> = std::fs::read_dir(bin)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    versions.sort_by_key(|path| std::cmp::Reverse(version_key(path)));
    for version_dir in versions {
        for candidate in [
            version_dir.join(arch).join("rc.exe"),
            version_dir.join("x64").join("rc.exe"),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn version_key(path: &Path) -> Vec<u32> {
    path.file_name()
        .map(|name| {
            name.to_string_lossy()
                .split('.')
                .map(|piece| piece.parse().unwrap_or(0))
                .collect()
        })
        .unwrap_or_default()
}
