use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, MessageBoxW, ShowWindow, MB_ICONERROR, MB_ICONWARNING, MB_OK, SW_HIDE, SW_SHOW,
};

use crate::config::ProgramSettings;
use crate::editor::host::EditorHandle;
use crate::winvis::{force_foreground, Action, Role, VisState, WinEvent};

use super::countdown::wait_capture_delay;
use super::hotkeys::{
    mode_key, mode_label, reload_hotkeys, MODE_ACTIVE_WINDOW, MODE_CROSSHAIR, MODE_FIXED_REGION,
    MODE_FOCUS, MODE_FREEHAND, MODE_FULL_SCREEN, MODE_MAGNIFIER, MODE_PASTE_CLIPBOARD, MODE_PICKER,
    MODE_RECTANGLE, MODE_REPEAT, MODE_RULER, MODE_SCROLLING, MODE_SETTINGS, MODE_WINDOW_OBJECT,
};
use super::menu::{
    show_delay_popup, show_output_popup, TRAY_OPEN_FILE_CLIPBOARD, TRAY_OPEN_FILE_OPEN,
    TRAY_REOPEN_DISCARDED,
};
use super::output::{open_preview_image, route_capture_output};
use super::tray::{apply_icon_size_change, WinTraySink};
use super::{persist_settings, show_messagebox, sync_atomics_from_settings, LAST_SAVED_PATH};

