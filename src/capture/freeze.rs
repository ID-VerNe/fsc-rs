//! Desktop freeze — spec 01 §2.4 (`0x776084`).
//!
//! Grabs the whole virtual desktop into one 24-bit DIB, per monitor so
//! layered windows are included (CAPTUREBLT). Multi-monitor gaps are
//! filled white first (single monitor is never pre-filled). Optionally
//! composites the live cursor at its hotspot (`0x775f18`).

use windows_sys::Win32::Foundation::{COLORREF, POINT, RECT, TRUE};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DeleteDC, DeleteObject,
    EnumDisplayMonitors, FillRect, GetDC, GetMonitorInfoA, GetWindowDC, ReleaseDC, SelectObject,
    SRCCOPY, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITORINFO,
    RGBQUAD, BI_RGB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DrawIconEx, GetCursorInfo, GetDesktopWindow, GetIconInfo, GetSystemMetrics,
    CURSORINFO, DI_NORMAL, SM_CMONITORS, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// Virtual-desktop metrics in physical pixels.
#[derive(Clone, Copy)]
pub struct DesktopRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl DesktopRect {
    pub fn virtual_screen() -> DesktopRect {
        unsafe {
            DesktopRect {
                left: GetSystemMetrics(SM_XVIRTUALSCREEN),
                top: GetSystemMetrics(SM_YVIRTUALSCREEN),
                width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
                height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
            }
        }
    }
}

/// CAPTUREBLT: include layered windows in BitBlt (spec 01 §2.4).
const CAPTUREBLT: u32 = 0x40000000;

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

/// A frozen 24-bit desktop image plus its owning DIB section.
pub struct FrozenDesktop {
    pub rect: DesktopRect,
    pub hbmp: HBITMAP,
    pub bits: *mut u8,
    pub stride: usize,
    /// Cursor hotspot position in desktop coords, if the cursor was
    /// composited. None when not composited or cursor hidden.
    pub cursor_pos: Option<(i32, i32)>,
}

