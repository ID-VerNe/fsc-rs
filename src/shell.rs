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

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconA, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NOTIFYICONDATAA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuA, CreatePopupMenu, CreateWindowExA, DefWindowProcA, DestroyMenu,
    DestroyWindow, DispatchMessageA, GetCursorPos, GetMessageA, GetSystemMetrics, GetWindowRect,
    MoveWindow, PostQuitMessage, RegisterClassExA, SetForegroundWindow, ShowWindow, TrackPopupMenu,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, HMENU, MF_CHECKED, MF_DISABLED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_SHOW,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_DESTROY, WM_HOTKEY, WNDCLASSEXA, WS_EX_NOACTIVATE,
    WS_POPUP,
};

use crate::config::{IconSize, ProgramSettings};
use crate::editor::host::EditorHandle;
use crate::winvis::{Action, Role, VisState, WinEvent};
use crate::winvis::force_foreground;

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
struct Slot {
    id: i32,
    mods: u32,
    vk: u32,
    mode: i32,
    registered: bool,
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

fn mode_for_slot(slot: usize) -> i32 {
    match slot {
        1 => MODE_MAGNIFIER,
        2 => MODE_WINDOW_OBJECT,
        3 => MODE_RECTANGLE,
        6 => MODE_SCROLLING,
        _ => 0, // other slots: registered so conflicts surface, no handler yet
    }
}

fn add_tray(hwnd: HWND) {
    // NIF_ICON requires a valid hIcon; without one Windows 11 silently
    // drops the notification. Use the app icon (the original ships one in
    // the DFM; a placeholder icon is fine for the skeleton).
    let hicon = unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::LoadIconA(
            std::ptr::null_mut(),
            windows_sys::Win32::UI::WindowsAndMessaging::IDI_APPLICATION as *const u8,
        )
    };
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

