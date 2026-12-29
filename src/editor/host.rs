//! The Draw page's host: an egui window created **once** and kept hidden
//! until `D` asks for it.
//!
//! This answers spec 04 §6.5 directly. That section measured the original
//! at 2.6–3.2 s per `D` because it destroys and rebuilds ~53 child windows
//! on every press (`FUN_007a9d80` on exit, `FUN_00795a10` on open, plus two
//! `GWL_HWNDPARENT` changes), and prescribes:
//!
//! > build the draw page's 53 windows **once at first use**, keep them
//! > alive, and on subsequent `D` only swap the image/selection references
//! > and re-show
//!
//! Measured on this machine (`examples/spike_eframe.rs`): creating an eframe
//! window costs **205–260 ms** to its first `ui` call; re-showing an
//! already-created one costs **22–29 ms**. So the page is spawned once at
//! process start, stays idle until woken on demand via `request_repaint`, and
//! `D` pays only the re-show cost.
//!
//! **In-place contract** (spec 04 §6.4). The original hands the page the
//! *live* image object and expects it to mutate that; there is no
//! copy-back, and a Cancel must undo the page's own edits. Here the page
//! owns the pixel buffer and hands the flattened result back only on OK —
//! the caller keeps its own copy, so Cancel is a no-op by construction
//! rather than a restore.
//!
//! **Two textures.** The base grab is uploaded once on `Open`; annotations
//! live in a second, transparent RGBA buffer re-rasterised only when the
//! board actually changes. Re-uploading the base on every drag frame would
//! cost ~48 MB for a 12 Mpx grab.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use crate::config::{IconSize, SingleKeyShortcutMode};
use crate::editor::board::{self, Board, State};
use crate::editor::model::{self, Dash, Geom, SelShape};
use crate::editor::raster;
use crate::image::RgbaImage;
use egui::{Color32, ColorImage, Rect, TextureOptions, Vec2};

#[path = "host_ui/mod.rs"]
mod host_ui;
pub use host_ui::Theme;

/// What the shell asks the page to do.
pub enum Cmd {
    /// Show the page editing `image`. Taking the pixels by value is the
    /// in-place handoff of spec 04 §6.4.
    ///
    /// `t` is when the `D` keypress happened, stamped by the *sender*. The
    /// page only learns about the request on its next frame, so measuring
    /// from inside `drain` would hide up to a whole frame of latency — which
    /// is exactly the number this project is trying to hit.
    Open { image: RgbaImage, t: Instant },
    /// Hide the page, keeping the window and its tree alive for the next `D`.
    Close,
    /// Bring the page forward: show it (if hidden) and take focus. Used by
    /// the preview's `D` path so the Draw page does not end up stacked
    /// behind the preview.
    Raise,
    /// Flatten and write a PNG (harness path; the interactive save will grow
    /// a real dialog).
    Save { path: PathBuf },
    /// Refresh the toolbar/rail icon tier on the already-spawned page
    /// (issue #22): tier changes apply at runtime, no restart required.
    SetIconSize { tier: IconSize },
    /// Update single-character shortcut policy live without restarting the Draw page.
    SetSingleKeyShortcutMode { mode: SingleKeyShortcutMode },
    /// Internal completion notification posted by a background save worker
    /// thread back onto the page's command channel.
    #[cfg_attr(not(test), allow(dead_code))]
    SaveFinished { path: PathBuf, ok: bool },
    /// Re-query Windows High Contrast / system colors and refresh egui Visuals
    /// live without restarting the Draw page.
    RefreshTheme,
}

/// What the page reports back.
pub enum Result {
    /// OK pressed: `pixels` is the flattened RGBA buffer.
    Accepted {
        pixels: Vec<u8>,
        width: u32,
        height: u32,
    },
    /// Cancel pressed; the caller's copy is untouched.
    Cancelled,
    /// A save completed.
    Saved(PathBuf),
}

/// Cloneable handle the shell holds.
///
/// `Receiver` is not `Clone`, so the out channel sits behind a mutex; the
/// shell polls it, and only one thread ever does.
#[derive(Clone)]
pub struct EditorHandle {
    tx: Sender<Cmd>,
    out: std::sync::Arc<std::sync::Mutex<Receiver<Result>>>,
    ctx: std::sync::Arc<std::sync::OnceLock<egui::Context>>,
}

impl EditorHandle {
    fn send(&self, cmd: Cmd) {
        if self.tx.send(cmd).is_ok() {
            if let Some(ctx) = self.ctx.get() {
                ctx.request_repaint();
            }
        }
    }
    pub fn open(&self, image: RgbaImage) {
        self.send(Cmd::Open {
            image,
            t: Instant::now(),
        });
    }
    pub fn close(&self) {
        self.send(Cmd::Close);
    }
    /// Show + focus the page without swapping its image.
    pub fn raise(&self) {
        self.send(Cmd::Raise);
    }
    pub fn save(&self, path: PathBuf) {
        self.send(Cmd::Save { path });
    }
    /// Push a new icon tier to the page; it takes effect on the next frame.
    pub fn set_icon_size(&self, tier: IconSize) {
        self.send(Cmd::SetIconSize { tier });
    }
    /// Push a new single-character shortcut mode to the page; it takes effect on the next frame.
    pub fn set_single_key_shortcut_mode(&self, mode: SingleKeyShortcutMode) {
        self.send(Cmd::SetSingleKeyShortcutMode { mode });
    }
    /// Notify the Draw thread that Windows theme/High Contrast settings changed.
    pub fn refresh_theme(&self) {
        let _ = self.tx.send(Cmd::RefreshTheme);
    }
    /// Drain whatever the page has reported. Non-blocking.
    pub fn poll(&self) -> Vec<Result> {
        let Ok(guard) = self.out.lock() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while let Ok(r) = guard.try_recv() {
            out.push(r);
        }
        out
    }
}

/// Spawn the page on its own thread and return the shell's handle.
///
/// egui/winit needs a thread running its own message loop. On Windows that
/// thread need not be the process main thread, so the page can live beside
/// the Win32 preview instead of replacing it.
pub fn spawn(
    theme: Theme,
    icon: IconSize,
    shortcut_mode: SingleKeyShortcutMode,
) -> Option<EditorHandle> {
    let (tx, rx) = mpsc::channel();
    let (out_tx, out_rx) = mpsc::channel();
    let handle = EditorHandle {
        tx,
        out: std::sync::Arc::new(std::sync::Mutex::new(out_rx)),
        ctx: std::sync::Arc::new(std::sync::OnceLock::new()),
    };
    // A clone goes to the page thread so the in-page 另存为… button can issue
    // the same `Save` command the shell side sends through `EditorHandle::save`.
    let page_handle = handle.clone();
    std::thread::Builder::new()
        .name("draw-page".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || run(rx, out_tx, page_handle, theme, icon, shortcut_mode))
        .ok()?;
    Some(handle)
}

/// The process-wide page, created at most once.
///
/// Spec 04 §6.5's whole point is that the window tree is built once and
/// reused, so there must be exactly one page per process no matter how many
/// code paths ask for one (the shell, the preview smoke test, a future
/// toolbar button). `OnceLock` also means the ~260 ms first-frame cost is
/// paid on the first call and never again.
static PAGE: std::sync::OnceLock<Option<EditorHandle>> = std::sync::OnceLock::new();

pub fn spawn_once(
    theme: Theme,
    icon: IconSize,
    shortcut_mode: SingleKeyShortcutMode,
) -> Option<EditorHandle> {
    PAGE.get_or_init(|| spawn(theme, icon, shortcut_mode))
        .clone()
}

/// Where a Draw-page save writes, decided without touching a dialog or the
/// filesystem (issue #48). The decision is split from the Win32 dialog so
/// every branch stays headless-testable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveTarget {
    /// Write directly to this path: an explicit `FSC_RS_OUT` override, or a
    /// path the user picked in the save-as dialog.
    Direct(PathBuf),
    /// The user cancelled the dialog: write nothing, keep the page open.
    Cancelled,
}

