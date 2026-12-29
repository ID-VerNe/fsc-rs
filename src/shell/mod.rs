//! Main-panel skeleton: tray icon + global hotkey registration.
//!
//! Mirrors `TMainPanel` (spec 04): the panel window never takes focus
//! (`WS_EX_NOACTIVATE`, 0x7663e8:458), and a failed `RegisterHotKey` leaves
//! that slot unassigned instead of losing the action (spec 04 §1.6).
//!
//! Slot -> mode mapping is spec 04 §1.4 (verified against fsc.db bytes):
//!   slot 2 -> window/object capture   slot 3 -> rectangle capture
//!   slot 6 -> scrolling-window capture
//! All 15 slots are read from settings; nothing is hard-coded.

use std::mem;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExA, DefWindowProcA, DestroyWindow, DispatchMessageA, GetMessageA, MessageBoxW,
    PostMessageW, RegisterClassExA, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    MB_ICONERROR, MB_ICONWARNING, MB_OK, SW_HIDE, SW_SHOW, WM_DESTROY, WM_HOTKEY,
    WM_SYSCOLORCHANGE, WM_TIMER, WNDCLASSEXA, WS_EX_NOACTIVATE, WS_POPUP,
};

use crate::config::{IconSize, ProgramSettings, SingleKeyShortcutMode};
use crate::editor::host::EditorHandle;
use crate::updater::{self, CheckTrigger, UpdateService, UpdateState};
use crate::winvis::VisState;

mod countdown;
mod dispatch;
mod hotkeys;
mod menu;
pub(crate) mod output;
#[cfg(test)]
mod tests;
mod tray;

#[cfg(test)]
pub use hotkeys::MODE_MAGNIFIER;
pub use hotkeys::{MODE_RECTANGLE, MODE_SCROLLING, MODE_WINDOW_OBJECT};
pub use tray::WM_USER_FSC_PANEL;

pub(crate) use dispatch::dispatch_mode;
pub(crate) use hotkeys::{combo_label, decode_slots, resolve_hotkey, HotkeyRegStatus, Slot};
#[cfg(test)]
pub(crate) use output::auto_save_extension;

use dispatch::run_panel_command;
use hotkeys::{
    build_conflict_report, mode_key, readiness_marker, register_hotkey_slots, HOTKEY_SLOTS,
};
use menu::{
    tray_menu, CaptureDest, TRAY_CHECK_UPDATE, TRAY_ICON_BASE, TRAY_INSTALL_UPDATE, TRAY_LANG_BASE,
};
use output::poll_direct_draw;
use tray::{
    add_tray, apply_icon_size_change, decode_tray_event, refresh_tray_tooltip,
    resolve_tray_menu_anchor, show_tray_balloon, tray_v4_active, TrayAction, WinTraySink,
    WM_USER_FSC_TRAY,
};

/// Whether the startup hotkey conflict dialog should be shown.
/// Defaults to `true` unless the user explicitly enabled suppression
/// (`not_show_hotkey_conflict == Some(true)`).
pub(super) fn should_show_startup_conflict_warning(not_show_hotkey_conflict: Option<bool>) -> bool {
    !not_show_hotkey_conflict.unwrap_or(false)
}

/// Visible non-blocking message box for a capture failure.
pub(super) fn show_messagebox(text: &str, icon: u32) {
    let caption = crate::i18n::wide_nul(crate::i18n::t("app.title"));
    let body = crate::i18n::wide_nul(text);
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body.as_ptr(),
            caption.as_ptr(),
            icon | MB_OK,
        );
    }
}