    // --- Register the 15 hotkey slots from settings -----------------------
    let mut slots: Vec<Slot> = Vec::new();
    let mut conflicts: Vec<usize> = Vec::new();
    for slot in 1..=15usize {
        let (ctrl, code) = match ctrl_code(&settings, slot) {
            Some(pair) => pair,
            None => continue,
        };
        let mods = mods_to_win32(ctrl);
        let ok = unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey(
                hwnd,
                slot as i32,
                mods,
                code,
            )
        };
        if ok == 0 {
            conflicts.push(slot);
        }
        slots.push(Slot {
            id: slot as i32,
            mods,
            vk: code,
            mode: mode_for_slot(slot),
            registered: ok != 0,
        });
    }

    if !conflicts.is_empty() {
        // Original shows a warning dialog unless NotShowHotkeyConflict
        // (fsc.db default True). Skeleton prints to stderr; the toolbar
        // affordance for the slot survives later, so the action is not lost.
        let suppress = settings.not_show_hotkey_conflict.unwrap_or(true);
        let list: Vec<String> = conflicts.iter().map(|s| s.to_string()).collect();
        eprintln!(
            "hotkey registration failed for slot(s) {}{}",
            list.join(", "),
            if suppress {
                " (warning suppressed)"
            } else {
                ""
            }
        );
    }

    add_tray(hwnd);
    let panel = crate::main_panel::create(hwnd, settings.icon_size());
    if panel.is_null() {
        eprintln!("[panel] creation failed; tray and hotkeys remain usable");
    }

    println!("skeleton running, {} hotkey slot(s):", slots.len());
    for s in &slots {
        if s.registered {
            println!(
                "  slot {:2}  mods={:#04x} vk={:#04x}  mode={}",
                s.id, s.mods, s.vk, s.mode
            );
        }
    }
    println!("press Ctrl+C to exit");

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
                if let Some(s) = slots.iter().find(|s| s.id == id) {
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
                            // Persist the tier to fsc.db; the open panel/rail
                            // re-read it on the next launch (live re-layout of
                            // an already-open window is deferred, see PR impact).
                            settings_ref.icon_size = Some(tier.as_i8());
                            if let Err(e) = crate::config::save(&db_path, &settings_ref) {
                                eprintln!("[settings] icon size not persisted: {e}");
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
            let label = format!("{text}\0");
            AppendMenuA(m, flags, id, label.as_ptr());
        };
        let sep = |m: HMENU| AppendMenuA(m, MF_SEPARATOR, 0, std::ptr::null());
        let sub = |m: HMENU, text: &str, build: &dyn Fn(HMENU)| {
            let child = CreatePopupMenu();
            build(child);
            let label = format!("{text}\0");
            AppendMenuA(m, MF_POPUP, child as usize, label.as_ptr());
        };

        item(menu, MF_STRING, TRAY_MINIMIZE, "Minimize");
        sep(menu);

        item(menu, MF_STRING, crate::main_panel::CMD_ACTIVE_WINDOW as usize, "Capture Active Window");
        item(menu, MF_STRING, crate::main_panel::CMD_WINDOW_OBJECT as usize, "Capture Window / Object");
        item(menu, MF_STRING, crate::main_panel::CMD_RECTANGLE as usize, "Capture Rectangular Region");
        item(menu, MF_GRAYED | MF_STRING, 1401, "Capture Freehand Region");
        item(menu, MF_STRING, crate::main_panel::CMD_FULL_SCREEN as usize, "Capture Full Screen");
        item(menu, MF_STRING, crate::main_panel::CMD_SCROLLING as usize, "Capture Scrolling Window");
        item(menu, MF_GRAYED | MF_STRING, 1402, "Capture Fixed-Size Region");
        item(menu, MF_STRING, crate::main_panel::CMD_REPEAT as usize, "Repeat Last Capture");
        sep(menu);

        sub(menu, "Output", &|m| {
            item(m, MF_STRING | MF_DISABLED, 0, "Destination:");
            sep(m);
            for (i, text) in DESTINATIONS.iter().enumerate() {
                let id = TRAY_DEST_BASE + i;
                let mut flags = MF_STRING;
                if CAPTURE_DEST.load(std::sync::atomic::Ordering::Relaxed) == i as i32 {
                    flags |= MF_CHECKED;
                }
                if matches!(i, 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11) {
                    flags |= MF_GRAYED;
                }
                item(m, flags, id, text);
            }
        });
        sub(menu, "Options", &|m| {
            sub(m, "Delay before Capture", &|m| {
                let cur = DELAY_SECS.load(std::sync::atomic::Ordering::Relaxed);
                for (i, text) in DELAY_LABELS.iter().enumerate() {
                    let mut flags = MF_STRING;
                    if cur == i as i32 {
                        flags |= MF_CHECKED;
                    }
                    item(m, flags, TRAY_DELAY_BASE + i, text);
                }
                sep(m);
                item(m, MF_GRAYED | MF_STRING, 0, "Auto-Reset to 0");
            });
            sep(m);
            item(
                m,
                MF_STRING | if INCLUDE_CURSOR.load(std::sync::atomic::Ordering::Relaxed) { MF_CHECKED } else { 0 },
                TRAY_TOGGLE_BASE,
                "Include Mouse Pointer",
            );
            item(m, MF_GRAYED | MF_STRING, TRAY_TOGGLE_BASE + 1, "Copy to Clipboard");
            item(m, MF_GRAYED | MF_STRING, TRAY_TOGGLE_BASE + 2, "Auto Caption");
            item(m, MF_GRAYED | MF_STRING, TRAY_TOGGLE_BASE + 3, "Auto Edge/Watermark");
            item(m, MF_GRAYED | MF_STRING, TRAY_TOGGLE_BASE + 4, "Preview in Editor");
            sep(m);
            sub(m, "Icon Size", &|m| {
                for tier in IconSize::ALL {
                    let mut flags = MF_STRING;
                    if settings.icon_size() == tier {
                        flags |= MF_CHECKED;
                    }
                    item(m, flags, TRAY_ICON_BASE + tier.as_i8() as usize, tier.label());
                }
            });
        });
        sep(menu);

        sub(menu, "Open File in Editor", &|m| {
            item(m, MF_GRAYED | MF_STRING, 1500, "New");
            item(m, MF_GRAYED | MF_STRING, 1501, "Open");
            item(m, MF_GRAYED | MF_STRING, 1502, "Import from Clipboard");
        });
        item(menu, MF_GRAYED | MF_STRING, 1503, "Open Last File Location");
        sep(menu);

        item(menu, MF_GRAYED | MF_STRING, 1510, "Auto Screen Capture");
        item(menu, MF_GRAYED | MF_STRING, 1511, "Screen Recorder");
        item(menu, MF_GRAYED | MF_STRING, 1512, "Screen Focus");
        item(menu, MF_STRING, crate::main_panel::CMD_MAGNIFIER as usize, "Screen Magnifier");
        item(menu, MF_GRAYED | MF_STRING, 1513, "Screen Color Picker");
        item(menu, MF_GRAYED | MF_STRING, 1514, "Screen Crosshair");
        item(menu, MF_GRAYED | MF_STRING, 1515, "Screen Ruler");
        sep(menu);

        item(menu, MF_GRAYED | MF_STRING, 1520, "Acquire Images from Scanner");
        item(menu, MF_GRAYED | MF_STRING, 1521, "Convert Images into a Single PDF File");
        item(menu, MF_GRAYED | MF_STRING, 1522, "Combine Images into a Single Image File");
        sep(menu);

        item(menu, MF_GRAYED | MF_STRING, 1530, "Settings");
        item(menu, MF_STRING, TRAY_RESET_POS, "Reset Capture Panel Position");
        item(menu, MF_STRING, TRAY_POS_UR, "Upper Right");
        item(menu, MF_STRING, TRAY_POS_LR, "Lower Right");
        sep(menu);
        item(menu, MF_STRING, crate::main_panel::CMD_EXIT as usize, "Exit");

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

const DESTINATIONS: [&str; 12] = [
    "To Editor",
    "To Draw (Skip Editor)",
    "To Clipboard",
    "To File",
    "To File (Auto Save)",
    "To Printer",
    "To Email",
    "To OneNote",
    "To Word",
    "To Excel",
    "To PowerPoint",
    "To Web (FTP)",
];
const DELAY_LABELS: [&str; 11] = [
    "No Delay",
    "\u{2014}",
    "1 second",
    "2 seconds",
    "3 seconds",
    "4 seconds",
    "5 seconds",
    "6 seconds",
    "7 seconds",
    "8 seconds",
    "9 seconds",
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
        CMD_ACTIVE_WINDOW, CMD_FULL_SCREEN, CMD_MAGNIFIER, CMD_OPEN_FILE, CMD_RECTANGLE, CMD_REPEAT,
        CMD_SCROLLING, CMD_WINDOW_OBJECT,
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
            let text = format!("Could not open {}:\n{e}\0", path.display());
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxA(
                    std::ptr::null_mut(),
                    text.as_ptr() as *const u8,
                    b"FastStone Capture\0".as_ptr() as *const u8,
                    windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR
                        | windows_sys::Win32::UI::WindowsAndMessaging::MB_OK,
                );
            }
        }
    }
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
            apply_actions(&vis.plan(WinEvent::CaptureCancelled), panel, editor);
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
                open_preview(settings, &r, editor, panel, vis);
            }
            None => {
                eprintln!("[active] capture failed");
                apply_actions(&vis.plan(WinEvent::CaptureCancelled), panel, editor);
            }
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {    match msg {
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcA(hwnd, msg, wp, lp) },
    }
}

