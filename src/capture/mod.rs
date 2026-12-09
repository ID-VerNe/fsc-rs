//! Rectangular region capture (spec 01, Alt+A).
//!
//! Flow: freeze the virtual desktop into a DIB -> show a borderless
//! overlay covering the whole desktop -> run the mouse/keyboard state
//! machine -> on accept crop the selection out of the frozen bitmap.

pub mod overlay;
pub mod freeze;
pub mod tips;

use crate::config::ProgramSettings;

/// Entry point called by the shell when hotkey slot 3 fires.
/// Returns Some(cropped 24-bit RGB pixels) on accept, None on cancel.
pub fn run(settings: &ProgramSettings) -> Option<overlay::CaptureResult> {
    overlay::run(settings)
}

/// Print the process's view of DPI awareness and the virtual screen.
pub fn probe_environment() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    unsafe {
        let l = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let t = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        println!("virtual screen: {l},{t} {w}x{h}");
        let hdc = windows_sys::Win32::Graphics::Gdi::GetDC(std::ptr::null_mut());
        if !hdc.is_null() {
            let dx = windows_sys::Win32::Graphics::Gdi::GetDeviceCaps(hdc, 88);
            let dy = windows_sys::Win32::Graphics::Gdi::GetDeviceCaps(hdc, 90);
            println!("GetDeviceCaps LOGPIXELSX/Y: {dx}x{dy}");
            windows_sys::Win32::Graphics::Gdi::ReleaseDC(std::ptr::null_mut(), hdc);
        }
    }
    // Process DPI-awareness context (Windows 10 1703+).
    use windows_sys::Win32::UI::HiDpi::{
        GetAwarenessFromDpiAwarenessContext, GetDpiAwarenessContextForProcess,
    };
    unsafe {
        let ctx = GetDpiAwarenessContextForProcess(std::ptr::null_mut());
        let a = GetAwarenessFromDpiAwarenessContext(ctx);
        let d = windows_sys::Win32::UI::HiDpi::GetDpiFromDpiAwarenessContext(ctx);
        println!("awareness={a} dpi={d}");
    }
}

/// Headless end-to-end test path (no GUI, no hotkey): freeze the
/// desktop, crop a fixed rectangle out of it, and write a PNG. Used by
/// the automated test script to verify the freeze + crop + encode chain
/// without driving the mouse/keyboard state machine.
///
/// Returns the crop rect and the PNG path on success.
pub fn run_headless_test(out_png: &std::path::Path) -> Result<(i32, i32, i32, i32), String> {
    use freeze::{DesktopRect, FrozenDesktop};

    let frozen = FrozenDesktop::grab(false).ok_or("freeze failed")?;
    let d = frozen.rect;

    // Crop a 200x150 region from the top-left of the virtual screen,
    // clamped to the actual desktop size.
    let w = 200.min(d.width);
    let h = 150.min(d.height);
    if w <= 0 || h <= 0 {
        return Err("desktop too small".into());
    }

    // Copy the region out of the frozen DIB.
    let mut pixels = vec![0u8; (w as usize) * (h as usize) * 3];
    let row_bytes = (d.width * 3) as usize;
    for row in 0..h as usize {
        let start = row * frozen.stride;
        unsafe {
            std::ptr::copy_nonoverlapping(
                frozen.bits.add(start),
                pixels.as_mut_ptr().add(row * (w as usize) * 3),
                (w as usize) * 3,
            );
        }
    }
    let _ = row_bytes;

    // Encode to PNG (BGR -> RGB).
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for p in pixels.chunks_exact(3) {
        rgb.extend_from_slice(&[p[2], p[1], p[0]]);
    }
    let img = image::RgbaImage::from_raw(
        w as u32,
        h as u32,
        rgb.into_iter()
            .flat_map(|b| [b, b, b, 255])
            .collect::<Vec<u8>>(),
    )
    .ok_or("image build failed")?;
    img.save_with_format(out_png, image::ImageFormat::Png)
        .map_err(|e| format!("png save failed: {e}"))?;

    Ok((d.left, d.top, w, h))
}

/// Pixel-consistency test: freeze twice in a row and compare the same
/// crop region. The desktop is static between the two grabs (nothing
/// animates in a headless test), so the pixels must match exactly.
/// Returns (width, height, differing_pixel_count).
pub fn run_pixel_consistency_test() -> Result<(i32, i32, usize), String> {
    use freeze::{DesktopRect, FrozenDesktop};

    let a = FrozenDesktop::grab(false).ok_or("freeze A failed")?;
    let b = FrozenDesktop::grab(false).ok_or("freeze B failed")?;
    let d = DesktopRect::virtual_screen();

    let w = 200.min(d.width);
    let h = 150.min(d.height);
    if w <= 0 || h <= 0 {
        return Err("desktop too small".into());
    }

    let mut diff = 0usize;
    for row in 0..h as usize {
        for col in 0..w as usize {
            let ia = row * a.stride + col * 3;
            let ib = row * b.stride + col * 3;
            for k in 0..3 {
                if unsafe { *a.bits.add(ia + k) } != unsafe { *b.bits.add(ib + k) } {
                    diff += 1;
                    break;
                }
            }
        }
    }
    Ok((w, h, diff))
}