/// Normalise an `FSC_RS_OUT` value: a present but empty or whitespace-only
/// variable is treated as unset, so a blank override can never collapse into
/// an empty/temp path.
fn env_override(env: Option<&str>) -> Option<PathBuf> {
    env.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Resolve the save target from the explicit environment override and the
/// path the user picked in the save-as dialog.
///
/// Priority: a non-empty `FSC_RS_OUT` wins over the dialog pick (harness /
/// e2e override); otherwise the picked path wins; no pick means cancel.
/// There is no silent temp-dir fallback in the editor save path (issue #48).
pub fn resolve_save_target(env: Option<&str>, dialog_pick: Option<PathBuf>) -> SaveTarget {
    match env_override(env) {
        Some(path) => SaveTarget::Direct(path),
        None => match dialog_pick {
            Some(path) => SaveTarget::Direct(path),
            None => SaveTarget::Cancelled,
        },
    }
}

/// Parent folder of a just-written path; it becomes the next save-as
/// dialog's initial folder (issue #48). A root path has no parent and maps
/// to `None` so the dialog uses its default folder.
fn parent_dir(path: &Path) -> Option<PathBuf> {
    path.parent().map(|p| p.to_path_buf())
}

/// Seed folder for the save-as dialog (issue #48). Priority: an explicit
/// `FSC_RS_OUT` bypasses the dialog entirely (handled in `resolve_save_target`);
/// the dialog opens in the last successful save directory; otherwise the
/// shell's default folder.
fn save_dialog_seed(last_save_dir: Option<PathBuf>) -> Option<PathBuf> {
    last_save_dir
}

struct Page {
    rx: Receiver<Cmd>,
    tx: Sender<Result>,
    /// Handle clone the page uses to ask the host to save. The out receiver
    /// inside it is never locked on this side.
    handle: EditorHandle,
    board: Board,
    /// The grab before annotations. Kept so an undo can re-rasterise without
    /// asking the caller for a copy.
    base: Option<RgbaImage>,
    base_tex: Option<egui::TextureHandle>,
    annot_tex: Option<egui::TextureHandle>,
    chess_tex: Option<egui::TextureHandle>,
    font: Option<ab_glyph::FontArc>,
    /// Wall clock of the frame that serviced `Open`, for the D-to-first-paint
    /// measurement.
    opened_at: Option<Instant>,
    /// Set once the frame after an `Open` has been drawn.
    reported_first_paint: bool,
    /// Mirrors the viewport's visibility. Tracked locally because it decides
    /// two things the channel cannot: whether a second `Open` should reset
    /// the board or merely re-foreground, and how hard to repaint.
    visible: bool,
    /// Set when the base pixel layer changed and `"base"` must be re-uploaded.
    base_dirty: bool,
    /// Set when vector annotations changed and `"annotations"` must be re-rasterised.
    annot_dirty: bool,
    /// Last `board.pixel_version` uploaded to `base_tex`.
    uploaded_pixel_version: u64,
    /// Persistent RGBA scratch buffer reused by `retexture` across frames to
    /// avoid allocating a fresh 4K buffer on every drag frame.
    annot_buf: Vec<u8>,
    /// One-shot diagnostics log, see `ui`.
    log_once: bool,
    /// Set on `Open` when `FSC_RS_TRACE` is set; makes the first visible
    /// frame print the toolbar button and canvas rects so a test can click
    /// the layout it actually got instead of hardcoding coordinates.
    trace_ui: bool,
    /// Like `trace_ui` but stays on for the whole session: logs pointer and
    /// tool events so a failing e2e can be told "click missed" from "board
    /// ignored the drag".
    trace_io: bool,
    /// True once we have countermanded eframe's forced first-frame show.
    ///
    /// eframe calls `window.set_visible(true)` unconditionally after the
    /// first paint (`epi_integration.rs`, "We keep hidden until we've
    /// painted something"), which defeats `with_visible(false)`. Without
    /// this the Draw window would sit on the desktop from process start.
    countered_show: bool,
    /// Last-used image directory (spec 07 §11.1 `Watermark*` persistence
    /// family, simplified to the path only): pre-selects the Insert Image
    /// dialog's initial folder. Process-lifetime; the original persists
    /// it in fsc.db.
    last_image_dir: Option<PathBuf>,
    /// Last successful save directory: pre-selects the save-as dialog's
    /// initial folder. Process-lifetime; distinct from `last_image_dir`,
    /// which seeds the Insert Image dialog (issue #48).
    last_save_dir: Option<PathBuf>,
    /// Expand-canvas panel state (spec 07 §12 `TExpandCanvas`): the
    /// modeless panel's live parameters. The original keeps them on the
    /// dialog; the board owns the applied result.
    expand: ExpandState,
    /// Whether the Expand Canvas panel is shown (spec 07 §12: modeless).
    show_expand: bool,
    status: String,
    /// Draw-page colours from `EditorBackgroundColor` / `EditorChessBoard`
    /// (spec 04 §5.2), captured when the page is spawned.
    theme: Theme,
    /// Toolbar/rail icon tier (issue #14), captured when the page is spawned.
    icon_size: IconSize,
    /// Single-character shortcut policy (WCAG 2.2 SC 2.1.4), updated live via
    /// `Cmd::SetSingleKeyShortcutMode`.
    single_key_shortcut_mode: SingleKeyShortcutMode,
    /// Request to open the canvas object context menu on the next canvas pass
    /// (triggered by keyboard `Shift+F10`).
    open_canvas_context_menu: bool,
    /// Set once the light Windows visuals + Tahoma font have been installed.
    themed: bool,
    /// Shared accessible palette (default WCAG AA light or live Windows High Contrast).
    ui_palette: crate::theme::ThemePalette,
    /// Last observed `crate::theme::generation()` applied to `egui::Visuals`.
    last_theme_gen: u64,
    /// Canvas rect size from the last frame, used by the rail's Fit button.
    canvas_size: Vec2,
    /// Emoji picker visibility (DFM `BntEmoji`).
    emoji_picker: bool,
    /// Cursor picker visibility (DFM `CursorPopupMenu`).
    cursor_picker: bool,
    /// Shadow Options dialog visibility (DFM `BntShadowSettingsClick`).
    show_shadow: bool,
    /// Last UI language applied to the viewport title (issue #49).
    last_lang: crate::i18n::Lang,
    /// In-page object clipboard for Ctrl+C / Ctrl+X / Ctrl+V.
    object_clipboard: Vec<model::DrawObject>,
    /// UI text scale factor (1.0..=2.0), independent of canvas image zoom.
    ui_text_scale: f32,
    /// Last UI text scale applied to egui `Style`.
    applied_text_scale: f32,
    /// Completion channel for background save worker jobs.
    save_tx: Sender<std::result::Result<PathBuf, ()>>,
    save_rx: Receiver<std::result::Result<PathBuf, ()>>,
    /// Whether an egui widget held keyboard focus at the end of the previous
    /// frame. Needed because `egui::Memory::begin_pass` clears focus on `Esc`
    /// before `page_ui` runs, so checking `egui_wants_keyboard_input()` alone
    /// would miss that `Esc` was cancelling an active `DragValue`/`TextEdit`.
    widget_had_focus: bool,
    /// Space/middle-button pan drag is in progress (keeps panning alive when
    /// the pointer leaves the canvas mid-drag).
    panning: bool,
    /// Tracks whether the active Draw session has unsaved edits since the last
    /// clean baseline (`Cmd::Open`, `Result::Accepted`, or `Result::Saved`).
    session_dirty: SessionDirty,
    /// True while the in-page discard-confirmation modal is open.
    confirm_discard: bool,
}

/// Session-level dirty baseline for the Draw page.
///
/// The session is dirty whenever `board.objects` is non-empty (or changed
/// since the last clean baseline), `board.undo` is non-empty (or changed),
/// or `board.pixel_version` increased after `Cmd::Open` / `Accepted` / `Saved`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SessionDirty {
    baseline_objects: usize,
    baseline_undo: usize,
    baseline_pixel_version: u64,
}

impl SessionDirty {
    fn mark_clean(&mut self, board: &Board) {
        self.baseline_objects = board.objects.len();
        self.baseline_undo = board.undo.len();
        self.baseline_pixel_version = board.pixel_version;
    }

    fn is_dirty(&self, board: &Board) -> bool {
        board.objects.len() != self.baseline_objects
            || board.undo.len() != self.baseline_undo
            || board.pixel_version != self.baseline_pixel_version
    }
}

/// The Expand Canvas panel's live state (spec 07 §12).
#[derive(Clone)]
struct ExpandState {
    /// Pixels to add (positive) or remove (negative) on each axis.
    width: i64,
    height: i64,
    /// Nine-anchor grid position, row-major 0..8 (spec 07 §12 Tag 444).
    anchor: usize,
    /// Fill colour for the new area (`ExpandCanvasColor`).
    color: Color32,
}

impl Default for ExpandState {
    fn default() -> Self {
        ExpandState {
            width: 0,
            height: 0,
            anchor: 4,
            color: Color32::WHITE,
        }
    }
}

fn run(
    rx: Receiver<Cmd>,
    tx: Sender<Result>,
    handle: EditorHandle,
    theme: Theme,
    icon: IconSize,
    shortcut_mode: SingleKeyShortcutMode,
) {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // TTextBoard.Caption (dfm/TTEXTBOARD.json): "Draw".
            .with_title(crate::i18n::t("tb.draw"))
            // TTextBoard.ClientWidth/Height = 1182x572 at 96 dpi.
            .with_inner_size([1182.0, 572.0])
            // Scrollable rail, action column, and option body allow compact
            // viewports (WCAG 2.2 SC 1.4.10 reflow on 200%-scaled displays).
            .with_min_inner_size([640.0, 400.0])
            // The whole point: the window exists before anyone presses D.
            .with_visible(false),
        // winit refuses to build an event loop off the main thread unless
        // told explicitly (winit 0.30 `event_loop.rs:190`). This page *must*
        // be off the main thread: the Win32 shell owns that thread's message
        // loop and cannot hand it to winit. `any_thread` is the sanctioned
        // escape hatch; on Windows it means the loop uses this thread's own
        // message queue, which is exactly what we want.
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::windows::EventLoopBuilderExtWindows;
            builder.with_any_thread(true);
        })),
        ..Default::default()
    };
    // A failure here used to be silent, which presented as "D does nothing"
    // with no clue why. Say it out loud.
    // The eframe `app_name` also seeds the viewport `app_id` (storage
    // identifier); the visible title already comes from `with_title` above.
    // This product does not persist eframe storage (no `App::save` /
    // `persistence_path`), so localizing the name carries no stored-state
    // tradeoff (issue #49).
    let result = eframe::run_native(
        crate::i18n::t("tb.draw"),
        options,
        Box::new(move |cc| {
            let _ = handle.ctx.set(cc.egui_ctx.clone());
            let (save_tx, save_rx) = mpsc::channel();
            let page = Page {
                rx,
                tx,
                handle,
                board: Board::new(),
                base: None,
                base_tex: None,
                annot_tex: None,
                chess_tex: None,
                font: raster::default_font(),
                opened_at: None,
                reported_first_paint: false,
                visible: false,
                base_dirty: false,
                annot_dirty: false,
                uploaded_pixel_version: 0,
                annot_buf: Vec::new(),
                countered_show: false,
                last_image_dir: None,
                last_save_dir: None,
                expand: ExpandState::default(),
                show_expand: false,
                log_once: false,
                trace_ui: false,
                trace_io: std::env::var_os("FSC_RS_TRACE").is_some(),
                status: String::new(),
                theme,
                icon_size: icon,
                single_key_shortcut_mode: shortcut_mode,
                open_canvas_context_menu: false,
                themed: false,
                ui_palette: crate::theme::current(),
                last_theme_gen: 0,
                canvas_size: Vec2::new(900.0, 480.0),
                emoji_picker: false,
                cursor_picker: false,
                show_shadow: false,
                last_lang: crate::i18n::current(),
                object_clipboard: Vec::new(),
                ui_text_scale: 1.0,
                applied_text_scale: 1.0,
                save_tx,
                save_rx,
                widget_had_focus: false,
                panning: false,
                session_dirty: SessionDirty::default(),
                confirm_discard: false,
            };
            Ok(Box::new(page) as Box<dyn eframe::App>)
        }),
    );
    match result {
        Err(e) => eprintln!("[draw] event loop failed: {e}"),
        Ok(()) => println!("[draw] page thread finished"),
    }
}

