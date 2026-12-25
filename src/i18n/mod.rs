//! Minimal i18n layer (issue #13).
//!
//! Two static `key → string` tables (`zh-CN`, `en-US`) and a process-wide
//! current language resolved from the persisted `LanguageNo` setting or the
//! OS UI language. There is deliberately no third language, no runtime
//! resource parsing and no new heavy dependency: lookup is a linear scan
//! over a few hundred entries, which is negligible against every UI path.
//!
//! All user-facing strings must go through [`t`] / [`tr`]. Internal trace
//! and log output stays English by design (see PR exception list).

use std::sync::atomic::{AtomicI8, Ordering};

mod en;
#[cfg(test)]
mod tests;
mod zh;

pub use en::EN;
pub use zh::ZH;

/// Encode a Rust `&str` (UTF-8) into a NUL-terminated UTF-16 `Vec<u16>` for
/// W-series Win32 entry points (`AppendMenuW`, `TextOutW`, `MessageBoxW`,
/// `CreateWindowExW`, …). The returned `Vec` must be kept alive for the
/// duration of the FFI call; the trailing `0` satisfies the API's NUL
/// requirement without an explicit `format!("…\0")` on the bytes side.
pub fn wide_nul(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Supported UI languages. Persisted as the existing `LanguageNo` Int8 key
/// (issue #13 reuses the field; it was parsed and written but never consumed).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    ZhCn,
    EnUs,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::ZhCn, Lang::EnUs];

    /// Decode from the persisted Int8. Encoding follows the original product
    /// (decompiled `TMainPanel.LanguageMenuPopup`, symbol `0x787d88`: code 2
    /// loads `Languages\FSC02.fslang` = 简体, code 3 loads `FSC03.fslang` =
    /// 繁体; the English item is checked for values `<2`). A live `fsc.db`
    /// was inspected and carries `LanguageNo=2` (Simplified).
    ///
    /// | value | original meaning | decoded here |
    /// |---|---|---|
    /// | 0 | follow system | `None` → system detection |
    /// | 1 | English | [`Lang::EnUs`] |
    /// | 2 | Simplified Chinese | [`Lang::ZhCn`] |
    /// | 3 | Traditional Chinese | folded into [`Lang::ZhCn`] this round (no zh-TW table yet; see PR residual list) |
    ///
    /// Unknown values return `None` so the caller falls back to
    /// auto-detection instead of materialising garbage.
    pub fn from_i8(v: i8) -> Option<Self> {
        Some(match v {
            1 => Self::EnUs,
            2 | 3 => Self::ZhCn,
            _ => return None,
        })
    }

    pub const fn as_i8(self) -> i8 {
        match self {
            Self::EnUs => 1,
            Self::ZhCn => 2,
        }
    }

    /// Visible name in the language picker itself (kept in the target
    /// language so each option identifies itself).
    pub fn label(self) -> &'static str {
        match self {
            Self::ZhCn => "中文",
            Self::EnUs => "English",
        }
    }
}

/// Process-wide current language. `0` means "not resolved yet"; reading an
/// unresolved slot defaults to [`Lang::ZhCn`] (Chinese-first product).
static CURRENT: AtomicI8 = AtomicI8::new(0);

/// Store the resolved language for the running process.
pub fn set_current(lang: Lang) {
    CURRENT.store(lang.as_i8(), Ordering::Relaxed);
}

/// Current process language.
pub fn current() -> Lang {
    match Lang::from_i8(CURRENT.load(Ordering::Relaxed)) {
        Some(l) => l,
        None => Lang::ZhCn,
    }
}

fn lookup(table: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .iter()
        .find_map(|(k, v)| if *k == key { Some(*v) } else { None })
}

/// Translate `key` for an explicit language. Falls back to the English
/// table, and finally to an empty string (defence-in-depth only; the tests
/// below pin that every registered key resolves in both tables).
pub fn tr(lang: Lang, key: &str) -> &'static str {
    let en = lookup(EN, key);
    let zh = lookup(ZH, key);
    match lang {
        Lang::ZhCn => zh.or(en),
        Lang::EnUs => en.or(zh),
    }
    .unwrap_or("")
}

/// Translate `key` for the current process language.
pub fn t(key: &str) -> &'static str {
    tr(current(), key)
}

/// Pure branch over an LCID: primary language `0x04` is any Chinese variant
/// (zh-CN/zh-TW/…), everything else falls back to English.
pub fn lang_from_lcid(lcid: u16) -> Lang {
    let primary = lcid & 0x03FF;
    if primary == 0x04 {
        Lang::ZhCn
    } else {
        Lang::EnUs
    }
}

/// Read the OS default UI language (Win32 `GetUserDefaultUILanguage`).
fn detect_system() -> Lang {
    // Declared locally: windows-sys 0.101 does not expose this entry in the
    // enabled feature set. The symbol lives in kernel32 and never fails.
    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    let lcid = unsafe { GetUserDefaultUILanguage() };
    lang_from_lcid(lcid)
}

/// Resolve the effective language: an explicit persisted choice wins; absent
/// or invalid values follow the system UI language.
pub fn resolve(language_no: Option<i8>) -> Lang {
    match language_no.and_then(Lang::from_i8) {
        Some(lang) => lang,
        None => detect_system(),
    }
}

/// Injectable variant of [`resolve`] for tests that must not touch Win32.
#[cfg(test)]
pub fn resolve_with(preferred: Option<i8>, system: Lang) -> Lang {
    match preferred.and_then(Lang::from_i8) {
        Some(lang) => lang,
        None => system,
    }
}