pub(super) fn run_panel_command(
    cmd: i32,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
    vis: &mut VisState,
) {
    use crate::main_panel::{
        CMD_ACTIVE_WINDOW, CMD_CROSSHAIR, CMD_DELAY, CMD_FIXED_REGION, CMD_FOCUS, CMD_FREEHAND,
        CMD_FULL_SCREEN, CMD_MAGNIFIER, CMD_OPEN_FILE, CMD_OUTPUT, CMD_PICKER, CMD_RECTANGLE,
        CMD_REPEAT, CMD_RULER, CMD_SCROLLING, CMD_SETTINGS, CMD_WINDOW_OBJECT,
    };
    let popup_owner = if !panel.is_null() { panel } else { shell_hwnd };
    match cmd {
        CMD_OPEN_FILE => open_file_in_editor(settings, editor, panel, vis),
        c if c == TRAY_OPEN_FILE_OPEN as i32 => open_file_in_editor(settings, editor, panel, vis),
        c if c == TRAY_OPEN_FILE_CLIPBOARD as i32 => {
            import_from_clipboard(settings, editor, panel, vis)
        }
        c if c == TRAY_REOPEN_DISCARDED as i32 => {
            reopen_discarded_image(settings, editor, panel, vis)
        }
        CMD_ACTIVE_WINDOW => dispatch_mode(
            MODE_ACTIVE_WINDOW,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_WINDOW_OBJECT => dispatch_mode(
            MODE_WINDOW_OBJECT,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_RECTANGLE => dispatch_mode(
            MODE_RECTANGLE,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_FREEHAND => dispatch_mode(
            MODE_FREEHAND,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_FULL_SCREEN => dispatch_mode(
            MODE_FULL_SCREEN,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_SCROLLING => dispatch_mode(
            MODE_SCROLLING,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_FIXED_REGION => dispatch_mode(
            MODE_FIXED_REGION,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_MAGNIFIER => dispatch_mode(
            MODE_MAGNIFIER,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_PICKER => dispatch_mode(
            MODE_PICKER,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_CROSSHAIR => dispatch_mode(
            MODE_CROSSHAIR,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_RULER => dispatch_mode(
            MODE_RULER, settings, db_path, editor, shell_hwnd, panel, vis,
        ),
        CMD_FOCUS => dispatch_mode(
            MODE_FOCUS, settings, db_path, editor, shell_hwnd, panel, vis,
        ),
        CMD_REPEAT => dispatch_mode(
            MODE_REPEAT,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        CMD_OUTPUT => show_output_popup(popup_owner, settings, db_path),
        CMD_DELAY => show_delay_popup(popup_owner, settings, db_path),
        CMD_SETTINGS => dispatch_mode(
            MODE_SETTINGS,
            settings,
            db_path,
            editor,
            shell_hwnd,
            panel,
            vis,
        ),
        _ => {}
    }
}

/// Last capture mode for `BntRepeat`; 0 means nothing captured yet.
static LAST_MODE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// `BntOpenFile` / `TRAY` Open: choose an image and show it in the same
/// preview window a capture uses (spec 04 §7: open/save/copy all operate on
/// the editor's image). A decode error is visible, not silent.
fn open_file_in_editor(
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    let initial_dir = settings
        .last_save_as_path_w
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let Some(path) =
        crate::editor::filedialog::open_image(initial_dir.as_deref(), std::ptr::null_mut())
    else {
        return;
    };
    match crate::image::RgbaImage::load_image(&path) {
        Ok(img) => {
            println!("[open] {} ({}x{})", path.display(), img.width, img.height);
            open_preview_image(settings, img, editor, panel, vis);
        }
        Err(e) => {
            let text = crate::i18n::wide_nul(&format!(
                "{} {}:\n{e}",
                crate::i18n::t("err.open_file"),
                path.display()
            ));
            let caption = crate::i18n::wide_nul(crate::i18n::t("app.title"));
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    text.as_ptr(),
                    caption.as_ptr(),
                    MB_ICONERROR | MB_OK,
                );
            }
        }
    }
}

/// `TRAY` Reopen Last Discarded Image: restore the single-slot in-memory
/// discarded draft into Preview and clear the slot deterministically.
fn reopen_discarded_image(
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    if let Some(img) = super::take_discarded_image() {
        println!(
            "[recovery] reopening discarded {}x{} in Preview",
            img.width, img.height
        );
        open_preview_image(settings, img, editor, panel, vis);
    }
}

/// `TRAY` Open File -> Import from Clipboard / hotkey slot 12.
fn import_from_clipboard(
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    match crate::editor::clipboard::get_image() {
        Some(clip) => match crate::image::RgbaImage::from_raw(clip.width, clip.height, clip.rgba) {
            Some(img) => {
                println!("[clipboard] imported {}x{}", img.width, img.height);
                open_preview_image(settings, img, editor, panel, vis);
            }
            None => {
                show_messagebox(crate::i18n::t("err.clipboard_format"), MB_ICONERROR);
            }
        },
        None => {
            show_messagebox(crate::i18n::t("err.clipboard_empty"), MB_ICONWARNING);
        }
    }
}

/// Query the Windows directory via a `GetWindowsDirectoryW`-compatible closure,
/// retrying once if the initial buffer is too small.
pub(super) fn windows_directory_with<F>(mut query: F) -> Option<PathBuf>
where
    F: FnMut(&mut [u16]) -> u32,
{
    const INITIAL_LEN: usize = 260;
    let mut buf = vec![0u16; INITIAL_LEN];
    let mut len = query(&mut buf);
    if len == 0 {
        return None;
    }
    if len as usize >= buf.len() {
        buf.resize(len as usize, 0);
        len = query(&mut buf);
        if len == 0 || len as usize >= buf.len() {
            return None;
        }
    }
    let slice = &buf[..len as usize];
    if slice.is_empty() || slice.contains(&0) {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(slice)))
}

/// Validate that `dir` is an absolute local Windows directory without
/// traversal components or NUL bytes, and return `<dir>\explorer.exe`.
fn validate_windows_root(dir: &Path) -> Option<PathBuf> {
    use std::path::Component;

    let raw = dir.as_os_str();
    if raw.is_empty() {
        return None;
    }
    if let Some(s) = raw.to_str() {
        if s.trim().is_empty() || s.contains('\0') {
            return None;
        }
    }
    if !dir.is_absolute() {
        return None;
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let has_local_disk_prefix = dir.components().next().is_some_and(|c| {
            matches!(
                c,
                Component::Prefix(p)
                    if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            )
        });
        if !has_local_disk_prefix {
            return None;
        }
    }
    if dir
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return None;
    }
    Some(dir.join("explorer.exe"))
}

/// Validate a resolved Windows directory and return the absolute path to
/// `explorer.exe` inside it if it exists as a regular file.
pub(super) fn explorer_path_from_windows_dir(windows_dir: &Path) -> Option<PathBuf> {
    let candidate = validate_windows_root(windows_dir)?;
    if candidate.is_absolute() && candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

/// Resolve the controlled absolute path to `explorer.exe`, preferring the
/// Win32 `GetWindowsDirectoryW` result and falling back to `%SystemRoot%`.
pub(super) fn resolve_explorer_path_from(
    windows_dir: Option<&Path>,
    system_root_env: Option<&str>,
) -> Option<PathBuf> {
    if let Some(dir) = windows_dir {
        if let Some(path) = validate_windows_root(dir) {
            return Some(path);
        }
    }
    if let Some(root) = system_root_env {
        let trimmed = root.trim();
        if !trimmed.is_empty() {
            if let Some(path) = validate_windows_root(Path::new(trimmed)) {
                return Some(path);
            }
        }
    }
    None
}

/// Resolve `explorer.exe` to an existing absolute system path on this machine,
/// preferring `GetWindowsDirectoryW` and falling back to `%SystemRoot%`.
pub(super) fn explorer_exe_path() -> Option<PathBuf> {
    let win_dir = windows_directory_with(|buf| unsafe {
        GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32)
    });
    if let Some(path) = win_dir.as_deref().and_then(explorer_path_from_windows_dir) {
        return Some(path);
    }
    let env_root = std::env::var("SystemRoot").ok();
    let candidate = resolve_explorer_path_from(None, env_root.as_deref())?;
    if candidate.is_absolute() && candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

/// Resolve the trusted `%SystemRoot%\explorer.exe` path so `Command::new`
/// never searches the application directory or `PATH` (CWE-427).
pub(super) fn resolve_explorer_path() -> Option<PathBuf> {
    explorer_exe_path()
}

/// Spawn Windows Explorer using its controlled absolute system path.
fn spawn_explorer_with_arg(arg: impl AsRef<OsStr>) {
    let Some(explorer_path) = resolve_explorer_path() else {
        eprintln!(
            "[shell] failed to resolve system path for explorer.exe; refusing unqualified launch"
        );
        show_messagebox(crate::i18n::t("err.explorer_not_found"), MB_ICONWARNING);
        return;
    };
    let _ = std::process::Command::new(&explorer_path).arg(arg).spawn();
}

/// `TRAY` Open Last File Location: reveal the most recently saved file in
/// Explorer, or open the configured auto-save folder.
pub(super) fn open_last_saved_location(settings: &ProgramSettings) {
    let saved_file = LAST_SAVED_PATH
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .or_else(|| {
            settings
                .lastest_file_name_w
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        });
    if let Some(path) = saved_file {
        if path.is_file() {
            let arg = format!("/select,{}", path.display());
            spawn_explorer_with_arg(arg);
            return;
        }
        if path.is_dir() {
            spawn_explorer_with_arg(&path);
            return;
        }
    }
    if let Some(dir) = settings
        .last_save_as_path_w
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
    {
        if dir.is_dir() {
            spawn_explorer_with_arg(&dir);
            return;
        }
    }
    show_messagebox(
        crate::i18n::t("err.open_last_location_empty"),
        MB_ICONWARNING,
    );
}

/// Advance the visibility state after a headless active-window capture.
///
/// `accepted` mirrors the overlay accept (`Some` result) vs the failure /
/// no-foreground path (`None`). Split out so the success-vs-cancel state
/// mapping is unit-testable without a real foreground window.
pub(super) fn plan_capture_outcome(vis: &mut VisState, accepted: bool) -> Vec<Action> {
    let raw = if accepted {
        vis.plan(WinEvent::CaptureAccepted)
    } else {
        vis.plan(WinEvent::CaptureCancelled)
    };
    // Translate `Restore` snapshot actions into concrete Show/Hide for the
    // execution layer; the accepted path has no restore actions.
    vis.resolve(&raw)
}

fn capture_active_window(
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
    vis: &mut VisState,
) {
    // Rule 1: step the panel, preview and Draw aside before the overlay asks
    // the OS who is foreground.
    apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
    if !wait_capture_delay(settings, db_path) {
        apply_actions(&plan_capture_outcome(vis, false), panel, editor);
        return;
    }
    // Let focus return to the window the user was working in before asking
    // the OS who is foreground.
    std::thread::sleep(Duration::from_millis(120));
    unsafe {
        let hwnd = windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        if hwnd.is_null() {
            eprintln!("[active] no foreground window");
            show_messagebox(
                crate::i18n::t("err.active_window_no_foreground"),
                MB_ICONERROR,
            );
            apply_actions(&plan_capture_outcome(vis, false), panel, editor);
            return;
        }
        let mut rc = RECT::default();
        GetWindowRect(hwnd, &mut rc);
        let pt = POINT {
            x: (rc.left + rc.right) / 2,
            y: (rc.top + rc.bottom) / 2,
        };
        match crate::capture::run_window_headless(settings, pt, hwnd) {
            Some(r) => {
                println!(
                    "[capture] active window {}x{} at ({},{})",
                    r.width, r.height, r.left, r.top
                );
                let _ = plan_capture_outcome(vis, true);
                route_capture_output(settings, db_path, &r, editor, shell_hwnd, panel, vis);
            }
            None => {
                eprintln!("[active] capture failed");
                let err = crate::capture::take_capture_failure()
                    .unwrap_or_else(|| "headless window capture returned no image".into());
                show_messagebox(
                    &crate::i18n::t("err.active_window_failed").replace("{err}", &err),
                    MB_ICONERROR,
                );
                apply_actions(&plan_capture_outcome(vis, false), panel, editor);
            }
        }
    }
}

/// Shared accept / cancel / failure handling for the capture overlays.
///
/// A `None` result means either the user cancelled (Esc / right-click) or the
/// overlay could not start (freeze / DIB / DC / window / foreground failure).
/// The overlay records the latter in the capture-failure channel; when it is
/// present we show a visible error instead of silently treating the failure
/// as a cancel.
fn handle_capture_result(
    mode: i32,
    result: Option<crate::capture::overlay::CaptureResult>,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
    vis: &mut VisState,
) {
    match result {
        Some(r) => {
            println!(
                "[capture] accepted {}x{} at ({},{})",
                r.width, r.height, r.left, r.top
            );
            vis.plan(WinEvent::CaptureAccepted);
            route_capture_output(settings, db_path, &r, editor, shell_hwnd, panel, vis);
        }
        None => match crate::capture::take_capture_failure() {
            Some(err) => {
                eprintln!(
                    "[capture] mode {mode} ({}) failed: {err}",
                    crate::i18n::tr(crate::i18n::Lang::EnUs, mode_key(mode))
                );
                let body = crate::i18n::t("err.capture_start_failed")
                    .replace("{mode}", mode_label(mode))
                    .replace("{err}", &err);
                show_messagebox(&body, MB_ICONERROR);
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
            }
            None => {
                println!("[capture] cancelled");
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
            }
        },
    }
}

// ---------------------------------------------------------------------------
// Settings dialog integration
// ---------------------------------------------------------------------------

fn run_settings_dialog(
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
) {
    if crate::settings_dialog::show(settings) {
        persist_settings(db_path, settings, "settings dialog");
        sync_atomics_from_settings(settings);
        crate::i18n::set_current(settings.language());
        let sink = WinTraySink { hwnd: shell_hwnd };
        apply_icon_size_change(panel, editor, &sink, settings.icon_size());
        reload_hotkeys(shell_hwnd, settings);
    }
}

pub(crate) fn dispatch_mode(
    mode: i32,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
    editor: &Option<EditorHandle>,
    shell_hwnd: HWND,
    panel: HWND,
    vis: &mut VisState,
) {
    if matches!(
        mode,
        MODE_ACTIVE_WINDOW
            | MODE_WINDOW_OBJECT
            | MODE_RECTANGLE
            | MODE_FREEHAND
            | MODE_FULL_SCREEN
            | MODE_SCROLLING
            | MODE_FIXED_REGION
    ) {
        LAST_MODE.store(mode, Ordering::Relaxed);
    }
    match mode {
        MODE_ACTIVE_WINDOW => {
            println!("[hotkey] active window (mode 1)");
            capture_active_window(settings, db_path, editor, shell_hwnd, panel, vis);
        }
        MODE_WINDOW_OBJECT => {
            println!("[hotkey] window/object capture (mode 2)");
            if std::env::var_os("FSC_RS_TRACE").is_some() {
                crate::capture::probe_environment();
            }
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::run_window(settings);
            handle_capture_result(
                MODE_WINDOW_OBJECT,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_RECTANGLE => {
            println!("[hotkey] rectangle capture (mode 3)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::run(settings);
            handle_capture_result(
                MODE_RECTANGLE,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_FREEHAND => {
            println!("[hotkey] freehand capture (mode 4)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::freehand::run(settings);
            handle_capture_result(
                MODE_FREEHAND,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_FULL_SCREEN => {
            println!("[hotkey] full screen (mode 5)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::run_full_screen(settings);
            handle_capture_result(
                MODE_FULL_SCREEN,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_SCROLLING => {
            println!("[hotkey] scrolling capture (mode 6)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::run_scrolling(settings);
            handle_capture_result(
                MODE_SCROLLING,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_MAGNIFIER => {
            println!("[hotkey] screen magnifier (mode 7)");
            crate::capture::magnifier::run(settings);
        }
        MODE_PICKER => {
            println!("[hotkey] color picker (mode 8)");
            crate::capture::color_picker::run(settings);
        }
        MODE_RULER => {
            println!("[hotkey] screen ruler (mode 9)");
            crate::capture::ruler::run(settings);
        }
        MODE_FIXED_REGION => {
            println!("[hotkey] fixed-size region (mode 10)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            if !wait_capture_delay(settings, db_path) {
                let raw = vis.plan(WinEvent::CaptureCancelled);
                apply_actions(&vis.resolve(&raw), panel, editor);
                return;
            }
            let res = crate::capture::fixed_region::run(settings);
            handle_capture_result(
                MODE_FIXED_REGION,
                res,
                settings,
                db_path,
                editor,
                shell_hwnd,
                panel,
                vis,
            );
        }
        MODE_REPEAT => {
            let last = LAST_MODE.load(Ordering::Relaxed);
            if last != 0 && last != MODE_REPEAT {
                dispatch_mode(last, settings, db_path, editor, shell_hwnd, panel, vis);
            }
        }
        MODE_PASTE_CLIPBOARD => {
            println!("[hotkey] paste from clipboard (mode 12)");
            import_from_clipboard(settings, editor, panel, vis);
        }
        MODE_CROSSHAIR => {
            println!("[hotkey] screen crosshair (mode 13)");
            crate::capture::crosshair::run(settings);
        }
        MODE_SETTINGS => {
            println!("[hotkey] settings dialog (mode 14)");
            run_settings_dialog(settings, db_path, editor, shell_hwnd, panel);
        }
        MODE_FOCUS => {
            println!("[hotkey] screen focus (mode 15)");
            crate::capture::focus::run(settings);
        }
        0 => println!("[hotkey] slot registered but no handler wired yet"),
        m => println!("[hotkey] mode {m} -- not implemented"),
    }
}

/// Translate the state machine's action set into Win32 / channel calls.
///
/// The panel HWND is owned here; the preview HWND and the Draw page are
/// reached through their existing handles. Missing handles are skipped rather
/// than panicked, matching the existing null-HWND guards elsewhere.
pub(super) fn apply_actions(actions: &[Action], panel: HWND, editor: &Option<EditorHandle>) {
    let preview_hwnd = crate::preview::hwnd();
    for action in actions {
        unsafe {
            match *action {
                Action::Show(Role::Panel) => {
                    if !panel.is_null() {
                        ShowWindow(panel, SW_SHOW);
                    }
                }
                Action::Hide(Role::Panel) => {
                    if !panel.is_null() {
                        ShowWindow(panel, SW_HIDE);
                    }
                }
                Action::Foreground(Role::Panel) => {
                    if !panel.is_null() {
                        force_foreground(panel);
                    }
                }
                Action::Show(Role::Preview) => {
                    if let Some(h) = preview_hwnd {
                        ShowWindow(h, SW_SHOW);
                    }
                }
                Action::Hide(Role::Preview) => {
                    if let Some(h) = preview_hwnd {
                        ShowWindow(h, SW_HIDE);
                    }
                }
                Action::Foreground(Role::Preview) => {
                    if let Some(h) = preview_hwnd {
                        force_foreground(h);
                    }
                }
                Action::Show(Role::Draw) | Action::Foreground(Role::Draw) => {
                    if let Some(e) = editor {
                        e.raise();
                    }
                }
                Action::Hide(Role::Draw) => {
                    if let Some(e) = editor {
                        e.close();
                    }
                }
                Action::Restore(_) => {
                    // Resolved to Show/Hide by `VisState::resolve` before this
                    // layer runs; an unresolved restore here is a wiring bug, so
                    // log and skip rather than guess a visibility.
                    eprintln!(
                        "[shell] unresolved Restore action reached the execution layer; skipping"
                    );
                }
            }
        }
    }
}