impl Page {
    // --- shell channel ---------------------------------------------------

    fn drain(&mut self, ctx: &egui::Context) {
        self.poll_save_results();
        while let Ok(cmd) = self.rx.try_recv() {
            match cmd {
                Cmd::Open { image, t } => {
                    // Already showing? Then `D` means "bring it forward", not
                    // "throw away what I drew". Resetting here would silently
                    // destroy annotations every time the user re-pressed the
                    // key, which is the opposite of spec 04 §6.5's intent.
                    if self.visible {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        continue;
                    }
                    self.base_tex = Some(upload(ctx, "base", &image));
                    self.base = Some(image);
                    self.board = Board::new();
                    self.session_dirty.mark_clean(&self.board);
                    self.confirm_discard = false;
                    self.uploaded_pixel_version = self.board.pixel_version;
                    self.base_dirty = false;
                    self.annot_dirty = true;
                    // Open at Fit: the whole image is visible and centred on
                    // the first frame. `canvas_panel` re-runs `fit` against
                    // the live canvas rect every frame while Fit mode is on,
                    // so it also survives window resizes and crop/expand
                    // until the user zooms manually.
                    self.board.fit = true;
                    self.panning = false;
                    self.reported_first_paint = false;
                    // Stamped by the sender, so this measures the real
                    // keypress-to-pixels interval rather than frame-to-frame.
                    self.opened_at = Some(t);
                    self.visible = true;
                    self.log_once = std::env::var_os("FSC_RS_TRACE").is_some();
                    self.trace_ui = std::env::var_os("FSC_RS_TRACE").is_some();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                }
                Cmd::Close => {
                    self.visible = false;
                    self.confirm_discard = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                }
                Cmd::Raise => {
                    self.visible = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Cmd::Save { path } => {
                    self.service_save(path, ctx);
                }
                Cmd::SetIconSize { tier } => {
                    self.icon_size = tier;
                }
                Cmd::SetSingleKeyShortcutMode { mode } => {
                    self.single_key_shortcut_mode = mode;
                }
                Cmd::SaveFinished { path, ok } => {
                    self.complete_save(path, ok);
                }
                Cmd::RefreshTheme => {
                    self.ui_palette = crate::theme::refresh();
                    self.last_theme_gen = crate::theme::generation();
                    self.apply_visuals(ctx);
                }
            }
        }
    }

    /// Apply the outcome of a completed background save on the UI thread.
    fn complete_save(&mut self, path: PathBuf, ok: bool) {
        if ok {
            self.last_save_dir = parent_dir(&path);
            self.mark_session_clean();
            crate::shell::record_last_saved_path_from_ui(&path);
            self.status =
                crate::i18n::t("status.saved_to").replace("{path}", &path.display().to_string());
            let _ = self.tx.send(Result::Saved(path));
        } else {
            self.status = crate::i18n::t("err.save").into();
        }
    }

    /// Apply a completed background (or synchronous `FSC_RS_OUT`) save result
    /// on the egui UI thread.
    fn apply_save_outcome(&mut self, outcome: std::result::Result<PathBuf, ()>) {
        match outcome {
            Ok(path) => self.complete_save(path, true),
            Err(()) => {
                self.status = crate::i18n::t("err.save").into();
            }
        }
    }

    /// Poll completed background save results without blocking the egui frame.
    fn poll_save_results(&mut self) {
        while let Ok(outcome) = self.save_rx.try_recv() {
            self.apply_save_outcome(outcome);
        }
    }

    /// Flatten the current board on the UI thread and offload encoding and
    /// disk I/O to the background save worker. When `FSC_RS_OUT` is set
    /// (harness / e2e override), waits for the worker job synchronously so
    /// automated tests observe the written file immediately.
    fn service_save(&mut self, path: PathBuf, ctx: &egui::Context) {
        let Some((pixels, w, h)) = self.flatten_current() else {
            self.status = "nothing to save".into();
            return;
        };
        let img = match RgbaImage::from_raw(w as usize, h as usize, pixels) {
            Some(img) => img,
            None => {
                self.status = "flatten produced a bad buffer".into();
                return;
            }
        };
        let sync_harness = env_override(
            std::env::var_os("FSC_RS_OUT")
                .and_then(|s| s.into_string().ok())
                .as_deref(),
        )
        .is_some();
        let img_arc = std::sync::Arc::new(img);
        if sync_harness {
            let res = crate::save_worker::submit_single_and_wait(img_arc, path, None);
            self.apply_save_outcome(res.map_err(|_| ()));
        } else {
            let save_tx = self.save_tx.clone();
            let repaint_ctx = ctx.clone();
            crate::save_worker::submit_single(img_arc, path, None, move |res| {
                let _ = save_tx.send(res.map_err(|_| ()));
                repaint_ctx.request_repaint();
            });
        }
    }

    #[cfg(test)]
    fn service_save_async(
        &mut self,
        path: PathBuf,
        ctx: Option<egui::Context>,
    ) -> Option<std::thread::JoinHandle<()>> {
        let Some((pixels, w, h)) = self.flatten_current() else {
            self.status = "nothing to save".into();
            return None;
        };
        let img = match RgbaImage::from_raw(w as usize, h as usize, pixels) {
            Some(img) => img,
            None => {
                self.status = "flatten produced a bad buffer".into();
                return None;
            }
        };
        let notify_tx = self.handle.tx.clone();
        let path_for_worker = path.clone();
        let payload = std::sync::Arc::new(std::sync::Mutex::new(Some(img)));
        let worker_payload = std::sync::Arc::clone(&payload);
        match std::thread::Builder::new()
            .name("draw-save".into())
            .spawn(move || {
                let ok = worker_payload
                    .lock()
                    .ok()
                    .and_then(|mut g| g.take())
                    .is_some_and(|img| img.save_owned_with_quality(&path_for_worker, 90).is_ok());
                let _ = notify_tx.send(Cmd::SaveFinished {
                    path: path_for_worker,
                    ok,
                });
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            }) {
            Ok(handle) => Some(handle),
            Err(_) => {
                let ok = payload
                    .lock()
                    .ok()
                    .and_then(|mut g| g.take())
                    .is_some_and(|img| img.save_owned_with_quality(&path, 90).is_ok());
                self.complete_save(path, ok);
                None
            }
        }
    }

    /// Ask the host to save the current board. A non-empty `FSC_RS_OUT`
    /// writes straight to that path (harness / e2e override); otherwise the
    /// save-as dialog opens, matching the preview side. A cancelled dialog
    /// writes nothing and keeps the page open (issue #48). The page services
    /// the `Save` command on its next frame and reports `Saved` back.
    fn request_save(&mut self) {
        let env = std::env::var_os("FSC_RS_OUT").and_then(|s| s.into_string().ok());
        // The env override bypasses the dialog; without it the native
        // save-as dialog picks the destination (parity with `src/preview/`).
        let pick = if env_override(env.as_deref()).is_some() {
            None
        } else {
            let mut settings = crate::shell::current_settings_snapshot();
            if let Some(dir) = save_dialog_seed(self.last_save_dir.clone()) {
                settings.last_save_as_path_w = Some(dir.to_string_lossy().into_owned());
            }
            let defaults = crate::shell::output::resolve_save_dialog_defaults(&settings);
            crate::editor::filedialog::save_image(
                &defaults.filename,
                Some(&defaults.initial_dir),
                std::ptr::null_mut(),
            )
        };
        let target = resolve_save_target(env.as_deref(), pick);
        apply_save_target_with(&self.handle, &mut self.status, target);
    }

    fn flatten_current(&self) -> Option<(Vec<u8>, u32, u32)> {
        let base = self.base.as_ref()?;
        let font = self.font.clone()?;
        // Pixel tools edit the layer in place; flatten from it when present
        // so the edited pixels are what gets handed to the caller. The
        // crop resizes the pixel layer, so its dimensions — not the base
        // grab's — are what the result must carry.
        let (data, w, h) = match self.board.pixels.as_deref() {
            Some(pixels) => (pixels, self.board.pixel_w, self.board.pixel_h),
            None => (&base.data[..], base.width, base.height),
        };
        let pixels = self.board.flatten(data, w, h, &font);
        Some((pixels, w as u32, h as u32))
    }

    /// Active canvas dimensions in image pixels: the pixel layer's size when
    /// present (after Crop, Expand Canvas, or Undo/Redo of either), falling
    /// back to the base grab's dimensions.
    pub(super) fn active_size(&self) -> Option<(usize, usize)> {
        if self.board.pixels.is_some() && self.board.pixel_w > 0 && self.board.pixel_h > 0 {
            Some((self.board.pixel_w, self.board.pixel_h))
        } else {
            self.base.as_ref().map(|b| (b.width, b.height))
        }
    }

    /// Sync `self.base` dimensions and pixels whenever `board.pixels` has
    /// changed size (after Crop, Expand Canvas, or Undo/Redo of either), so
    /// `annot_tex`, `draw_canvas`, and `base` never desync or stretch.
    pub(super) fn sync_base_dimensions(&mut self) {
        if let (Some(pixels), Some(b)) = (self.board.pixels.as_ref(), self.base.as_mut()) {
            let expected = self
                .board
                .pixel_w
                .saturating_mul(self.board.pixel_h)
                .saturating_mul(4);
            if (b.width != self.board.pixel_w || b.height != self.board.pixel_h)
                && self.board.pixel_w > 0
                && self.board.pixel_h > 0
                && pixels.len() == expected
            {
                b.width = self.board.pixel_w;
                b.height = self.board.pixel_h;
                b.data = pixels.clone();
            }
        }
    }

    /// Flatten the current canvas and copy the result to the system clipboard.
    pub(super) fn copy_to_clipboard(&mut self) {
        let Some((pixels, w, h)) = self.flatten_current() else {
            self.status = crate::i18n::t("err.copy_failed").into();
            return;
        };
        if crate::editor::clipboard::set_image(&pixels, w as usize, h as usize) {
            self.status = crate::i18n::t("status.copied").into();
        } else {
            self.status = crate::i18n::t("err.copy_failed").into();
        }
    }

    pub(super) fn copy_selected_objects(&mut self) -> bool {
        let copied: Vec<model::DrawObject> = self
            .board
            .selected
            .iter()
            .filter_map(|&i| self.board.objects.get(i).cloned())
            .collect();
        if copied.is_empty() {
            return false;
        }
        self.object_clipboard = copied;
        self.status = crate::i18n::t("status.copied").into();
        true
    }

    pub(super) fn cut_selected_objects(&mut self) -> bool {
        if !self.copy_selected_objects() {
            return false;
        }
        self.board.delete_selected();
        self.mark_annot_dirty();
        self.status = crate::i18n::t("status.cut").into();
        true
    }

    pub(super) fn paste_objects(&mut self) -> bool {
        if paste_objects_into_board(
            &mut self.board,
            &self.object_clipboard,
            Vec2::new(12.0, 12.0),
        ) {
            self.mark_annot_dirty();
            self.status = crate::i18n::t("status.pasted").into();
            true
        } else {
            false
        }
    }

    pub(super) fn duplicate_selected_objects(&mut self) -> bool {
        let copies: Vec<model::DrawObject> = self
            .board
            .selected
            .iter()
            .filter_map(|&i| self.board.objects.get(i).cloned())
            .collect();
        if paste_objects_into_board(&mut self.board, &copies, Vec2::new(12.0, 12.0)) {
            self.mark_annot_dirty();
            true
        } else {
            false
        }
    }

    pub(super) fn bring_selected_to_front(&mut self) -> bool {
        if bring_to_front_objects(&mut self.board) {
            self.mark_annot_dirty();
            true
        } else {
            false
        }
    }

    pub(super) fn send_selected_to_back(&mut self) -> bool {
        if send_to_back_objects(&mut self.board) {
            self.mark_annot_dirty();
            true
        } else {
            false
        }
    }

    /// Insert Image (spec 07 §11.1): open the file dialog, load the
    /// chosen image, and place it as a picture object at the canvas
    /// centre. The chosen file's directory becomes the dialog's initial
    /// folder next time.
    fn insert_image(&mut self) {
        let path = match crate::editor::filedialog::open_image(
            self.last_image_dir.as_deref(),
            std::ptr::null_mut(),
        ) {
            Some(p) => p,
            None => {
                self.status = "Insert Image cancelled".into();
                return;
            }
        };
        // Remember the folder for the next dialog.
        if let Some(dir) = path.parent() {
            self.last_image_dir = Some(dir.to_path_buf());
        }
        let Ok(img) = RgbaImage::load_image(&path) else {
            self.status = format!("could not load {}", path.display());
            return;
        };
        let pic = crate::editor::model::Picture::new(img.width, img.height, img.data);
        // Canvas centre in image px.
        let (aw, ah) = self.active_size().unwrap_or((1, 1));
        let cx = (aw as f32 / 2.0).max(1.0);
        let cy = (ah as f32 / 2.0).max(1.0);
        self.board.insert_picture(pic, cx, cy);
        self.mark_annot_dirty();
        self.status = format!("inserted {}", path.display());
    }

    /// Apply the Expand Canvas panel live (spec 07 §12): resize the pixel
    /// layer and re-sync `base` so the re-rasteriser, the canvas painter
    /// and the flatten path all see the new dimensions. The panel is
    /// modeless, so this runs on every parameter change.
    fn apply_expand(&mut self) {
        // The pixel layer is the canvas the expand operates on; create it
        // from the base grab on first use.
        if let Some(b) = self.base.as_ref() {
            self.board.init_pixel_layer(&b.data, b.width, b.height);
        }
        if self.board.expand_canvas(
            self.expand.width,
            self.expand.height,
            self.expand.anchor,
            self.expand.color,
        ) {
            // Re-sync base from the resized pixel layer so every consumer
            // (retexture, draw_canvas, flatten_current) sees the new size.
            if let (Some(pixels), Some(b)) = (self.board.pixels.clone(), self.base.as_mut()) {
                b.width = self.board.pixel_w;
                b.height = self.board.pixel_h;
                b.data = pixels;
            }
            self.mark_base_dirty();
        }
    }

    // --- textures --------------------------------------------------------

    pub(super) fn mark_annot_dirty(&mut self) {
        self.annot_dirty = true;
        if self.board.pixel_version != self.uploaded_pixel_version {
            self.base_dirty = true;
        }
    }

    pub(super) fn mark_base_dirty(&mut self) {
        self.base_dirty = true;
        self.annot_dirty = true;
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.base_dirty
            || self.annot_dirty
            || self.board.pixel_version != self.uploaded_pixel_version
    }

    /// True when the active Draw session has unsaved edits since the last
    /// `Cmd::Open`, `Result::Accepted`, or `Result::Saved`.
    pub(super) fn has_unsaved_edits(&self) -> bool {
        self.session_dirty.is_dirty(&self.board)
    }

    /// Record the current board state as clean and dismiss any discard modal.
    pub(super) fn mark_session_clean(&mut self) {
        self.session_dirty.mark_clean(&self.board);
        self.confirm_discard = false;
    }

    /// Handle an Esc/Cancel close request. Returns `true` when the session is
    /// clean and can close immediately, or `false` after arming the in-page
    /// discard-confirmation modal.
    pub(super) fn request_cancel(&mut self) -> bool {
        if self.has_unsaved_edits() {
            self.confirm_discard = true;
            false
        } else {
            self.confirm_discard = false;
            true
        }
    }

    /// Re-rasterise only the dirty layer(s) and upload them.
    ///
    /// Splitting `base_dirty` and `annot_dirty` guarantees that vector/annotation
    /// dragging never redundantly re-uploads the `"base"` texture, and reusing
    /// `self.annot_buf` avoids per-frame 4K buffer allocations.
    fn retexture(&mut self, ctx: &egui::Context) {
        if self.board.pixel_version != self.uploaded_pixel_version {
            self.base_dirty = true;
        }
        if !self.base_dirty && !self.annot_dirty {
            return;
        }
        self.sync_base_dimensions();
        let Some((w, h)) = self.active_size() else {
            return;
        };
        let Some(font) = self.font.clone() else {
            return;
        };
        // Pixel layer: only re-upload the base texture when pixel data changed.
        if self.base_dirty {
            if let Some(pixels) = self.board.pixels.as_ref() {
                let img = ColorImage::from_rgba_unmultiplied(
                    [self.board.pixel_w, self.board.pixel_h],
                    pixels,
                );
                self.base_tex = Some(ctx.load_texture("base", img, TextureOptions::LINEAR));
            }
            self.uploaded_pixel_version = self.board.pixel_version;
            self.base_dirty = false;
        }
        if self.annot_dirty {
            // An empty vector layer must not cost a full-size texture. The
            // annotation layer is transparent until something is drawn, and
            // uploading a zeroed image the size of the grab dominated the first
            // frame of a freshly opened page (~10 ms of memcpy for a 1080p grab).
            if self.board.objects.is_empty() {
                self.annot_tex = None;
                self.annot_dirty = false;
                return;
            }
            let needed = w * h * 4;
            let mut buf = std::mem::take(&mut self.annot_buf);
            buf.resize(needed, 0);
            buf.fill(0);
            let mut canvas = raster::Canvas::from_rgba(w, h, buf);
            let base_slice = self
                .board
                .pixels
                .as_deref()
                .or_else(|| self.base.as_ref().map(|b| b.data.as_slice()));
            self.board.paint_with_base(&mut canvas, &font, base_slice);
            let img = ColorImage::from_rgba_unmultiplied([w, h], &canvas.data);
            self.annot_tex = Some(ctx.load_texture("annotations", img, TextureOptions::LINEAR));
            self.annot_buf = canvas.data;
            self.annot_dirty = false;
        }
    }

    // --- canvas painting -------------------------------------------------

    fn draw_canvas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, rect: Rect) {
        // Clip to the canvas: the image can be larger than the viewport.
        ui.set_clip_rect(rect);
        let painter = ui.painter();

        // Mat behind the image: `EditorBackgroundColor` (0xC8C8C8 in
        // fsc.db, spec 04 §5.2) or the optional chessboard
        // (`EditorChessBoard`). A black mat made the image boundary and
        // empty space indistinguishable.
        if self.theme.chess {
            let tex = self.chess_tex.get_or_insert_with(|| {
                let dark = Color32::from_rgb(0xB4, 0xB4, 0xB4);
                let light = Color32::from_rgb(0xE8, 0xE8, 0xE8);
                let img = ColorImage::new([2, 2], vec![dark, light, light, dark]);
                ctx.load_texture("chessboard", img, TextureOptions::NEAREST_REPEAT)
            });
            let uv = Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(rect.width() / 16.0, rect.height() / 16.0),
            );
            painter.image(tex.id(), rect, uv, Color32::WHITE);
        } else {
            painter.rect_filled(rect, 0.0, self.theme.mat);
        }

