//! Win32 clipboard interop for the Draw page's selection commands
//! (spec 07 §10.2: Cut / Copy / Paste move bitmaps through the clipboard).
//!
//! The original's clipboard helpers are ImageEn's closed-source code, so
//! this is a behavioural reimplementation against the documented contract:
//! Cut copies the selection and clears it, Copy copies without clearing,
//! Paste overlays the clipboard bitmap onto the canvas. The exchange
//! format is CF_DIB (a BITMAPINFOHEADER + bottom-up pixel data); our
//! internal format is top-down RGBA, so both directions convert.

use windows_sys::Win32::Foundation::{HANDLE, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

/// CF_DIB: device-independent bitmap (BITMAPINFOHEADER + pixels).
const CF_DIB: u32 = 8;
/// CF_DIBV5: the V5 variant, also accepted on read.
const CF_DIBV5: u32 = 17;

/// A BITMAPINFOHEADER, little-endian, as it appears in a CF_DIB block.
#[repr(C, packed)]
#[derive(Clone, Copy)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

/// Top-down RGBA image handed to / returned from the clipboard.
pub struct ClipImage {
    pub width: usize,
    pub height: usize,
    /// Row-major RGBA, top-left origin.
    pub rgba: Vec<u8>,
}

/// Copy `rgba` (top-down RGBA) onto the clipboard as CF_DIB. Returns false
/// when the clipboard is held by another process.
pub fn set_image(rgba: &[u8], width: usize, height: usize) -> bool {
    unsafe {
        let owner: HWND = std::ptr::null_mut();
        if OpenClipboard(owner) == 0 {
            return false;
        }
        let ok = set_image_inner(rgba, width, height);
        CloseClipboard();
        ok
    }
}

unsafe fn set_image_inner(rgba: &[u8], width: usize, height: usize) -> bool {
    EmptyClipboard();
    // CF_DIB payload: BITMAPINFOHEADER + bottom-up 32-bit BGRA rows.
    let header_size = std::mem::size_of::<BitmapInfoHeader>();
    let stride = (width * 4 + 3) & !3;
    let mut dib = vec![0u8; header_size + stride * height];
    let header = BitmapInfoHeader {
        bi_size: header_size as u32,
        bi_width: width as i32,
        // Positive height = bottom-up rows.
        bi_height: height as i32,
        bi_planes: 1,
        bi_bit_count: 32,
        bi_compression: 0, // BI_RGB
        bi_size_image: (stride * height) as u32,
        bi_x_pels_per_meter: 0,
        bi_y_pels_per_meter: 0,
        bi_clr_used: 0,
        bi_clr_important: 0,
    };
    dib[..header_size].copy_from_slice(bytemuck_cast(&header));
    // Convert top-down RGBA -> bottom-up BGRA.
    for y in 0..height {
        let src = y * width * 4;
        let dst = header_size + (height - 1 - y) * stride;
        for x in 0..width {
            let s = src + x * 4;
            let d = dst + x * 4;
            dib[d] = rgba[s + 2]; // B
            dib[d + 1] = rgba[s + 1]; // G
            dib[d + 2] = rgba[s]; // R
            dib[d + 3] = rgba[s + 3]; // A
        }
    }
    let h = GlobalAlloc(GMEM_MOVEABLE, dib.len());
    if h.is_null() {
        return false;
    }
    let ptr = GlobalLock(h) as *mut u8;
    if ptr.is_null() {
        return false;
    }
    std::ptr::copy_nonoverlapping(dib.as_ptr(), ptr, dib.len());
    GlobalUnlock(h);
    !SetClipboardData(CF_DIB, h as HANDLE).is_null()
}

/// Read a CF_DIB / CF_DIBV5 image from the clipboard, converted to
/// top-down RGBA. Returns false when no bitmap is present.
pub fn get_image() -> Option<ClipImage> {
    unsafe {
        let owner: HWND = std::ptr::null_mut();
        if OpenClipboard(owner) == 0 {
            return false_to_none();
        }
        let img = get_image_inner();
        CloseClipboard();
        img
    }
}

unsafe fn get_image_inner() -> Option<ClipImage> {
    let fmt = if IsClipboardFormatAvailable(CF_DIB) != 0 {
        CF_DIB
    } else if IsClipboardFormatAvailable(CF_DIBV5) != 0 {
        CF_DIBV5
    } else {
        return None;
    };
    let h = GetClipboardData(fmt);
    if h.is_null() {
        return None;
    }
    let ptr = GlobalLock(h as HANDLE) as *const u8;
    if ptr.is_null() {
        return None;
    }
    // BITMAPINFOHEADER is the common prefix of both formats; V5 just adds
    // trailing fields we do not need.
    let header_size = std::mem::size_of::<BitmapInfoHeader>();
    let header = std::slice::from_raw_parts(ptr, header_size);
    let bi = &*(header.as_ptr() as *const BitmapInfoHeader);
    let width = bi.bi_width.unsigned_abs() as usize;
    let height = bi.bi_height.unsigned_abs() as usize;
    let bpp = (bi.bi_bit_count / 8) as usize;
    if width == 0 || height == 0 || (bpp != 4 && bpp != 3) {
        GlobalUnlock(h as HANDLE);
        return None;
    }
    let stride = (width * bpp + 3) & !3;
    let mut rgba = vec![0u8; width * height * 4];
    let base = ptr.add(header_size);
    // Bottom-up rows -> top-down RGBA.
    for y in 0..height {
        let src = base.add((height - 1 - y) * stride);
        let dst = y * width * 4;
        for x in 0..width {
            let s = src.add(x * bpp);
            let d = dst + x * 4;
            let (b, g, r, a) = if bpp == 4 {
                (*s, *s.add(1), *s.add(2), *s.add(3))
            } else {
                (*s, *s.add(1), *s.add(2), 255)
            };
            rgba[d] = b;
            rgba[d + 1] = g;
            rgba[d + 2] = r;
            rgba[d + 3] = a;
        }
    }
    GlobalUnlock(h as HANDLE);
    Some(ClipImage {
        width,
        height,
        rgba,
    })
}

fn false_to_none() -> Option<ClipImage> {
    None
}

/// Reinterpret a `BitmapInfoHeader` as bytes without pulling in a serde
/// crate: the struct is `repr(C, packed)` and POD, so a transmute is safe.
fn bytemuck_cast(h: &BitmapInfoHeader) -> &[u8] {
    unsafe {
        std::slice::from_raw_parts(
            (h as *const BitmapInfoHeader) as *const u8,
            std::mem::size_of::<BitmapInfoHeader>(),
        )
    }
}