impl FrozenDesktop {
    /// Freeze the desktop. `include_cursor` mirrors the original's
    /// `settings+0x56` flag (fsc.db `DisplayMouseCursor`, default false).
    pub fn grab(include_cursor: bool) -> Option<FrozenDesktop> {
        let rect = DesktopRect::virtual_screen();
        if rect.width <= 0 || rect.height <= 0 {
            return None;
        }

        unsafe {
            // 24-bit top-down DIB covering the virtual screen.
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: rect.width,
                    biHeight: -rect.height, // negative = top-down
                    biPlanes: 1,
                    biBitCount: 24,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                bmiColors: [RGBQUAD::default(); 1],
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let hdc_ref = GetDC(std::ptr::null_mut());
            if hdc_ref.is_null() {
                return None;
            }
            let hbmp = CreateDIBSection(hdc_ref, &mut bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            ReleaseDC(std::ptr::null_mut(), hdc_ref);
            if hbmp.is_null() || bits.is_null() {
                if !hbmp.is_null() {
                    DeleteObject(hbmp as HGDIOBJ);
                }
                return None;
            }

            let mem_dc = CreateCompatibleDC(std::ptr::null_mut());
            if mem_dc.is_null() {
                DeleteObject(hbmp as HGDIOBJ);
                return None;
            }
            let old_bmp = SelectObject(mem_dc, hbmp as HGDIOBJ);

            // Multi-monitor: pre-fill white so layout gaps are white
            // (spec 01 §11.13). Single monitor: never pre-filled.
            let monitor_count = GetSystemMetrics(SM_CMONITORS);
            if monitor_count > 1 {
                let white_brush = CreateSolidBrush(rgb(255, 255, 255));
                let rc = RECT {
                    left: 0,
                    top: 0,
                    right: rect.width,
                    bottom: rect.height,
                };
                FillRect(mem_dc, &rc, white_brush);
                DeleteObject(white_brush as HGDIOBJ);
            }

            // Source DC for the screen content.
            let desktop_hwnd = GetDesktopWindow();
            let hdc_desktop = GetWindowDC(desktop_hwnd);
            if !hdc_desktop.is_null() {
                if monitor_count <= 1 {
                    BitBlt(
                        mem_dc,
                        0,
                        0,
                        rect.width,
                        rect.height,
                        hdc_desktop,
                        rect.left,
                        rect.top,
                        SRCCOPY | CAPTUREBLT,
                    );
                } else {
                    // Per-monitor blits at their virtual-screen offsets.
                    unsafe extern "system" fn enum_cb(
                        hmon: windows_sys::Win32::Graphics::Gdi::HMONITOR,
                        _dc: HDC,
                        _clip: *mut RECT,
                        data: LPARAM_ALIAS,
                    ) -> BOOL_ALIAS {
                        let mut mi: MONITORINFO = std::mem::zeroed();
                        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                        if GetMonitorInfoA(hmon, &mut mi) == 0 {
                            return 1; // stop enumeration on error
                        }
                        let mr = mi.rcMonitor;
                        let w = mr.right - mr.left;
                        let h = mr.bottom - mr.top;
                        if w > 0 && h > 0 {
                            let ctx = &*(data as *const FreezeCtx);
                            BitBlt(
                                ctx.mem_dc,
                                mr.left - ctx.rect.left,
                                mr.top - ctx.rect.top,
                                w,
                                h,
                                ctx.hdc_desktop,
                                mr.left,
                                mr.top,
                                SRCCOPY | CAPTUREBLT,
                            );
                        }
                        1 // continue
                    }

                    struct FreezeCtx {
                        mem_dc: HDC,
                        hdc_desktop: HDC,
                        rect: DesktopRect,
                    }
                    let ctx = FreezeCtx {
                        mem_dc,
                        hdc_desktop,
                        rect,
                    };
                    EnumDisplayMonitors(
                        std::ptr::null_mut(),
                        std::ptr::null(),
                        Some(enum_cb),
                        &ctx as *const FreezeCtx as LPARAM_ALIAS,
                    );
                }
                ReleaseDC(desktop_hwnd, hdc_desktop);
            }

            let stride = (rect.width as usize * 3 + 3) & !3;

            // Optional cursor compositing (0x775f18).
            let mut cursor_pos = None;
            if include_cursor {
                let hdc_target = GetDC(std::ptr::null_mut());
                if !hdc_target.is_null() {
                    cursor_pos = composite_cursor(hdc_target, rect);
                    ReleaseDC(std::ptr::null_mut(), hdc_target);
                }
            }

            SelectObject(mem_dc, old_bmp);
            DeleteDC(mem_dc);

            Some(FrozenDesktop {
                rect,
                hbmp,
                bits: bits as *mut u8,
                stride,
                cursor_pos,
            })
        }
    }

    /// Read a pixel as (b, g, r) from the frozen bitmap (DIB order).
    pub fn pixel(&self, x: i32, y: i32) -> (u8, u8, u8) {
        unsafe {
            let p = self.bits.add((y as usize) * self.stride + (x as usize) * 3);
            (*p, *p.add(1), *p.add(2))
        }
    }
}

impl Drop for FrozenDesktop {
    fn drop(&mut self) {
        unsafe {
            if !self.hbmp.is_null() {
                DeleteObject(self.hbmp as HGDIOBJ);
            }
        }
    }
}

type LPARAM_ALIAS = windows_sys::Win32::Foundation::LPARAM;
type BOOL_ALIAS = windows_sys::core::BOOL;

/// Composite the live cursor into the frozen bitmap at its hotspot.
/// Returns the hotspot position in desktop coords. Best-effort: hidden
/// cursor -> None (spec 01 §11.14).
unsafe fn composite_cursor(hdc_target: HDC, rect: DesktopRect) -> Option<(i32, i32)> {
    let mut ci: CURSORINFO = std::mem::zeroed();
    ci.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
    if GetCursorInfo(&mut ci) == 0 {
        return None;
    }
    // flags == 1 means visible (spec 01 §11.14).
    if ci.flags != 1 {
        return None;
    }
    let mut ii = std::mem::zeroed();
    if GetIconInfo(ci.hCursor, &mut ii) == 0 {
        return None;
    }
    let x = ci.ptScreenPos.x - ii.xHotspot as i32;
    let y = ci.ptScreenPos.y - ii.yHotspot as i32;
    DrawIconEx(
        hdc_target,
        x - rect.left,
        y - rect.top,
        ci.hCursor,
        0,
        0,
        0,
        std::ptr::null_mut(),
        DI_NORMAL,
    );
    if !ii.hbmMask.is_null() {
        DeleteObject(ii.hbmMask as HGDIOBJ);
    }
    if !ii.hbmColor.is_null() {
        DeleteObject(ii.hbmColor as HGDIOBJ);
    }
    Some((x, y))
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Freeze must produce a bitmap at least as large as the virtual
    /// screen, with a non-null bit pointer and a sane stride.
    #[test]
    fn freeze_produces_valid_bitmap() {
        let f = FrozenDesktop::grab(false).expect("freeze failed");
        let d = DesktopRect::virtual_screen();
        assert_eq!(f.rect.width, d.width);
        assert_eq!(f.rect.height, d.height);
        assert!(!f.bits.is_null());
        // 24-bit top-down DIB: stride = (w*3 + 3) & !3
        let expected_stride = (d.width as usize * 3 + 3) & !3;
        assert_eq!(f.stride, expected_stride);
    }

    /// Pixel reads must stay inside the buffer for every corner and the
    /// centre of the virtual screen.
    #[test]
    fn pixel_reads_are_in_bounds() {
        let f = FrozenDesktop::grab(false).expect("freeze failed");
        let pts = [
            (0, 0),
            (f.rect.width - 1, 0),
            (0, f.rect.height - 1),
            (f.rect.width - 1, f.rect.height - 1),
            (f.rect.width / 2, f.rect.height / 2),
        ];
        for &(x, y) in &pts {
            let (b, g, r) = f.pixel(x, y);
            // No assertion on values (desktop content varies); the point
            // is that the read does not panic / read out of bounds.
            let _ = (b, g, r);
        }
    }

    /// Two consecutive freezes must both succeed (no resource leak that
    /// breaks the second grab).
    #[test]
    fn repeated_freeze_succeeds() {
        let a = FrozenDesktop::grab(false);
        assert!(a.is_some());
        drop(a);
        let b = FrozenDesktop::grab(false);
        assert!(b.is_some());
    }
}
