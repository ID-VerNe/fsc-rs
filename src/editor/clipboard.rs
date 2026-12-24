//! Win32 clipboard interop for the Draw page's selection commands
//! (spec 07 §10.2: Cut / Copy / Paste move bitmaps through the clipboard).
//!
//! The original's clipboard helpers are ImageEn's closed-source code, so
//! this is a behavioural reimplementation against the documented contract:
//! Cut copies the selection and clears it, Copy copies without clearing,
//! Paste overlays the clipboard bitmap onto the canvas. The exchange
//! format is CF_DIB (a BITMAPINFOHEADER + bottom-up pixel data); our
//! internal format is top-down RGBA, so both directions convert.

use windows_sys::Win32::Foundation::{GetLastError, GlobalFree, HANDLE, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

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

/// Retry a fallible predicate up to `attempts` times with `delay` between
/// failed attempts. Used to absorb transient Win11 clipboard contention
/// (Clipboard History / Explorer holding the clipboard briefly).
fn retry_until_ok(
    attempts: usize,
    delay: std::time::Duration,
    mut f: impl FnMut() -> bool,
) -> bool {
    let tries = attempts.max(1);
    for i in 0..tries {
        if f() {
            return true;
        }
        if i + 1 < tries && !delay.is_zero() {
            std::thread::sleep(delay);
        }
    }
    false
}

/// Open the Windows clipboard with transient-contention retry (20 × 50 ms = 1 s).
pub fn open_clipboard_with_retry(owner: HWND) -> bool {
    retry_until_ok(20, std::time::Duration::from_millis(50), || unsafe {
        OpenClipboard(owner) != 0
    })
}

/// Copy `rgba` (top-down RGBA) onto the clipboard as CF_DIB, associating
/// clipboard ownership with `owner` (per Win32 docs, `EmptyClipboard` +
/// `SetClipboardData` require a non-NULL owner HWND to avoid spurious
/// `SetClipboardData` failures).
///
/// Encodes and allocates the DIB *before* opening the clipboard so the
/// clipboard lock is held only for `EmptyClipboard` + `SetClipboardData`.
pub fn set_image_with_owner(owner: HWND, rgba: &[u8], width: usize, height: usize) -> bool {
    let dib = encode_dib(rgba, width, height);
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, dib.len());
        if h.is_null() {
            eprintln!(
                "[clipboard] GlobalAlloc({} bytes) failed, last_error={}",
                dib.len(),
                GetLastError()
            );
            return false;
        }
        let ptr = GlobalLock(h) as *mut u8;
        if ptr.is_null() {
            eprintln!(
                "[clipboard] GlobalLock failed, last_error={}",
                GetLastError()
            );
            GlobalFree(h);
            return false;
        }
        std::ptr::copy_nonoverlapping(dib.as_ptr(), ptr, dib.len());
        GlobalUnlock(h);

        if !open_clipboard_with_retry(owner) {
            eprintln!(
                "[clipboard] OpenClipboard(owner={owner:?}) failed after retries, last_error={}",
                GetLastError()
            );
            GlobalFree(h);
            return false;
        }
        if EmptyClipboard() == 0 {
            eprintln!(
                "[clipboard] EmptyClipboard failed, last_error={}",
                GetLastError()
            );
        }
        let stored = SetClipboardData(CF_DIB, h as HANDLE);
        let ok = !stored.is_null();
        if !ok {
            eprintln!(
                "[clipboard] SetClipboardData(CF_DIB, {} bytes) failed, last_error={}",
                dib.len(),
                GetLastError()
            );
            GlobalFree(h);
        }
        CloseClipboard();
        ok
    }
}

/// Copy `rgba` (top-down RGBA) onto the clipboard as CF_DIB using the
/// current thread's active window as owner. Returns false when the
/// clipboard stays held by another process after retries.
pub fn set_image(rgba: &[u8], width: usize, height: usize) -> bool {
    let owner = unsafe { GetActiveWindow() };
    set_image_with_owner(owner, rgba, width, height)
}

/// Cheap check whether the clipboard currently holds a DIB image without
/// opening the clipboard or copying the bitmap payload.
pub fn has_image() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_DIB) != 0 || IsClipboardFormatAvailable(CF_DIBV5) != 0 }
}

/// Encode top-down RGBA pixels into a bottom-up 32-bit `CF_DIB` payload
/// (`BITMAPINFOHEADER` + BGRA rows).
fn encode_dib(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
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
    dib
}

/// Read a CF_DIB / CF_DIBV5 image from the clipboard, converted to
/// top-down RGBA. Returns None when no bitmap is present.
pub fn get_image() -> Option<ClipImage> {
    unsafe {
        let owner: HWND = std::ptr::null_mut();
        if !open_clipboard_with_retry(owner) {
            return None;
        }
        let img = get_image_inner();
        CloseClipboard();
        img
    }
}

