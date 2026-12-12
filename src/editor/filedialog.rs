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
    let mut file_buf = vec![0u16; 260];
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: file_buf.as_mut_ptr(),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: initial.as_ptr(),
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

/// Show a Save-As dialog for a PNG. Returns `None` on cancel. The preview's
/// Save button used to print "set FSC_RS_OUT", which is a test hook leaking
/// into the product UI; the shell now offers the same dialog the original
/// preview does.
pub fn save_image(default_name: &str, initial_dir: Option<&Path>, owner: HWND) -> Option<PathBuf> {
    const SAVE_FILTER: &str = "PNG image\0*.png\0All files\0*.*\0\0";
    let filter: Vec<u16> = OsStr::new(SAVE_FILTER).encode_wide().collect();
    let ext: Vec<u16> = OsStr::new("png")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let initial: Vec<u16> = initial_dir
        .and_then(|d| d.to_str())
        .map(|s| {
            OsStr::new(s)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        })
        .unwrap_or_default();
    let mut file_buf = vec![0u16; 260];
    for (dst, src) in file_buf
        .iter_mut()
        .zip(OsStr::new(default_name).encode_wide())
    {
        *dst = src;
    }
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: file_buf.as_mut_ptr(),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: initial.as_ptr(),
        lpstrDefExt: ext.as_ptr(),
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
        Some(path)
    }
}
