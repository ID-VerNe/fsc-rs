//! Process-level DPI awareness setup.
//!
//! The original `FSCapture.exe` manifest declares `dpiAware=true/pm` plus
//! `dpiAwareness=PerMonitor`. Without an equivalent declaration this
//! process is DPI-*unaware*: Windows virtualises its coordinates and GDI
//! DPI, so screen grabs, overlay geometry and mouse coordinates all get
//! scaled wrong on a non-96-DPI desktop.

use windows_sys::Win32::UI::HiDpi::{
    GetAwarenessFromDpiAwarenessContext, GetDpiAwarenessContextForProcess,
    GetDpiFromDpiAwarenessContext, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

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
}