pub fn run(settings: ProgramSettings, db_path: std::path::PathBuf) -> Result<(), String> {
    // Spawn the Draw page *before* anything else. Its first egui frame costs
    // 205-260 ms on this machine (see src/editor/host.rs), and that cost has
    // to land somewhere: either here, while the user is still reaching for
    // the hotkey, or on the `D` press, where it would blow the 100 ms budget
    // by 2.5x. Starting it first is the entire reason the architecture is
    // shaped this way.
    let theme = crate::editor::host::Theme::from_settings(&settings);
    let editor = crate::editor::host::spawn_once(
        theme,
        settings.icon_size(),
        settings.single_key_shortcut_mode(),
    );
    match &editor {
        Some(_) => println!("[draw] page spawned, window built hidden"),
        None => eprintln!("[draw] page thread failed to start; D will not work"),
    }

    let class_name = b"FSCaptureSkeletonPanel\0";
    let hinstance = unsafe { GetModuleHandleA(std::ptr::null()) };

    let wc = WNDCLASSEXA {
        cbSize: mem::size_of::<WNDCLASSEXA>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    if unsafe { RegisterClassExA(&wc) } == 0 && unsafe { GetLastError() } != 1410 {
        return Err("RegisterClassExA failed".into());
    }

    // Zero-size popup, never activated. The tray icon is the user-facing
    // surface for now; the preview host window arrives in step 3.
    let hwnd = unsafe {
        CreateWindowExA(
            WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            c"FSCapture Skeleton".as_ptr().cast(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(), // hwndParent
            std::ptr::null_mut(), // hmenu
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExA failed".into());
    }

    // --- Register the 15 hotkey slots from settings -----------------------
    let slots = register_hotkey_slots(hwnd, &settings);
    if let Ok(mut guard) = HOTKEY_SLOTS.lock() {
        *guard = slots.clone();
    }

    // Conflict visibility: build the report, always log it to stderr.
    // `not_show_hotkey_conflict` defaults to False (show the warning dialog);
    // when it is True, startup alerts are suppressed per user preference. The
    // toolbar affordance for the slot survives later, so the action is not
    // lost.
    let failed: Vec<Slot> = slots.iter().filter(|s| !s.registered).cloned().collect();
    if !failed.is_empty() {
        let report = build_conflict_report(&failed);
        eprintln!("{report}");
        if should_show_startup_conflict_warning(settings.not_show_hotkey_conflict) {
            show_messagebox(&report, MB_ICONWARNING);
        }
    }

    let mut tray_guard = add_tray(hwnd, settings.icon_size());
    let panel = crate::main_panel::create(hwnd, settings.icon_size());
    if panel.is_null() {
        eprintln!("[panel] creation failed; tray and hotkeys remain usable");
    }

    let trace = std::env::var_os("FSC_RS_TRACE").is_some();
    // Readiness marker and slot table go to stderr: the e2e harnesses match
    // `skeleton running` in the stderr log (issue #9, NIT-4); stdout used to
    // leave every startup loop waiting the full 15 s deadline.
    eprintln!("{}", readiness_marker(slots.len()));
    for s in &slots {
        // Internal trace stays English by design (see `src/i18n/mod.rs` module docs).
        let mode = crate::i18n::tr(crate::i18n::Lang::EnUs, mode_key(s.mode));
        if s.registered {
            eprintln!(
                "  slot {:2}  combo={:<22} mode={}({}) registered=true",
                s.id,
                combo_label(s.mods, s.vk),
                s.mode,
                mode
            );
        } else {
            eprintln!(
                "  slot {:2}  combo={:<22} mode={}({}) registered=false last_error={}",
                s.id,
                combo_label(s.mods, s.vk),
                s.mode,
                mode,
                s.last_error
            );
        }
        if trace {
            eprintln!(
                "    [trace] slot {} mods={:#04x} vk={:#04x}",
                s.id, s.mods, s.vk
            );
        }
    }
    eprintln!("press Ctrl+C to exit");

    // Sync runtime atomics and shared settings snapshot from persisted settings (spec 04 §4.1 / §3.1).
    sync_atomics_from_settings(&settings);
    sync_shared_settings(&settings, Some(&db_path));
    if let Some(ref p) = settings.lastest_file_name_w {
        if !p.is_empty() {
            if let Ok(mut g) = LAST_SAVED_PATH.lock() {
                *g = Some(PathBuf::from(p));
            }
        }
    }

    // Install thread-local shell state so `shell::wnd_proc` handles WM_HOTKEY,
    // WM_USER_FSC_PANEL, WM_USER_FSC_TRAY, and DRAW_POLL_TIMER even while a
    // nested Preview message loop is running (enabling 2nd-capture new tabs).
    SHELL.with(|c| {
        *c.borrow_mut() = Some(ShellState {
            hwnd,
            panel,
            db_path,
            editor,
            settings,
            vis: VisState::new(),
            in_dispatch: false,
            direct_draw_active: false,
            exit_requested: false,
            preview_run_seq: 0,
            notified_update: None,
        });
    });

    // Auto-updater: check shortly after launch and every 6 hours in the
    // background; files download silently and verified installers wait for the
    // user's tray-menu confirmation (matching abdm-rs' default policy).
    if let Some(service) = updater::init_global_service() {
        spawn_update_scheduler(hwnd as usize, service);
    }

    // Message loop: DispatchMessageA routes all shell messages into `wnd_proc`.
    let mut msg = unsafe { mem::zeroed() };
    loop {
        let r = unsafe { GetMessageA(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break; // WM_QUIT (0) or error (-1)
        }
        if !crate::update_dialog::is_dialog_message(&msg) {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageA(&msg);
            }
        }
        if shell_exit_requested() {
            break;
        }
    }
    crate::update_dialog::close();
    crate::pin::close_all();
    crate::save_worker::drain_and_shutdown();
    drain_shell_save_events();
    SHELL.with(|c| {
        *c.borrow_mut() = None;
    });
    tray_guard.remove();
    unsafe {
        DestroyWindow(hwnd);
    }
    Ok(())
}

/// Timer id for polling direct-to-Draw completion in the shell message loop.
pub(super) const DRAW_POLL_TIMER: usize = 0x5101;
/// Custom window message posted by the background save worker when a shell
/// `AutoSave` or `File` save finishes.
pub(super) const WM_APP_SAVE_DONE: u32 = 0x8003;
/// Custom window message posted when a background update check/download finishes.
pub(super) const WM_APP_UPDATE_DONE: u32 = 0x8004;
/// Custom window message posted by a pinned window when the user selects
/// "Open in Preview".
const WM_APP_OPEN_IN_PREVIEW: u32 = 0x8005;
/// Custom window message posted when an update check or download emits live
/// progress (throttled in `UpdateService::check_at_with_progress`).
pub(super) const WM_APP_UPDATE_PROGRESS: u32 = 0x8006;

static PENDING_PREVIEW_IMAGES: Mutex<std::collections::VecDeque<crate::image::RgbaImage>> =
    Mutex::new(std::collections::VecDeque::new());

/// Open `image` in Preview from a modeless pinned window without re-entering
/// the pinned window's `wnd_proc`.
pub(crate) fn request_open_in_preview(image: crate::image::RgbaImage) {
    if crate::preview::is_open() {
        crate::preview::add_capture(image);
        return;
    }
    if let Ok(mut q) = PENDING_PREVIEW_IMAGES.lock() {
        q.push_back(image);
    }
    let shell_hwnd = SHELL.with(|c| c.borrow().as_ref().map(|st| st.hwnd));
    if let Some(hwnd) = shell_hwnd {
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_APP_OPEN_IN_PREVIEW, 0, 0);
            }
        }
    }
}

