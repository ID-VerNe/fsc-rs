use std::collections::HashSet;
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    DeleteDC, GetDeviceCaps, SetStretchBltMode, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HALFTONE, HDC, HORZRES, SRCCOPY, VERTRES,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    PrintDlgW, PD_NOPAGENUMS, PD_NOSELECTION, PD_RETURNDC, PRINTDLGW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer, MB_ICONERROR};

use crate::config::ProgramSettings;
use crate::editor::host::{EditorHandle, Result as DrawResult};
use crate::winvis::{VisState, WinEvent};

use super::dispatch::apply_actions;
use super::menu::CaptureDest;
use super::{
    post_shell_save_event, reacquire_dispatch_after_preview, record_last_saved_path,
    release_dispatch_for_preview, set_direct_draw_active, show_messagebox, ShellSaveEvent,
    DRAW_POLL_TIMER,
};

/// Effective capture output route resolved from an overlay override and the
/// persisted `CaptureDest` setting.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResolvedCaptureRoute {
    OverrideClipboard,
    OverrideSavePng,
    OverridePinToScreen,
    Destination(CaptureDest),
}

/// Resolve the effective output route for an accepted capture without touching
/// Win32 APIs so routing precedence stays unit-testable.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn resolve_capture_route(
    output_override: crate::capture::overlay::CaptureOutputOverride,
    dest: CaptureDest,
) -> ResolvedCaptureRoute {
    match output_override {
        crate::capture::overlay::CaptureOutputOverride::Clipboard => {
            ResolvedCaptureRoute::OverrideClipboard
        }
        crate::capture::overlay::CaptureOutputOverride::SavePng => {
            ResolvedCaptureRoute::OverrideSavePng
        }
        crate::capture::overlay::CaptureOutputOverride::PinToScreen => {
            ResolvedCaptureRoute::OverridePinToScreen
        }
        crate::capture::overlay::CaptureOutputOverride::Default => {
            ResolvedCaptureRoute::Destination(dest)
        }
    }
}

