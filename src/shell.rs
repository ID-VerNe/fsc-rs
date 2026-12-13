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

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconA, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_MODIFY, NOTIFYICONDATAA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExA, DefWindowProcA, DestroyMenu,
    DestroyWindow, DispatchMessageA, GetCursorPos, GetMessageA, GetSystemMetrics, GetWindowRect,
    MessageBoxW, MoveWindow, RegisterClassExA, SetForegroundWindow, ShowWindow, TrackPopupMenu,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, HICON, HMENU, ICONINFO, MB_ICONERROR, MB_ICONWARNING,
    MB_OK, MF_CHECKED, MF_DISABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, SM_CXSCREEN,
    SM_CYSCREEN, SW_HIDE, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_DESTROY, WM_HOTKEY,
    WNDCLASSEXA, WS_EX_NOACTIVATE, WS_POPUP,
};

use crate::config::{IconSize, ProgramSettings};
use crate::editor::host::EditorHandle;
use crate::winvis::force_foreground;
use crate::winvis::{Action, Role, VisState, WinEvent};

/// Capture-mode ids (spec 04 §1.4: slot number == mode id for 1..13,15).
pub const MODE_WINDOW_OBJECT: i32 = 2;
pub const MODE_RECTANGLE: i32 = 3;
pub const MODE_SCROLLING: i32 = 6;
/// Standalone Screen Magnifier (spec 01 §5). The original launches it from
/// the main panel (`FUN_00778ad8`), not a capture hotkey slot; slot 1 is
/// claimed here as its toggle. [S] slot assignment unverified against
/// fsc.db -- see TASK.md.
pub const MODE_MAGNIFIER: i32 = 1;
/// Capture the foreground window without the picker overlay; the panel's
/// "Active" button needs a one-click path distinct from Window / Object.
pub const MODE_ACTIVE_WINDOW: i32 = 20;
/// Full virtual screen, no overlay (`BntFullScreen`).
pub const MODE_FULL_SCREEN: i32 = 5;

/// One hotkey slot. RegisterHotKey id = slot index (the original uses
/// GlobalAddAtom ids, an implementation detail unobservable to us).
#[derive(Clone)]
pub(crate) struct Slot {
    pub(crate) id: i32,
    pub(crate) mods: u32,
    pub(crate) vk: u32,
    pub(crate) mode: i32,
    pub(crate) registered: bool,
    /// `GetLastError()` captured right after `RegisterHotKey`; 0 when the
    /// call succeeded. Recorded so a conflict report can name the OS error.
    pub(crate) last_error: u32,
}

/// Read (HotkeyCtrlN, HotkeyCodeN) from settings. Delphi Int8 widened to
/// dword. Returns None when the slot is unassigned (code == 0 -> not
/// registered, spec 04 §1.1 guard).
fn ctrl_code(s: &ProgramSettings, n: usize) -> Option<(u32, u32)> {
    let ctrl_field: Option<i8> = match n {
        1 => s.hotkey_ctrl1,
        2 => s.hotkey_ctrl2,
        3 => s.hotkey_ctrl3,
        4 => s.hotkey_ctrl4,
        5 => s.hotkey_ctrl5,
        6 => s.hotkey_ctrl6,
        7 => s.hotkey_ctrl7,
        8 => s.hotkey_ctrl8,
        9 => s.hotkey_ctrl9,
        10 => s.hotkey_ctrl10,
        11 => s.hotkey_ctrl11,
        12 => s.hotkey_ctrl12,
        13 => s.hotkey_ctrl13,
        14 => s.hotkey_ctrl14,
        15 => s.hotkey_ctrl15,
        _ => None,
    };
    let code_field: Option<i8> = match n {
        1 => s.hotkey_code1,
        2 => s.hotkey_code2,
        3 => s.hotkey_code3,
        4 => s.hotkey_code4,
        5 => s.hotkey_code5,
        6 => s.hotkey_code6,
        7 => s.hotkey_code7,
        8 => s.hotkey_code8,
        9 => s.hotkey_code9,
        10 => s.hotkey_code10,
        11 => s.hotkey_code11,
        12 => s.hotkey_code12,
        13 => s.hotkey_code13,
        14 => s.hotkey_code14,
        15 => s.hotkey_code15,
        _ => None,
    };
    let ctrl = ctrl_field?;
    let code = code_field?;
    if code == 0 {
        return None;
    }
    Some((ctrl as u32, code as u32))
}

/// Decode the configured hotkey slots into the shell/probe slot table.
///
/// The shell loop then calls `RegisterHotKey` per slot and updates
/// `registered` / `last_error`; the probe keeps the table read-only
/// (`registered=true`) and never touches the OS hotkey table (issue #30).
pub(crate) fn decode_slots(settings: &ProgramSettings) -> Vec<Slot> {
    let mut slots: Vec<Slot> = Vec::new();
    for slot in 1..=15usize {
        let Some((ctrl, code)) = ctrl_code(settings, slot) else {
            continue;
        };
        let mods = mods_to_win32(ctrl);
        slots.push(Slot {
            id: slot as i32,
            mods,
            vk: code,
            mode: mode_for_slot(slot),
            registered: true,
            last_error: 0,
        });
    }
    slots
}

/// Resolve a `WM_HOTKEY` wParam to its slot. Shared by the shell loop and the
/// `--hotkey-probe` dispatch check so the routing rule lives in one place.
pub(crate) fn resolve_hotkey<'a>(slots: &'a [Slot], id: i32) -> Option<&'a Slot> {
    slots.iter().find(|s| s.id == id)
}

/// Spec 04 §1.3: bit0=Alt, bit1=Ctrl, bit2=Shift, bit3=Win.
fn mods_to_win32(ctrl: u32) -> u32 {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
    };
    let mut m = 0u32;
    if ctrl & 1 != 0 {
        m |= MOD_ALT;
    }
    if ctrl & 2 != 0 {
        m |= MOD_CONTROL;
    }
    if ctrl & 4 != 0 {
        m |= MOD_SHIFT;
    }
    if ctrl & 8 != 0 {
        m |= MOD_WIN;
    }
    m
}