pub(super) struct ShellSaveEvent {
    pub(super) is_auto_save: bool,
    pub(super) chosen_serial: Option<u32>,
    pub(super) result: std::io::Result<PathBuf>,
}

static SHELL_SAVE_EVENTS: Mutex<std::collections::VecDeque<ShellSaveEvent>> =
    Mutex::new(std::collections::VecDeque::new());

pub(super) fn post_shell_save_event(hwnd_raw: usize, event: ShellSaveEvent) {
    if let Ok(mut q) = SHELL_SAVE_EVENTS.lock() {
        q.push_back(event);
    }
    if hwnd_raw != 0 {
        unsafe {
            PostMessageW(hwnd_raw as HWND, WM_APP_SAVE_DONE, 0, 0);
        }
    }
}

pub(super) fn drain_shell_save_events() {
    let events: Vec<ShellSaveEvent> = match SHELL_SAVE_EVENTS.lock() {
        Ok(mut q) => q.drain(..).collect(),
        Err(_) => return,
    };
    let mut errors: Vec<String> = Vec::new();
    if !events.is_empty() {
        SHELL.with(|c| {
            let mut b = c.borrow_mut();
            for ev in events {
                match ev.result {
                    Ok(path) => {
                        if ev.is_auto_save {
                            println!("[output] auto-saved to {}", path.display());
                        } else {
                            println!("[output] saved to {}", path.display());
                        }
                        if let Some(st) = b.as_mut() {
                            if let Some(serial) = ev.chosen_serial {
                                let cur = st.settings.auto_serial.unwrap_or(0);
                                st.settings.auto_serial = Some(serial.max(cur));
                            }
                            let db = st.db_path.clone();
                            record_last_saved_path(&path, &mut st.settings, Some(&db));
                        } else if let Ok(mut g) = LAST_SAVED_PATH.lock() {
                            *g = Some(path);
                        }
                    }
                    Err(e) => {
                        if ev.is_auto_save {
                            eprintln!("[output] auto-save failed: {e}");
                        } else {
                            eprintln!("[output] save failed: {e}");
                        }
                        errors.push(format!("{}\n{e}", crate::i18n::t("err.save")));
                    }
                }
            }
        });
    }
    for msg in errors {
        show_messagebox(&msg, MB_ICONERROR);
    }
}