        let Some((aw, ah)) = self.active_size() else {
            return;
        };
        let view = rect.size();
        // Shared layout: the renderer and the hit-test path derive the image
        // placement from this one helper so their origins agree (issue #10).
        // The helper returns a rect relative to the canvas rect's top-left;
        // the Painter has no translate transform and takes absolute screen
        // points (`egui-0.38.0/src/painter.rs:17`, `:212`), so add `rect.min`
        // exactly once here. The selection outline below and the Board's
        // recorded origin derive the same `rect.min + off` basis.
        let image_size = egui::vec2(aw as f32, ah as f32);
        let (off, img_rect_rel) =
            Board::image_layout(image_size, self.board.zoom, view, self.board.scroll);
        let img_rect = Rect::from_min_size(rect.min + off, img_rect_rel.size());
        if self.trace_io {
            eprintln!(
                "[draw] img {:.2} {:.2} {:.2} {:.2} zoom={:.2}",
                img_rect.min.x, img_rect.min.y, img_rect.max.x, img_rect.max.y, self.board.zoom
            );
        }
        let uv = Rect::from_two_pos(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));

        // 1 px boundary around the image so "where the image is" is
        // visible at a glance even when the mat colour is close to the
        // grab's own edges (issue #2 4-level #2 fix direction 2).
        painter.rect_stroke(
            img_rect,
            0.0,
            egui::Stroke::new(1.0, Color32::from_rgb(0x60, 0x60, 0x60)),
            egui::StrokeKind::Outside,
        );

        if let Some(t) = &self.base_tex {
            painter.image(t.id(), img_rect, uv, Color32::WHITE);
        }
        if let Some(t) = &self.annot_tex {
            painter.image(t.id(), img_rect, uv, Color32::WHITE);
        }

        // Selection outline + the 8 handles, drawn in screen space so they
        // stay a constant size at any zoom (spec 05 §3.2). The selection rect
        // is image px; map it to absolute screen through the shared Board
        // transform. The old code added image px onto `rect.min + off`
        // directly, dropping the zoom scale and scroll offset (issue #10).
        if let Some(r) = self.board.selection_rect() {
            let sr = self.board.image_rect_to_screen(rect.min, r);
            let blue = Color32::from_rgb(0, 120, 215);
            painter.rect_stroke(
                sr,
                0.0,
                egui::Stroke::new(1.0, blue),
                egui::StrokeKind::Inside,
            );
            let sw = sr.width().max(1.0);
            let sh = sr.height().max(1.0);
            for (fx, fy) in crate::editor::model::HANDLES {
                let p = egui::pos2(sr.min.x + fx * sw, sr.min.y + fy * sh);
                let box_ = Rect::from_center_size(p, egui::vec2(7.0, 7.0));
                painter.rect_filled(box_, 0.0, Color32::WHITE);
                painter.rect_stroke(
                    box_,
                    0.0,
                    egui::Stroke::new(1.0, blue),
                    egui::StrokeKind::Inside,
                );
            }
        }

        // Canvas selection (spec 07 §10, Select Canvas): one outline per
        // region, in the region's shape.
        let blue = Color32::from_rgb(0, 120, 215);
        if let Some(regions) = self.board.canvas_selection.as_ref() {
            // `region.rect` / `region.pts` are image px; map through the same
            // image→screen transform as the selection outline, adding
            // `rect.min` exactly once (issue #10).
            let to_screen = |p: egui::Pos2| self.board.image_point_to_screen(rect.min, p);
            for region in regions {
                match region.shape {
                    SelShape::Rectangle | SelShape::RoundRect => {
                        let sr = Rect::from_two_pos(
                            to_screen(region.rect.min),
                            to_screen(region.rect.max),
                        );
                        painter.rect_stroke(
                            sr,
                            if region.shape == SelShape::RoundRect {
                                6.0
                            } else {
                                0.0
                            },
                            egui::Stroke::new(1.0, blue),
                            egui::StrokeKind::Inside,
                        );
                    }
                    SelShape::Oval => {
                        let sr = Rect::from_two_pos(
                            to_screen(region.rect.min),
                            to_screen(region.rect.max),
                        );
                        painter.circle_stroke(
                            sr.center(),
                            sr.width().min(sr.height()) / 2.0,
                            egui::Stroke::new(1.0, blue),
                        );
                    }
                    SelShape::Freehand | SelShape::Polygon => {
                        let pts: Vec<egui::Pos2> =
                            region.pts.iter().map(|p| to_screen(*p)).collect();
                        if pts.len() >= 2 {
                            painter.add(egui::Shape::line(pts, egui::Stroke::new(1.0, blue)));
                        }
                    }
                }
            }
        }

        // Rubber band. `from` is canvas-local (recorded against the allocated
        // canvas rect); `to` is the egui absolute screen point. The old code
        // built the band straight from these two different bases, so it
        // opened on the wrong corner whenever the canvas was scrolled or
        // zoomed (issue #10). Lift the local start onto the same `rect.min`
        // absolute basis as the image rect and the selection outline.
        if self.board.state == State::RubberBand {
            if let Some(from) = self.board.rubber_from_screen() {
                if let Some(to) = ui.ctx().pointer_interact_pos() {
                    let band = Rect::from_two_pos(rect.min + from.to_vec2(), to);
                    painter.rect_stroke(
                        band,
                        0.0,
                        egui::Stroke::new(1.0, Color32::from_rgb(0, 120, 215)),
                        egui::StrokeKind::Inside,
                    );
                }
            }
        }

        // Visible live caret while editing a Text / TextBox object.
        if let Some(edit) = self.board.text_edit.as_ref() {
            if let Some(obj) = self.board.objects.iter().find(|o| o.id == edit.object_id) {
                let sr = self
                    .board
                    .image_rect_to_screen(rect.min, obj.geom.bounding());
                let z = self.board.zoom / 100.0;
                let font_px = (obj.text.size * z).max(8.0);
                let pad = 4.0 * z;
                let line_h = if obj.text.line_spacing > 0.0 {
                    obj.text.line_spacing * z
                } else {
                    font_px * 1.2
                };
                let (line_idx, before_cursor, full_line) = edit.caret_line_context();
                let before_w = ui.fonts_mut(|f| {
                    f.layout_no_wrap(
                        before_cursor.to_owned(),
                        egui::FontId::proportional(font_px),
                        Color32::WHITE,
                    )
                    .size()
                    .x
                });
                let full_w = if before_cursor.len() == full_line.len() {
                    before_w
                } else {
                    ui.fonts_mut(|f| {
                        f.layout_no_wrap(
                            full_line.to_owned(),
                            egui::FontId::proportional(font_px),
                            Color32::WHITE,
                        )
                        .size()
                        .x
                    })
                };
                let caret_x = match obj.text.align {
                    model::Align::Left => sr.min.x + pad + before_w,
                    model::Align::Center => sr.center().x - full_w * 0.5 + before_w,
                    model::Align::Right => sr.max.x - pad - full_w + before_w,
                }
                .clamp(sr.min.x + 2.0, (sr.max.x - 2.0).max(sr.min.x + 2.0));
                let caret_y = sr.min.y + pad + (line_idx as f32) * line_h;
                let blink_on = ((ctx.input(|i| i.time) * 2.0) as i64) % 2 == 0;
                if blink_on {
                    let caret_color = if obj.text.color.a() > 0 {
                        obj.text.color
                    } else {
                        Color32::BLACK
                    };
                    painter.line_segment(
                        [
                            egui::pos2(caret_x, caret_y),
                            egui::pos2(caret_x, caret_y + font_px),
                        ],
                        egui::Stroke::new(1.5, caret_color),
                    );
                }
            }
        }

        // Live size_readout overlay pill near the cursor while creating,
        // dragging, or resizing an object (spec 05 §3.2).
        if let Some((rw, rh)) = self.board.size_readout {
            let label = format!("{rw} × {rh}");
            let font_id = egui::FontId::proportional(11.0);
            let galley = ui.fonts_mut(|f| f.layout_no_wrap(label, font_id, Color32::WHITE));
            let pill_size = galley.size() + egui::vec2(10.0, 6.0);
            let anchor = ctx
                .pointer_interact_pos()
                .map(|p| p + egui::vec2(14.0, -pill_size.y - 8.0))
                .unwrap_or_else(|| rect.min + egui::vec2(8.0, 8.0));
            let x = anchor.x.clamp(
                rect.min.x + 4.0,
                (rect.max.x - pill_size.x - 4.0).max(rect.min.x + 4.0),
            );
            let y = anchor.y.clamp(
                rect.min.y + 4.0,
                (rect.max.y - pill_size.y - 4.0).max(rect.min.y + 4.0),
            );
            let pill = Rect::from_min_size(egui::pos2(x, y), pill_size);
            painter.rect_filled(pill, 3.0, Color32::from_rgba_unmultiplied(24, 24, 24, 215));
            painter.rect_stroke(
                pill,
                3.0,
                egui::Stroke::new(1.0, Color32::from_gray(160)),
                egui::StrokeKind::Inside,
            );
            painter.galley(pill.min + egui::vec2(5.0, 3.0), galley, Color32::WHITE);
        }
    }
}