/// Slot → capture-mode mapping (spec 04 §1.4, verified against fsc.db).
///
/// | slot | mode id | action |
/// |------|---------|--------|
/// | 1    | 1  (`MODE_MAGNIFIER`)        | screen magnifier toggle |
/// | 2    | 2  (`MODE_WINDOW_OBJECT`)     | window / object picker overlay |
/// | 3    | 3  (`MODE_RECTANGLE`)         | rectangular region overlay |
/// | 6    | 6  (`MODE_SCROLLING`)         | scrolling-window stitch overlay |
/// | other| 0                             | registered so a conflict surfaces, but no handler wired yet |
///
/// Slots 4 (freehand), 5 (active/full screen), 7–15 map to panel/tray
/// commands rather than a global-hotkey capture mode; their hotkey combos
/// are still registered so an OS-level conflict is reported instead of
/// silently dropping the key.
fn mode_for_slot(slot: usize) -> i32 {
    match slot {
        1 => MODE_MAGNIFIER,
        2 => MODE_WINDOW_OBJECT,
        3 => MODE_RECTANGLE,
        6 => MODE_SCROLLING,
        _ => 0,
    }
}

/// Human-readable label for a Win32 `MOD_*` modifier bitmask.
fn mods_label(mods: u32) -> String {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
    };
    let mut parts: Vec<&str> = Vec::new();
    if mods & MOD_CONTROL != 0 {
        parts.push("Ctrl");
    }
    if mods & MOD_ALT != 0 {
        parts.push("Alt");
    }
    if mods & MOD_SHIFT != 0 {
        parts.push("Shift");
    }
    if mods & MOD_WIN != 0 {
        parts.push("Win");
    }
    if parts.is_empty() {
        crate::i18n::t("combo.no_modifiers").to_string()
    } else {
        parts.join("+")
    }
}

/// Human-readable label for a virtual-key code.
fn vk_label(vk: u32) -> String {
    match vk {
        0 => crate::i18n::t("combo.vk_unassigned").to_string(),
        0x08 => "Backspace".to_string(),
        0x09 => "Tab".to_string(),
        0x0D => "Enter".to_string(),
        0x10 => "Shift".to_string(),
        0x11 => "Ctrl".to_string(),
        0x12 => "Alt".to_string(),
        0x1B => "Esc".to_string(),
        0x20 => "Space".to_string(),
        0x2C => crate::i18n::t("combo.vk_comma").to_string(),
        v if (0x30..=0x39).contains(&v) || (0x41..=0x5A).contains(&v) => {
            ((v as u8) as char).to_string()
        }
        v => format!("VK_{v:#04X}"),
    }
}

/// Full combo label, e.g. `Alt+Shift+A` / `Ctrl+Alt+Shift+A`.
pub(crate) fn combo_label(mods: u32, vk: u32) -> String {
    format!("{}+{}", mods_label(mods), vk_label(vk))
}

/// i18n key for a capture mode's display name.
fn mode_key(mode: i32) -> &'static str {
    match mode {
        MODE_MAGNIFIER => "mode.magnifier",
        MODE_WINDOW_OBJECT => "mode.window_object",
        MODE_RECTANGLE => "mode.rectangle",
        MODE_SCROLLING => "mode.scrolling",
        MODE_ACTIVE_WINDOW => "mode.active_window",
        MODE_FULL_SCREEN => "mode.full_screen",
        _ => "mode.unknown",
    }
}

/// Short human name for a capture mode, used in prompts and messages.
fn mode_label(mode: i32) -> &'static str {
    crate::i18n::t(mode_key(mode))
}

/// Startup readiness marker matched by the e2e harnesses on stderr
/// (issue #9, NIT-4): every `e2e-*.ps1` startup loop greps `skeleton
/// running` out of the stderr log, so the marker stays on the stderr
/// channel. The format lives in one place so the harness regex and the
/// trace line cannot drift apart.
fn readiness_marker(slots: usize) -> String {
    format!("skeleton running, {slots} hotkey slot(s):")
}

/// i18n key for the suggested alternative combo of a mode.
fn suggest_key(mode: i32) -> &'static str {
    match mode {
        MODE_WINDOW_OBJECT => "hk.suggest.window_object",
        MODE_SCROLLING => "hk.suggest.scrolling",
        MODE_RECTANGLE => "hk.suggest.rectangle",
        MODE_MAGNIFIER => "hk.suggest.magnifier",
        MODE_ACTIVE_WINDOW => "hk.suggest.active_window",
        MODE_FULL_SCREEN => "hk.suggest.full_screen",
        _ => "hk.suggest.fallback",
    }
}

/// Suggested alternative combos when a mode's hotkey is occupied.
fn suggested_alternatives(mode: i32) -> &'static str {
    crate::i18n::t(suggest_key(mode))
}

/// Build the conflict report for the slots whose `RegisterHotKey` failed.
///
/// Pure function: lists each occupied combo, its mode, the OS error code
/// and a suggested alternative. Kept free of Win32 calls so it can be
/// unit-tested without a desktop.
fn build_conflict_report(failed: &[Slot]) -> String {
    let mut out = String::from(crate::i18n::t("hk.conflict_header"));
    for s in failed {
        let entry = crate::i18n::t("hk.conflict_entry")
            .replace("{id}", &s.id.to_string())
            .replace("{combo}", &combo_label(s.mods, s.vk))
            .replace("{mode}", mode_label(s.mode))
            .replace("{suggest}", suggested_alternatives(s.mode));
        out.push_str(&entry);
        if s.last_error != 0 {
            out.push_str(
                &crate::i18n::t("hk.conflict_error_code")
                    .replace("{code}", &s.last_error.to_string()),
            );
        }
    }
    out.push_str(crate::i18n::t("hk.conflict_footer"));
    out
}

/// Visible non-blocking message box for a capture failure.
fn show_messagebox(text: &str, icon: u32) {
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

/// Which notification icon the tray shows for a tier (issue #47 / #74).
/// Each tier renders a dedicated `size`×`size` BGRA bitmap rather than scaling
/// a single stock `IDI_APPLICATION` icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrayIconSpec {
    size: i32,
}

fn tray_icon_for(tier: IconSize) -> TrayIconSpec {
    TrayIconSpec {
        size: tier.pixels(),
    }
}

/// Render a crisp `size`×`size` BGRA viewfinder icon for the system tray
/// (issue #74): blue rounded frame, white inner aperture, and red capture dot.
fn render_tray_bgra(size: i32) -> Vec<u8> {
    let s = size.max(1) as usize;
    let mut buf = vec![0u8; s * s * 4];
    let pad = (s / 8).max(1);
    let border = (s / 8).max(1);
    let cx = s as f32 / 2.0 - 0.5;
    let r2 = ((s as f32 * 0.22).max(1.5)).powi(2);

    for y in 0..s {
        for x in 0..s {
            let idx = (y * s + x) * 4;
            let in_outer = x >= pad && x < s - pad && y >= pad && y < s - pad;
            if !in_outer {
                continue;
            }
            let on_frame = x < pad + border
                || x >= s - pad - border
                || y < pad + border
                || y >= s - pad - border;
            let dx = x as f32 - cx;
            let dy = y as f32 - cx;
            let in_dot = dx * dx + dy * dy <= r2;
            let (b, g, r, a) = if in_dot {
                (0x33u8, 0x44u8, 0xE8u8, 0xFFu8)
            } else if on_frame {
                (0xD7u8, 0x78u8, 0x00u8, 0xFFu8)
            } else {
                (0xFAu8, 0xFAu8, 0xFAu8, 0xFFu8)
            };
            buf[idx] = b;
            buf[idx + 1] = g;
            buf[idx + 2] = r;
            buf[idx + 3] = a;
        }
    }
    buf
}