pub(super) static CAPTURE_DEST: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
pub(super) static DELAY_SECS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
pub(super) static INCLUDE_CURSOR: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
pub(super) static LAST_SAVED_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
static SHARED_SETTINGS: std::sync::OnceLock<Mutex<ProgramSettings>> = std::sync::OnceLock::new();
static SHARED_DB_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

fn shared_settings_lock() -> &'static Mutex<ProgramSettings> {
    SHARED_SETTINGS.get_or_init(|| Mutex::new(ProgramSettings::default()))
}

fn sync_shared_settings(settings: &ProgramSettings, db_path: Option<&Path>) {
    if let Ok(mut g) = shared_settings_lock().lock() {
        *g = settings.clone();
    }
    if let Some(p) = db_path {
        if let Ok(mut g) = SHARED_DB_PATH.lock() {
            *g = Some(p.to_path_buf());
        }
    }
}

/// Snapshot the latest `ProgramSettings` safely from any thread (Shell, Preview, or Draw).
pub(crate) fn current_settings_snapshot() -> ProgramSettings {
    if let Some(s) = SHELL.with(|c| {
        c.try_borrow()
            .ok()
            .and_then(|slot| slot.as_ref().map(|st| st.settings.clone()))
    }) {
        return s;
    }
    shared_settings_lock()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

pub(super) fn sync_atomics_from_settings(settings: &ProgramSettings) {
    let dest = CaptureDest::from_setting(settings.capture_destination);
    CAPTURE_DEST.store(dest.as_setting() as i32, Ordering::Relaxed);
    let delay = settings.delay_before_capture.unwrap_or(0).clamp(0, 9) as i32;
    DELAY_SECS.store(delay, Ordering::Relaxed);
    INCLUDE_CURSOR.store(
        settings.display_mouse_cursor.unwrap_or(false),
        Ordering::Relaxed,
    );
}

pub(super) fn persist_settings(db_path: Option<&Path>, settings: &ProgramSettings, label: &str) {
    sync_shared_settings(settings, db_path);
    if let Some(path) = db_path {
        if let Err(e) = crate::config::save(path, settings) {
            eprintln!("[settings] {label} not persisted: {e}");
        }
    }
}

/// Update and persist `SingleKeyShortcutMode` when toggled from the preview `&View` menu.
pub(crate) fn persist_single_key_shortcut_mode(mode: SingleKeyShortcutMode) {
    SHELL.with(|c| {
        if let Ok(mut slot) = c.try_borrow_mut() {
            if let Some(st) = slot.as_mut() {
                st.settings.single_key_shortcut_mode = Some(mode.as_i8());
                persist_settings(Some(&st.db_path), &st.settings, "single-key shortcuts");
                if let Some(ed) = &st.editor {
                    ed.set_single_key_shortcut_mode(mode);
                }
            }
        }
    });
}

pub(super) fn record_last_saved_path(
    path: &Path,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
) {
    if let Ok(mut g) = LAST_SAVED_PATH.lock() {
        *g = Some(path.to_path_buf());
    }
    settings.lastest_file_name_w = Some(path.to_string_lossy().into_owned());
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            settings.last_save_as_path_w = Some(parent.to_string_lossy().into_owned());
        }
    }
    persist_settings(db_path, settings, "last save path");
}

/// Record a completed save path from Preview or Draw into shared `LAST_SAVED_PATH`
/// and persist `lastest_file_name_w` / `last_save_as_path_w` safely across threads.
pub(crate) fn record_last_saved_path_from_ui(path: &Path) {
    let handled_on_shell = SHELL.with(|c| {
        if let Ok(mut slot) = c.try_borrow_mut() {
            if let Some(st) = slot.as_mut() {
                let db = st.db_path.clone();
                record_last_saved_path(path, &mut st.settings, Some(&db));
                return true;
            }
        }
        false
    });
    if handled_on_shell {
        return;
    }
    if let Ok(mut g) = LAST_SAVED_PATH.lock() {
        *g = Some(path.to_path_buf());
    }
    let db_path = SHARED_DB_PATH.lock().ok().and_then(|g| g.clone());
    if let Ok(mut s) = shared_settings_lock().lock() {
        s.lastest_file_name_w = Some(path.to_string_lossy().into_owned());
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                s.last_save_as_path_w = Some(parent.to_string_lossy().into_owned());
            }
        }
        if let Some(ref db) = db_path {
            if let Err(e) = crate::config::save(db, &s) {
                eprintln!("[settings] last save path not persisted: {e}");
            }
        }
    }
}