/// Paste cloned objects into `board` translated by `offset`, assigning fresh
/// monotonic ids, recording one undo checkpoint, and selecting the new copies.
pub(super) fn paste_objects_into_board(
    board: &mut Board,
    copies: &[model::DrawObject],
    offset: Vec2,
) -> bool {
    if copies.is_empty() {
        return false;
    }
    board
        .undo
        .push(board::UndoSnapshot::Objects(board.objects.clone()));
    board.redo.clear();
    let next_id = board.objects.iter().map(|o| o.id).max().unwrap_or(0) + 1;
    let start = board.objects.len();
    for (id, src) in (next_id..).zip(copies) {
        let mut o = src.clone();
        o.id = id;
        o.geom.translate(offset);
        board.objects.push(o);
    }
    board.selected = (start..board.objects.len()).collect();
    board.modified = true;
    true
}

/// Move all currently selected objects to the top (end) of `board.objects`,
/// preserving their relative order and updating `board.selected`.
pub(super) fn bring_to_front_objects(board: &mut Board) -> bool {
    board.selected.sort_unstable();
    board.selected.dedup();
    board.bring_to_front()
}

/// Move all currently selected objects to the bottom (front) of `board.objects`,
/// preserving their relative order and updating `board.selected`.
pub(super) fn send_to_back_objects(board: &mut Board) -> bool {
    board.selected.sort_unstable();
    board.selected.dedup();
    board.send_to_back()
}

/// button plus a 16-colour palette popup — the simplest thing that meets
/// the requirement. (The original opens the Win32 colour dialog.)
/// The 16-colour palette the original's fly-out uses (spec 07 §13), in
/// the same order for every swatch so the e2e harness can address palette
/// entries by name (`pal red ...`).
const PALETTE: [Color32; 19] = [
    Color32::BLACK,
    Color32::WHITE,
    Color32::RED,
    Color32::GREEN,
    Color32::BLUE,
    Color32::YELLOW,
    Color32::CYAN,
    Color32::MAGENTA,
    Color32::GRAY,
    Color32::DARK_GRAY,
    Color32::LIGHT_RED,
    Color32::LIGHT_GREEN,
    Color32::LIGHT_BLUE,
    Color32::ORANGE,
    Color32::PURPLE,
    Color32::BROWN,
    Color32::from_rgb(0xFF, 0xD7, 0x00), // gold
    Color32::from_rgb(0xC0, 0xC0, 0xC0), // silver
    Color32::from_rgb(0x00, 0x80, 0x80), // teal
];

