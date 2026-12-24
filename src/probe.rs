//! `--hotkey-probe` diagnostic (issue #30): occupancy probe + dispatch-link check.
//!
//! Headless and short-lived. The probe never registers the application's real
//! hotkeys:
//!
//! * **Occupancy** registers each configured combo against its own
//!   message-only window and unregisters it immediately. A successful
//!   registration means the combo is free right now; `ERROR_HOTKEY_ALREADY_
//!   REGISTERED` (1409) means another registrant holds it. Windows does not
//!   report who holds the hotkey, so the probe emits the combo + OS error code
//!   only -- never a guessed owner process name.
//! * **Dispatch** posts `WM_HOTKEY` to a probe-owned window and runs the shared
//!   slot-resolution rule used by the shell loop. It separates "handler not
//!   reached" from "handler reached but overlay absent". The optional overlay
//!   open check (`open_overlay`) goes through the real `dispatch_mode` with a
//!   bounded watchdog and closes the overlay with `WM_CLOSE`.
//!
//! Exit codes: `0` all free and dispatch routed; `1` at least one occupied;
//! `2` internal / routing error.

use std::mem;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExA, DefWindowProcA, DestroyWindow, DispatchMessageA, EnumWindows, GetClassNameW,
    GetMessageA, GetWindowThreadProcessId, IsWindowVisible, PostMessageA, RegisterClassExA,
    TranslateMessage, HWND_MESSAGE, WM_CLOSE, WM_HOTKEY, WNDCLASSEXA, WS_POPUP,
};

use crate::config::ProgramSettings;
use crate::shell::{self, Slot};

/// `ERROR_HOTKEY_ALREADY_REGISTERED`: another process (or a prior registration
/// in this session) already owns the combo.
const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;

/// Probe sub-mode selected from the CLI argument.
pub enum ProbeMode {
    Occupancy,
    Dispatch,
    All,
}

/// Parse the optional `--hotkey-probe <occupancy|dispatch|all>` argument.
/// Anything unrecognized (including `None`) defaults to `All`.
pub fn parse_mode(arg: Option<&str>) -> ProbeMode {
    match arg {
        Some("occupancy") => ProbeMode::Occupancy,
        Some("dispatch") => ProbeMode::Dispatch,
        _ => ProbeMode::All,
    }
}

/// Result of a single occupancy registration attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OccState {
    /// Combo could be registered to the probe window: free right now.
    Free,
    /// `ERROR_HOTKEY_ALREADY_REGISTERED`: another registrant holds it.
    Occupied,
    /// Any other OS error; carries the raw `GetLastError()` code.
    Error(u32),
}

/// Pure classification of a `RegisterHotKey` result. Kept free of Win32 calls so
/// it can be unit-tested without a desktop.
fn classify_register(ok: i32, err: u32) -> OccState {
    if ok != 0 {
        OccState::Free
    } else if err == ERROR_HOTKEY_ALREADY_REGISTERED {
        OccState::Occupied
    } else {
        OccState::Error(err)
    }
}

/// Overlay window class expected for a wired capture mode. `None` when the
/// mode has no overlay the probe can enumerate (magnifier, full screen, ...).
fn expected_class(mode: i32) -> Option<&'static str> {
    use crate::shell::{MODE_RECTANGLE, MODE_SCROLLING, MODE_WINDOW_OBJECT};
    match mode {
        MODE_WINDOW_OBJECT => Some("FSCaptureWindowOverlay"),
        MODE_RECTANGLE => Some("FSCaptureRectOverlay"),
        MODE_SCROLLING => Some("FSCaptureScrollOverlay"),
        _ => None,
    }
}

/// Probe entry point. Returns the process exit code.
pub fn run(settings: &ProgramSettings, mode: ProbeMode, open_overlay: bool) -> i32 {
    let slots = shell::decode_slots(settings);
    let (mut free, mut occupied, mut errored) = (0usize, 0usize, 0usize);

    if matches!(mode, ProbeMode::Occupancy | ProbeMode::All) {
        match occupancy_probe(&slots) {
            Ok((f, o, e)) => {
                free = f;
                occupied = o;
                errored = e;
            }
            Err(e) => {
                eprintln!("[probe] occupancy probe failed: {e}");
                return 2;
            }
        }
    }

    let mut dispatch_ok = true;
    if matches!(mode, ProbeMode::Dispatch | ProbeMode::All) {
        dispatch_ok = dispatch_probe(settings, &slots, open_overlay);
    }

    println!(
        "probe result: free={free} occupied={occupied} error={errored} dispatch={}",
        if dispatch_ok { "ok" } else { "partial" }
    );
    if occupied > 0 {
        1
    } else if errored > 0 || !dispatch_ok {
        2
    } else {
        0
    }
}