fn dispatch_mode(
    mode: i32,
    settings: &ProgramSettings,
    editor: &Option<EditorHandle>,
    panel: HWND,
    vis: &mut VisState,
) {
    if matches!(mode, MODE_MAGNIFIER | MODE_WINDOW_OBJECT | MODE_RECTANGLE | MODE_SCROLLING | MODE_ACTIVE_WINDOW | MODE_FULL_SCREEN) {
        LAST_MODE.store(mode, std::sync::atomic::Ordering::Relaxed);
    }
    match mode {
        MODE_RECTANGLE => {
            println!("[hotkey] rectangle capture (mode 3)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            match crate::capture::run(settings) {
                Some(r) => {
                    println!(
                        "[capture] accepted {}x{} at ({},{})",
                        r.width, r.height, r.left, r.top
                    );
                    vis.plan(WinEvent::CaptureAccepted);
                    open_preview(settings, &r, editor, panel, vis);
                }
                None => {
                    println!("[capture] cancelled");
                    apply_actions(&vis.plan(WinEvent::CaptureCancelled), panel, editor);
                }
            }
        }
        MODE_WINDOW_OBJECT => {
            println!("[hotkey] window/object capture (mode 2)");
            if std::env::var_os("FSC_RS_TRACE").is_some() {
                crate::capture::probe_environment();
            }
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            match crate::capture::run_window(settings) {
                Some(r) => {
                    println!(
                        "[capture] accepted {}x{} at ({},{})",
                        r.width, r.height, r.left, r.top
                    );
                    vis.plan(WinEvent::CaptureAccepted);
                    open_preview(settings, &r, editor, panel, vis);
                }
                None => {
                    println!("[capture] cancelled");
                    apply_actions(&vis.plan(WinEvent::CaptureCancelled), panel, editor);
                }
            }
        }
        MODE_SCROLLING => {
            println!("[hotkey] scrolling capture (mode 6)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            match crate::capture::run_scrolling(settings) {
                Some(r) => {
                    println!(
                        "[capture] accepted {}x{} at ({},{})",
                        r.width, r.height, r.left, r.top
                    );
                    vis.plan(WinEvent::CaptureAccepted);
                    open_preview(settings, &r, editor, panel, vis);
                }
                None => {
                    println!("[capture] cancelled");
                    apply_actions(&vis.plan(WinEvent::CaptureCancelled), panel, editor);
                }
            }
        }
        MODE_MAGNIFIER => {
            println!("[hotkey] screen magnifier (mode 1)");
            crate::capture::magnifier::run(settings);
        }
        MODE_FULL_SCREEN => {
            println!("[hotkey] full screen (mode 5)");
            apply_actions(&vis.plan(WinEvent::CaptureStart), panel, editor);
            match crate::capture::run_full_screen(settings) {
                Some(r) => {
                    vis.plan(WinEvent::CaptureAccepted);
                    open_preview(settings, &r, editor, panel, vis);
                }
                None => {
                    eprintln!("[fullscreen] capture failed");
                    apply_actions(&vis.plan(WinEvent::CaptureCancelled), panel, editor);
                }
            }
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