struct ShellState {
    hwnd: HWND,
    panel: HWND,
    db_path: PathBuf,
    editor: Option<EditorHandle>,
    settings: ProgramSettings,
    vis: VisState,
    in_dispatch: bool,
    direct_draw_active: bool,
    exit_requested: bool,
    preview_run_seq: u64,
    notified_update: Option<String>,
}

thread_local! {
    static SHELL: std::cell::RefCell<Option<ShellState>> = const { std::cell::RefCell::new(None) };
}

fn shell_exit_requested() -> bool {
    SHELL.with(|c| {
        c.borrow()
            .as_ref()
            .map(|s| s.exit_requested)
            .unwrap_or(false)
    })
}

fn request_shell_exit() {
    SHELL.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.exit_requested = true;
        }
    });
    crate::update_dialog::close();
    crate::pin::close_all();
    if let Some(prev_hwnd) = crate::preview::hwnd() {
        unsafe {
            DestroyWindow(prev_hwnd);
        }
    }
    crate::save_worker::drain_and_shutdown();
    drain_shell_save_events();
}

struct DispatchGuard;

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        SHELL.with(|c| {
            if let Some(st) = c.borrow_mut().as_mut() {
                st.in_dispatch = false;
            }
        });
    }
}

pub(super) fn set_direct_draw_active(active: bool) {
    SHELL.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.direct_draw_active = active;
        }
    });
}

fn is_direct_draw_active() -> bool {
    SHELL.with(|c| {
        c.borrow()
            .as_ref()
            .map(|s| s.direct_draw_active)
            .unwrap_or(false)
    })
}

pub(super) fn release_dispatch_for_preview(settings: &ProgramSettings, vis: VisState) {
    SHELL.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.settings = settings.clone();
            st.vis = vis;
            st.in_dispatch = false;
            st.preview_run_seq = st.preview_run_seq.wrapping_add(1);
        }
    });
}

pub(super) fn reacquire_dispatch_after_preview(vis: &mut VisState) {
    SHELL.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.in_dispatch = true;
            *vis = st.vis;
        }
    });
}

/// Background update scheduler: delayed startup check, single download retry,
/// and periodic checks. UI work happens back on the window thread after
/// `WM_APP_UPDATE_DONE` is posted.
fn spawn_update_scheduler(hwnd_raw: usize, service: Arc<UpdateService>) {
    let spawned = thread::Builder::new()
        .name("fsc-updater".into())
        .spawn(move || {
            let startup_at =
                Instant::now() + Duration::from_secs(updater::STARTUP_CHECK_DELAY_SECS);
            let mut startup_done = false;
            loop {
                thread::sleep(Duration::from_millis(500));
                if service.is_busy() {
                    continue;
                }
                let trigger = if !startup_done && Instant::now() >= startup_at {
                    startup_done = true;
                    CheckTrigger::Startup
                } else {
                    let now = updater::unix_now();
                    if service.take_due_retry(now).is_some() {
                        CheckTrigger::Retry
                    } else if service.periodic_check_due(now) {
                        CheckTrigger::Scheduled
                    } else {
                        continue;
                    }
                };
                if service
                    .check_with_progress(trigger, true, |_| unsafe {
                        PostMessageW(hwnd_raw as HWND, WM_APP_UPDATE_PROGRESS, 0, 0);
                    })
                    .is_some()
                {
                    unsafe {
                        PostMessageW(hwnd_raw as HWND, WM_APP_UPDATE_DONE, trigger.as_usize(), 0);
                    }
                }
            }
        });
    if let Err(err) = spawned {
        eprintln!("[updater] failed to start scheduler thread: {err}");
    }
}

fn format_template(key: &str, values: &[(&str, &str)]) -> String {
    let mut text = crate::i18n::t(key).to_string();
    for (placeholder, value) in values {
        text = text.replace(placeholder, value);
    }
    text
}

fn start_manual_update_check(hwnd: HWND) {
    let Some(service) = updater::global_service() else {
        let state = UpdateState::Failed(updater::UpdateError::service_unavailable(crate::i18n::t(
            "update.err.service_unavailable",
        )));
        crate::update_dialog::open_or_focus(&state);
        return;
    };
    if service.is_busy() {
        let state = service.current_state();
        crate::update_dialog::open_or_focus(&state);
        return;
    }
    crate::update_dialog::open_or_focus(&UpdateState::Checking);
    let hwnd_raw = hwnd as usize;
    let worker = Arc::clone(&service);
    let spawned = thread::Builder::new()
        .name("fsc-updater-check".into())
        .spawn(move || {
            if worker
                .check_with_progress(CheckTrigger::Manual, true, |_| unsafe {
                    PostMessageW(hwnd_raw as HWND, WM_APP_UPDATE_PROGRESS, 0, 0);
                })
                .is_some()
            {
                unsafe {
                    PostMessageW(
                        hwnd_raw as HWND,
                        WM_APP_UPDATE_DONE,
                        CheckTrigger::Manual.as_usize(),
                        0,
                    );
                }
            }
        });
    if let Err(err) = spawned {
        eprintln!("[updater] failed to start manual check thread: {err}");
        let state = UpdateState::Failed(updater::UpdateError::service_unavailable(format!(
            "failed to start manual check thread: {err}"
        )));
        crate::update_dialog::open_or_focus(&state);
    }
}