/// Route an accepted capture according to `settings.capture_destination`,
/// `settings.auto_copy_to_clipboard`, and `settings.preview_in_editor`
/// (spec 04 §4.1).
pub(super) fn route_capture_output(
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    r: &crate::capture::overlay::CaptureResult,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
    vis: &mut VisState,
) {
    let image = bgr_to_rgba(r);
    // Leave a debug PNG behind for the harness only when FSC_RS_DEBUG_DUMP is enabled
    // (uses FSC_RS_OUT when set).
    save_debug_png(&image);

    match r.output_override {
        crate::capture::overlay::CaptureOutputOverride::Clipboard => {
            if crate::editor::clipboard::set_image_with_owner(
                shell_hwnd,
                &image.data,
                image.width,
                image.height,
            ) {
                println!(
                    "[output] copied {}x{} to clipboard (overlay Ctrl+C)",
                    image.width, image.height
                );
            } else {
                eprintln!("[output] clipboard copy failed (overlay Ctrl+C)");
                show_messagebox(crate::i18n::t("err.copy_failed"), MB_ICONERROR);
            }
            apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            return;
        }
        crate::capture::overlay::CaptureOutputOverride::SavePng => {
            let initial_dir = auto_save_dir(settings);
            let serial = (settings.auto_serial.unwrap_or(0).max(0) as u32) + 1;
            let tpl = settings
                .filename_template_w
                .as_deref()
                .unwrap_or("$Y-$M-$D_#####");
            let stem = expand_filename_template(tpl, LocalDateTime::now(), serial);
            let default_name = format!("{stem}.png");
            if let Some(path) =
                crate::editor::filedialog::save_png(&default_name, Some(&initial_dir), panel)
            {
                match image.save_png(&path) {
                    Ok(()) => {
                        println!("[output] saved PNG to {} (overlay Ctrl+S)", path.display());
                        record_last_saved_path(&path, settings, db_path);
                    }
                    Err(e) => {
                        eprintln!("[output] PNG save failed (overlay Ctrl+S): {e}");
                        show_messagebox(
                            &format!("{}\n{e}", crate::i18n::t("err.save")),
                            MB_ICONERROR,
                        );
                    }
                }
            }
            apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            return;
        }
        crate::capture::overlay::CaptureOutputOverride::PinToScreen => {
            if crate::pin::spawn_pinned(std::sync::Arc::new(image), Some((r.left, r.top))) {
                println!(
                    "[output] pinned {}x{} at ({}, {}) (overlay Ctrl+P)",
                    r.width, r.height, r.left, r.top
                );
            } else {
                eprintln!("[output] failed to create pinned window (overlay Ctrl+P)");
            }
            apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            return;
        }
        crate::capture::overlay::CaptureOutputOverride::Default => {}
    }

    let dest = CaptureDest::from_setting(settings.capture_destination);
    let auto_copy = settings.auto_copy_to_clipboard.unwrap_or(false);
    let preview_after = settings.preview_in_editor.unwrap_or(false);

    if auto_copy && dest != CaptureDest::Clipboard {
        if crate::editor::clipboard::set_image_with_owner(
            shell_hwnd,
            &image.data,
            image.width,
            image.height,
        ) {
            println!(
                "[output] auto-copied {}x{} to clipboard",
                image.width, image.height
            );
        } else {
            eprintln!("[output] auto-copy to clipboard failed");
        }
    }

    match dest {
        CaptureDest::Editor => {
            open_preview_image(settings, image, editor, panel, vis);
        }
        CaptureDest::Draw => {
            if let Some(ed) = editor {
                println!(
                    "[output] opening {}x{} directly in Draw host",
                    image.width, image.height
                );
                let _ = vis.plan(WinEvent::DrawRequested);
                set_direct_draw_active(true);
                ed.open(image);
                ed.raise();
                if !shell_hwnd.is_null() {
                    unsafe {
                        SetTimer(shell_hwnd, DRAW_POLL_TIMER, 50, None);
                    }
                }
            } else {
                eprintln!("[output] Draw host unavailable; falling back to Preview");
                open_preview_image(settings, image, editor, panel, vis);
            }
        }
        CaptureDest::Clipboard => {
            if crate::editor::clipboard::set_image_with_owner(
                shell_hwnd,
                &image.data,
                image.width,
                image.height,
            ) {
                println!(
                    "[output] copied {}x{} to clipboard",
                    image.width, image.height
                );
            } else {
                eprintln!("[output] clipboard copy failed");
                show_messagebox(crate::i18n::t("err.copy_failed"), MB_ICONERROR);
            }
            if preview_after {
                open_preview_image(settings, image, editor, panel, vis);
            } else {
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
        CaptureDest::File => {
            let defaults = resolve_save_dialog_defaults(settings);
            if let Some(path) = crate::editor::filedialog::save_image(
                &defaults.filename,
                Some(&defaults.initial_dir),
                panel,
            ) {
                let quality = settings.jpeg_quality.unwrap_or(90).clamp(1, 100) as u8;
                let hwnd_raw = shell_hwnd as usize;
                let (save_img, preview_img) = if preview_after {
                    (std::sync::Arc::new(image.clone()), Some(image))
                } else {
                    (std::sync::Arc::new(image), None)
                };
                crate::save_worker::submit_single(save_img, path, Some(quality), move |result| {
                    post_shell_save_event(
                        hwnd_raw,
                        ShellSaveEvent {
                            is_auto_save: false,
                            chosen_serial: None,
                            result,
                        },
                    );
                });
                if let Some(preview_img) = preview_img {
                    open_preview_image(settings, preview_img, editor, panel, vis);
                } else {
                    apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
                }
            } else if preview_after {
                open_preview_image(settings, image, editor, panel, vis);
            } else {
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
        CaptureDest::AutoSave => {
            let dir = auto_save_dir(settings);
            let tpl = settings
                .filename_template_w
                .as_deref()
                .unwrap_or("$Y-$M-$D_#####")
                .to_string();
            let ext = auto_save_extension(settings);
            let dt = LocalDateTime::now();
            let start_serial = settings.auto_serial.unwrap_or(0).saturating_add(1);
            let quality = settings
                .auto_jpeg_quality
                .or(settings.jpeg_quality)
                .unwrap_or(90)
                .clamp(1, 100) as u8;
            let hwnd_raw = shell_hwnd as usize;
            let (save_img, preview_img) = if preview_after {
                (std::sync::Arc::new(image.clone()), Some(image))
            } else {
                (std::sync::Arc::new(image), None)
            };
            crate::save_worker::submit_custom(move || {
                let res = std::fs::create_dir_all(&dir).and_then(|()| {
                    let (target, chosen_serial, _probes) =
                        resolve_auto_save_target(&dir, &tpl, ext, dt, start_serial);
                    crate::image::save_arc_rgba_to_path(save_img, &target, Some(quality))
                        .map(|()| (target, chosen_serial))
                });
                let event = match res {
                    Ok((path, chosen_serial)) => ShellSaveEvent {
                        is_auto_save: true,
                        chosen_serial: Some(chosen_serial),
                        result: Ok(path),
                    },
                    Err(e) => ShellSaveEvent {
                        is_auto_save: true,
                        chosen_serial: None,
                        result: Err(e),
                    },
                };
                post_shell_save_event(hwnd_raw, event);
            });
            if let Some(preview_img) = preview_img {
                open_preview_image(settings, preview_img, editor, panel, vis);
            } else {
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
        CaptureDest::Printer => {
            if let Err(e) = print_image(&image, panel) {
                eprintln!("[output] print failed: {e}");
                show_messagebox(
                    &format!("{}\n{e}", crate::i18n::t("err.print_failed")),
                    MB_ICONERROR,
                );
            }
            if preview_after {
                open_preview_image(settings, image, editor, panel, vis);
            } else {
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
        CaptureDest::PinToScreen => {
            let (pin_img, preview_img) = if preview_after {
                (std::sync::Arc::new(image.clone()), Some(image))
            } else {
                (std::sync::Arc::new(image), None)
            };
            if crate::pin::spawn_pinned(pin_img, Some((r.left, r.top))) {
                println!(
                    "[output] pinned {}x{} at ({}, {})",
                    r.width, r.height, r.left, r.top
                );
            } else {
                eprintln!("[output] failed to create pinned window");
            }
            if let Some(preview_img) = preview_img {
                open_preview_image(settings, preview_img, editor, panel, vis);
            } else {
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
    }
}

/// Routing decision for an accepted Direct Draw image (`CaptureDest::Draw`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DirectDrawRoute {
    /// Open accepted image directly in Preview (`preview_in_editor == true`).
    OpenPreview,
    /// Clipboard copy succeeded; restore the main panel (`preview_in_editor == false`).
    CopiedToClipboard,
    /// Clipboard copy failed; show an error dialog and open Preview as a safe fallback.
    ClipboardFailedFallbackPreview,
}

/// Decide where `DrawResult::Accepted` goes in Direct Draw mode without touching
/// Win32 APIs directly so every branch stays unit-testable.
pub(super) fn decide_direct_draw_route(
    preview_in_editor: bool,
    copy_to_clipboard: impl FnOnce() -> bool,
) -> DirectDrawRoute {
    if preview_in_editor {
        DirectDrawRoute::OpenPreview
    } else if copy_to_clipboard() {
        DirectDrawRoute::CopiedToClipboard
    } else {
        DirectDrawRoute::ClipboardFailedFallbackPreview
    }
}

/// Poll direct-to-Draw replies while `CaptureDest::Draw` is active.
pub(super) fn poll_direct_draw(
    shell_hwnd: HWND,
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    let Some(ed) = editor else {
        set_direct_draw_active(false);
        unsafe {
            KillTimer(shell_hwnd, DRAW_POLL_TIMER);
        }
        return;
    };
    for reply in ed.poll() {
        match reply {
            DrawResult::Accepted {
                pixels,
                width,
                height,
            } => {
                set_direct_draw_active(false);
                unsafe {
                    KillTimer(shell_hwnd, DRAW_POLL_TIMER);
                }
                let preview_after = settings.preview_in_editor.unwrap_or(false);
                if let Some(img) =
                    crate::image::RgbaImage::from_raw(width as usize, height as usize, pixels)
                {
                    match decide_direct_draw_route(preview_after, || {
                        crate::editor::clipboard::set_image_with_owner(
                            shell_hwnd, &img.data, img.width, img.height,
                        )
                    }) {
                        DirectDrawRoute::OpenPreview => {
                            open_preview_image(settings, img, editor, panel, vis);
                            return;
                        }
                        DirectDrawRoute::CopiedToClipboard => {
                            println!(
                                "[output] copied Direct Draw {}x{} to clipboard",
                                img.width, img.height
                            );
                        }
                        DirectDrawRoute::ClipboardFailedFallbackPreview => {
                            eprintln!(
                                "[output] Direct Draw clipboard copy failed; falling back to Preview"
                            );
                            show_messagebox(crate::i18n::t("err.copy_failed"), MB_ICONERROR);
                            open_preview_image(settings, img, editor, panel, vis);
                            return;
                        }
                    }
                }
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
            DrawResult::Cancelled => {
                set_direct_draw_active(false);
                unsafe {
                    KillTimer(shell_hwnd, DRAW_POLL_TIMER);
                }
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
            DrawResult::Saved(path) => {
                set_direct_draw_active(false);
                super::record_last_saved_path_from_ui(&path);
                unsafe {
                    KillTimer(shell_hwnd, DRAW_POLL_TIMER);
                }
                apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
            }
        }
    }
}

/// Hand an `RgbaImage` to the preview window (spec 04 §4.2/§5).
pub(super) fn open_preview_image(
    settings: &ProgramSettings,
    image: crate::image::RgbaImage,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    if crate::preview::is_open() {
        // A capture while the editor is open becomes a new tab (spec 04 §11).
        crate::preview::add_capture(image);
        println!("[preview] added capture as a new editor tab");
        return;
    }
    // Sync current settings/vis and release `in_dispatch` before entering the
    // blocking Preview message loop so hotkeys, panel commands, and tray clicks
    // remain responsive (e.g. taking a 2nd capture into a new tab).
    release_dispatch_for_preview(settings, *vis);
    let t = Instant::now();
    match crate::preview::run_preview(settings.clone(), image, editor.clone()) {
        Some(preview) => {
            println!(
                "[preview] closed after {} ms{}",
                t.elapsed().as_millis(),
                if preview.draw_requested {
                    " (D pressed)"
                } else {
                    ""
                }
            );
        }
        None => eprintln!("[preview] no preview returned (reused tab or creation failed)"),
    }
    // Re-acquire dispatch state and pick up any `vis` updates from nested
    // captures that ran while Preview was open.
    reacquire_dispatch_after_preview(vis);
    // Rule 6: the preview loop has ended. Restore the panel and make sure no
    // orphan Draw page stays on screen.
    apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
}

// ---------------------------------------------------------------------------
// Auto-Save filename template expansion & format encoding
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LocalDateTime {
    pub(crate) year: u16,
    pub(crate) month: u16,
    pub(crate) day: u16,
    pub(crate) hour: u16,
    pub(crate) minute: u16,
    pub(crate) second: u16,
}

impl LocalDateTime {
    fn now() -> Self {
        unsafe {
            let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
            Self {
                year: st.wYear,
                month: st.wMonth,
                day: st.wDay,
                hour: st.wHour,
                minute: st.wMinute,
                second: st.wSecond,
            }
        }
    }
}

/// Expand FastStone Capture filename template tokens (`$Y`, `$y`, `$M`, `$D`,
/// `$H`, `$N`/`$m`, `$S`/`$s`, and `#` serial runs like `#####`).
/// The resulting stem is sanitized for Windows filename safety: ASCII control
/// characters, path separators / `..` traversal, trailing dots/spaces, and
/// Windows reserved device names are neutralized, falling back to a safe
/// default stem if the result is empty.
pub(crate) fn expand_filename_template(template: &str, dt: LocalDateTime, serial: u32) -> String {
    let default_stem = format!("{:04}-{:02}-{:02}_{serial:05}", dt.year, dt.month, dt.day);
    let src = if template.trim().is_empty() {
        "$Y-$M-$D_#####"
    } else {
        template.trim()
    };
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len() + 16);
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            let next = chars[i + 1];
            match next {
                'Y' => out.push_str(&format!("{:04}", dt.year)),
                'y' => out.push_str(&format!("{:02}", dt.year % 100)),
                'M' => out.push_str(&format!("{:02}", dt.month)),
                'D' => out.push_str(&format!("{:02}", dt.day)),
                'H' => out.push_str(&format!("{:02}", dt.hour)),
                'N' | 'm' => out.push_str(&format!("{:02}", dt.minute)),
                'S' | 's' => out.push_str(&format!("{:02}", dt.second)),
                '$' => out.push('$'),
                other => {
                    out.push('$');
                    out.push(other);
                }
            }
            i += 2;
        } else if chars[i] == '#' {
            let start = i;
            while i < chars.len() && chars[i] == '#' {
                i += 1;
            }
            let width = i - start;
            out.push_str(&format!("{serial:0width$}"));
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    sanitize_filename_stem(&out, &default_stem)
}

/// Sanitize a generated filename stem for safe creation on Windows:
/// - Strips ASCII control characters (`0x00..=0x1F` and `0x7F`).
/// - Replaces illegal Windows filename characters (`< > : " / \ | ? *`) with `_`.
/// - Removes any `..` path traversal sequences.
/// - Trims trailing dots (`.`) and spaces (` `) and leading spaces.
/// - Neutralizes Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`,
///   `COM1`–`COM9`, `LPT1`–`LPT9`, case-insensitive, with or without extension)
///   by prefixing `_`.
/// - Falls back to `fallback` (or `"capture"` if `fallback` is empty) when
///   sanitization yields an empty string.
pub(crate) fn sanitize_filename_stem(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c <= '\x1F' || c == '\x7F' {
            continue;
        }
        match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => out.push('_'),
            _ => out.push(c),
        }
    }
    while out.contains("..") {
        out = out.replace("..", "");
    }
    let trimmed = out.trim_end_matches(['.', ' ']).trim_start_matches(' ');
    if trimmed.is_empty() {
        return if fallback.is_empty() {
            "capture".to_string()
        } else {
            fallback.to_string()
        };
    }
    if is_windows_reserved_name(trimmed) {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

fn is_windows_reserved_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = base.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Default Save As dialog seed resolved from [`ProgramSettings`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SaveDialogDefaults {
    pub(crate) initial_dir: PathBuf,
    pub(crate) filename: String,
}

/// Resolve Save As dialog defaults (initial folder and suggested filename with
/// extension) from `ProgramSettings` at a deterministic timestamp.
pub(crate) fn resolve_save_dialog_defaults_at(
    settings: &ProgramSettings,
    dt: LocalDateTime,
) -> SaveDialogDefaults {
    let initial_dir = auto_save_dir(settings);
    let serial = settings.auto_serial.unwrap_or(0).saturating_add(1);
    let tpl = settings
        .filename_template_w
        .as_deref()
        .unwrap_or("$Y-$M-$D_#####");
    let stem = expand_filename_template(tpl, dt, serial);
    let ext = auto_save_extension(settings);
    SaveDialogDefaults {
        initial_dir,
        filename: format!("{stem}.{ext}"),
    }
}

/// Resolve Save As dialog defaults using the current local time.
pub(crate) fn resolve_save_dialog_defaults(settings: &ProgramSettings) -> SaveDialogDefaults {
    resolve_save_dialog_defaults_at(settings, LocalDateTime::now())
}

/// Resolve the target directory for Auto Save / Save As.
fn auto_save_dir(settings: &ProgramSettings) -> PathBuf {
    if let Some(ref p) = settings.last_save_as_path_w {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        let pics = home.join("Pictures");
        if pics.is_dir() {
            return pics;
        }
        let desk = home.join("Desktop");
        if desk.is_dir() {
            return desk;
        }
    }
    std::env::temp_dir()
}

/// Resolve the auto-save image extension from `AutoOutputFormat` / `NewImageSaveFormat`.
pub(crate) fn auto_save_extension(settings: &ProgramSettings) -> &'static str {
    match settings.auto_output_format {
        Some(0) => "bmp",
        Some(1) => "gif",
        Some(2) => "jpg",
        Some(4) => "png",
        Some(5) => "tif",
        _ => {
            if let Some(ref fmt) = settings.new_image_save_format {
                let norm = fmt.trim().trim_start_matches('.').to_ascii_lowercase();
                match norm.as_str() {
                    "bmp" => return "bmp",
                    "gif" => return "gif",
                    "jpg" | "jpeg" => return "jpg",
                    "tif" | "tiff" => return "tif",
                    "png" => return "png",
                    _ => {}
                }
            }
            "png"
        }
    }
}

/// Save an `RgbaImage` atomically using the format indicated by `path`'s
/// extension. Delegates to [`crate::image::save_rgba_borrowed`] (borrowed
/// zero-copy encoding + `atomic_write_with`).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn save_rgba_to_path(
    img: &crate::image::RgbaImage,
    path: &Path,
    jpeg_quality: u8,
) -> std::io::Result<()> {
    crate::image::save_rgba_borrowed(img, path, Some(jpeg_quality))
}

/// Active background export target paths, normalized to lowercase for
/// case-insensitive collision safety on Windows.
#[cfg_attr(not(test), allow(dead_code))]
fn in_flight_saves() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

#[cfg_attr(not(test), allow(dead_code))]
fn normalize_path_key(path: &Path) -> String {
    path.to_string_lossy().to_ascii_lowercase()
}

#[cfg_attr(not(test), allow(dead_code))]
struct InFlightGuard {
    key: String,
}

#[cfg_attr(not(test), allow(dead_code))]
impl InFlightGuard {
    fn reserve(path: &Path) -> Self {
        let key = normalize_path_key(path);
        if let Ok(mut g) = in_flight_saves().lock() {
            g.insert(key.clone());
        }
        Self { key }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = in_flight_saves().lock() {
            g.remove(&self.key);
        }
    }
}

/// Offload atomic image encoding & disk write onto a background worker thread.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn spawn_background_save(
    img: crate::image::RgbaImage,
    path: PathBuf,
    jpeg_quality: u8,
    on_done: impl FnOnce(std::io::Result<()>) + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let guard = InFlightGuard::reserve(&path);
    let path_for_worker = path.clone();
    let payload = std::sync::Arc::new(Mutex::new(Some((img, guard, on_done))));
    let worker_payload = std::sync::Arc::clone(&payload);
    match std::thread::Builder::new()
        .name("export-save".into())
        .spawn(move || {
            if let Some((img, _guard, on_done)) =
                worker_payload.lock().ok().and_then(|mut g| g.take())
            {
                let res = img.save_owned_with_quality(&path_for_worker, jpeg_quality);
                on_done(res);
            }
        }) {
        Ok(handle) => Some(handle),
        Err(_) => {
            // Thread spawn failed: fall back to synchronous atomic save.
            if let Some((img, _guard, on_done)) = payload.lock().ok().and_then(|mut g| g.take()) {
                let res = img.save_owned_with_quality(&path, jpeg_quality);
                on_done(res);
            }
            None
        }
    }
}

/// Find the next collision-free sequential filename in `dir` for template `tpl`.
///
/// Fast path (`bump == 0`): checks the initial candidate with a single
/// `Path::exists()` call (zero directory scan when free).
///
/// Collision path: reads `dir` entries **once** into a case-insensitive
/// `HashSet<String>` and probes `bump = 1..10_000` in memory instead of
/// issuing up to 10,000 sequential `Path::exists()` syscalls. Performs one
/// final `!candidate.exists()` check on the chosen candidate to guard against
/// concurrent external file creation.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn find_next_available_path(
    dir: &Path,
    tpl: &str,
    dt: LocalDateTime,
    ext: &str,
    start_serial: u32,
    extra_reserved: &HashSet<String>,
) -> (PathBuf, u32) {
    let has_serial = tpl.contains('#');
    let first_stem = expand_filename_template(tpl, dt, start_serial);
    let first_name = format!("{first_stem}.{ext}");
    let first_candidate = dir.join(&first_name);
    let first_key = normalize_path_key(&first_candidate);
    if !extra_reserved.contains(&first_key) && !first_candidate.exists() {
        return (first_candidate, start_serial);
    }

    // Read the directory once into a case-insensitive filename set.
    let mut existing: Option<HashSet<String>> = std::fs::read_dir(dir).ok().map(|rd| {
        rd.filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_ascii_lowercase())
            .collect()
    });

    if let Some(ref mut set) = existing {
        set.insert(first_name.to_ascii_lowercase());
    }

    for bump in 1..10_000u32 {
        let candidate_serial = start_serial.saturating_add(bump);
        let name = if has_serial {
            let stem = expand_filename_template(tpl, dt, candidate_serial);
            format!("{stem}.{ext}")
        } else {
            format!("{first_stem}_{}.{ext}", bump + 1)
        };
        let lower = name.to_ascii_lowercase();
        if let Some(ref set) = existing {
            if set.contains(&lower) {
                continue;
            }
        }
        let candidate = dir.join(&name);
        if extra_reserved.contains(&normalize_path_key(&candidate)) {
            continue;
        }
        if !candidate.exists() {
            return (candidate, candidate_serial);
        }
        if let Some(ref mut set) = existing {
            set.insert(lower);
        }
    }

    (first_candidate, start_serial)
}

/// Resolve the next available auto-save path starting from `start_serial`,
/// returning `(target_path, chosen_serial, exists_probe_count)`.
pub(super) fn resolve_auto_save_target(
    dir: &Path,
    tpl: &str,
    ext: &str,
    dt: LocalDateTime,
    start_serial: u32,
) -> (PathBuf, u32, usize) {
    let mut chosen_serial = start_serial;
    let mut target = dir.join(format!(
        "{}.{ext}",
        expand_filename_template(tpl, dt, chosen_serial)
    ));
    let has_serial = tpl.contains('#');
    let mut probes = 0usize;
    for bump in 0..10_000u32 {
        let candidate_serial = start_serial.saturating_add(bump);
        let stem = expand_filename_template(tpl, dt, candidate_serial);
        let candidate = if bump == 0 || has_serial {
            dir.join(format!("{stem}.{ext}"))
        } else {
            dir.join(format!("{stem}_{}.{ext}", bump + 1))
        };
        probes += 1;
        if !candidate.exists() {
            chosen_serial = candidate_serial;
            target = candidate;
            break;
        }
    }
    (target, chosen_serial, probes)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn auto_save_image(
    img: &crate::image::RgbaImage,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
) -> std::io::Result<PathBuf> {
    let dir = auto_save_dir(settings);
    std::fs::create_dir_all(&dir)?;
    let tpl = settings
        .filename_template_w
        .as_deref()
        .unwrap_or("$Y-$M-$D_#####")
        .to_string();
    let ext = auto_save_extension(settings);
    let dt = LocalDateTime::now();
    let start_serial = settings.auto_serial.unwrap_or(0).saturating_add(1);
    let (target, chosen_serial, _probes) =
        resolve_auto_save_target(&dir, &tpl, ext, dt, start_serial);
    let quality = settings
        .auto_jpeg_quality
        .or(settings.jpeg_quality)
        .unwrap_or(90)
        .clamp(1, 100) as u8;
    save_rgba_to_path(img, &target, quality)?;
    settings.auto_serial = Some(chosen_serial);
    record_last_saved_path(&target, settings, db_path);
    Ok(target)
}

// ---------------------------------------------------------------------------
// Win32 Print path (`PrintDlgW` + `StartDocW` + `StretchDIBits`)
// ---------------------------------------------------------------------------

fn print_image(img: &crate::image::RgbaImage, owner: HWND) -> Result<(), String> {
    #[repr(C)]
    #[allow(non_snake_case)]
    struct DocInfoW {
        cbSize: i32,
        lpszDocName: *const u16,
        lpszOutput: *const u16,
        lpszDatatype: *const u16,
        fwType: u32,
    }
    #[link(name = "gdi32")]
    extern "system" {
        fn StartDocW(hdc: HDC, lpdi: *const DocInfoW) -> i32;
        fn EndDoc(hdc: HDC) -> i32;
        fn StartPage(hdc: HDC) -> i32;
        fn EndPage(hdc: HDC) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalFree(hmem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }

    if img.width == 0 || img.height == 0 {
        return Err("cannot print an empty image".into());
    }
    unsafe {
        let mut pd: PRINTDLGW = mem::zeroed();
        pd.lStructSize = mem::size_of::<PRINTDLGW>() as u32;
        pd.hwndOwner = owner;
        pd.Flags = PD_RETURNDC | PD_NOPAGENUMS | PD_NOSELECTION;
        pd.nCopies = 1;
        if PrintDlgW(&mut pd) == 0 {
            // User cancelled the print dialog.
            return Ok(());
        }
        let hdc = pd.hDC;
        if !pd.hDevMode.is_null() {
            GlobalFree(pd.hDevMode);
        }
        if !pd.hDevNames.is_null() {
            GlobalFree(pd.hDevNames);
        }
        if hdc.is_null() {
            return Err("printer device context was null".into());
        }

        let doc_name = crate::i18n::wide_nul(crate::i18n::t("app.title"));
        let di = DocInfoW {
            cbSize: mem::size_of::<DocInfoW>() as i32,
            lpszDocName: doc_name.as_ptr(),
            lpszOutput: std::ptr::null(),
            lpszDatatype: std::ptr::null(),
            fwType: 0,
        };

        let job = StartDocW(hdc, &di);
        if job <= 0 {
            DeleteDC(hdc);
            return Err(format!("StartDocW failed ({job})"));
        }
        if StartPage(hdc) <= 0 {
            EndDoc(hdc);
            DeleteDC(hdc);
            return Err("StartPage failed".into());
        }

        let page_w = GetDeviceCaps(hdc, HORZRES as i32).max(1);
        let page_h = GetDeviceCaps(hdc, VERTRES as i32).max(1);
        let scale = (page_w as f64 / img.width as f64).min(page_h as f64 / img.height as f64);
        let dst_w = ((img.width as f64 * scale).round() as i32).clamp(1, page_w);
        let dst_h = ((img.height as f64 * scale).round() as i32).clamp(1, page_h);
        let dst_x = (page_w - dst_w) / 2;
        let dst_y = (page_h - dst_h) / 2;

        // Top-down 32-bit BGRA for StretchDIBits.
        let mut bgra = vec![0u8; img.width * img.height * 4];
        for (src, dst) in img
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .zip(bgra.as_chunks_mut::<4>().0.iter_mut())
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: img.width as i32,
                biHeight: -(img.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: bgra.len() as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [mem::zeroed()],
        };

        SetStretchBltMode(hdc, HALFTONE);
        let lines = StretchDIBits(
            hdc,
            dst_x,
            dst_y,
            dst_w,
            dst_h,
            0,
            0,
            img.width as i32,
            img.height as i32,
            bgra.as_ptr() as *const _,
            &bmi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        EndPage(hdc);
        EndDoc(hdc);
        DeleteDC(hdc);
        if lines == 0 {
            return Err("StretchDIBits returned 0".into());
        }
        Ok(())
    }
}

/// DIB BGR -> RGBA.
fn bgr_to_rgba(r: &crate::capture::overlay::CaptureResult) -> crate::image::RgbaImage {
    let mut out = crate::image::RgbaImage::new(r.width as usize, r.height as usize);
    for (i, px) in r.pixels.as_chunks::<3>().0.iter().enumerate() {
        let o = i * 4;
        out.data[o] = px[2];
        out.data[o + 1] = px[1];
        out.data[o + 2] = px[0];
        out.data[o + 3] = 255;
    }
    out
}

/// Resolve an explicit debug PNG output path from `FSC_RS_OUT`.
///
/// Returns `None` when unset, empty, or whitespace-only.
fn debug_png_path(env: Option<&str>) -> Option<PathBuf> {
    env.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Return true only when `FSC_RS_DEBUG_DUMP` is explicitly set to a truthy
/// value (`1`, `true`, `yes`, `on`, case-insensitive). Defaults to disabled.
pub(super) fn is_debug_dump_enabled(val: Option<&str>) -> bool {
    let Some(raw) = val else {
        return false;
    };
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Resolve the debug PNG dump path when `FSC_RS_DEBUG_DUMP` is enabled.
/// Returns `None` when debug dumping is disabled (the default).
pub(super) fn debug_dump_path(
    debug_dump_env: Option<&str>,
    out_env: Option<&str>,
) -> Option<PathBuf> {
    if !is_debug_dump_enabled(debug_dump_env) {
        return None;
    }
    Some(debug_png_path(out_env).unwrap_or_else(|| std::env::temp_dir().join("fsc-rs-capture.png")))
}

fn save_debug_png(img: &crate::image::RgbaImage) {
    let dump_env = std::env::var("FSC_RS_DEBUG_DUMP").ok();
    let out_env = std::env::var("FSC_RS_OUT").ok();
    let Some(path) = debug_dump_path(dump_env.as_deref(), out_env.as_deref()) else {
        return;
    };
    if img.width == 0 || img.height == 0 {
        return;
    }
    match img.save_png(&path) {
        Ok(_) => println!("[capture] saved debug PNG: {}", path.display()),
        Err(e) => eprintln!("[capture] PNG save failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_png_path_returns_none_when_unset() {
        assert_eq!(debug_png_path(None), None);
    }

    #[test]
    fn debug_png_path_returns_none_when_empty() {
        assert_eq!(debug_png_path(Some("")), None);
    }

    #[test]
    fn debug_png_path_returns_none_when_whitespace_only() {
        assert_eq!(debug_png_path(Some("   \t\r\n  ")), None);
    }

    #[test]
    fn debug_png_path_trims_valid_path() {
        assert_eq!(
            debug_png_path(Some("  C:/out/shot.png \t ")),
            Some(PathBuf::from("C:/out/shot.png"))
        );
        assert_eq!(
            debug_png_path(Some("C:/out/shot.png")),
            Some(PathBuf::from("C:/out/shot.png"))
        );
    }
}