// ---------------------------------------------------------------------------
// Occupancy probe
// ---------------------------------------------------------------------------

fn occupancy_probe(slots: &[Slot]) -> Result<(usize, usize, usize), String> {
    let hwnd = create_message_window(b"FSCProbeOccupancy\0")?;
    let (mut free, mut occupied, mut errored) = (0usize, 0usize, 0usize);

    for s in slots {
        // Distinct probe ids (0x5000+) so two combos never collide inside the
        // probe process; the combo is released immediately after the check.
        let probe_id = 0x5000 + s.id;
        let ok = unsafe { RegisterHotKey(hwnd, probe_id, s.mods, s.vk) };
        let err = if ok == 0 {
            unsafe { GetLastError() }
        } else {
            0
        };
        let combo = shell::combo_label(s.mods, s.vk);
        match classify_register(ok, err) {
            OccState::Free => {
                unsafe {
                    let _ = UnregisterHotKey(hwnd, probe_id);
                }
                free += 1;
                println!(
                    "slot={} combo={combo} mods={:#04x} vk={:#04x} state=free",
                    s.id, s.mods, s.vk
                );
            }
            OccState::Occupied => {
                occupied += 1;
                println!(
                    "slot={} combo={combo} mods={:#04x} vk={:#04x} state=occupied",
                    s.id, s.mods, s.vk
                );
            }
            OccState::Error(code) => {
                errored += 1;
                println!(
                    "slot={} combo={combo} mods={:#04x} vk={:#04x} state=error code={code}",
                    s.id, s.mods, s.vk
                );
            }
        }
    }

    unsafe {
        DestroyWindow(hwnd);
    }
    Ok((free, occupied, errored))
}

// ---------------------------------------------------------------------------
// Dispatch probe
// ---------------------------------------------------------------------------

fn dispatch_probe(settings: &ProgramSettings, slots: &[Slot], open_overlay: bool) -> bool {
    let hwnd = match create_message_window(b"FSCProbeDispatch\0") {
        Ok(h) => h,
        Err(e) => {
            eprintln!("[probe] dispatch window failed: {e}");
            return false;
        }
    };

    let mut all_ok = true;
    for s in slots {
        if s.mode == 0 {
            println!(
                "dispatch slot={} mode=0 handler=skip reason=no-handler",
                s.id
            );
            continue;
        }
        unsafe {
            PostMessageA(hwnd, WM_HOTKEY, s.id as WPARAM, 0);
        }
        match pump_until_hotkey(hwnd, slots, s.id) {
            Some(mode) => {
                let overlay = match (open_overlay, expected_class(mode)) {
                    (true, Some(class)) => {
                        if open_overlay_and_check(settings, mode, class) {
                            format!("present class={class}")
                        } else {
                            format!("absent class={class}")
                        }
                    }
                    (true, None) => "not-mapped".to_string(),
                    (false, _) => "not-checked opt-in".to_string(),
                };
                println!(
                    "dispatch slot={} mode={mode} handler=hit overlay={overlay}",
                    s.id
                );
            }
            None => {
                all_ok = false;
                println!("dispatch slot={} handler=miss", s.id);
            }
        }
    }

    unsafe {
        DestroyWindow(hwnd);
    }
    all_ok
}

/// Pump the probe window's queue until the matching `WM_HOTKEY` is consumed.
/// Returns the resolved mode when the slot matched, `None` on timeout / no match.
fn pump_until_hotkey(hwnd: HWND, slots: &[Slot], id: i32) -> Option<i32> {
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut msg = unsafe { mem::zeroed() };
    loop {
        if Instant::now() >= deadline {
            return None;
        }
        let r = unsafe { GetMessageA(&mut msg, hwnd, 0, 0) };
        if r <= 0 {
            return None;
        }
        if msg.message == WM_HOTKEY {
            let got = msg.wParam as i32;
            if got == id {
                return shell::resolve_hotkey(slots, id).map(|s| s.mode);
            }
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }
    }
}

/// Overlay window classes the probe can open, for watchdog close-out.
const ALL_OVERLAY_CLASSES: &[&str] = &[
    "FSCaptureWindowOverlay",
    "FSCaptureRectOverlay",
    "FSCaptureScrollOverlay",
];

