//! Pure window-visibility state machine for capture → preview → Draw.
//!
//! The decision (which window gets Show / Hide / Foreground) lives here, free
//! of Win32 handles. The shell, preview and host execution layers translate
//! each [`Action`] into a `ShowWindow`, `SetForegroundWindow` or egui
//! `ViewportCommand`. Keeping the six issue #15 rules in this pure module
//! makes them assertable without a real desktop.

use windows_sys::Win32::Foundation::{FALSE, HWND, TRUE};

/// The three cooperating top-level windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Main capture panel (owned by the shell message loop).
    Panel,
    /// Grab preview window (owned by the preview thread).
    Preview,
    /// Draw page (owned by the eframe thread).
    Draw,
}

/// Visibility tracked by the state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vis {
    Shown,
    Hidden,
}

/// Events that drive the visibility workflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinEvent {
    /// A capture overlay is opening (hotkey / panel button / tray command).
    CaptureStart,
    /// The capture accepted a selection and produced an image.
    CaptureAccepted,
    /// The capture was cancelled or failed; restore the pre-entry state.
    CaptureCancelled,
    /// The preview handed the grab to the Draw page (`D`).
    DrawRequested,
    /// Draw reported OK / Ctrl+S (`Accepted`).
    DrawAccepted,
    /// Draw reported Esc / Cancel (`Cancelled`).
    DrawCancelled,
    /// The preview window closed; restore the panel and drop any orphan Draw.
    PreviewClosed,
}

/// One concrete visibility decision the execution layer must perform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Show(Role),
    Hide(Role),
    Foreground(Role),
    /// Restore the role's window to the visibility recorded in the snapshot
    /// captured at `CaptureStart`. Only `CaptureCancelled` emits this; rules
    /// 4/5 return the preview with a plain `Show`, not a snapshot restore.
    Restore(Role),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Idle,
    Capturing,
    Previewing,
    Editing,
}

/// Current visibility of the three windows plus the capture-entry snapshot.
///
/// The snapshot lets `CaptureCancelled` restore exactly what was on screen
/// before the overlay opened, instead of guessing.
#[derive(Clone, Copy, Debug)]
pub struct VisState {
    panel: Vis,
    preview: Vis,
    draw: Vis,
    stage: Stage,
    snapshot: Option<(Vis, Vis, Vis)>,
}

impl Default for VisState {
    fn default() -> Self {
        Self::new()
    }
}

impl VisState {
    /// Initial state: panel shown, preview and Draw hidden.
    pub fn new() -> Self {
        Self {
            panel: Vis::Shown,
            preview: Vis::Hidden,
            draw: Vis::Hidden,
            stage: Stage::Idle,
            snapshot: None,
        }
    }

    /// Feed `event`, return the action set the execution layer must apply.
    pub fn plan(&mut self, event: WinEvent) -> Vec<Action> {
        match event {
            WinEvent::CaptureStart => self.on_capture_start(),
            WinEvent::CaptureAccepted => self.on_capture_accepted(),
            WinEvent::CaptureCancelled => self.on_capture_cancelled(),
            WinEvent::DrawRequested => self.on_draw_requested(),
            WinEvent::DrawAccepted => self.on_draw_accepted(),
            WinEvent::DrawCancelled => self.on_draw_cancelled(),
            WinEvent::PreviewClosed => self.on_preview_closed(),
        }
    }

    fn set(&mut self, role: Role, vis: Vis, out: &mut Vec<Action>) {
        let action = match vis {
            Vis::Shown => Action::Show(role),
            Vis::Hidden => Action::Hide(role),
        };
        out.push(action);
        match role {
            Role::Panel => self.panel = vis,
            Role::Preview => self.preview = vis,
            Role::Draw => self.draw = vis,
        }
    }

    fn restore(&mut self, role: Role, vis: Vis, out: &mut Vec<Action>) {
        out.push(Action::Restore(role));
        match role {
            Role::Panel => self.panel = vis,
            Role::Preview => self.preview = vis,
            Role::Draw => self.draw = vis,
        }
    }

    fn visibility(&self, role: Role) -> Vis {
        match role {
            Role::Panel => self.panel,
            Role::Preview => self.preview,
            Role::Draw => self.draw,
        }
    }