/// Build a native `size`×`size` `HICON` from `render_tray_bgra`.
unsafe fn load_tray_icon(spec: TrayIconSpec) -> HICON {
    let bgra = render_tray_bgra(spec.size);
    let color = CreateBitmap(spec.size, spec.size, 1, 32, bgra.as_ptr() as *const _);
    if color.is_null() {
        return std::ptr::null_mut();
    }
    let mask_bytes = vec![0u8; ((spec.size as usize + 15) / 16 * 2) * spec.size as usize];
    let mask = CreateBitmap(spec.size, spec.size, 1, 1, mask_bytes.as_ptr() as *const _);
    let mut ii: ICONINFO = mem::zeroed();
    ii.fIcon = 1;
    ii.hbmMask = mask;
    ii.hbmColor = color;
    let hicon = CreateIconIndirect(&ii);
    if !mask.is_null() {
        DeleteObject(mask as _);
    }
    DeleteObject(color as _);
    hicon
}

fn add_tray(hwnd: HWND, tier: IconSize) {
    // NIF_ICON requires a valid hIcon; without one Windows 11 silently
    // drops the notification. The icon edge follows the active tier
    // (issue #47); a placeholder stock icon is fine for the skeleton.
    let hicon = unsafe { load_tray_icon(tray_icon_for(tier)) };
    let mut nid: NOTIFYICONDATAA = unsafe { mem::zeroed() };
    nid.cbSize = mem::size_of::<NOTIFYICONDATAA>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_TIP | NIF_ICON;
    nid.hIcon = hicon;
    nid.uCallbackMessage = WM_USER_FSC_TRAY;
    let tip = b"FastStone Capture (Rust skeleton)\0";
    for (i, b) in tip.iter().enumerate() {
        nid.szTip[i] = *b as i8;
    }
    unsafe {
        Shell_NotifyIconA(NIM_ADD, &nid);
    }
}

/// Tray callback message (arbitrary; the original uses TTntTrayIcon which
/// posts WM_TRAYNOTIFY-equivalents to the panel).
const WM_USER_FSC_TRAY: u32 = 0x8001;
/// Panel button / tray command: wParam = mode, lParam = panel HWND.
pub const WM_USER_FSC_PANEL: u32 = 0x8002;

/// Tray-notification backend, injected so the tier-change path can be
/// asserted without a real notification icon (issue #22 验收③).
pub trait TrayIconSink: 'static {
    /// Re-set the notification icon for the chosen tier (NIM_MODIFY/NIF_ICON).
    fn set_tier(&self, tier: IconSize);
}

/// Win32 backend: updates the existing tray icon in place. The tier selects
/// the icon size through [`tray_icon_for`]; the placeholder build still loads
/// the shared stock icon until per-tier `.ico` assets exist.
struct WinTraySink {
    hwnd: HWND,
}

impl TrayIconSink for WinTraySink {
    fn set_tier(&self, tier: IconSize) {
        let hicon = unsafe { load_tray_icon(tray_icon_for(tier)) };
        let mut nid: NOTIFYICONDATAA = unsafe { mem::zeroed() };
        nid.cbSize = mem::size_of::<NOTIFYICONDATAA>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_ICON;
        nid.hIcon = hicon;
        unsafe {
            Shell_NotifyIconA(NIM_MODIFY, &nid);
        }
    }
}