fn open_update_dialog_for_current_state() {
    let state = updater::current_state();
    crate::update_dialog::open_or_focus(&state);
}

/// Invoked from the modeless update dialog's Retry button.
pub(crate) fn retry_manual_update_from_dialog() {
    let hwnd = SHELL.with(|c| c.borrow().as_ref().map(|st| st.hwnd));
    if let Some(hwnd) = hwnd {
        start_manual_update_check(hwnd);
    }
}

/// Invoked from the modeless update dialog's Install and Restart button.
pub(crate) fn install_ready_update_from_dialog() {
    let hwnd = SHELL.with(|c| c.borrow().as_ref().map(|st| st.hwnd));
    if let Some(hwnd) = hwnd {
        install_ready_update(hwnd);
    }
}

/// Launches the staged installer and exits the app so files can be replaced.
/// Checks any open Preview window for unsaved edits first; if the user cancels
/// closing Preview, the install is aborted and the staged installer stays ready.
fn install_ready_update(_hwnd: HWND) -> bool {
    let Some(service) = updater::global_service() else {
        let state = UpdateState::Failed(updater::UpdateError::service_unavailable(crate::i18n::t(
            "update.err.service_unavailable",
        )));
        crate::update_dialog::open_or_focus(&state);
        return false;
    };
    let Some((_info, installer)) = service.ready_installer() else {
        return false;
    };
    if !crate::preview::try_close_for_exit() {
        return false;
    }
    match updater::launch_installer(&installer) {
        Ok(()) => {
            crate::update_dialog::close();
            request_shell_exit();
            true
        }
        Err(err) => {
            let state =
                UpdateState::Failed(updater::UpdateError::installer_launch(format!("{err:#}")));
            crate::update_dialog::open_or_focus(&state);
            false
        }
    }
}

fn handle_update_done(hwnd: HWND, trigger: CheckTrigger) {
    let Some(service) = updater::global_service() else {
        return;
    };
    let state = service.current_state();
    if trigger == CheckTrigger::Manual {
        if let UpdateState::Ready { ref info, .. } = state {
            SHELL.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.notified_update = Some(info.version.clone());
                }
            });
        }
        crate::update_dialog::open_or_focus(&state);
        return;
    }

    crate::update_dialog::sync_state(&state);
    if let UpdateState::Ready { info, .. } = state {
        let should_notify = SHELL.with(|c| {
            let mut b = c.borrow_mut();
            let Some(st) = b.as_mut() else {
                return true;
            };
            if st.notified_update.as_deref() == Some(info.version.as_str()) {
                false
            } else {
                st.notified_update = Some(info.version.clone());
                true
            }
        });
        if should_notify {
            let title = crate::i18n::t("update.balloon_title");
            let body = format_template(
                "update.balloon_body",
                &[("{version}", info.version.as_str())],
            );
            show_tray_balloon(hwnd, title, &body);
        }
    }
}