    /// Expand snapshot-restore actions (`Restore(role)`) into the concrete
    /// Show/Hide recorded for that role. The execution layer only consumes
    /// Show/Hide/Foreground; `Restore` stays in `plan()`'s output so a caller
    /// can tell "restore the pre-entry snapshot" apart from a plain show.
    pub fn resolve(&self, actions: &[Action]) -> Vec<Action> {
        actions
            .iter()
            .map(|a| match a {
                Action::Restore(role) => match self.visibility(*role) {
                    Vis::Shown => Action::Show(*role),
                    Vis::Hidden => Action::Hide(*role),
                },
                other => *other,
            })
            .collect()
    }

    fn on_capture_start(&mut self) -> Vec<Action> {
        if self.stage == Stage::Capturing {
            return Vec::new();
        }
        // Snapshot what was on screen so a cancel / failure can restore it.
        self.snapshot = Some((self.panel, self.preview, self.draw));
        let mut out = Vec::new();
        self.set(Role::Panel, Vis::Hidden, &mut out);
        self.set(Role::Preview, Vis::Hidden, &mut out);
        self.set(Role::Draw, Vis::Hidden, &mut out);
        self.stage = Stage::Capturing;
        out
    }

    fn on_capture_accepted(&mut self) -> Vec<Action> {
        // Accepted from a fresh capture, or a second capture that becomes a
        // preview tab: either way the preview must be visible and forward.
        let mut out = Vec::new();
        self.set(Role::Preview, Vis::Shown, &mut out);
        out.push(Action::Foreground(Role::Preview));
        self.stage = Stage::Previewing;
        out
    }

    fn on_capture_cancelled(&mut self) -> Vec<Action> {
        if self.stage != Stage::Capturing {
            return Vec::new();
        }
        let Some((panel, preview, draw)) = self.snapshot.take() else {
            self.stage = Stage::Idle;
            return Vec::new();
        };
        let mut out = Vec::new();
        self.restore(Role::Panel, panel, &mut out);
        self.restore(Role::Preview, preview, &mut out);
        self.restore(Role::Draw, draw, &mut out);
        self.stage = if draw == Vis::Shown {
            Stage::Editing
        } else if preview == Vis::Shown {
            Stage::Previewing
        } else {
            Stage::Idle
        };
        out
    }

    fn on_draw_requested(&mut self) -> Vec<Action> {
        // The preview-side instance starts from `Idle`; there is no capture
        // event on this thread, so the request is accepted from any stage.
        let mut out = Vec::new();
        self.set(Role::Preview, Vis::Hidden, &mut out);
        self.set(Role::Draw, Vis::Shown, &mut out);
        out.push(Action::Foreground(Role::Draw));
        self.stage = Stage::Editing;
        out
    }

    fn on_draw_accepted(&mut self) -> Vec<Action> {
        self.on_draw_returned()
    }

    fn on_draw_cancelled(&mut self) -> Vec<Action> {
        self.on_draw_returned()
    }

