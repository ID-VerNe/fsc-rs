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
    AppendMenuA, CreatePopupMenu, CreateWindowExA, DefWindowProcA, DestroyMenu, DestroyWindow,
    DispatchMessageA, GetCursorPos, GetMessageA, PostQuitMessage, RegisterClassExA, SetForegroundWindow,
    ShowWindow, TrackPopupMenu, TranslateMessage, CS_HREDRAW, CS_VREDRAW, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, SW_HIDE, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_DESTROY, WM_HOTKEY,
    WNDCLASSEXA, WS_EX_NOACTIVATE, WS_POPUP,
};

use crate::config::ProgramSettings;
use crate::editor::host::EditorHandle;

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

pub fn run(settings: ProgramSettings) -> Result<(), String> {
    // Spawn the Draw page *before* anything else. Its first egui frame costs
    // 205-260 ms on this machine (see src/editor/host.rs), and that cost has
    // to land somewhere: either here, while the user is still reaching for
    // the hotkey, or on the `D` press, where it would blow the 100 ms budget
    // by 2.5x. Starting it first is the entire reason the architecture is
    // shaped this way.
    let theme = crate::editor::host::Theme::from_settings(&settings);
    let editor = crate::editor::host::spawn_once(theme);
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
    let panel = crate::main_panel::create(hwnd);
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
    let settings_ref = settings;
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
                        dispatch_mode(s.mode, &settings_ref, &editor);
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
                    if let Some(cmd) = tray_menu(hwnd, panel) {
                        if cmd == crate::main_panel::CMD_EXIT {
                            break;
                        }
                        run_panel_command(cmd, &settings_ref, &editor);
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
                run_panel_command(cmd, &settings_ref, &editor);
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

/// Tray menu, the subset of `TMainPanel.TrayMenu` this build implements.
/// Returns the capture command, or handles panel/exit locally.
fn tray_menu(owner: HWND, panel: HWND) -> Option<i32> {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        AppendMenuA(menu, MF_STRING, 1001, b"Show Capture Panel\0".as_ptr());
        AppendMenuA(menu, MF_SEPARATOR, 0, std::ptr::null());
        for item in crate::main_panel::ITEMS {
            let flags = if item.enabled { MF_STRING } else { MF_STRING | MF_GRAYED };
            let label = format!("{}\0", item.label);
            AppendMenuA(menu, flags, item.cmd as usize, label.as_ptr());
        }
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
        match cmd {
            1001 => {
                if !panel.is_null() {
                    ShowWindow(panel, SW_SHOW);
                }
                None
            }
            0 => None,
            c => Some(c),
        }
    }
}

fn run_panel_command(cmd: i32, settings: &ProgramSettings, editor: &Option<EditorHandle>) {
    use crate::main_panel::{
        CMD_ACTIVE_WINDOW, CMD_FULL_SCREEN, CMD_MAGNIFIER, CMD_RECTANGLE, CMD_REPEAT,
        CMD_SCROLLING, CMD_WINDOW_OBJECT,
    };
    match cmd {
        CMD_WINDOW_OBJECT => dispatch_mode(MODE_WINDOW_OBJECT, settings, editor),
        CMD_RECTANGLE => dispatch_mode(MODE_RECTANGLE, settings, editor),
        CMD_SCROLLING => dispatch_mode(MODE_SCROLLING, settings, editor),
        CMD_MAGNIFIER => dispatch_mode(MODE_MAGNIFIER, settings, editor),
        CMD_ACTIVE_WINDOW => capture_active_window(settings, editor),
        CMD_FULL_SCREEN => dispatch_mode(MODE_FULL_SCREEN, settings, editor),
        CMD_REPEAT => {
            let mode = LAST_MODE.load(std::sync::atomic::Ordering::Relaxed);
            if mode != 0 {
                dispatch_mode(mode, settings, editor);
            }
        }
        _ => {}
    }
}

/// Last capture mode for `BntRepeat`; 0 means nothing captured yet.
static LAST_MODE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

fn capture_active_window(settings: &ProgramSettings, editor: &Option<EditorHandle>) {
    // The panel hid itself in the caller; let focus return to the window the
    // user was working in before asking the OS who is foreground.
    std::thread::sleep(std::time::Duration::from_millis(120));
    unsafe {
        let hwnd = windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        if hwnd.is_null() {
            eprintln!("[active] no foreground window");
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
                open_preview(settings, &r, editor);
            }
            None => eprintln!("[active] capture failed"),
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

fn dispatch_mode(mode: i32, settings: &ProgramSettings, editor: &Option<EditorHandle>) {
    if matches!(mode, MODE_MAGNIFIER | MODE_WINDOW_OBJECT | MODE_RECTANGLE | MODE_SCROLLING | MODE_ACTIVE_WINDOW | MODE_FULL_SCREEN) {
        LAST_MODE.store(mode, std::sync::atomic::Ordering::Relaxed);
    }
    match mode {
        MODE_RECTANGLE => {
            println!("[hotkey] rectangle capture (mode 3)");
            match crate::capture::run(settings) {
                Some(r) => {
                    println!(
                        "[capture] accepted {}x{} at ({},{})",
                        r.width, r.height, r.left, r.top
                    );
                    open_preview(settings, &r, editor);
                }
                None => println!("[capture] cancelled"),
            }
        }
        MODE_WINDOW_OBJECT => {
            println!("[hotkey] window/object capture (mode 2)");
            if std::env::var_os("FSC_RS_TRACE").is_some() {
                crate::capture::probe_environment();
            }
            match crate::capture::run_window(settings) {
                Some(r) => {
                    println!(
                        "[capture] accepted {}x{} at ({},{})",
                        r.width, r.height, r.left, r.top
                    );
                    open_preview(settings, &r, editor);
                }
                None => println!("[capture] cancelled"),
            }
        }
        MODE_SCROLLING => {
            println!("[hotkey] scrolling capture (mode 6)");
            match crate::capture::run_scrolling(settings) {
                Some(r) => {
                    println!(
                        "[capture] accepted {}x{} at ({},{})",
                        r.width, r.height, r.left, r.top
                    );
                    open_preview(settings, &r, editor);
                }
                None => println!("[capture] cancelled"),
            }
        }
        MODE_MAGNIFIER => {
            println!("[hotkey] screen magnifier (mode 1)");
            crate::capture::magnifier::run(settings);
        }
        MODE_FULL_SCREEN => {
            println!("[hotkey] full screen (mode 5)");
            match crate::capture::run_full_screen(settings) {
                Some(r) => open_preview(settings, &r, editor),
                None => eprintln!("[fullscreen] capture failed"),
            }
        }
        MODE_ACTIVE_WINDOW => {
            println!("[hotkey] active window (mode 20)");
            capture_active_window(settings, editor);
        }
        0 => println!("[hotkey] slot registered but no handler wired yet"),
        m => println!("[hotkey] mode {m} -- not implemented"),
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
) {
    let image = bgr_to_rgba(r);
    // Always leave a PNG behind for the harness, exactly as before: the
    // preview is interactive, and a test run must not depend on anyone
    // clicking Save.
    save_debug_png(r);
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
        None => eprintln!("[preview] window creation failed"),
    }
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
