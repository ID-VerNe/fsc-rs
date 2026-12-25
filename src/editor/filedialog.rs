//! Win32 file-open dialog for the Draw page's Insert Image command
//! (spec 07 §11.1 `BntWatermarkClick`: `TOpenImageEnDialog` with the
//! last-used directory as `InitialDir`).
//!
//! The original's dialog is ImageEn's closed-source `TOpenImageEnDialog`;
//! this is a behavioural reimplementation against the Win32
//! `GetOpenFileNameW` contract: the chosen path comes back as a
//! `std::path::PathBuf`, or `None` when the user cancels.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

/// Return a null pointer when the wide string buffer is empty, so a dialog
/// field does not receive the dangling non-null address of an empty `Vec`.
/// That address is dereferenced by the common dialog and crashes with
/// `0xC0000005` (issue #78).
fn null_if_empty(v: &[u16]) -> *const u16 {
    if v.is_empty() {
        std::ptr::null()
    } else {
        v.as_ptr()
    }
}

/// Wide-char buffer size for `OPENFILENAMEW::lpstrFile` (4096 UTF-16 code units,
/// well above legacy `MAX_PATH = 260` so long paths do not fail or truncate).
const FILE_BUF_LEN: usize = 4096;

/// Allocate a zero-initialized `FILE_BUF_LEN` wide buffer pre-populated with
/// `default_name`, always preserving at least one trailing NUL terminator.
fn init_file_buf(default_name: &str) -> Vec<u16> {
    let mut file_buf = vec![0u16; FILE_BUF_LEN];
    for (dst, src) in file_buf[..FILE_BUF_LEN - 1]
        .iter_mut()
        .zip(OsStr::new(default_name).encode_wide())
    {
        *dst = src;
    }
    file_buf[FILE_BUF_LEN - 1] = 0;
    file_buf
}

/// The image filter shown in the dialog. The original uses ImageEn's own
/// filter string, which covers the formats ImageEn can read; PNG is the
/// only one this build can decode (see `Cargo.toml`), so the filter lists
/// the decodable set plus the common image extensions the original's
/// filter covers, for behavioural parity of the dialog itself.
const FILTER: &str = "Images\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.tiff\0All files\0*.*\0\0";

/// Show an open-file dialog filtered to images. `initial_dir` pre-selects
/// the folder (spec 07 §11.1: the last-used image directory). `owner` is
/// the window that should be modal-parented; pass null when none.
pub fn open_image(initial_dir: Option<&Path>, owner: HWND) -> Option<PathBuf> {
    let filter: Vec<u16> = OsStr::new(FILTER).encode_wide().collect();
    let initial: Vec<u16> = initial_dir
        .and_then(|d| d.to_str())
        .map(|s| {
            OsStr::new(s)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        })
        .unwrap_or_default();
    let mut file_buf = vec![0u16; FILE_BUF_LEN];
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: file_buf.as_mut_ptr(),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: null_if_empty(&initial),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY,
        ..Default::default()
    };
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return None;
    }
    let end = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    let s = OsString::from_wide(&file_buf[..end]);
    let path = PathBuf::from(s);
    if path.as_os_str().is_empty() {
        return None;
    }
    Some(path)
}

/// Multi-format Save-As filter (PNG, JPEG, BMP, GIF, TIFF, All files).
const SAVE_FILTER: &str = "PNG image (*.png)\0*.png\0JPEG image (*.jpg;*.jpeg)\0*.jpg;*.jpeg\0BMP image (*.bmp)\0*.bmp\0GIF image (*.gif)\0*.gif\0TIFF image (*.tif;*.tiff)\0*.tif;*.tiff\0All files (*.*)\0*.*\0\0";

/// Append the default extension matching the selected `OPENFILENAMEW::nFilterIndex`
/// (1-based) when the user typed a filename without an extension.
fn apply_filter_extension(mut path: PathBuf, filter_index: u32) -> PathBuf {
    if path.extension().is_none() {
        let ext = match filter_index {
            2 => "jpg",
            3 => "bmp",
            4 => "gif",
            5 => "tif",
            _ => "png",
        };
        path.set_extension(ext);
    }
    path
}

/// PNG-only Save-As filter for direct overlay `Ctrl+S` (locked PNG decision).
const SAVE_PNG_FILTER: &str = "PNG image (*.png)\0*.png\0\0";

/// Guarantee that a direct Save-As PNG path ends with `.png` (case-insensitive).
fn ensure_png_extension(mut path: PathBuf) -> PathBuf {
    let is_png = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
    if !is_png {
        let mut s = path.into_os_string();
        s.push(".png");
        path = PathBuf::from(s);
    }
    path
}