const PALETTE_NAMES: [&str; 19] = [
    "black",
    "white",
    "red",
    "green",
    "blue",
    "yellow",
    "cyan",
    "magenta",
    "gray",
    "dark gray",
    "light red",
    "light green",
    "light blue",
    "orange",
    "purple",
    "brown",
    "gold",
    "silver",
    "teal",
];

pub(super) const PALETTE_KEYS: [&str; 19] = [
    "pal.black",
    "pal.white",
    "pal.red",
    "pal.green",
    "pal.blue",
    "pal.yellow",
    "pal.cyan",
    "pal.magenta",
    "pal.gray",
    "pal.dark_gray",
    "pal.light_red",
    "pal.light_green",
    "pal.light_blue",
    "pal.orange",
    "pal.purple",
    "pal.brown",
    "pal.gold",
    "pal.silver",
    "pal.teal",
];

/// A colour swatch. `name` labels the swatch in the `FSC_RS_TRACE` log
/// ("" = unlabelled, as before); `accessible_label` provides the localized
/// name exposed via AccessKit. Palette entries are always traced with
/// their colour name, so a harness can click e.g. `pal red` after opening
/// the `opt pen color` swatch.
fn color_swatch(
    ui: &mut egui::Ui,
    color: &mut Color32,
    name: &str,
    accessible_label: &str,
) -> egui::Response {
    // 32x24 (issue #2 2-level: 24x18 was too small to hit reliably) with
    // the RGB value as a hover tooltip, so the swatch carries its own
    // colour identity instead of relying on memory.
    let swatch_border = crate::theme::current().swatch_border.to_color32();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 24.0), egui::Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, *color);
    painter.rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0, swatch_border),
        egui::StrokeKind::Middle,
    );
    if resp.has_focus() {
        host_ui::draw_focus_ring(painter, rect, 2.0);
    }
    // The RGB value as a hover tooltip, so the swatch carries its own
    // colour identity instead of relying on memory. Placement goes through
    // the shared `widget_tooltip` strategy (above, edge-flip, horizontal
    // clamp), same as every other widget (issue #49, follow-up to #26).
    let tip = format!(
        "{}({}, {}, {})",
        crate::i18n::t("fld.rgb"),
        color.r(),
        color.g(),
        color.b()
    );
    resp.widget_info(|| {
        let mut info =
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), accessible_label);
        info.current_text_value = Some(tip.clone());
        info
    });
    if resp.hovered() {
        host_ui::widget_tooltip(ui, &resp, &tip, rect);
    }
    // Palette popup anchored to the swatch; clicking a swatch in the
    // palette closes it (PopupCloseBehavior::Selection closes on any
    // interaction outside, and we also close explicitly on pick).
    let popup = egui::Popup::from_toggle_button_response(&resp);
    static TRACE_SWATCH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let trace = *TRACE_SWATCH.get_or_init(|| std::env::var_os("FSC_RS_TRACE").is_some());
    // Only the swatch itself is traced under `FSC_RS_TRACE`; palette
    // entries are traced when their popup opens (see below), so a harness
    // can address `pal red` after clicking the named swatch.
    if trace && !name.is_empty() {
        eprintln!(
            "[draw] swatch {name} {:.2} {:.2} {:.2} {:.2}",
            rect.min.x, rect.min.y, rect.max.x, rect.max.y
        );
    }
    popup.show(|ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, c) in PALETTE.iter().enumerate() {
                let (r, swatch_resp) =
                    ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                ui.painter().rect_filled(r, 2.0, *c);
                ui.painter().rect_stroke(
                    r,
                    2.0,
                    egui::Stroke::new(1.0, swatch_border),
                    egui::StrokeKind::Middle,
                );
                if swatch_resp.has_focus() {
                    host_ui::draw_focus_ring(ui.painter(), r, 2.0);
                }
                // Non-color selection cue (WCAG 1.4.1): inner contrast ring
                // plus checkmark in a contrasting ink against the swatch fill.
                if *color == *c {
                    let mark_ink = crate::theme::contrast_ink(crate::theme::Rgb::from_color32(*c))
                        .to_color32();
                    ui.painter().rect_stroke(
                        r.shrink(2.0),
                        1.0,
                        egui::Stroke::new(1.5, mark_ink),
                        egui::StrokeKind::Inside,
                    );
                    let stroke = egui::Stroke::new(2.0, mark_ink);
                    ui.painter().line_segment(
                        [
                            egui::pos2(r.min.x + 5.0, r.center().y),
                            egui::pos2(r.min.x + 8.5, r.max.y - 5.5),
                        ],
                        stroke,
                    );
                    ui.painter().line_segment(
                        [
                            egui::pos2(r.min.x + 8.5, r.max.y - 5.5),
                            egui::pos2(r.max.x - 4.5, r.min.y + 5.5),
                        ],
                        stroke,
                    );
                }
                if trace {
                    eprintln!(
                        "[draw] pal {} {:.2} {:.2} {:.2} {:.2}",
                        PALETTE_NAMES[i], r.min.x, r.min.y, r.max.x, r.max.y
                    );
                }
                // `resp.clicked()` handles standard clicks and AccessKit / UIA
                // Invoke actions; the pointer release fallback handles a click
                // on the very first frame the popup opens before hover history
                // exists.
                let clicked_here = swatch_resp.clicked()
                    || ui.input(|i| {
                        i.pointer
                            .button_released(egui::PointerButton::Primary)
                            .then(|| i.pointer.interact_pos())
                            .flatten()
                            .is_some_and(|p| r.contains(p))
                    });
                if clicked_here {
                    *color = *c;
                    ui.close();
                }
                let pal_name = crate::i18n::t(PALETTE_KEYS[i]);
                let pal_rgb = format!(
                    "{}({}, {}, {})",
                    crate::i18n::t("fld.rgb"),
                    c.r(),
                    c.g(),
                    c.b()
                );
                let selected = *color == *c;
                swatch_resp.widget_info(|| {
                    let mut info = egui::WidgetInfo::selected(
                        egui::Role::Button,
                        ui.is_enabled(),
                        selected,
                        pal_name,
                    );
                    info.current_text_value = Some(pal_rgb.clone());
                    info
                });
                let pal_tip = format!("{} — {}", pal_name, pal_rgb);
                host_ui::widget_tooltip(ui, &swatch_resp, &pal_tip, r);
            }
        });
        // Inline editor (spec 07 §13: the fly-out carries a 19-swatch
        // list plus an edit panel, not just a fixed palette).
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(crate::i18n::t("fld.rgb"));
            let mut r = color.r() as u32;
            let mut g = color.g() as u32;
            let mut b = color.b() as u32;
            let mut changed = false;
            changed |= ui
                .add(egui::DragValue::new(&mut r).range(0..=255))
                .changed();
            changed |= ui
                .add(egui::DragValue::new(&mut g).range(0..=255))
                .changed();
            changed |= ui
                .add(egui::DragValue::new(&mut b).range(0..=255))
                .changed();
            if changed {
                *color = Color32::from_rgb(r as u8, g as u8, b as u8);
            }
        });
        ui.horizontal(|ui| {
            ui.label(crate::i18n::t("fld.hex"));
            let mut hex = format!("{:02X}{:02X}{:02X}", color.r(), color.g(), color.b());
            if ui
                .add(egui::TextEdit::singleline(&mut hex).desired_width(70.0))
                .changed()
            {
                let h = hex.trim_start_matches('#');
                if h.len() == 6 {
                    if let (Ok(r), Ok(g), Ok(b)) = (
                        u8::from_str_radix(&h[0..2], 16),
                        u8::from_str_radix(&h[2..4], 16),
                        u8::from_str_radix(&h[4..6], 16),
                    ) {
                        *color = Color32::from_rgb(r, g, b);
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(crate::i18n::t("fld.more"));
            egui::color_picker::color_edit_button_srgba(
                ui,
                color,
                egui::color_picker::Alpha::Opaque,
            );
        });
    });
    resp
}

fn dash_label(d: Dash) -> &'static str {
    crate::i18n::t(match d {
        Dash::Solid => "dash.solid",
        Dash::Dot => "dash.dot",
        Dash::Dash => "dash.dash",
        Dash::DashDot => "dash.dash_dot",
        Dash::DashDotDot => "dash.dash_dot_dot",
    })
}

/// Cap-shape i18n key for an `EndStyle` A/B value (spec 06 §3.1; the glyph
/// geometry itself is [U], the names come from `raster::stroke_cap`:
/// 0 = flat end, 1 = square block, 2 = round dot).
fn cap_key(v: u8) -> &'static str {
    match v {
        0 => "cap.flat",
        1 => "cap.block",
        _ => "cap.dot",
    }
}

/// The End combo's display label for one `END_STYLES` index, resolved for an
/// explicit language. Index 9 carries the `+0x194` special bit, which the
/// renderer does not consume, so it shares index 8's label plus `*`.
fn end_label_for(lang: crate::i18n::Lang, i: usize) -> String {
    let e = model::END_STYLES[i.min(9)];
    let a = crate::i18n::tr(lang, cap_key(e.a));
    let b = crate::i18n::tr(lang, cap_key(e.b));
    if e.special {
        format!("{a} / {b} *")
    } else {
        format!("{a} / {b}")
    }
}

/// Current-process-language wrapper around [`end_label_for`].
fn end_label(i: usize) -> String {
    end_label_for(crate::i18n::current(), i)
}

fn upload(ctx: &egui::Context, name: &'static str, img: &RgbaImage) -> egui::TextureHandle {
    let ci = ColorImage::from_rgba_unmultiplied([img.width, img.height], &img.data);
    ctx.load_texture(name, ci, TextureOptions::LINEAR)
}

impl eframe::App for Page {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let lang = crate::i18n::current();
        if lang != self.last_lang {
            self.last_lang = lang;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Title(
                crate::i18n::t("tb.draw").to_string(),
            ));
        }
        // The whole Draw-page shell lives in `host_ui`; this impl only
        // keeps eframe's entry point next to the channel plumbing.
        self.page_ui(ui);
    }
}