/// Open the real capture overlay through `dispatch_mode` on a worker thread,
/// watch for the expected class by PID, then close every overlay with
/// `WM_CLOSE`. Returns `true` when the expected class was observed in the
/// watchdog window.
fn open_overlay_and_check(settings: &ProgramSettings, mode: i32, class: &'static str) -> bool {
    let pid = unsafe { GetCurrentProcessId() };
    let settings = settings.clone();
    let handle = thread::spawn(move || {
        let mut settings = settings;
        let mut vis = crate::winvis::VisState::new();
        shell::dispatch_mode(
            mode,
            &mut settings,
            None,
            &None,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut vis,
        );
    });

    let deadline = Instant::now() + Duration::from_millis(1500);
    let mut found = false;
    while Instant::now() < deadline {
        if find_overlay(pid, class).is_some() {
            found = true;
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }

    // Watchdog close-out: post WM_CLOSE to every overlay class this probe may
    // have opened, not just the expected one. A missed class must not leave a
    // topmost overlay on the desktop.
    for cls in ALL_OVERLAY_CLASSES {
        if let Some(h) = find_overlay(pid, cls) {
            unsafe {
                PostMessageA(h, WM_CLOSE, 0, 0);
            }
        }
    }

    // Bounded poll only: never block the probe on a stuck overlay. If the
    // worker has not finished after the bound, the process exit tears the
    // thread and its window down.
    for _ in 0..33 {
        if handle.is_finished() {
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }
    found
}

/// EnumWindows callback context for overlay lookup by PID + class name.
struct FindCtx {
    pid: u32,
    class: &'static str,
    hit: HWND,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> i32 {
    let ctx = &mut *(lp as *mut FindCtx);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == ctx.pid && IsWindowVisible(hwnd) != 0 {
        let mut buf = [0u16; 256];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), 256);
        let name = String::from_utf16_lossy(&buf[..n as usize]);
        if name == ctx.class {
            ctx.hit = hwnd;
            return 0; // stop enumerating
        }
    }
    1
}

fn find_overlay(pid: u32, class: &'static str) -> Option<HWND> {
    let mut ctx = FindCtx {
        pid,
        class,
        hit: std::ptr::null_mut(),
    };
    unsafe {
        EnumWindows(Some(enum_cb), &mut ctx as *mut _ as LPARAM);
    }
    if ctx.hit.is_null() {
        None
    } else {
        Some(ctx.hit)
    }
}

// ---------------------------------------------------------------------------
// Shared message-only window plumbing
// ---------------------------------------------------------------------------

unsafe extern "system" fn probe_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcA(hwnd, msg, wp, lp)
}

fn create_message_window(class_name: &[u8]) -> Result<HWND, String> {
    let hinstance = unsafe { GetModuleHandleA(std::ptr::null()) };
    let wc = WNDCLASSEXA {
        cbSize: mem::size_of::<WNDCLASSEXA>() as u32,
        style: 0,
        lpfnWndProc: Some(probe_wndproc),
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
    if unsafe { RegisterClassExA(&wc) } == 0
        && unsafe { windows_sys::Win32::Foundation::GetLastError() } != 1410
    {
        return Err("RegisterClassExA failed".into());
    }
    let hwnd = unsafe {
        CreateWindowExA(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(), // hMenu
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExA failed".into());
    }
    Ok(hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mode_defaults_to_all() {
        assert!(matches!(parse_mode(None), ProbeMode::All));
        assert!(matches!(
            parse_mode(Some("occupancy")),
            ProbeMode::Occupancy
        ));
        assert!(matches!(parse_mode(Some("dispatch")), ProbeMode::Dispatch));
        assert!(matches!(parse_mode(Some("garbage")), ProbeMode::All));
    }

    #[test]
    fn classify_register_maps_os_codes() {
        assert_eq!(classify_register(1, 0), OccState::Free);
        assert_eq!(
            classify_register(0, ERROR_HOTKEY_ALREADY_REGISTERED),
            OccState::Occupied
        );
        assert_eq!(classify_register(0, 5), OccState::Error(5));
    }

    #[test]
    fn expected_class_maps_wired_modes() {
        use crate::shell::{MODE_RECTANGLE, MODE_SCROLLING, MODE_WINDOW_OBJECT};
        assert_eq!(
            expected_class(MODE_WINDOW_OBJECT),
            Some("FSCaptureWindowOverlay")
        );
        assert_eq!(expected_class(MODE_RECTANGLE), Some("FSCaptureRectOverlay"));
        assert_eq!(
            expected_class(MODE_SCROLLING),
            Some("FSCaptureScrollOverlay")
        );
        assert_eq!(expected_class(0), None);
        assert_eq!(expected_class(crate::shell::MODE_MAGNIFIER), None);
    }
}