    fn on_draw_returned(&mut self) -> Vec<Action> {
        if self.stage != Stage::Editing {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.set(Role::Draw, Vis::Hidden, &mut out);
        self.set(Role::Preview, Vis::Shown, &mut out);
        out.push(Action::Foreground(Role::Preview));
        self.stage = Stage::Previewing;
        out
    }

    fn on_preview_closed(&mut self) -> Vec<Action> {
        if self.stage == Stage::Idle {
            return Vec::new();
        }
        let mut out = Vec::new();
        // No orphan Draw: hide the page even if the preview was closed while
        // it was open.
        self.set(Role::Draw, Vis::Hidden, &mut out);
        self.set(Role::Panel, Vis::Shown, &mut out);
        self.preview = Vis::Hidden;
        self.stage = Stage::Idle;
        out
    }
}

/// Bring `hwnd` to the foreground even though we are not the foreground
/// process.
///
/// A bare `SetForegroundWindow` is refused whenever the calling process did
/// not receive the last input event. That is always true here: windows appear
/// after a global hotkey or a channel command, so the user was last typing in
/// some other application. The documented workaround is to attach our input
/// queue to the foreground thread's for the duration of the call; Windows
/// then treats the two as one process for the focus decision. Detach
/// immediately afterwards so the foreground thread's input state is untouched.
pub(crate) unsafe fn force_foreground(hwnd: HWND) {
    use windows_sys::Win32::System::Threading::AttachThreadInput;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
    };
    let fg = GetForegroundWindow();
    if fg.is_null() || fg == hwnd {
        SetForegroundWindow(hwnd);
        return;
    }
    let fg_thread = GetWindowThreadProcessId(fg, std::ptr::null_mut());
    let my_thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
    let attached = fg_thread != my_thread && AttachThreadInput(my_thread, fg_thread, TRUE) != 0;
    SetForegroundWindow(hwnd);
    BringWindowToTop(hwnd);
    if attached {
        AttachThreadInput(my_thread, fg_thread, FALSE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(out: &[Action], action: Action) -> bool {
        out.contains(&action)
    }

    /// Rule 1: capture start hides panel / preview / Draw so none of them
    /// cover the selection region.
    #[test]
    fn rule1_capture_start_hides_all_floating_windows() {
        let mut s = VisState::new();
        // A preview is already open from an earlier capture.
        s.preview = Vis::Shown;
        let out = s.plan(WinEvent::CaptureStart);
        assert!(has(&out, Action::Hide(Role::Panel)));
        assert!(has(&out, Action::Hide(Role::Preview)));
        assert!(has(&out, Action::Hide(Role::Draw)));
        assert_eq!(s.panel, Vis::Hidden);
        assert_eq!(s.preview, Vis::Hidden);
        assert_eq!(s.draw, Vis::Hidden);
    }

    /// Rule 1 supplement: cancelling / failing the capture restores the exact
    /// pre-entry visibility instead of leaving windows permanently hidden.
    #[test]
    fn rule1b_capture_cancelled_restores_pre_entry_visibility() {
        let mut s = VisState::new(); // panel Shown, preview Hidden, draw Hidden
        let _ = s.plan(WinEvent::CaptureStart);
        assert_eq!(s.panel, Vis::Hidden);
        let out = s.plan(WinEvent::CaptureCancelled);
        // The raw decision restores via `Restore`; `resolve` turns it into the
        // concrete Show/Hide recorded in the snapshot.
        assert!(has(&out, Action::Restore(Role::Panel)));
        let resolved = s.resolve(&out);
        assert!(has(&resolved, Action::Show(Role::Panel)));
        assert!(has(&resolved, Action::Hide(Role::Preview)));
        assert_eq!(s.panel, Vis::Shown);
        assert_eq!(s.preview, Vis::Hidden);
        assert_eq!(s.draw, Vis::Hidden);
    }

    /// Issue #21 项2: the cancel path restores the snapshot with a `Restore`
    /// action, not a plain `Show`; a plain show would force the preview back
    /// visible even when its pre-entry snapshot was hidden.
    #[test]
    fn cancelled_emits_restore_not_a_plain_show() {
        let mut s = VisState::new(); // preview Hidden on entry
        let _ = s.plan(WinEvent::CaptureStart);
        let out = s.plan(WinEvent::CaptureCancelled);
        assert!(has(&out, Action::Restore(Role::Panel)));
        assert!(has(&out, Action::Restore(Role::Preview)));
        assert!(has(&out, Action::Restore(Role::Draw)));
        assert!(
            !has(&out, Action::Show(Role::Preview)),
            "cancel must not force a plain show on the preview: {out:?}"
        );
    }

    /// Rules 4/5 return the preview with a plain `Show`, not a snapshot restore.
    #[test]
    fn draw_round_trip_uses_show_not_restore() {
        let mut s = VisState::new();
        let _ = s.plan(WinEvent::CaptureStart);
        let _ = s.plan(WinEvent::CaptureAccepted);
        let _ = s.plan(WinEvent::DrawRequested);
        let accepted = s.plan(WinEvent::DrawAccepted);
        assert!(has(&accepted, Action::Show(Role::Preview)));
        assert!(!has(&accepted, Action::Restore(Role::Preview)));

        let mut s = VisState::new();
        let _ = s.plan(WinEvent::CaptureStart);
        let _ = s.plan(WinEvent::CaptureAccepted);
        let _ = s.plan(WinEvent::DrawRequested);
        let cancelled = s.plan(WinEvent::DrawCancelled);
        assert!(has(&cancelled, Action::Show(Role::Preview)));
        assert!(!has(&cancelled, Action::Restore(Role::Preview)));
    }

    /// `Restore` resolves to the concrete visibility recorded in the snapshot,
    /// for both a Shown and a Hidden entry state.
    #[test]
    fn restore_resolves_to_snapshot_visibility() {
        // Entry: panel Shown, preview Shown, draw Hidden.
        let mut s = VisState::new();
        s.preview = Vis::Shown;
        let _ = s.plan(WinEvent::CaptureStart);
        let out = s.plan(WinEvent::CaptureCancelled);
        let resolved = s.resolve(&out);
        assert!(has(&resolved, Action::Show(Role::Panel)));
        assert!(has(&resolved, Action::Show(Role::Preview)));
        assert!(has(&resolved, Action::Hide(Role::Draw)));

        // Entry: preview Hidden (the default).
        let mut s = VisState::new();
        let _ = s.plan(WinEvent::CaptureStart);
        let out = s.plan(WinEvent::CaptureCancelled);
        let resolved = s.resolve(&out);
        assert!(has(&resolved, Action::Hide(Role::Preview)));
    }

    /// Rule 2: capture accepted shows the preview and brings it forward; the
    /// panel keeps its original policy (stays hidden until the preview closes).
    #[test]
    fn rule2_capture_accepted_shows_and_foregrounds_preview() {
        let mut s = VisState::new();
        let _ = s.plan(WinEvent::CaptureStart);
        let out = s.plan(WinEvent::CaptureAccepted);
        assert!(has(&out, Action::Show(Role::Preview)));
        assert!(has(&out, Action::Foreground(Role::Preview)));
        assert_eq!(s.preview, Vis::Shown);
        assert_eq!(s.panel, Vis::Hidden);
    }

    /// Rule 3: `D` shows + foregrounds the Draw page and hides the preview
    /// (image and HWND are retained, not destroyed).
    #[test]
    fn rule3_draw_requested_shows_draw_foregrounds_and_hides_preview() {
        let mut s = VisState::new();
        let _ = s.plan(WinEvent::CaptureStart);
        let _ = s.plan(WinEvent::CaptureAccepted);
        let out = s.plan(WinEvent::DrawRequested);
        assert!(has(&out, Action::Hide(Role::Preview)));
        assert!(has(&out, Action::Show(Role::Draw)));
        assert!(has(&out, Action::Foreground(Role::Draw)));
        assert_eq!(s.preview, Vis::Hidden);
        assert_eq!(s.draw, Vis::Shown);
    }

    /// Rule 4: Draw Accepted hides the Draw page and restores the preview,
    /// brought forward with the updated image.
    #[test]
    fn rule4_draw_accepted_hides_draw_and_restores_preview_foreground() {
        let mut s = VisState::new();
        let _ = s.plan(WinEvent::CaptureStart);
        let _ = s.plan(WinEvent::CaptureAccepted);
        let _ = s.plan(WinEvent::DrawRequested);
        let out = s.plan(WinEvent::DrawAccepted);
        assert!(has(&out, Action::Hide(Role::Draw)));
        assert!(has(&out, Action::Show(Role::Preview)));
        assert!(has(&out, Action::Foreground(Role::Preview)));
        assert_eq!(s.draw, Vis::Hidden);
        assert_eq!(s.preview, Vis::Shown);
    }

    /// Rule 5: Draw Cancelled hides the Draw page and restores the preview
    /// (original pixels are kept by the preview layer).
    #[test]
    fn rule5_draw_cancelled_hides_draw_and_restores_preview() {
        let mut s = VisState::new();
        let _ = s.plan(WinEvent::CaptureStart);
        let _ = s.plan(WinEvent::CaptureAccepted);
        let _ = s.plan(WinEvent::DrawRequested);
        let out = s.plan(WinEvent::DrawCancelled);
        assert!(has(&out, Action::Hide(Role::Draw)));
        assert!(has(&out, Action::Show(Role::Preview)));
        assert!(has(&out, Action::Foreground(Role::Preview)));
        assert_eq!(s.draw, Vis::Hidden);
        assert_eq!(s.preview, Vis::Shown);
    }

    /// Rule 6: closing the preview restores the panel and leaves no orphan
    /// Draw window.
    #[test]
    fn rule6_preview_closed_restores_panel_and_leaves_no_orphan_draw() {
        let mut s = VisState::new();
        let _ = s.plan(WinEvent::CaptureStart);
        let _ = s.plan(WinEvent::CaptureAccepted);
        let out = s.plan(WinEvent::PreviewClosed);
        assert!(has(&out, Action::Hide(Role::Draw)));
        assert!(has(&out, Action::Show(Role::Panel)));
        assert_eq!(s.draw, Vis::Hidden);
        assert_eq!(s.panel, Vis::Shown);
        assert_eq!(s.preview, Vis::Hidden);
    }

    /// Two full capture → D → save rounds back to back: the state stays
    /// correct and no orphan Draw survives the preview close.
    #[test]
    fn two_full_round_trips_leave_correct_state_without_orphan() {
        let mut s = VisState::new();
        for _ in 0..2 {
            let _ = s.plan(WinEvent::CaptureStart);
            assert_eq!(s.panel, Vis::Hidden);
            let _ = s.plan(WinEvent::CaptureAccepted);
            assert_eq!(s.preview, Vis::Shown);
            let _ = s.plan(WinEvent::DrawRequested);
            assert_eq!(s.draw, Vis::Shown);
            assert_eq!(s.preview, Vis::Hidden);
            let _ = s.plan(WinEvent::DrawAccepted);
            assert_eq!(s.draw, Vis::Hidden);
            assert_eq!(s.preview, Vis::Shown);
        }
        let _ = s.plan(WinEvent::PreviewClosed);
        assert_eq!(s.panel, Vis::Shown);
        assert_eq!(s.preview, Vis::Hidden);
        assert_eq!(s.draw, Vis::Hidden);
    }

    /// Issue #78: cancelling the Draw page or closing the preview must only
    /// emit visibility actions. The visibility layer owns no process-exit
    /// signal; breaking the shell loop stays reserved for the explicit
    /// `CMD_EXIT` command, so no close gesture can terminate the process.
    #[test]
    fn close_preview_or_draw_emit_no_process_exit_signal() {
        let mut s = VisState::new();
        let _ = s.plan(WinEvent::CaptureStart);
        let _ = s.plan(WinEvent::CaptureAccepted);
        let _ = s.plan(WinEvent::DrawRequested);

        // Draw cancelled: only Hide(Draw) + Show/Foreground(Preview).
        let cancelled = s.plan(WinEvent::DrawCancelled);
        for action in &cancelled {
            assert!(
                matches!(
                    action,
                    Action::Show(_) | Action::Hide(_) | Action::Foreground(_) | Action::Restore(_)
                ),
                "close gesture must not emit an exit action: {action:?}"
            );
        }
        assert!(has(&cancelled, Action::Hide(Role::Draw)));
        assert!(has(&cancelled, Action::Show(Role::Preview)));

        // Preview closed: only Hide(Draw) + Show(Panel).
        let closed = s.plan(WinEvent::PreviewClosed);
        for action in &closed {
            assert!(
                matches!(
                    action,
                    Action::Show(_) | Action::Hide(_) | Action::Foreground(_) | Action::Restore(_)
                ),
                "close gesture must not emit an exit action: {action:?}"
            );
        }
        assert!(has(&closed, Action::Hide(Role::Draw)));
        assert!(has(&closed, Action::Show(Role::Panel)));
    }

    #[test]
    fn cancelling_second_capture_while_previewing_keeps_preview_stage_for_close() {
        let mut s = VisState::new();
        let _ = s.plan(WinEvent::CaptureStart);
        let _ = s.plan(WinEvent::CaptureAccepted);
        assert_eq!(s.preview, Vis::Shown);
        assert_eq!(s.panel, Vis::Hidden);

        // Trigger a 2nd capture while preview is open, then cancel it.
        let _ = s.plan(WinEvent::CaptureStart);
        let cancel_actions = s.plan(WinEvent::CaptureCancelled);
        let resolved = s.resolve(&cancel_actions);
        assert!(has(&resolved, Action::Show(Role::Preview)));
        assert!(has(&resolved, Action::Hide(Role::Panel)));

        // Closing the preview afterwards must still restore the main panel.
        let closed = s.plan(WinEvent::PreviewClosed);
        assert!(
            has(&closed, Action::Show(Role::Panel)),
            "panel must be restored when preview closes after cancelled 2nd capture: {closed:?}"
        );
        assert_eq!(s.panel, Vis::Shown);
    }
}
