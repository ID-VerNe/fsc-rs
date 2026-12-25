//! Process-level DPI awareness setup.
//!
//! The original `FSCapture.exe` manifest declares `dpiAware=true/pm` plus
//! `dpiAwareness=PerMonitor`. Without an equivalent declaration this
//! process is DPI-*unaware*: Windows virtualises its coordinates and GDI
//! DPI, so screen grabs, overlay geometry and mouse coordinates all get
//! scaled wrong on a non-96-DPI desktop.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::HiDpi::{
    GetAwarenessFromDpiAwarenessContext, GetDpiAwarenessContextForProcess, GetDpiForWindow,
    GetDpiFromDpiAwarenessContext, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

/// Standard 100% display scaling baseline (96 DPI).
pub const BASE_DPI: u32 = 96;

/// WCAG 2.2 SC 2.5.8 Target Size (Minimum): 24x24 logical px.
pub const MIN_TARGET_PX: i32 = 24;

/// WCAG 2.2 SC 2.5.8 Target Size (Minimum) in logical points for egui surfaces.
pub const MIN_TARGET_F32: f32 = 24.0;

/// Minimum half-extent (tolerance) in logical px for a centered resize handle
/// so its hit box is at least 24x24 logical px (`2 * 12`).
pub const MIN_HANDLE_TOL_PX: i32 = MIN_TARGET_PX / 2;

/// Minimum half-extent (tolerance) in logical points for a centered resize
/// handle in egui (`2 * 12.0 = 24.0`).
pub const MIN_HANDLE_TOL_F32: f32 = MIN_TARGET_F32 / 2.0;

/// Query the effective DPI for `hwnd`, falling back to [`BASE_DPI`] when
/// `hwnd` is null or Win32 returns 0 (e.g. headless unit tests).
pub fn window_dpi(hwnd: HWND) -> u32 {
    if hwnd.is_null() {
        return BASE_DPI;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        BASE_DPI
    } else {
        dpi
    }
}

/// Scale a logical pixel value (at 96 DPI) to physical pixels at `dpi`,
/// rounding half away from zero. A zero `dpi` falls back to [`BASE_DPI`].
pub const fn scale_i32(logical: i32, dpi: u32) -> i32 {
    let d = if dpi == 0 { BASE_DPI } else { dpi };
    if d == BASE_DPI {
        return logical;
    }
    let num = logical as i64 * d as i64;
    let half = (BASE_DPI as i64) / 2;
    if num >= 0 {
        ((num + half) / BASE_DPI as i64) as i32
    } else {
        ((num - half) / BASE_DPI as i64) as i32
    }
}

/// Scale a logical floating-point value (at 96 DPI) to physical pixels at `dpi`.
#[allow(dead_code)]
pub fn scale_f32(logical: f32, dpi: u32) -> f32 {
    let d = if dpi == 0 { BASE_DPI } else { dpi };
    logical * (d as f32 / BASE_DPI as f32)
}

/// Declare Per-Monitor-V2 awareness. Must run before any window or DC is
/// created. Returns the awareness actually in effect afterwards.
pub fn declare_per_monitor_v2() -> (i32, u32) {
    unsafe {
        // 0 = success, but a prior call may already have set awareness;
        // either way we re-read the context below.
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let ctx = GetDpiAwarenessContextForProcess(std::ptr::null_mut());
        (
            GetAwarenessFromDpiAwarenessContext(ctx),
            GetDpiFromDpiAwarenessContext(ctx),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn awareness_is_not_unaware() {
        let (a, _dpi) = declare_per_monitor_v2();
        // PROCESS_DPI_UNAWARE == 0; after the call we must be aware.
        assert_ne!(a, 0, "SetProcessDpiAwarenessContext did not take effect");
    }

    #[test]
    fn min_target_constants_meet_wcag_24px() {
        const {
            assert!(MIN_TARGET_PX >= 24);
            assert!(MIN_TARGET_F32 >= 24.0);
            assert!(MIN_HANDLE_TOL_PX * 2 >= MIN_TARGET_PX);
            assert!(MIN_HANDLE_TOL_F32 * 2.0 >= MIN_TARGET_F32);
        }
    }

    #[test]
    fn scale_i32_and_f32_cover_standard_dpi_tiers() {
        assert_eq!(window_dpi(std::ptr::null_mut()), BASE_DPI);
        assert_eq!(scale_i32(MIN_TARGET_PX, 0), 24);
        assert_eq!(scale_i32(MIN_TARGET_PX, 96), 24);
        assert_eq!(scale_i32(MIN_TARGET_PX, 120), 30);
        assert_eq!(scale_i32(MIN_TARGET_PX, 144), 36);
        assert_eq!(scale_i32(MIN_TARGET_PX, 192), 48);

        assert_eq!(scale_i32(MIN_HANDLE_TOL_PX, 96), 12);
        assert_eq!(scale_i32(MIN_HANDLE_TOL_PX, 120), 15);
        assert_eq!(scale_i32(MIN_HANDLE_TOL_PX, 144), 18);
        assert_eq!(scale_i32(MIN_HANDLE_TOL_PX, 192), 24);

        assert!((scale_f32(MIN_TARGET_F32, 96) - 24.0).abs() < 0.01);
        assert!((scale_f32(MIN_TARGET_F32, 120) - 30.0).abs() < 0.01);
        assert!((scale_f32(MIN_TARGET_F32, 144) - 36.0).abs() < 0.01);
        assert!((scale_f32(MIN_TARGET_F32, 192) - 48.0).abs() < 0.01);
    }
}