fn apply_save_target_with(handle: &EditorHandle, status: &mut String, target: SaveTarget) {
    match target {
        SaveTarget::Direct(path) => handle.save(path),
        SaveTarget::Cancelled => {
            // The user backed out of the dialog: write nothing and say so
            // in the status strip.
            *status = crate::i18n::t("status.save_cancelled").into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        end_label, end_label_for, parent_dir, resolve_save_target, save_dialog_seed, Board, Cmd,
        EditorHandle, ExpandState, Geom, IconSize, Page, Result, RgbaImage, SaveTarget,
        SessionDirty, Theme, Vec2,
    };
    use crate::editor::{model, raster};
    use crate::i18n::Lang;
    use std::path::PathBuf;

    /// Issue #50 项4: End combo labels are pinned against a hand-written
    /// snapshot per language. The previous expectation was rebuilt from the
    /// same `END_STYLES` table under test — a self-aligned check that cannot
    /// catch a mapping drift. Any change to the cap A/B mapping, the `cap.*`
    /// translations, or the special-bit marker must surface as a snapshot
    /// diff here instead of passing silently.
    #[test]
    fn end_labels_pinned_snapshot() {
        let zh: [&str; 10] = [
            "平直 / 平直",
            "平直 / 圆点",
            "圆点 / 圆点",
            "平直 / 方块",
            "圆点 / 方块",
            "方块 / 圆点",
            "圆点 / 平直",
            "方块 / 方块",
            "方块 / 平直",
            "方块 / 平直 *",
        ];
        let en: [&str; 10] = [
            "Flat / Flat",
            "Flat / Dot",
            "Dot / Dot",
            "Flat / Block",
            "Dot / Block",
            "Block / Dot",
            "Dot / Flat",
            "Block / Block",
            "Block / Flat",
            "Block / Flat *",
        ];
        for (i, &expected) in zh.iter().enumerate() {
            assert_eq!(
                end_label_for(Lang::ZhCn, i),
                expected,
                "ZhCn END_STYLES index {i}"
            );
        }
        for (i, &expected) in en.iter().enumerate() {
            assert_eq!(
                end_label_for(Lang::EnUs, i),
                expected,
                "EnUs END_STYLES index {i}"
            );
        }
        // Out-of-range clamps to the last entry instead of panicking.
        assert_eq!(end_label_for(Lang::ZhCn, 99), end_label_for(Lang::ZhCn, 9));
        // The current-language wrapper stays consistent with the ZhCn default.
        assert_eq!(end_label(0), end_label_for(Lang::ZhCn, 0));
    }

    /// Issue #21 项3: the save chain round-trips through the channel —
    /// `save` issues `Cmd::Save` inbound, and the page's `Result::Saved`
    /// reply is consumed by `poll()` on the host side. This is the channel
    /// plumbing behind the in-page 另存为… trigger and the preview consumer.
    #[test]
    fn save_command_round_trips_and_saved_result_is_pollable() {
        use std::sync::mpsc;
        use std::sync::{Arc, Mutex};

        let (tx, rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();
        let handle = EditorHandle {
            tx,
            out: Arc::new(Mutex::new(out_rx)),
            ctx: Arc::new(std::sync::OnceLock::new()),
        };

        // `save` issues the `Cmd::Save` command on the inbound channel.
        let path = std::env::temp_dir().join("fsc-rs-rt.png");
        handle.save(path.clone());
        let cmd = rx.try_recv().expect("Save command must reach the page");
        match cmd {
            Cmd::Save { path: p } => assert_eq!(p, path),
            _ => panic!("expected Save command"),
        }

        // The page services the save and replies `Result::Saved`; the host
        // poll must pick that reply up instead of leaving it unconsumed.
        out_tx
            .send(Result::Saved(path.clone()))
            .expect("reply send");
        let replies = handle.poll();
        let consumed = matches!(&replies[..], [Result::Saved(p)] if *p == path);
        assert!(consumed, "Saved reply was not consumed");
    }

    /// Issue #48: the env override wins over a dialog pick — the harness /
    /// e2e path must always write to `FSC_RS_OUT`, never to the picked path.
    #[test]
    fn resolve_save_target_env_override_wins_over_dialog_pick() {
        let env = Some("C:/out/shot.png");
        let pick = Some(PathBuf::from("D:/picked.png"));
        assert_eq!(
            resolve_save_target(env, pick),
            SaveTarget::Direct(PathBuf::from("C:/out/shot.png"))
        );
    }

    /// Issue #48: with no env override, a picked dialog path is the target.
    #[test]
    fn resolve_save_target_uses_picked_path_without_env() {
        let pick = PathBuf::from("D:/picked.png");
        assert_eq!(
            resolve_save_target(None, Some(pick.clone())),
            SaveTarget::Direct(pick)
        );
    }

    /// Issue #48: cancelling the dialog (no env, no pick) resolves to
    /// `Cancelled` — no silent temp-dir write.
    #[test]
    fn resolve_save_target_cancels_when_pick_is_none() {
        assert_eq!(resolve_save_target(None, None), SaveTarget::Cancelled);
    }

    /// Issue #48: an empty / whitespace-only `FSC_RS_OUT` is treated as
    /// unset; it must not produce an empty direct path, and a pick still
    /// lands on the picked path.
    #[test]
    fn resolve_save_target_treats_empty_env_as_unset() {
        assert_eq!(resolve_save_target(Some(""), None), SaveTarget::Cancelled);
        assert_eq!(
            resolve_save_target(Some("   "), None),
            SaveTarget::Cancelled
        );
        let pick = PathBuf::from("D:/picked.png");
        assert_eq!(
            resolve_save_target(Some(""), Some(pick.clone())),
            SaveTarget::Direct(pick)
        );
    }

    /// Issue #48: a successful save's parent directory becomes the next
    /// dialog's seed folder; a root path has no parent and falls back to the
    /// dialog default.
    #[test]
    fn parent_dir_extracts_parent_folder() {
        let path = PathBuf::from("C:/out/shot.png");
        assert_eq!(parent_dir(&path), Some(PathBuf::from("C:/out")));
        assert_eq!(parent_dir(&PathBuf::from("C:/")), None);
    }

    /// Issue #48: the dialog seed is the last successful save directory; with
    /// none remembered the dialog uses its own default folder. The env
    /// override bypasses the dialog entirely and never consults this seed.
    #[test]
    fn save_dialog_seed_uses_last_saved_directory() {
        assert_eq!(save_dialog_seed(None), None);
        let dir = Some(PathBuf::from("D:/shots"));
        assert_eq!(save_dialog_seed(dir), Some(PathBuf::from("D:/shots")));
    }

    #[test]
    fn set_icon_size_command_reaches_the_page_channel() {
        use crate::config::IconSize;
        use std::sync::mpsc;
        use std::sync::{Arc, Mutex};

        let (tx, rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();
        let handle = EditorHandle {
            tx,
            out: Arc::new(Mutex::new(out_rx)),
            ctx: Arc::new(std::sync::OnceLock::new()),
        };

        // `set_icon_size` pushes the tier over the inbound channel; the page
        // applies it on the next frame (issue #22 live refresh).
        handle.set_icon_size(IconSize::XL);
        let cmd = rx
            .try_recv()
            .expect("SetIconSize command must reach the page");
        match cmd {
            Cmd::SetIconSize { tier } => assert_eq!(tier, IconSize::XL),
            _ => panic!("expected SetIconSize command"),
        }
        let _ = out_tx;
    }

    /// Issue #68: call-site contract verifying `color_swatch` actually routes
    /// its RGB tooltip through `host_ui::widget_tooltip` (and `tooltip_placement`)
    /// rather than bypassing it with `on_hover_text`.
    #[test]
    fn color_swatch_routes_tooltip_through_widget_tooltip() {
        let _ = super::host_ui::take_tooltip_calls();
        let ctx = egui::Context::default();
        let mut color = egui::Color32::from_rgb(12, 34, 56);
        let mut swatch_rect = egui::Rect::NOTHING;
        // Pass 1: lay out the swatch without hovering; tooltip must be skipped.
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            swatch_rect =
                super::color_swatch(ui, &mut color, "test", crate::i18n::t("fld.color")).rect;
        });
        out.textures_delta.clear();
        assert!(
            super::host_ui::take_tooltip_calls().is_empty(),
            "unhovered color_swatch must not run widget_tooltip"
        );

        // Pass 2: hover the swatch centre; tooltip must route through widget_tooltip.
        let hover_input = egui::RawInput {
            events: vec![egui::Event::PointerMoved(swatch_rect.center())],
            ..Default::default()
        };
        let mut out = ctx.run_ui(hover_input, |ui| {
            super::color_swatch(ui, &mut color, "test", crate::i18n::t("fld.color"));
        });
        out.textures_delta.clear();
        let calls = super::host_ui::take_tooltip_calls();
        let expected = format!("{}({}, {}, {})", crate::i18n::t("fld.rgb"), 12, 34, 56);
        assert!(
            calls.iter().any(|(text, _, _)| text == &expected),
            "color_swatch must route {expected:?} through widget_tooltip, got {calls:?}"
        );
    }

    /// Issue #85: drive the production `SaveTarget::Cancelled` branch via
    /// `apply_save_target_with`, verifying it queues no `Cmd::Save` and sets
    /// the cancelled status string. (Dismissing the save-as dialog leaves
    /// the page open; Ctrl+S no longer goes through a file dialog at all.)
    #[test]
    fn request_save_cancelled_sends_no_command_and_sets_status() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (_rtx, rrx) = std::sync::mpsc::channel();
        let handle = EditorHandle {
            tx,
            out: std::sync::Arc::new(std::sync::Mutex::new(rrx)),
            ctx: std::sync::Arc::new(std::sync::OnceLock::new()),
        };
        let mut status = String::new();

        let target = resolve_save_target(None, None);
        super::apply_save_target_with(&handle, &mut status, target);

        assert!(
            rx.try_recv().is_err(),
            "Cancelled must not enqueue Cmd::Save"
        );
        assert_eq!(status, crate::i18n::t("status.save_cancelled"));
    }

    fn test_page_with_base(w: usize, h: usize) -> Page {
        let (tx, rx) = std::sync::mpsc::channel();
        let (out_tx, out_rx) = std::sync::mpsc::channel();
        let (save_tx, save_rx) = std::sync::mpsc::channel();
        let handle = EditorHandle {
            tx,
            out: std::sync::Arc::new(std::sync::Mutex::new(out_rx)),
            ctx: std::sync::Arc::new(std::sync::OnceLock::new()),
        };
        let mut img = RgbaImage::new(w, h);
        img.data.fill(200);
        let mut board = Board::new();
        board.init_pixel_layer(&img.data, w, h);
        let font = raster::default_font().or_else(|| {
            egui::FontDefinitions::default()
                .font_data
                .values()
                .find_map(|d| {
                    ab_glyph::FontArc::try_from_vec(d.font.as_ref().as_ref().to_vec()).ok()
                })
        });
        Page {
            rx,
            tx: out_tx,
            handle,
            board,
            base: Some(img),
            base_tex: None,
            annot_tex: None,
            chess_tex: None,
            font,
            opened_at: None,
            reported_first_paint: false,
            visible: true,
            base_dirty: true,
            annot_dirty: true,
            uploaded_pixel_version: 0,
            annot_buf: Vec::new(),
            log_once: false,
            trace_ui: false,
            trace_io: false,
            countered_show: false,
            last_image_dir: None,
            last_save_dir: None,
            expand: ExpandState::default(),
            show_expand: false,
            status: String::new(),
            theme: Theme::default(),
            icon_size: IconSize::Medium,
            single_key_shortcut_mode: crate::config::SingleKeyShortcutMode::Enabled,
            open_canvas_context_menu: false,
            themed: false,
            ui_palette: crate::theme::ThemePalette::light_default(),
            last_theme_gen: 0,
            canvas_size: Vec2::new(900.0, 480.0),
            emoji_picker: false,
            cursor_picker: false,
            show_shadow: false,
            last_lang: crate::i18n::current(),
            object_clipboard: Vec::new(),
            ui_text_scale: 1.0,
            applied_text_scale: 1.0,
            save_tx,
            save_rx,
            widget_had_focus: false,
            panning: false,
            session_dirty: SessionDirty::default(),
            confirm_discard: false,
        }
    }

    #[test]
    fn retexture_separates_base_and_annot_dirty_and_reuses_annot_buf() {
        let ctx = egui::Context::default();
        let mut page = test_page_with_base(32, 24);
        let Some(_font) = page.font.as_ref() else {
            // Skip GPU-less font-free environment if no system font is installed.
            return;
        };
        // Add a vector object so annotation rasterisation runs.
        page.board.add_object(model::DrawObject::new(
            0,
            model::Kind::Rect,
            Geom::Box {
                l: 2.0,
                t: 2.0,
                r: 20.0,
                b: 16.0,
                round: 0.0,
                oval: false,
            },
        ));

        // Initial retexture uploads both base and annotations.
        page.retexture(&ctx);
        assert!(!page.base_dirty);
        assert!(!page.annot_dirty);
        let base_id_1 = page.base_tex.as_ref().map(|t| t.id());
        assert!(base_id_1.is_some());
        let buf_ptr_1 = page.annot_buf.as_ptr();
        let buf_cap_1 = page.annot_buf.capacity();
        assert_eq!(page.annot_buf.len(), 32 * 24 * 4);

        // Vector-only edit: only annot_dirty is set; base_tex is NOT re-uploaded
        // and annot_buf reuses the exact same allocation.
        page.board.objects[0].geom.translate(Vec2::new(2.0, 1.0));
        page.mark_annot_dirty();
        assert!(!page.base_dirty, "vector edit must not mark base_dirty");
        assert!(page.annot_dirty);
        page.retexture(&ctx);
        assert_eq!(
            page.base_tex.as_ref().map(|t| t.id()),
            base_id_1,
            "base texture must not be recreated on annotation-only drag"
        );
        assert_eq!(
            page.annot_buf.as_ptr(),
            buf_ptr_1,
            "annot_buf must reuse its allocation across frames"
        );
        assert_eq!(page.annot_buf.capacity(), buf_cap_1);

        // Pixel edit: board.pixel_version advances -> base_dirty becomes true
        // and base_tex is re-uploaded.
        page.board.blur_rect(0, 0, 10, 10, &model::Style::default());
        assert!(page.is_dirty());
        page.retexture(&ctx);
        assert!(!page.base_dirty);
        assert_eq!(page.uploaded_pixel_version, page.board.pixel_version);
        assert_ne!(
            page.base_tex.as_ref().map(|t| t.id()),
            base_id_1,
            "pixel edit must trigger a fresh base texture upload"
        );
    }

    #[test]
    fn editor_handle_send_wakes_bound_context() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (_out_tx, out_rx) = std::sync::mpsc::channel();
        let ctx = egui::Context::default();
        // Warm up 3 passes so a fresh egui::Context settles to idle.
        for t in [1.0, 2.0, 3.0] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    time: Some(t),
                    ..Default::default()
                },
                |_ui| {},
            );
            out.textures_delta.clear();
        }
        assert!(!ctx.has_requested_repaint());

        let ctx_lock = std::sync::Arc::new(std::sync::OnceLock::new());
        let _ = ctx_lock.set(ctx.clone());
        let handle = EditorHandle {
            tx,
            out: std::sync::Arc::new(std::sync::Mutex::new(out_rx)),
            ctx: ctx_lock,
        };

        handle.raise();
        assert!(matches!(rx.try_recv(), Ok(Cmd::Raise)));
        assert!(
            ctx.has_requested_repaint(),
            "sending a command must wake the bound egui::Context"
        );
    }

    #[test]
    fn draw_canvas_chessboard_emits_single_textured_mesh() {
        let ctx = egui::Context::default();
        let mut page = test_page_with_base(32, 24);
        page.theme.chess = true;
        // Drop base so draw_canvas paints only the chessboard background and
        // returns before drawing the image/border.
        page.base = None;
        page.board.pixels = None;

        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1600.0, 960.0));
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            page.draw_canvas(ui, &ctx, rect);
        });
        out.textures_delta.clear();

        let chess_id = page
            .chess_tex
            .as_ref()
            .expect("chess_tex must be lazily initialized")
            .id();
        let mut chess_meshes = 0usize;
        let mut total_shapes = 0usize;
        for clipped in &out.shapes {
            total_shapes += 1;
            if let egui::Shape::Mesh(mesh) = &clipped.shape {
                if mesh.texture_id == chess_id {
                    chess_meshes += 1;
                    assert_eq!(mesh.vertices.len(), 4, "single tiled quad has 4 vertices");
                    assert_eq!(mesh.indices.len(), 6, "single tiled quad has 2 triangles");
                    let max_u = mesh.vertices.iter().map(|v| v.uv.x).fold(0.0f32, f32::max);
                    let max_v = mesh.vertices.iter().map(|v| v.uv.y).fold(0.0f32, f32::max);
                    assert!((max_u - rect.width() / 16.0).abs() < 1e-3);
                    assert!((max_v - rect.height() / 16.0).abs() < 1e-3);
                }
            }
        }
        assert_eq!(
            chess_meshes, 1,
            "chessboard must emit exactly one textured mesh"
        );
        assert!(
            total_shapes <= 2,
            "chessboard must not emit O(W * H) quads, got {total_shapes} shapes"
        );
    }

    #[test]
    fn draw_session_dirty_tracks_objects_undo_pixels_and_resets_on_clean_events() {
        let ctx = egui::Context::default();
        let mut page = test_page_with_base(32, 24);
        page.mark_session_clean();
        assert!(!page.has_unsaved_edits(), "fresh session must be clean");
        assert!(
            page.request_cancel(),
            "clean session must close immediately on Esc/Cancel"
        );
        assert!(!page.confirm_discard);

        // Adding an annotation marks the session dirty and arms confirmation.
        page.board.add_object(model::DrawObject::new(
            1,
            model::Kind::Rect,
            Geom::Box {
                l: 2.0,
                t: 2.0,
                r: 20.0,
                b: 16.0,
                round: 0.0,
                oval: false,
            },
        ));
        assert!(page.has_unsaved_edits());
        assert!(
            !page.request_cancel(),
            "dirty session must require confirmation before closing"
        );
        assert!(page.confirm_discard);

        // Saving clears the dirty flag and dismisses confirmation without
        // removing existing objects from the board.
        let path =
            std::env::temp_dir().join(format!("fsc-rs-draw-dirty-test-{}.png", std::process::id()));
        if page.font.is_some() {
            if let Some(worker) = page.service_save_async(path.clone(), Some(ctx.clone())) {
                worker.join().expect("background save thread panicked");
                page.drain(&ctx);
            }
            let replies = page.handle.poll();
            assert!(
                matches!(&replies[..], [Result::Saved(p)] if *p == path),
                "expected Result::Saved({path:?})"
            );
            let _ = std::fs::remove_file(&path);
        } else {
            page.mark_session_clean();
        }
        assert!(!page.has_unsaved_edits(), "Saved must clear dirty state");
        assert!(!page.confirm_discard);
        assert!(page.request_cancel());

        // A subsequent pixel edit (pixel_version increase) marks dirty again.
        page.board.blur_rect(0, 0, 10, 10, &model::Style::default());
        assert!(page.has_unsaved_edits());
        assert!(!page.request_cancel());
        assert!(page.confirm_discard);

        // Accepting / reopening resets board and clears dirty state.
        page.board = Board::new();
        page.mark_session_clean();
        assert!(!page.has_unsaved_edits());
        assert!(!page.confirm_discard);
        assert!(page.request_cancel());
    }

    #[test]
    fn service_save_async_writes_atomically_off_thread_and_notifies_host() {
        let ctx = egui::Context::default();
        let mut page = test_page_with_base(16, 12);
        if page.font.is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "fsc_rs_draw_async_save_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("draw_export.png");

        let worker = page
            .service_save_async(path.clone(), Some(ctx.clone()))
            .expect("background save worker thread must spawn");
        worker.join().expect("background save thread panicked");

        // Drain the completion notification posted by the worker thread.
        page.drain(&ctx);

        assert_eq!(page.last_save_dir, Some(dir.clone()));
        let replies = page.handle.poll();
        assert!(
            matches!(&replies[..], [Result::Saved(p)] if *p == path),
            "expected Result::Saved({path:?})"
        );
        let bytes = std::fs::read(&path).expect("read exported png");
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