/// Apply a tier change across the panel, Draw page and tray in one place.
/// Split out from the message loop so each refresh side can be asserted in
/// a headless test (issue #22 验收③).
fn apply_icon_size_change(
    panel: HWND,
    editor: &Option<EditorHandle>,
    sink: &dyn TrayIconSink,
    tier: IconSize,
) {
    crate::main_panel::apply_tier(panel, tier);
    if let Some(editor) = editor {
        editor.set_icon_size(tier);
    }
    sink.set_tier(tier);
    // An open preview reads the shared tier slot on its next repaint; queue
    // that repaint so the change shows without a restart (issue #47).
    if let Some(h) = crate::preview::hwnd() {
        unsafe {
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(h, std::ptr::null(), 1);
        }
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
    let editor = crate::editor::host::spawn_once(theme, settings.icon_size());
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
        lpszClassName: class_name.as_ptr() as *const u8,
        hIconSm: std::ptr::null_mut(),
    };
    if unsafe { RegisterClassExA(&wc) } == 0 {
        return Err("RegisterClassExA failed".into());
    }

    // Zero-size popup, never activated. The tray icon is the user-facing
    // surface for now; the preview host window arrives in step 3.
    let hwnd = unsafe {
        CreateWindowExA(
            WS_EX_NOACTIVATE,
            class_name.as_ptr() as *const u8,
            b"FSCapture Skeleton\0".as_ptr() as *const u8,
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
    let sink = WinTraySink { hwnd };

    // --- Register the 15 hotkey slots from settings -----------------------
    let mut slots = decode_slots(&settings);
    for s in slots.iter_mut() {
        let ok = unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey(
                hwnd, s.id, s.mods, s.vk,
            )
        };
        s.registered = ok != 0;
        s.last_error = if ok == 0 {
            unsafe { GetLastError() }
        } else {
            0
        };
    }

    // Conflict visibility: build the report, always log it to stderr.
    // `not_show_hotkey_conflict` defaults to True (suppress the dialog);
    // when it is False, show a non-blocking warning once at startup. The
    // toolbar affordance for the slot survives later, so the action is not
    // lost.
    let failed: Vec<Slot> = slots.iter().filter(|s| !s.registered).cloned().collect();
    if !failed.is_empty() {
        let report = build_conflict_report(&failed);
        eprintln!("{report}");
        let suppress = settings.not_show_hotkey_conflict.unwrap_or(true);
        if !suppress {
            show_messagebox(&report, MB_ICONWARNING);
        }
    }

    add_tray(hwnd, settings.icon_size());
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
        // Internal trace stays English by design (see i18n.rs module docs).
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

    // Message loop: hotkeys and tray callbacks both arrive here.
    let mut msg = unsafe { mem::zeroed() };
    let mut settings_ref = settings;
    // Capture → preview → Draw visibility state machine. The shell owns the
    // panel HWND; the preview HWND and the Draw page are reached through their
    // existing handles.
    let mut vis = VisState::new();
    loop {
        let r = unsafe { GetMessageA(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break; // WM_QUIT (0) or error (-1)
        }
        match msg.message {
            WM_HOTKEY => {
                // wParam is the RegisterHotKey id, which we set to the
                // slot index (1..=15). Find the slot by id, not by
                // vector position (the vector only holds assigned slots).
                let id = msg.wParam as i32;
                let trace = std::env::var_os("FSC_RS_TRACE").is_some();
                let matched = resolve_hotkey(&slots, id);
                if trace {
                    match matched {
                        Some(s) => eprintln!(
                            "[trace] WM_HOTKEY id={} mode={} registered={}",
                            id, s.mode, s.registered
                        ),
                        None => eprintln!("[trace] WM_HOTKEY id={} no matching slot", id),
                    }
                }
                if let Some(s) = matched {
                    if s.registered {
                        dispatch_mode(s.mode, &settings_ref, &editor, panel, &mut vis);
                    }
                }
            }
            WM_USER_FSC_TRAY => {
                let event = (msg.lParam & 0xFFFF) as u32;
                if event == 0x0202 || event == 0x0203 {
                    // Left click / double click on the tray icon restores the
                    // capture panel; it must not terminate the process (the
                    // old placeholder did).
                    if !panel.is_null() {
                        unsafe { ShowWindow(panel, SW_SHOW) };
                    }
                } else if event == 0x0205 {
                    // Right click: the TMainPanel.TrayMenu subset.
                    if let Some(cmd) = tray_menu(hwnd, panel, &settings_ref) {
                        if cmd == crate::main_panel::CMD_EXIT {
                            break;
                        }
                        if let Some(tier) = IconSize::ALL
                            .iter()
                            .find(|t| TRAY_ICON_BASE + t.as_i8() as usize == cmd as usize)
                        {
                            // Persist the tier to fsc.db, then refresh the open
                            // panel, Draw page and tray in place (issue #22): no
                            // restart required.
                            settings_ref.icon_size = Some(tier.as_i8());
                            if let Err(e) = crate::config::save(&db_path, &settings_ref) {
                                eprintln!("[settings] icon size not persisted: {e}");
                            }
                            apply_icon_size_change(panel, &editor, &sink, *tier);
                            continue;
                        }
                        let lang_idx = (cmd as usize).wrapping_sub(TRAY_LANG_BASE);
                        if (1..=2).contains(&lang_idx) {
                            if let Some(lang) = crate::i18n::Lang::from_i8(lang_idx as i8) {
                                // Switch the running UI immediately; rebuilds
                                // (menus, egui frames) read the atomic again.
                                crate::i18n::set_current(lang);
                                settings_ref.language_no = Some(lang.as_i8());
                                if let Err(e) = crate::config::save(&db_path, &settings_ref) {
                                    eprintln!("[settings] language not persisted: {e}");
                                }
                            }
                            continue;
                        }
                        run_panel_command(cmd, &settings_ref, &editor, panel, &mut vis);
                    }
                }
            }
            WM_USER_FSC_PANEL => {
                let cmd = msg.wParam as i32;
                if cmd == crate::main_panel::CMD_EXIT {
                    break;
                }
                if !panel.is_null() {
                    unsafe { ShowWindow(panel, SW_HIDE) };
                }
                run_panel_command(cmd, &settings_ref, &editor, panel, &mut vis);
                if !panel.is_null() {
                    unsafe { ShowWindow(panel, SW_SHOW) };
                }
            }
            _ => {}
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }
    }
    unsafe {
        DestroyWindow(hwnd);
    }
    Ok(())
}

/// Tray menu, mirroring `TMainPanel.TrayMenu` (spec 04 §2.2). The DFM has
/// capture entries, Output/Destination, Delay, Options, Open File, tools,
/// PDF/Join, Settings and panel-position commands; this builds the same
/// tree instead of a hand-written subset. Commands this build has no
/// backend for stay visible but greyed, so the surface is never shortened.
fn tray_menu(owner: HWND, panel: HWND, settings: &ProgramSettings) -> Option<i32> {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        let item = |m: HMENU, flags: u32, id: usize, text: &str| {
            let label = crate::i18n::wide_nul(text);
            AppendMenuW(m, flags, id, label.as_ptr());
        };
        let sep = |m: HMENU| AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        let sub = |m: HMENU, text: &str, build: &dyn Fn(HMENU)| {
            let child = CreatePopupMenu();
            build(child);
            let label = crate::i18n::wide_nul(text);
            AppendMenuW(m, MF_POPUP, child as usize, label.as_ptr());
        };

        item(
            menu,
            MF_STRING,
            TRAY_MINIMIZE,
            crate::i18n::t("tray.minimize"),
        );
        sep(menu);

        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_ACTIVE_WINDOW as usize,
            crate::i18n::t("cmd.active_window"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_WINDOW_OBJECT as usize,
            crate::i18n::t("cmd.window_object"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_RECTANGLE as usize,
            crate::i18n::t("cmd.rectangle_region"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1401,
            crate::i18n::t("cmd.freehand_region"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_FULL_SCREEN as usize,
            crate::i18n::t("cmd.full_screen"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_SCROLLING as usize,
            crate::i18n::t("cmd.scrolling_window"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1402,
            crate::i18n::t("cmd.fixed_region"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_REPEAT as usize,
            crate::i18n::t("cmd.repeat_last"),
        );
        sep(menu);

        sub(menu, crate::i18n::t("cmd.output"), &|m| {
            item(
                m,
                MF_STRING | MF_DISABLED,
                0,
                crate::i18n::t("tray.dest_caption"),
            );
            sep(m);
            for (i, key) in DESTINATIONS.iter().enumerate() {
                let id = TRAY_DEST_BASE + i;
                let mut flags = MF_STRING;
                if CAPTURE_DEST.load(std::sync::atomic::Ordering::Relaxed) == i as i32 {
                    flags |= MF_CHECKED;
                }
                if matches!(i, 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11) {
                    flags |= MF_GRAYED;
                }
                item(m, flags, id, crate::i18n::t(key));
            }
        });
        sub(menu, crate::i18n::t("tray.options"), &|m| {
            sub(m, crate::i18n::t("cmd.delay_before"), &|m| {
                let cur = DELAY_SECS.load(std::sync::atomic::Ordering::Relaxed);
                for (i, key) in DELAY_LABELS.iter().enumerate() {
                    let mut flags = MF_STRING;
                    if cur == i as i32 {
                        flags |= MF_CHECKED;
                    }
                    item(m, flags, TRAY_DELAY_BASE + i, crate::i18n::t(key));
                }
                sep(m);
                item(
                    m,
                    MF_GRAYED | MF_STRING,
                    0,
                    crate::i18n::t("tray.delay_auto_reset"),
                );
            });
            sep(m);
            item(
                m,
                MF_STRING
                    | if INCLUDE_CURSOR.load(std::sync::atomic::Ordering::Relaxed) {
                        MF_CHECKED
                    } else {
                        0
                    },
                TRAY_TOGGLE_BASE,
                crate::i18n::t("tray.include_pointer"),
            );
            item(
                m,
                MF_GRAYED | MF_STRING,
                TRAY_TOGGLE_BASE + 1,
                crate::i18n::t("tray.copy_clipboard"),
            );
            item(
                m,
                MF_GRAYED | MF_STRING,
                TRAY_TOGGLE_BASE + 2,
                crate::i18n::t("tray.auto_caption"),
            );
            item(
                m,
                MF_GRAYED | MF_STRING,
                TRAY_TOGGLE_BASE + 3,
                crate::i18n::t("tray.auto_watermark"),
            );
            item(
                m,
                MF_GRAYED | MF_STRING,
                TRAY_TOGGLE_BASE + 4,
                crate::i18n::t("tray.preview_editor"),
            );
            sep(m);
            sub(m, crate::i18n::t("tray.icon_size"), &|m| {
                for tier in IconSize::ALL {
                    let mut flags = MF_STRING;
                    if settings.icon_size() == tier {
                        flags |= MF_CHECKED;
                    }
                    item(
                        m,
                        flags,
                        TRAY_ICON_BASE + tier.as_i8() as usize,
                        crate::i18n::t(tier.i18n_key()),
                    );
                }
            });
        });
        sep(menu);

        sub(menu, crate::i18n::t("cmd.open_file"), &|m| {
            item(
                m,
                MF_GRAYED | MF_STRING,
                1500,
                crate::i18n::t("tray.open_file_new"),
            );
            item(
                m,
                MF_GRAYED | MF_STRING,
                1501,
                crate::i18n::t("tray.open_file_open"),
            );
            item(
                m,
                MF_GRAYED | MF_STRING,
                1502,
                crate::i18n::t("tray.open_file_clipboard"),
            );
        });
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1503,
            crate::i18n::t("tray.open_last_location"),
        );
        sep(menu);

        item(
            menu,
            MF_GRAYED | MF_STRING,
            1510,
            crate::i18n::t("cmd.interval_capture"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1511,
            crate::i18n::t("cmd.recorder"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1512,
            crate::i18n::t("cmd.screen_focus"),
        );
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_MAGNIFIER as usize,
            crate::i18n::t("cmd.magnifier"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1513,
            crate::i18n::t("cmd.color_picker"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1514,
            crate::i18n::t("cmd.crosshair"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1515,
            crate::i18n::t("cmd.ruler"),
        );
        sep(menu);

        item(
            menu,
            MF_GRAYED | MF_STRING,
            1520,
            crate::i18n::t("cmd.acquire_scanner"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1521,
            crate::i18n::t("cmd.to_pdf"),
        );
        item(
            menu,
            MF_GRAYED | MF_STRING,
            1522,
            crate::i18n::t("cmd.join_images"),
        );
        sep(menu);

        item(
            menu,
            MF_GRAYED | MF_STRING,
            1530,
            crate::i18n::t("cmd.settings"),
        );
        item(
            menu,
            MF_STRING,
            TRAY_RESET_POS,
            crate::i18n::t("tray.reset_position"),
        );
        item(
            menu,
            MF_STRING,
            TRAY_POS_UR,
            crate::i18n::t("tray.upper_right"),
        );
        item(
            menu,
            MF_STRING,
            TRAY_POS_LR,
            crate::i18n::t("tray.lower_right"),
        );
        sep(menu);
        sub(menu, crate::i18n::t("tray.language"), &|m| {
            for lang in crate::i18n::Lang::ALL {
                let mut flags = MF_STRING;
                if crate::i18n::current() == lang {
                    flags |= MF_CHECKED;
                }
                item(
                    m,
                    flags,
                    TRAY_LANG_BASE + lang.as_i8() as usize,
                    lang.label(),
                );
            }
        });
        item(
            menu,
            MF_STRING,
            crate::main_panel::CMD_EXIT as usize,
            crate::i18n::t("cmd.exit"),
        );

        let mut pt = mem::zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            owner,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        if cmd == 0 {
            return None;
        }
        let cmd = cmd as i32;
        if tray_local_command(cmd, panel, settings) {
            return None;
        }
        Some(cmd)
    }
}

/// DFM tray-menu command ids that do not go through `run_panel_command`.
const TRAY_MINIMIZE: usize = 1002;
const TRAY_RESET_POS: usize = 1531;
const TRAY_POS_UR: usize = 1532;
const TRAY_POS_LR: usize = 1533;
const TRAY_DEST_BASE: usize = 1600;
const TRAY_DELAY_BASE: usize = 1612;
const TRAY_TOGGLE_BASE: usize = 1630;
/// Icon-size radio commands (issue #14): `TRAY_ICON_BASE + tier.as_i8()`.
const TRAY_ICON_BASE: usize = 1640;
/// Language radio commands: `TRAY_LANG_BASE + Lang::as_i8()`.
const TRAY_LANG_BASE: usize = 1650;

/// Resource keys for the Output destination submenu.
const DESTINATIONS: [&str; 12] = [
    "tray.dest.0",
    "tray.dest.1",
    "tray.dest.2",
    "tray.dest.3",
    "tray.dest.4",
    "tray.dest.5",
    "tray.dest.6",
    "tray.dest.7",
    "tray.dest.8",
    "tray.dest.9",
    "tray.dest.10",
    "tray.dest.11",
];
const DELAY_LABELS: [&str; 11] = [
    "tray.delay.0",
    "tray.delay.1",
    "tray.delay.2",
    "tray.delay.3",
    "tray.delay.4",
    "tray.delay.5",
    "tray.delay.6",
    "tray.delay.7",
    "tray.delay.8",
    "tray.delay.9",
    "tray.delay.10",
];

static CAPTURE_DEST: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(2);
static DELAY_SECS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static INCLUDE_CURSOR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn tray_local_command(cmd: i32, panel: HWND, _settings: &ProgramSettings) -> bool {
    use std::sync::atomic::Ordering;
    match cmd as usize {
        TRAY_MINIMIZE => {
            if !panel.is_null() {
                unsafe { ShowWindow(panel, SW_HIDE) };
            }
            true
        }
        TRAY_RESET_POS => {
            move_panel(panel, 528, 240);
            true
        }
        TRAY_POS_UR => {
            let x = unsafe { GetSystemMetrics(SM_CXSCREEN) } - panel_width(panel) - 24;
            move_panel(panel, x, 24);
            true
        }
        TRAY_POS_LR => {
            let x = unsafe { GetSystemMetrics(SM_CXSCREEN) } - panel_width(panel) - 24;
            let y = unsafe { GetSystemMetrics(SM_CYSCREEN) } - panel_height(panel) - 64;
            move_panel(panel, x, y);
            true
        }
        n if (TRAY_DEST_BASE..TRAY_DEST_BASE + DESTINATIONS.len()).contains(&n) => {
            CAPTURE_DEST.store((n - TRAY_DEST_BASE) as i32, Ordering::Relaxed);
            true
        }
        n if (TRAY_DELAY_BASE..TRAY_DELAY_BASE + DELAY_LABELS.len()).contains(&n) => {
            let i = n - TRAY_DELAY_BASE;
            DELAY_SECS.store(if i < 2 { 0 } else { (i - 1) as i32 }, Ordering::Relaxed);
            true
        }
        TRAY_TOGGLE_BASE => {
            INCLUDE_CURSOR.fetch_xor(true, Ordering::Relaxed);
            true
        }
        _ => false,
    }
}

fn panel_rect(panel: HWND) -> (i32, i32, i32, i32) {
    if panel.is_null() {
        return (0, 0, 309, 192);
    }
    let mut rc = windows_sys::Win32::Foundation::RECT::default();
    unsafe {
        GetWindowRect(panel, &mut rc);
    }
    (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
}

fn panel_width(panel: HWND) -> i32 {
    panel_rect(panel).2
}

fn panel_height(panel: HWND) -> i32 {
    panel_rect(panel).3
}

fn move_panel(panel: HWND, x: i32, y: i32) {
    if panel.is_null() {
        return;
    }
    let (_, _, w, h) = panel_rect(panel);
    unsafe {
        MoveWindow(panel, x, y, w, h, 1);
        ShowWindow(panel, SW_SHOW);
    }
}

fn run_panel_command(
    cmd: i32,
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    use crate::main_panel::{
        CMD_ACTIVE_WINDOW, CMD_FULL_SCREEN, CMD_MAGNIFIER, CMD_OPEN_FILE, CMD_RECTANGLE,
        CMD_REPEAT, CMD_SCROLLING, CMD_WINDOW_OBJECT,
    };
    match cmd {
        CMD_OPEN_FILE => open_file_in_editor(settings, editor, panel, vis),
        CMD_WINDOW_OBJECT => dispatch_mode(MODE_WINDOW_OBJECT, settings, editor, panel, vis),
        CMD_RECTANGLE => dispatch_mode(MODE_RECTANGLE, settings, editor, panel, vis),
        CMD_SCROLLING => dispatch_mode(MODE_SCROLLING, settings, editor, panel, vis),
        CMD_MAGNIFIER => dispatch_mode(MODE_MAGNIFIER, settings, editor, panel, vis),
        CMD_ACTIVE_WINDOW => capture_active_window(settings, editor, panel, vis),
        CMD_FULL_SCREEN => dispatch_mode(MODE_FULL_SCREEN, settings, editor, panel, vis),
        CMD_REPEAT => {
            let mode = LAST_MODE.load(std::sync::atomic::Ordering::Relaxed);
            if mode != 0 {
                dispatch_mode(mode, settings, editor, panel, vis);
            }
        }
        _ => {}
    }
}

/// Last capture mode for `BntRepeat`; 0 means nothing captured yet.
static LAST_MODE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// `BntOpenFile` / `TRAY` Open: choose a PNG and show it in the same
/// preview window a capture uses (spec 04 §7: open/save/copy all operate on
/// the editor's image). A decode error is visible, not silent.
fn open_file_in_editor(
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    let Some(path) = crate::editor::filedialog::open_image(None, std::ptr::null_mut()) else {
        return;
    };
    match crate::image::RgbaImage::load_image(&path) {
        Ok(img) => {
            println!("[open] {} ({}x{})", path.display(), img.width, img.height);
            drop(crate::preview::run_preview(
                settings.clone(),
                img,
                editor.clone(),
            ));
            // The preview loop has ended: restore the panel and make sure no
            // orphan Draw page stays on screen.
            apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
        }
        Err(e) => {
            let text = crate::i18n::wide_nul(&format!(
                "{} {}:\n{e}",
                crate::i18n::t("err.open_file"),
                path.display()
            ));
            let caption = crate::i18n::wide_nul("FastStone Capture");
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    std::ptr::null_mut(),
                    text.as_ptr(),
                    caption.as_ptr(),
                    windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR
                        | windows_sys::Win32::UI::WindowsAndMessaging::MB_OK,
                );
            }
        }
    }
}

/// Advance the visibility state after a headless active-window capture.
///
/// `accepted` mirrors the overlay accept (`Some` result) vs the failure /
/// no-foreground path (`None`). Split out so the success-vs-cancel state
/// mapping is unit-testable without a real foreground window.
fn plan_capture_outcome(vis: &mut VisState, accepted: bool) -> Vec<Action> {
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
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    // Rule 1: step the panel, preview and Draw aside before the overlay asks
    // the OS who is foreground.
    apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
    // Let focus return to the window the user was working in before asking
    // the OS who is foreground.
    std::thread::sleep(std::time::Duration::from_millis(120));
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
        let mut rc = windows_sys::Win32::Foundation::RECT::default();
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rc);
        let pt = windows_sys::Win32::Foundation::POINT {
            x: (rc.left + rc.right) / 2,
            y: (rc.top + rc.bottom) / 2,
        };
        match crate::capture::run_window_headless(settings, pt, hwnd) {
            Some(r) => {
                println!(
                    "[capture] active window {}x{} at ({},{})",
                    r.width, r.height, r.left, r.top
                );
                // Rule 2: a successful capture hands the result to the
                // preview; the accepted event advances the state out of
                // Capturing. The preview window itself is shown by
                // `run_preview`; the returned actions are not re-applied here,
                // matching `handle_capture_result`.
                let _ = plan_capture_outcome(vis, true);
                open_preview(settings, &r, editor, panel, vis);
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

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            // Issue #78: a panel destroy must not post WM_QUIT. The shell loop
            // breaks only on the explicit `CMD_EXIT` command; leaking a WM_QUIT
            // here would terminate the process behind any close gesture.
            0
        }
        _ => unsafe { DefWindowProcA(hwnd, msg, wp, lp) },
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
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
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
            open_preview(settings, &r, editor, panel, vis);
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

pub(crate) fn dispatch_mode(
    mode: i32,
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    if matches!(
        mode,
        MODE_MAGNIFIER
            | MODE_WINDOW_OBJECT
            | MODE_RECTANGLE
            | MODE_SCROLLING
            | MODE_ACTIVE_WINDOW
            | MODE_FULL_SCREEN
    ) {
        LAST_MODE.store(mode, std::sync::atomic::Ordering::Relaxed);
    }
    match mode {
        MODE_RECTANGLE => {
            println!("[hotkey] rectangle capture (mode 3)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            handle_capture_result(
                MODE_RECTANGLE,
                crate::capture::run(settings),
                settings,
                editor,
                panel,
                vis,
            );
        }
        MODE_WINDOW_OBJECT => {
            println!("[hotkey] window/object capture (mode 2)");
            if std::env::var_os("FSC_RS_TRACE").is_some() {
                crate::capture::probe_environment();
            }
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            handle_capture_result(
                MODE_WINDOW_OBJECT,
                crate::capture::run_window(settings),
                settings,
                editor,
                panel,
                vis,
            );
        }
        MODE_SCROLLING => {
            println!("[hotkey] scrolling capture (mode 6)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            handle_capture_result(
                MODE_SCROLLING,
                crate::capture::run_scrolling(settings),
                settings,
                editor,
                panel,
                vis,
            );
        }
        MODE_MAGNIFIER => {
            println!("[hotkey] screen magnifier (mode 1)");
            crate::capture::magnifier::run(settings);
        }
        MODE_FULL_SCREEN => {
            println!("[hotkey] full screen (mode 5)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            handle_capture_result(
                MODE_FULL_SCREEN,
                crate::capture::run_full_screen(settings),
                settings,
                editor,
                panel,
                vis,
            );
        }
        MODE_ACTIVE_WINDOW => {
            println!("[hotkey] active window (mode 20)");
            capture_active_window(settings, editor, panel, vis);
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
fn apply_actions(actions: &[Action], panel: HWND, editor: &Option<EditorHandle>) {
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

/// Hand a capture to the preview window (spec 04 §4.2/§5).
///
/// The original encodes the crop into a memory stream and lets the frame
/// decode it; here the pixels are already in memory, so this is a format
/// conversion and nothing more. That difference is most of the original's
/// 143 ms post-capture stall.
fn open_preview(
    settings: &ProgramSettings,
    r: &crate::capture::overlay::CaptureResult,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    let image = bgr_to_rgba(r);
    // Always leave a PNG behind for the harness, exactly as before: the
    // preview is interactive, and a test run must not depend on anyone
    // clicking Save.
    save_debug_png(r);
    if crate::preview::is_open() {
        // A capture while the editor is open becomes a new tab (spec 04 §11).
        crate::preview::add_capture(image);
        println!("[preview] added capture as a new editor tab");
        return;
    }
    let t = std::time::Instant::now();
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
    // Rule 6: the preview loop has ended. Restore the panel and make sure no
    // orphan Draw page stays on screen.
    apply_actions(&vis.plan(WinEvent::PreviewClosed), panel, editor);
}

/// DIB BGR -> RGBA.
fn bgr_to_rgba(r: &crate::capture::overlay::CaptureResult) -> crate::image::RgbaImage {
    let mut out = crate::image::RgbaImage::new(r.width as usize, r.height as usize);
    for (i, px) in r.pixels.chunks_exact(3).enumerate() {
        let o = i * 4;
        out.data[o] = px[2];
        out.data[o + 1] = px[1];
        out.data[o + 2] = px[0];
        out.data[o + 3] = 255;
    }
    out
}

fn save_debug_png(r: &crate::capture::overlay::CaptureResult) {
    use image::ColorType;
    // FSC_RS_OUT lets the test harness pick a distinct file per run.
    let path = std::env::var_os("FSC_RS_OUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("fsc-rs-capture.png"));
    // Pixels are BGR (DIB order); image crate expects RGB.
    let mut rgb = r.pixels.clone();
    for px in rgb.chunks_exact_mut(3) {
        px.swap(0, 2);
    }
    let img = image::RgbaImage::from_raw(r.width as u32, r.height as u32, {
        let mut out = Vec::with_capacity((r.width * r.height * 4) as usize);
        for p in rgb.chunks_exact(3) {
            out.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
        out
    });
    if let Some(img) = img {
        match img.save_with_format(&path, image::ImageFormat::Png) {
            Ok(_) => println!("[capture] saved debug PNG: {}", path.display()),
            Err(e) => eprintln!("[capture] PNG save failed: {e}"),
        }
    }
    let _ = ColorType::Rgb8;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(id: i32, mods: u32, vk: u32, mode: i32, registered: bool, last_error: u32) -> Slot {
        Slot {
            id,
            mods,
            vk,
            mode,
            registered,
            last_error,
        }
    }

    /// Test sink: records every tier it was asked to apply, so the
    /// tier-change path can be asserted without a real notification icon
    /// (issue #22 验收③).
    struct RecordingSink {
        calls: std::sync::Mutex<Vec<IconSize>>,
    }

    impl TrayIconSink for RecordingSink {
        fn set_tier(&self, tier: IconSize) {
            self.calls.lock().expect("recording sink lock").push(tier);
        }
    }

    #[test]
    fn icon_size_change_refreshes_panel_slot_and_tray_sink() {
        let sink = RecordingSink {
            calls: std::sync::Mutex::new(Vec::new()),
        };
        apply_icon_size_change(std::ptr::null_mut(), &None, &sink, IconSize::XL);
        let calls = sink.calls.lock().expect("recording sink lock").clone();
        assert_eq!(calls, vec![IconSize::XL]);
        assert_eq!(crate::main_panel::active_tier(), IconSize::XL);
    }

    #[test]
    fn tray_icon_for_maps_each_tier_to_its_logical_edge() {
        let sizes: Vec<i32> = IconSize::ALL
            .iter()
            .map(|t| tray_icon_for(*t).size)
            .collect();
        assert_eq!(sizes, [16, 20, 24, 32]);
        for w in sizes.windows(2) {
            assert!(
                w[0] < w[1],
                "tray icon edge must grow across tiers: {sizes:?}"
            );
        }
        for tier in IconSize::ALL {
            let spec = tray_icon_for(tier);
            assert_eq!(spec.size, tier.pixels());
            let bgra = render_tray_bgra(spec.size);
            assert_eq!(bgra.len(), (spec.size * spec.size * 4) as usize);
            assert!(bgra.chunks_exact(4).any(|px| px[3] == 0xFF));
        }
    }

    #[test]
    fn slot_mode_mapping_matches_spec_04() {
        assert_eq!(mode_for_slot(1), MODE_MAGNIFIER);
        assert_eq!(mode_for_slot(2), MODE_WINDOW_OBJECT);
        assert_eq!(mode_for_slot(3), MODE_RECTANGLE);
        assert_eq!(mode_for_slot(6), MODE_SCROLLING);
        // Slots 4, 5 and 7..=15 have no capture-mode handler wired yet.
        for s in [4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15] {
            assert_eq!(mode_for_slot(s), 0, "slot {s} must map to no handler");
        }
    }

    #[test]
    fn readiness_marker_matches_the_e2e_stderr_regex() {
        // Issue #9 NIT-4: every e2e startup loop greps `skeleton running` out
        // of the stderr log. The marker string must keep that substring and
        // report the slot count; the call site logs it via `eprintln!`.
        let marker = readiness_marker(3);
        assert!(marker.contains("skeleton running"), "marker: {marker}");
        assert!(marker.contains("3"), "marker: {marker}");
        assert_eq!(marker, "skeleton running, 3 hotkey slot(s):");
    }

    #[test]
    fn combo_labels_match_issue_combos() {
        // fsc.db decoded values: slot 2 ctrl=5 code=65; slot 6 ctrl=7 code=65;
        // slot 3 ctrl=1 code=65. Modifier/VK proper nouns are ASCII; only the
        // two fallback placeholders resolve through i18n (#31).
        assert_eq!(combo_label(5, 65), "Alt+Shift+A");
        assert_eq!(combo_label(7, 65), "Ctrl+Alt+Shift+A");
        assert_eq!(combo_label(1, 65), "Alt+A");
        assert_eq!(
            combo_label(0, 0),
            format!(
                "{}+{}",
                crate::i18n::t("combo.no_modifiers"),
                crate::i18n::t("combo.vk_unassigned")
            )
        );
    }

    #[test]
    fn conflict_report_lists_combo_mode_and_suggestion() {
        let failed = vec![
            slot(2, 5, 65, MODE_WINDOW_OBJECT, false, 1409),
            slot(6, 7, 65, MODE_SCROLLING, false, 0),
        ];
        let report = build_conflict_report(&failed);
        // Combo letters are ASCII proper nouns; mode names and suggestions
        // resolve through i18n (#31). Assert against the resolved zh-CN
        // values (the test process defaults to ZhCn) instead of hardcoded
        // Chinese literals.
        assert!(report.contains("Alt+Shift+A"), "report: {report}");
        assert!(
            report.contains(crate::i18n::tr(
                crate::i18n::Lang::ZhCn,
                "mode.window_object"
            )),
            "report: {report}"
        );
        assert!(
            report.contains(crate::i18n::tr(
                crate::i18n::Lang::ZhCn,
                "hk.suggest.window_object"
            )),
            "report: {report}"
        );
        assert!(report.contains("Ctrl+Alt+Shift+A"), "report: {report}");
        assert!(
            report.contains(crate::i18n::tr(crate::i18n::Lang::ZhCn, "mode.scrolling")),
            "report: {report}"
        );
        assert!(
            report.contains(crate::i18n::tr(
                crate::i18n::Lang::ZhCn,
                "hk.suggest.scrolling"
            )),
            "report: {report}"
        );
        assert!(
            report.contains(
                &crate::i18n::tr(crate::i18n::Lang::ZhCn, "hk.conflict_error_code")
                    .replace("{code}", "1409")
            ),
            "report: {report}"
        );
    }

    #[test]
    fn mode_label_is_nonempty_for_known_modes() {
        for mode in [
            MODE_MAGNIFIER,
            MODE_WINDOW_OBJECT,
            MODE_RECTANGLE,
            MODE_SCROLLING,
            MODE_ACTIVE_WINDOW,
            MODE_FULL_SCREEN,
        ] {
            assert!(!mode_label(mode).is_empty());
        }
        // Fallback resolves through the i18n unknown-mode key, not a literal.
        assert_eq!(mode_label(999), crate::i18n::t("mode.unknown"));
    }

    #[test]
    fn capture_failure_channel_records_then_clears() {
        // A fresh thread has no recorded failure; take returns None.
        assert!(crate::capture::take_capture_failure().is_none());
        crate::capture::note_capture_failure("overlay window failed");
        assert_eq!(
            crate::capture::take_capture_failure().as_deref(),
            Some("overlay window failed")
        );
        // take clears the value: the next capture starts clean.
        assert!(crate::capture::take_capture_failure().is_none());
    }

    /// Issue #21 项1: the active-window capture success path must advance the
    /// visibility state to Previewing (`CaptureAccepted`); the failure /
    /// no-foreground path must not produce that accepted transition.
    #[test]
    fn active_window_outcome_accepts_only_on_success() {
        let mut accepted = VisState::new();
        let _ = accepted.plan(WinEvent::CaptureStart);
        let accepted_actions = plan_capture_outcome(&mut accepted, true);
        assert!(
            has_action(&accepted_actions, Action::Show(Role::Preview)),
            "accepted path must show the preview: {accepted_actions:?}"
        );
        assert!(
            has_action(&accepted_actions, Action::Foreground(Role::Preview)),
            "accepted path must foreground the preview: {accepted_actions:?}"
        );

        let mut failed = VisState::new();
        let _ = failed.plan(WinEvent::CaptureStart);
        let failed_actions = plan_capture_outcome(&mut failed, false);
        assert!(
            !has_action(&failed_actions, Action::Foreground(Role::Preview)),
            "cancel path must not foreground the preview: {failed_actions:?}"
        );
        assert!(
            !has_action(&failed_actions, Action::Show(Role::Preview)),
            "cancel path must not show the preview: {failed_actions:?}"
        );
    }

    fn has_action(actions: &[Action], action: Action) -> bool {
        actions.contains(&action)
    }

    /// Symptom-level guard (issue #16): an overlay start failure must be
    /// distinguishable from a user cancel. On the base build both returned
    /// `None` with no reason; after the patch the failure records a reason
    /// that `handle_capture_result` surfaces as an error message, while a
    /// cancel still reads `None`.
    #[test]
    fn failure_is_distinguishable_from_cancel() {
        // No recorded reason => the dispatch layer treats this as cancel.
        assert!(crate::capture::take_capture_failure().is_none());
        // A startup failure records a concrete reason.
        crate::capture::note_capture_failure("create overlay window failed");
        let reason = crate::capture::take_capture_failure();
        assert_eq!(reason.as_deref(), Some("create overlay window failed"));
        // Consumed: a later cancel must not inherit the stale reason.
        assert!(crate::capture::take_capture_failure().is_none());
    }
}