/// Decode a `CF_DIB` or `CF_DIBV5` memory block into top-down RGBA.
/// Respects `bi.bi_size` (40 for `BITMAPINFOHEADER`, 124 for `BITMAPV5HEADER`)
/// and negative `bi_height` (top-down DIBs).
unsafe fn decode_dib_ptr(ptr: *const u8, max_len: Option<usize>) -> Option<ClipImage> {
    let min_header = std::mem::size_of::<BitmapInfoHeader>();
    if let Some(len) = max_len {
        if len < min_header {
            return None;
        }
    }
    let bi = (ptr as *const BitmapInfoHeader).read_unaligned();
    let header_size = bi.bi_size as usize;
    if header_size < min_header {
        return None;
    }
    // For BITMAPINFOHEADER (40 bytes) with BI_BITFIELDS (3), three 4-byte
    // channel masks follow the header before the pixel data.
    const BI_BITFIELDS: u32 = 3;
    let mask_bytes = if header_size == min_header && bi.bi_compression == BI_BITFIELDS {
        12
    } else {
        0
    };
    let pixel_offset = header_size.checked_add(mask_bytes)?;
    let width = bi.bi_width.unsigned_abs() as usize;
    let height = bi.bi_height.unsigned_abs() as usize;
    let top_down = bi.bi_height < 0;
    let bpp = (bi.bi_bit_count / 8) as usize;
    if width == 0 || height == 0 || (bpp != 4 && bpp != 3) {
        return None;
    }
    let stride = (width.checked_mul(bpp)? + 3) & !3;
    let payload_bytes = stride.checked_mul(height)?;
    if let Some(len) = max_len {
        if pixel_offset.checked_add(payload_bytes)? > len {
            return None;
        }
    }
    let mut rgba = vec![0u8; width * height * 4];
    let base = ptr.add(pixel_offset);
    for y in 0..height {
        let src_row = if top_down { y } else { height - 1 - y };
        let src = base.add(src_row * stride);
        let dst = y * width * 4;
        for x in 0..width {
            let s = src.add(x * bpp);
            let d = dst + x * 4;
            let (b, g, r, a) = if bpp == 4 {
                (*s, *s.add(1), *s.add(2), *s.add(3))
            } else {
                (*s, *s.add(1), *s.add(2), 255)
            };
            rgba[d] = r;
            rgba[d + 1] = g;
            rgba[d + 2] = b;
            rgba[d + 3] = a;
        }
    }
    Some(ClipImage {
        width,
        height,
        rgba,
    })
}

#[cfg(test)]
fn decode_dib(dib: &[u8]) -> Option<ClipImage> {
    unsafe { decode_dib_ptr(dib.as_ptr(), Some(dib.len())) }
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
    let img = decode_dib_ptr(ptr, None);
    GlobalUnlock(h as HANDLE);
    img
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dib_roundtrip_preserves_rb_channels_and_row_order() {
        // 2x2 RGBA: top-left red, top-right green, bottom-left blue, bottom-right custom.
        let rgba: Vec<u8> = vec![
            255, 0, 0, 255, // (0, 0) red
            0, 255, 0, 200, // (1, 0) green
            0, 0, 255, 128, // (0, 1) blue
            10, 20, 30, 255, // (1, 1) rgb(10,20,30)
        ];
        let dib = encode_dib(&rgba, 2, 2);
        let decoded = decode_dib(&dib).expect("decode 32-bit bottom-up DIB");
        assert_eq!(decoded.width, 2);
        assert_eq!(decoded.height, 2);
        assert_eq!(decoded.rgba, rgba);
    }

    #[test]
    fn decode_dib_handles_top_down_negative_height() {
        let header_size = std::mem::size_of::<BitmapInfoHeader>();
        let header = BitmapInfoHeader {
            bi_size: header_size as u32,
            bi_width: 1,
            bi_height: -2, // negative = top-down
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0,
            bi_size_image: 8,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };
        let mut dib = Vec::new();
        dib.extend_from_slice(bytemuck_cast(&header));
        // Row 0 (top): red in BGRA = (0, 0, 255, 255)
        dib.extend_from_slice(&[0, 0, 255, 255]);
        // Row 1 (bottom): blue in BGRA = (255, 0, 0, 255)
        dib.extend_from_slice(&[255, 0, 0, 255]);

        let decoded = decode_dib(&dib).expect("decode top-down DIB");
        assert_eq!(decoded.width, 1);
        assert_eq!(decoded.height, 2);
        assert_eq!(&decoded.rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(&decoded.rgba[4..8], &[0, 0, 255, 255]);
    }

    #[test]
    fn decode_dib_uses_bi_size_offset_for_cf_dibv5() {
        // BITMAPV5HEADER is 124 bytes (84 extra bytes after BITMAPINFOHEADER).
        let v5_size: usize = 124;
        let header = BitmapInfoHeader {
            bi_size: v5_size as u32,
            bi_width: 1,
            bi_height: 1,
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0,
            bi_size_image: 4,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };
        let mut dib = vec![0xAAu8; v5_size + 4];
        dib[..std::mem::size_of::<BitmapInfoHeader>()].copy_from_slice(bytemuck_cast(&header));
        // Pixel at offset 124: BGRA for RGBA(40, 80, 120, 255).
        dib[v5_size..v5_size + 4].copy_from_slice(&[120, 80, 40, 255]);

        let decoded = decode_dib(&dib).expect("decode CF_DIBV5");
        assert_eq!(decoded.width, 1);
        assert_eq!(decoded.height, 1);
        assert_eq!(decoded.rgba, vec![40, 80, 120, 255]);
    }

    #[test]
    fn retry_until_ok_succeeds_after_transient_failures_and_stops_at_limit() {
        let mut calls = 0;
        assert!(retry_until_ok(5, std::time::Duration::ZERO, || {
            calls += 1;
            calls == 3
        }));
        assert_eq!(calls, 3);

        let mut fail_calls = 0;
        assert!(!retry_until_ok(4, std::time::Duration::ZERO, || {
            fail_calls += 1;
            false
        }));
        assert_eq!(fail_calls, 4);
    }
}