fn handle_shell_message(msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    match msg {
        WM_APP_SAVE_DONE => {
            drain_shell_save_events();
            true
        }
        WM_APP_UPDATE_PROGRESS => {
            if let Some(service) = updater::global_service() {
                crate::update_dialog::sync_state(&service.current_state());
            }
            true
        }
        WM_APP_UPDATE_DONE => {
            let hwnd = SHELL.with(|c| c.borrow().as_ref().map(|st| st.hwnd));
            if let Some(hwnd) = hwnd {
                handle_update_done(hwnd, CheckTrigger::from_usize(wp));
            }
            true
        }
        WM_APP_OPEN_IN_PREVIEW => {
            let images: Vec<crate::image::RgbaImage> = match PENDING_PREVIEW_IMAGES.lock() {
                Ok(mut q) => q.drain(..).collect(),
                Err(_) => Vec::new(),
            };
            for image in images {
                if crate::preview::is_open() {
                    crate::preview::add_capture(image);
                    continue;
                }
                let snapshot = SHELL.with(|c| {
                    let mut b = c.borrow_mut();
                    let st = b.as_mut()?;
                    if st.in_dispatch {
                        return None;
                    }
                    st.in_dispatch = true;
                    Some((
                        st.panel,
                        st.editor.clone(),
                        st.settings.clone(),
                        st.vis,
                        st.preview_run_seq,
                    ))
                });
                let Some((panel, editor, settings, mut vis, seq_before)) = snapshot else {
                    continue;
                };
                let _guard = DispatchGuard;
                output::open_preview_image(&settings, image, &editor, panel, &mut vis);
                SHELL.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        if st.preview_run_seq == seq_before {
                            st.settings = settings;
                        }
                        st.vis = vis;
                    }
                });
            }
            true
        }
        WM_TIMER if wp == DRAW_POLL_TIMER => {
            let snapshot = SHELL.with(|c| {
                let mut b = c.borrow_mut();
                let st = b.as_mut()?;
                if st.in_dispatch {
                    return None;
                }
                st.in_dispatch = true;
                Some((
                    st.hwnd,
                    st.panel,
                    st.settings.clone(),
                    st.editor.clone(),
                    st.vis,
                ))
            });
            let Some((hwnd, panel, settings, editor, mut vis)) = snapshot else {
                return true;
            };
            let _guard = DispatchGuard;
            poll_direct_draw(hwnd, &settings, &editor, panel, &mut vis);
            SHELL.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.vis = vis;
                }
            });
            true
        }
        WM_HOTKEY => {
            let id = wp as i32;
            let trace = std::env::var_os("FSC_RS_TRACE").is_some();
            let matched = HOTKEY_SLOTS
                .lock()
                .ok()
                .and_then(|s| resolve_hotkey(&s, id).cloned());
            if trace {
                match &matched {
                    Some(s) => eprintln!(
                        "[trace] WM_HOTKEY id={} mode={} registered={}",
                        id, s.mode, s.registered
                    ),
                    None => eprintln!("[trace] WM_HOTKEY id={} no matching slot", id),
                }
            }
            let Some(s) = matched else {
                return true;
            };
            if !s.registered {
                return true;
            }
            let snapshot = SHELL.with(|c| {
                let mut b = c.borrow_mut();
                let st = b.as_mut()?;
                if st.in_dispatch {
                    return None;
                }
                st.in_dispatch = true;
                Some((
                    st.hwnd,
                    st.panel,
                    st.db_path.clone(),
                    st.editor.clone(),
                    st.settings.clone(),
                    st.vis,
                    st.preview_run_seq,
                ))
            });
            let Some((hwnd, panel, db_path, editor, mut settings, mut vis, seq_before)) = snapshot
            else {
                return true;
            };
            let _guard = DispatchGuard;
            dispatch_mode(
                s.mode,
                &mut settings,
                Some(&db_path),
                &editor,
                hwnd,
                panel,
                &mut vis,
            );
            SHELL.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    if st.preview_run_seq == seq_before {
                        st.settings = settings;
                    }
                    st.vis = vis;
                }
            });
            true
        }
        WM_USER_FSC_TRAY => {
            match decode_tray_event(wp, lp, tray_v4_active()) {
                Some(TrayAction::Activate) => {
                    // Left click / double click / NIN_SELECT / NIN_KEYSELECT
                    // restores and focuses the capture panel.
                    let panel = SHELL.with(|c| c.borrow().as_ref().map(|s| s.panel));
                    if let Some(panel) = panel {
                        crate::main_panel::reveal_and_focus(panel);
                    }
                }
                Some(TrayAction::BalloonClick) => {
                    open_update_dialog_for_current_state();
                }
                Some(TrayAction::ContextMenu { anchor }) => {
                    let snapshot = SHELL.with(|c| {
                        let mut b = c.borrow_mut();
                        let st = b.as_mut()?;
                        if st.in_dispatch {
                            return None;
                        }
                        st.in_dispatch = true;
                        Some((
                            st.hwnd,
                            st.panel,
                            st.db_path.clone(),
                            st.editor.clone(),
                            st.settings.clone(),
                            st.vis,
                        ))
                    });
                    let Some((hwnd, panel, db_path, editor, mut settings, mut vis)) = snapshot
                    else {
                        return true;
                    };
                    let _guard = DispatchGuard;
                    let sink = WinTraySink { hwnd };
                    let menu_anchor = resolve_tray_menu_anchor(hwnd, anchor);
                    if let Some(cmd) = tray_menu(hwnd, panel, &mut settings, &db_path, menu_anchor)
                    {
                        if cmd == crate::main_panel::CMD_EXIT {
                            request_shell_exit();
                            return true;
                        }
                        if cmd as usize == TRAY_CHECK_UPDATE {
                            start_manual_update_check(hwnd);
                            return true;
                        }
                        if cmd as usize == TRAY_INSTALL_UPDATE {
                            open_update_dialog_for_current_state();
                            return true;
                        }
                        if let Some(tier) = IconSize::ALL
                            .iter()
                            .find(|t| TRAY_ICON_BASE + t.as_i8() as usize == cmd as usize)
                        {
                            settings.icon_size = Some(tier.as_i8());
                            persist_settings(Some(&db_path), &settings, "icon size");
                            apply_icon_size_change(panel, &editor, &sink, *tier);
                        } else {
                            let lang_idx = (cmd as usize).wrapping_sub(TRAY_LANG_BASE);
                            if (1..=2).contains(&lang_idx) {
                                if let Some(lang) = crate::i18n::Lang::from_i8(lang_idx as i8) {
                                    crate::i18n::set_current(lang);
                                    settings.language_no = Some(lang.as_i8());
                                    persist_settings(Some(&db_path), &settings, "language");
                                    refresh_tray_tooltip(hwnd);
                                    crate::update_dialog::sync_state(&updater::current_state());
                                }
                            } else {
                                run_panel_command(
                                    cmd,
                                    &mut settings,
                                    Some(&db_path),
                                    &editor,
                                    hwnd,
                                    panel,
                                    &mut vis,
                                );
                            }
                        }
                    }
                    SHELL.with(|c| {
                        if let Some(st) = c.borrow_mut().as_mut() {
                            st.settings = settings;
                            st.vis = vis;
                        }
                    });
                }
                None => {}
            }
            true
        }
        WM_USER_FSC_PANEL => {
            let cmd = wp as i32;
            if cmd == crate::main_panel::CMD_EXIT {
                request_shell_exit();
                return true;
            }
            let snapshot = SHELL.with(|c| {
                let mut b = c.borrow_mut();
                let st = b.as_mut()?;
                if st.in_dispatch {
                    return None;
                }
                st.in_dispatch = true;
                Some((
                    st.hwnd,
                    st.panel,
                    st.db_path.clone(),
                    st.editor.clone(),
                    st.settings.clone(),
                    st.vis,
                    st.preview_run_seq,
                ))
            });
            let Some((hwnd, panel, db_path, editor, mut settings, mut vis, seq_before)) = snapshot
            else {
                return true;
            };
            let _guard = DispatchGuard;
            let keep_panel_visible = matches!(
                cmd,
                crate::main_panel::CMD_OUTPUT
                    | crate::main_panel::CMD_DELAY
                    | crate::main_panel::CMD_SETTINGS
            );
            let preview_was_open = crate::preview::is_open();
            if !keep_panel_visible && !preview_was_open && !panel.is_null() {
                unsafe { ShowWindow(panel, SW_HIDE) };
            }
            run_panel_command(
                cmd,
                &mut settings,
                Some(&db_path),
                &editor,
                hwnd,
                panel,
                &mut vis,
            );
            if !keep_panel_visible
                && !panel.is_null()
                && !crate::preview::is_open()
                && !is_direct_draw_active()
            {
                unsafe { ShowWindow(panel, SW_SHOW) };
            }
            SHELL.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    if st.preview_run_seq == seq_before {
                        st.settings = settings;
                    }
                    st.vis = vis;
                }
            });
            true
        }
        WM_SYSCOLORCHANGE => {
            crate::theme::refresh();
            crate::update_dialog::refresh_theme();
            let targets =
                SHELL.with(|c| c.borrow().as_ref().map(|st| (st.panel, st.editor.clone())));
            if let Some((panel, editor)) = targets {
                if !panel.is_null() {
                    unsafe { InvalidateRect(panel, std::ptr::null(), 1) };
                }
                if let Some(ed) = editor {
                    ed.refresh_theme();
                }
            }
            true
        }
        _ => false,
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            // Issue #78: a panel destroy must not post WM_QUIT. The shell loop
            // breaks only on the explicit `CMD_EXIT` command; leaking a WM_QUIT
            // here would terminate the process behind any close gesture.
            0
        }
        _ => {
            if handle_shell_message(msg, wp, lp) {
                0
            } else {
                unsafe { DefWindowProcA(hwnd, msg, wp, lp) }
            }
        }
    }
}