/// Show a PNG-only Save-As dialog. Returns `None` on cancel.
pub fn save_png(default_name: &str, initial_dir: Option<&Path>, owner: HWND) -> Option<PathBuf> {
    let filter: Vec<u16> = OsStr::new(SAVE_PNG_FILTER).encode_wide().collect();
    let def_ext: Vec<u16> = OsStr::new("png\0").encode_wide().collect();
    let initial: Vec<u16> = initial_dir
        .and_then(|d| d.to_str())
        .map(|s| {
            OsStr::new(s)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        })
        .unwrap_or_default();
    let mut file_buf = init_file_buf(default_name);
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: file_buf.as_mut_ptr(),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: null_if_empty(&initial),
        lpstrDefExt: def_ext.as_ptr(),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    let ok = unsafe { GetSaveFileNameW(&mut ofn) };
    if ok == 0 {
        return None;
    }
    let end = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    let path = PathBuf::from(OsString::from_wide(&file_buf[..end]));
    if path.as_os_str().is_empty() {
        None
    } else {
        Some(ensure_png_extension(path))
    }
}

/// Show a multi-format Save-As dialog (PNG, JPEG, BMP, GIF, TIFF). Returns
/// `None` on cancel.
pub fn save_image(default_name: &str, initial_dir: Option<&Path>, owner: HWND) -> Option<PathBuf> {
    let filter: Vec<u16> = OsStr::new(SAVE_FILTER).encode_wide().collect();
    let initial: Vec<u16> = initial_dir
        .and_then(|d| d.to_str())
        .map(|s| {
            OsStr::new(s)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        })
        .unwrap_or_default();
    let mut file_buf = init_file_buf(default_name);
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: file_buf.as_mut_ptr(),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: null_if_empty(&initial),
        lpstrDefExt: std::ptr::null(),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    let ok = unsafe { GetSaveFileNameW(&mut ofn) };
    if ok == 0 {
        return None;
    }
    let end = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    let path = PathBuf::from(OsString::from_wide(&file_buf[..end]));
    if path.as_os_str().is_empty() {
        None
    } else {
        Some(apply_filter_extension(path, ofn.nFilterIndex))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #78: an empty wide buffer must hand the dialog a null pointer,
    /// not the dangling non-null address of an empty `Vec`; a non-empty
    /// buffer keeps its real pointer.
    #[test]
    fn null_if_empty_returns_null_only_for_empty_buffer() {
        let empty: Vec<u16> = Vec::new();
        assert!(null_if_empty(&empty).is_null());

        let filled = vec![u16::from(b'p'), u16::from(b'n'), u16::from(b'g'), 0];
        let ptr = null_if_empty(&filled);
        assert!(!ptr.is_null());
        assert_eq!(unsafe { *ptr }, u16::from(b'p'));
    }

    #[test]
    fn save_filter_includes_all_supported_formats_and_extension_dispatch() {
        for ext in ["*.png", "*.jpg;*.jpeg", "*.bmp", "*.gif", "*.tif;*.tiff"] {
            assert!(
                SAVE_FILTER.contains(ext),
                "SAVE_FILTER missing pattern {ext}"
            );
        }
        assert_eq!(
            apply_filter_extension(PathBuf::from("shot"), 1),
            PathBuf::from("shot.png")
        );
        assert_eq!(
            apply_filter_extension(PathBuf::from("shot"), 2),
            PathBuf::from("shot.jpg")
        );
        assert_eq!(
            apply_filter_extension(PathBuf::from("shot"), 3),
            PathBuf::from("shot.bmp")
        );
        assert_eq!(
            apply_filter_extension(PathBuf::from("shot"), 4),
            PathBuf::from("shot.gif")
        );
        assert_eq!(
            apply_filter_extension(PathBuf::from("shot"), 5),
            PathBuf::from("shot.tif")
        );
        // Existing explicit extension is preserved.
        assert_eq!(
            apply_filter_extension(PathBuf::from("shot.jpeg"), 1),
            PathBuf::from("shot.jpeg")
        );
    }

    #[test]
    fn init_file_buf_is_4096_and_guarantees_trailing_nul() {
        let buf = init_file_buf("Screenshot.png");
        assert_eq!(buf.len(), FILE_BUF_LEN);
        assert_eq!(*buf.last().unwrap(), 0);
        let end = buf.iter().position(|&c| c == 0).unwrap();
        assert_eq!(OsString::from_wide(&buf[..end]), "Screenshot.png");

        let long_name = "a".repeat(FILE_BUF_LEN + 500);
        let long_buf = init_file_buf(&long_name);
        assert_eq!(long_buf.len(), FILE_BUF_LEN);
        assert_eq!(*long_buf.last().unwrap(), 0);
        let long_end = long_buf.iter().position(|&c| c == 0).unwrap();
        assert_eq!(long_end, FILE_BUF_LEN - 1);
    }

    #[test]
    fn save_png_filter_is_png_only_and_enforces_extension() {
        assert!(SAVE_PNG_FILTER.contains("*.png"));
        assert!(!SAVE_PNG_FILTER.contains("*.jpg"));
        assert!(!SAVE_PNG_FILTER.contains("*.*"));
        assert_eq!(
            ensure_png_extension(PathBuf::from("shot")),
            PathBuf::from("shot.png")
        );
        assert_eq!(
            ensure_png_extension(PathBuf::from("shot.png")),
            PathBuf::from("shot.png")
        );
        assert_eq!(
            ensure_png_extension(PathBuf::from("shot.PNG")),
            PathBuf::from("shot.PNG")
        );
        assert_eq!(
            ensure_png_extension(PathBuf::from("shot.jpg")),
            PathBuf::from("shot.jpg.png")
        );
    }
}
