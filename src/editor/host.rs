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
//! already-created one costs **22–29 ms**. So the page is spawned at process
//! start, before any capture, and `D` pays the second number.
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

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use crate::editor::board::{self, Board, OptionChange, State, TextOption, Tool};
use crate::editor::model::{self, Align, DASH_ORDER, Dash, Geom, Kind, SelShape};
use crate::editor::raster;
use crate::image::RgbaImage;
use egui::{Color32, ColorImage, Rect, TextureOptions, Vec2};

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
    /// Flatten and write a PNG (harness path; the interactive save will grow
    /// a real dialog).
    Save { path: PathBuf },
}

/// What the page reports back.
pub enum Result {
    /// OK pressed: `pixels` is the flattened RGBA buffer.
    Accepted { pixels: Vec<u8>, width: u32, height: u32 },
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
}

impl EditorHandle {
    pub fn open(&self, image: RgbaImage) {
        let _ = self.tx.send(Cmd::Open {
            image,
            t: Instant::now(),
        });
    }
    pub fn close(&self) {
        let _ = self.tx.send(Cmd::Close);
    }
    pub fn save(&self, path: PathBuf) {
        let _ = self.tx.send(Cmd::Save { path });
    }
    /// Drain whatever the page has reported. Non-blocking.
    pub fn poll(&self) -> Vec<Result> {
        let Ok(guard) = self.out.lock() else { return Vec::new() };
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
pub fn spawn() -> Option<EditorHandle> {
    let (tx, rx) = mpsc::channel();
    let (out_tx, out_rx) = mpsc::channel();
    let handle = EditorHandle {
        tx,
        out: std::sync::Arc::new(std::sync::Mutex::new(out_rx)),
    };
    std::thread::Builder::new()
        .name("draw-page".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || run(rx, out_tx))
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

pub fn spawn_once() -> Option<EditorHandle> {
    PAGE.get_or_init(spawn).clone()
}

/// True once the page thread has been started. Useful for tests that want to
/// know whether a request could possibly have been served.
pub fn is_spawned() -> bool {
    PAGE.get().is_some()
}

struct Page {
    rx: Receiver<Cmd>,
    tx: Sender<Result>,
    board: Board,
    /// The grab before annotations. Kept so an undo can re-rasterise without
    /// asking the caller for a copy.
    base: Option<RgbaImage>,
    base_tex: Option<egui::TextureHandle>,
    annot_tex: Option<egui::TextureHandle>,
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
    /// Set by any mutation that changes what the canvas must show.
    dirty: bool,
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
    /// Expand-canvas panel state (spec 07 §12 `TExpandCanvas`): the
    /// modeless panel's live parameters. The original keeps them on the
    /// dialog; the board owns the applied result.
    expand: ExpandState,
    /// Whether the Expand Canvas panel is shown (spec 07 §12: modeless).
    show_expand: bool,
    status: String,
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

fn run(rx: Receiver<Cmd>, tx: Sender<Result>) {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FastStone Draw")
            .with_inner_size([1000.0, 700.0])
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
    let result = eframe::run_native(
        "FastStone Draw",
        options,
        Box::new(move |_cc| {
            let page = Page {
                rx,
                tx,
                board: Board::new(),
                base: None,
                base_tex: None,
                annot_tex: None,
                font: raster::default_font(),
                opened_at: None,
                reported_first_paint: false,
                visible: false,
                dirty: false,
                countered_show: false,
                last_image_dir: None,
                expand: ExpandState::default(),
                show_expand: false,
                log_once: false,
                trace_ui: false,
                trace_io: std::env::var_os("FSC_RS_TRACE").is_some(),
                status: String::new(),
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
                    // Spec 05 §6: a freshly opened page shows the whole image.
                    if let Some(b) = self.base.as_ref() {
                        self.board.fit(
                            b.width as u32,
                            b.height as u32,
                            Vec2::new(980.0, 620.0),
                        );
                    }
                    self.dirty = true;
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
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                }
                Cmd::Save { path } => {
                    if let Some((pixels, w, h)) = self.flatten_current() {
                        let saved = match RgbaImage::from_raw(w as usize, h as usize, pixels) {
                            Some(img) => img.save_png(&path).is_ok(),
                            None => {
                                self.status = "flatten produced a bad buffer".into();
                                false
                            }
                        };
                        self.status = if saved {
                            format!("saved {}", path.display())
                        } else {
                            format!("could not write {}", path.display())
                        };
                        if saved {
                            let _ = self.tx.send(Result::Saved(path));
                        }
                    }
                }
            }
        }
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
        // Only PNG decodes in this build (locked stack: image crate with
        // the png feature only).
        let loaded = image::open(&path).ok().map(|img| img.to_rgba8());
        let Some(img) = loaded else {
            self.status = format!("could not load {}", path.display());
            return;
        };
        let (w, h) = (img.width() as usize, img.height() as usize);
        let pic = crate::editor::model::Picture::new(w, h, img.into_raw());
        // Canvas centre in image px.
        let cx = (self.board.pixel_w as f32 / 2.0).max(1.0);
        let cy = (self.board.pixel_h as f32 / 2.0).max(1.0);
        self.board.insert_picture(pic, cx, cy);
        self.dirty = true;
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
            self.dirty = true;
        }
    }

    // --- textures --------------------------------------------------------

    /// Re-rasterise the annotation layer and upload it. When a pixel layer
    /// exists (a pixel tool has run), the base texture is re-uploaded from
    /// it so the edited pixels are what the canvas shows.
    fn retexture(&mut self, ctx: &egui::Context) {
        let Some(base) = self.base.as_ref() else { return };
        let Some(font) = self.font.clone() else { return };
        // Pixel layer: re-upload the base texture from it when present.
        if let Some(pixels) = self.board.pixels.as_ref() {
            let img = ColorImage::from_rgba_unmultiplied(
                [self.board.pixel_w, self.board.pixel_h],
                pixels,
            );
            self.base_tex = Some(ctx.load_texture("base", img, TextureOptions::LINEAR));
        }
        // An empty vector layer must not cost a full-size texture. The
        // annotation layer is transparent until something is drawn, and
        // uploading a zeroed image the size of the grab dominated the first
        // frame of a freshly opened page (~10 ms of memcpy for a 1080p grab).
        if self.board.objects.is_empty() {
            self.annot_tex = None;
            self.dirty = false;
            return;
        }
        let mut canvas = raster::Canvas::from_rgba(base.width, base.height, vec![0; base.data.len()]);
        self.board.paint(&mut canvas, &font);
        let img = ColorImage::from_rgba_unmultiplied(
            [base.width, base.height],
            &canvas.data,
        );
        self.annot_tex = Some(ctx.load_texture(
            "annotations",
            img,
            TextureOptions::LINEAR,
        ));
        self.dirty = false;
    }

    // --- canvas painting -------------------------------------------------

    fn draw_canvas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, rect: Rect) {
        // Clip to the canvas: the image can be larger than the viewport.
        ui.set_clip_rect(rect);
        let painter = ui.painter();

        // Mat behind the image (issue #2 4-level #2 + 2-level mat): the
        // original paints the canvas area with `EditorBackgroundColor`
        // (0xC8C8C8 in fsc.db, spec 04 §5.2); a black mat made the image
        // boundary and empty space indistinguishable.
        painter.rect_filled(rect, 0.0, Color32::from_rgb(0xC8, 0xC8, 0xC8));

        let z = self.board.zoom / 100.0;
        let Some(base) = self.base.as_ref() else { return };
        let iw = base.width as f32 * z;
        let ih = base.height as f32 * z;
        let view = rect.size();
        // Scroll is free-form (arrow keys, wheel) and never clamped; a
        // stale scroll can slide the image entirely off the viewport and
        // show nothing but mat. Keep at least 1 px of the image visible,
        // and when the image fits the viewport, centre it instead of
        // leaving a mat strip on one side (clamping only when drawing,
        // never mutating `scroll`).
        let max_off_x = (iw - view.x).max(0.0);
        let max_off_y = (ih - view.y).max(0.0);
        let off = if iw <= view.x {
            Vec2::new((view.x - iw) / 2.0, -self.board.scroll.y * z)
        } else {
            Vec2::new(
                (-self.board.scroll.x * z).clamp(-max_off_x + 1.0, max_off_x - 1.0),
                -self.board.scroll.y * z,
            )
        };
        let off = Vec2::new(
            off.x,
            if ih <= view.y {
                (view.y - ih) / 2.0
            } else {
                off.y.clamp(-max_off_y + 1.0, max_off_y - 1.0)
            },
        );
        let min = rect.min.to_vec2() + off;
        let img_rect = Rect::from_two_pos(min.to_pos2(), (min + Vec2::new(iw, ih)).to_pos2());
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
        // stay a constant size at any zoom (spec 05 §3.2).
        if let Some(r) = self.board.selection_rect() {
            let o = rect.min.to_vec2() + off;
            let sr = Rect::from_two_pos(
                (o + r.min.to_vec2()).to_pos2(),
                (o + r.max.to_vec2()).to_pos2(),
            );
            let blue = Color32::from_rgb(0, 120, 215);
            painter.rect_stroke(
                sr, 0.0, egui::Stroke::new(1.0, blue), egui::StrokeKind::Inside,
            );
            let sw = sr.width().max(1.0);
            let sh = sr.height().max(1.0);
            for (fx, fy) in crate::editor::model::HANDLES {
                let p = egui::pos2(sr.min.x + fx * sw, sr.min.y + fy * sh);
                let box_ = Rect::from_center_size(p, egui::vec2(7.0, 7.0));
                painter.rect_filled(box_, 0.0, Color32::WHITE);
                painter.rect_stroke(box_, 0.0, egui::Stroke::new(1.0, blue), egui::StrokeKind::Inside);
            }
        }

        // Canvas selection (spec 07 §10, Select Canvas): one outline per
        // region, in the region's shape.
        let blue = Color32::from_rgb(0, 120, 215);
        if let Some(regions) = self.board.canvas_selection.as_ref() {
            let o = rect.min.to_vec2() + off;
            let to_screen = |p: egui::Pos2| (o + p.to_vec2()).to_pos2();
            for region in regions {
                match region.shape {
                    SelShape::Rectangle | SelShape::RoundRect => {
                        let sr = Rect::from_two_pos(to_screen(region.rect.min), to_screen(region.rect.max));
                        painter.rect_stroke(
                            sr,
                            if region.shape == SelShape::RoundRect { 6.0 } else { 0.0 },
                            egui::Stroke::new(1.0, blue),
                            egui::StrokeKind::Inside,
                        );
                    }
                    SelShape::Oval => {
                        let sr = Rect::from_two_pos(to_screen(region.rect.min), to_screen(region.rect.max));
                        painter.circle_stroke(
                            sr.center(),
                            sr.width().min(sr.height()) / 2.0,
                            egui::Stroke::new(1.0, blue),
                        );
                    }
                    SelShape::Freehand | SelShape::Polygon => {
                        let pts: Vec<egui::Pos2> = region.pts.iter().map(|p| to_screen(*p)).collect();
                        if pts.len() >= 2 {
                            painter.add(egui::Shape::line(
                                pts,
                                egui::Stroke::new(1.0, blue),
                            ));
                        }
                    }
                }
            }
        }

        // Rubber band.
        if self.board.state == State::RubberBand {
            if let Some(from) = self.board.rubber_from_screen() {
                if let Some(to) = ui.ctx().pointer_interact_pos() {
                    let band = Rect::from_two_pos(from, to);
                    painter.rect_stroke(
                        band,
                        0.0,
                        egui::Stroke::new(1.0, Color32::from_rgb(0, 120, 215)),
                        egui::StrokeKind::Inside,
                    );
                }
            }
        }
        let _ = ctx;
    }
}

/// One tool button: strong selection highlight (issue #2 3-level: the
/// current tool must be findable at a glance among the groups) plus a
/// human tooltip. Traced under `FSC_RS_TRACE` with the same format as
/// before so the e2e harness keeps working; `trace` is the caller's
/// `Page::trace_io` (the e2e contract flag), not a fresh env read.
fn tool_button(
    ui: &mut egui::Ui,
    traced: &mut Vec<(&'static str, egui::Rect)>,
    board: &mut Board,
    t: Tool,
    trace: bool,
) {
    let active = board.tool == t;
    let mut text = egui::RichText::new(t.label());
    if active {
        text = text.strong().color(Color32::WHITE);
    }
    let mut btn = egui::Button::new(text);
    if active {
        btn = btn.fill(Color32::from_rgb(0, 90, 160));
    }
    let resp = ui.add(btn);
    let resp = resp.on_hover_text(t.tooltip());
    if trace {
        traced.push((t.label(), resp.rect));
    }
    if resp.clicked() {
        if trace {
            eprintln!("[draw] tool -> {}", t.label());
        }
        board.set_tool(t);
    }
}

/// Height of the pinned status line at the viewport bottom. The canvas
/// stops `STATUS_H` above the viewport bottom so the two never overlap.
const STATUS_H: f32 = 24.0;

/// One colour swatch: a small filled rect that toggles a palette popup.
/// egui 0.38 has no built-in colour picker widget, so this is a swatch
/// button plus a 16-colour palette popup — the simplest thing that meets
/// the requirement. (The original opens the Win32 colour dialog.)
/// The 16-colour palette the original's fly-out uses (spec 07 §13), in
/// the same order for every swatch so the e2e harness can address palette
/// entries by name (`pal red ...`).
const PALETTE: [Color32; 16] = [
    Color32::BLACK, Color32::WHITE, Color32::RED, Color32::GREEN,
    Color32::BLUE, Color32::YELLOW, Color32::CYAN, Color32::MAGENTA,
    Color32::GRAY, Color32::DARK_GRAY, Color32::LIGHT_RED,
    Color32::LIGHT_GREEN, Color32::LIGHT_BLUE, Color32::ORANGE,
    Color32::PURPLE, Color32::BROWN,
];

const PALETTE_NAMES: [&str; 16] = [
    "black", "white", "red", "green", "blue", "yellow", "cyan", "magenta",
    "gray", "dark gray", "light red", "light green", "light blue",
    "orange", "purple", "brown",
];

/// A colour swatch. `name` labels the swatch in the `FSC_RS_TRACE` log
/// ("" = unlabelled, as before); palette entries are always traced with
/// their colour name, so a harness can click e.g. `pal red` after opening
/// the `opt pen color` swatch.
fn color_swatch(ui: &mut egui::Ui, color: &mut Color32, name: &str) -> egui::Response {
    // 32x24 (issue #2 2-level: 24x18 was too small to hit reliably) with
    // the RGB value as a hover tooltip, so the swatch carries its own
    // colour identity instead of relying on memory.
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 24.0), egui::Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, *color);
    painter.rect_stroke(rect, 2.0, egui::Stroke::new(1.0, Color32::GRAY), egui::StrokeKind::Middle);
    let resp = resp.on_hover_text(format!(
        "RGB({}, {}, {})",
        color.r(),
        color.g(),
        color.b()
    ));
    // Palette popup anchored to the swatch; clicking a swatch in the
    // palette closes it (PopupCloseBehavior::Selection closes on any
    // interaction outside, and we also close explicitly on pick).
    let popup = egui::Popup::from_toggle_button_response(&resp);
    let trace = std::env::var_os("FSC_RS_TRACE").is_some();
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
                let (r, _) =
                    ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                ui.painter().rect_filled(r, 2.0, *c);
                ui.painter().rect_stroke(r, 2.0, egui::Stroke::new(1.0, Color32::GRAY), egui::StrokeKind::Middle);
                if trace {
                    eprintln!(
                        "[draw] pal {} {:.2} {:.2} {:.2} {:.2}",
                        PALETTE_NAMES[i], r.min.x, r.min.y, r.max.x, r.max.y
                    );
                }
                // `resp.clicked()` needs the pointer to have been hovering
                // the swatch, but a popup opened this very frame has no
                // hover history yet — the first click would be lost. Test
                // the click position against the rect instead.
                let clicked_here = ui.input(|i| {
                    i.pointer
                        .button_released(egui::PointerButton::Primary)
                        .then(|| i.pointer.interact_pos())
                        .flatten()
                        .map_or(false, |p| r.contains(p))
                });
                if clicked_here {
                    *color = *c;
                    ui.close();
                }
            }
        });
    });
    resp
}

fn dash_label(d: Dash) -> &'static str {
    match d {
        Dash::Solid => "Solid",
        Dash::Dot => "Dot",
        Dash::Dash => "Dash",
        Dash::DashDot => "Dash dot",
        Dash::DashDotDot => "Dash dot dot",
    }
}

/// Cap-shape name for an `EndStyle` A/B value (spec 06 §3.1; the glyph
/// geometry itself is [U], the names come from `raster::stroke_cap`:
/// 0 = flat end, 1 = square block, 2 = round dot).
fn cap_name(v: u8) -> &'static str {
    match v {
        0 => "Flat",
        1 => "Block",
        _ => "Dot",
    }
}

/// The End combo's display label for one `END_STYLES` index. Derived
/// from the authoritative table (`model::END_STYLES`) instead of a
/// hand-written second list: a hand-written table drifted 8/10 in the
/// issue #2 re-verification and no test caught it. Index 9 carries the
/// `+0x194` special bit, which the renderer does not consume, so it
/// shares index 8's label.
fn end_label(i: usize) -> String {
    let e = model::END_STYLES[i.min(9)];
    if e.special {
        format!("{} / {} *", cap_name(e.a), cap_name(e.b))
    } else {
        format!("{} / {}", cap_name(e.a), cap_name(e.b))
    }
}

fn upload(ctx: &egui::Context, name: &'static str, img: &RgbaImage) -> egui::TextureHandle {
    let ci = ColorImage::from_rgba_unmultiplied([img.width, img.height], &img.data);
    ctx.load_texture(name, ci, TextureOptions::LINEAR)
}

impl eframe::App for Page {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain(&ctx);

        // egui lays out in points. If `available_size` disagrees with the
        // window's physical size divided by pixels_per_point, the toolbar is
        // being laid out for a width the window does not have and will clip.
        if self.log_once {
            self.log_once = false;
            eprintln!(
                "[draw] ui available {:?} pts @ {:.2}x",
                ui.available_size(),
                ctx.pixels_per_point()
            );
        }

        // eframe force-shows the window on its first frame, so undo that
        // until a capture actually asks for the page. See `countered_show`.
        if !self.visible && !self.countered_show {
            self.countered_show = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        // --- keyboard ----------------------------------------------------
        let mut cancel = false;
        let mut accepted = false;
        let events: Vec<egui::Event> = ctx.input(|i| i.events.clone());

        // Character input into the in-progress text edit (spec 05 §4.1):
        // egui gives no built-in editor, so the board owns the draft and
        // the host appends printable keys to it. The draft renders on the
        // object while editing; Enter commits, Esc cancels.
        let mut typed = false;
        if self.board.text_edit.is_some() {
            for ev in &events {
                if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                    let ctrl = modifiers.command || modifiers.ctrl;
                    match key {
                        egui::Key::Backspace => {
                            if let Some(edit) = self.board.text_edit.as_mut() {
                                edit.draft.pop();
                                typed = true;
                            }
                        }
                        egui::Key::Enter | egui::Key::Escape | egui::Key::Tab => {}
                        _ if ctrl => {}
                        egui::Key::ArrowLeft | egui::Key::ArrowRight
                        | egui::Key::ArrowUp | egui::Key::ArrowDown => {}
                        k => {
                            let Some(c) = board::egui_key_to_char(*k) else { continue };
                            if let Some(edit) = self.board.text_edit.as_mut() {
                                edit.draft.push(c);
                                typed = true;
                            }
                        }
                    }
                }
            }
            if typed {
                self.dirty = true;
            }
        }
        for ev in &events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = ev
            {
                let ctrl = modifiers.command || modifiers.ctrl;
                match key {
                    egui::Key::Z if ctrl => {
                        self.board.undo_step();
                        self.dirty = true;
                    }
                    egui::Key::Y if ctrl => {
                        self.board.redo_step();
                        self.dirty = true;
                    }
                    egui::Key::Escape => {
                        // Esc first backs out of whatever is in flight; only
                        // a page with nothing left to cancel closes.
                        if !self.board.on_escape() {
                            cancel = true;
                        }
                    }
                    egui::Key::Enter => {
                        if self.trace_io {
                            eprintln!(
                                "[draw] enter state={:?} editing={}",
                                self.board.state,
                                self.board.text_edit.is_some()
                            );
                        }
                        // Editing is signalled by the draft, not the state:
                        // a second pointer event can flip the state while
                        // the edit is still open.
                        if self.board.text_edit.is_some() {
                            self.board.commit_text_edit();
                            self.dirty = true;
                        } else {
                            accepted = true;
                        }
                    }
                    egui::Key::Delete | egui::Key::Backspace => {
                        if !self.board.selected.is_empty()
                            && self.board.text_edit.is_none()
                        {
                            self.board.delete_selected();
                            self.dirty = true;
                        }
                    }
                    k @ (egui::Key::ArrowLeft
                    | egui::Key::ArrowRight
                    | egui::Key::ArrowUp
                    | egui::Key::ArrowDown
                    | egui::Key::PageUp
                    | egui::Key::PageDown
                    | egui::Key::Home
                    | egui::Key::End) => {
                        if self.board.selected.is_empty() {
                            self.board.on_nav_key(*k, modifiers.shift, ui.available_size());
                        }
                    }
                    _ => {}
                }
            }
        }

        // --- toolbar -----------------------------------------------------
        // Two zones (issue #2 4-level #1 + 3-level grouping): the action
        // zone is pinned to the right end of its own row, so Cancel/OK can
        // never be wrapped away next to the tools; the tool zone wraps on
        // its own. Traced rects keep the same `[draw] btn <label> x y x y`
        // format the e2e harness parses.
        //
        // Both zones are children pinned inside one band at the top of
        // the flow. The band's height comes from the parent's own
        // `available_height` (capped): a child Ui's max_rect does NOT
        // bound the parent's cursor, so measuring the tool wrap and
        // reserving it in the parent would grow the flow until the canvas
        // child (pinned below the flow) was pushed off-screen.
        //
        // The cap is 120 px, not 80: the tool zone wraps into three
        // 20-px rows here (Select | text family | line family | shapes |
        // pixel family | Insert Image / Expand Canvas) and the action
        // zone stacks two, so anything smaller clips the last row
        // (issue #2 re-verification: p7-shot showed Insert Image /
        // Expand Canvas cut off under the option panel).
        let vp0 = ctx.viewport_rect();
        let mut traced: Vec<(&'static str, egui::Rect)> = Vec::new();

        let toolbar_h = 120.0f32.min(ui.available_height() * 0.5);
        let (full, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), toolbar_h),
            egui::Sense::hover(),
        );
        let right_w = 240.0f32.min(full.width() * 0.4);
        let right_rect =
            egui::Rect::from_two_pos(egui::pos2(full.max.x - right_w, full.min.y), full.max);
        let left_rect = egui::Rect::from_two_pos(
            full.min,
            egui::pos2(full.max.x - right_w, full.max.y),
        );

        // Tool zone: left-aligned, wraps into as many rows as fit; a
        // couple of rows is the normal case at this window width.
        let mut tool_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        tool_ui.horizontal_wrapped(|ui| {
            tool_button(ui, &mut traced, &mut self.board, Tool::Select, self.trace_io);
            ui.separator();
            // Selection / text family.
            for t in [
                Tool::SelectImage,
                Tool::Text,
                Tool::TextOvalBox,
                Tool::TextRectBox,
                Tool::Number,
            ] {
                tool_button(ui, &mut traced, &mut self.board, t, self.trace_io);
            }
            ui.separator();
            // Line family.
            for t in [
                Tool::Line,
                Tool::Line2,
                Tool::Polyline,
                Tool::LLine,
                Tool::PLine,
                Tool::Bracket,
            ] {
                tool_button(ui, &mut traced, &mut self.board, t, self.trace_io);
            }
            ui.separator();
            // Shape family.
            for t in [
                Tool::Rectangle1,
                Tool::Rectangle2,
                Tool::Ellipse1,
                Tool::Ellipse2,
                Tool::Polygon,
            ] {
                tool_button(ui, &mut traced, &mut self.board, t, self.trace_io);
            }
            ui.separator();
            // Pixel / annotation family.
            for t in [
                Tool::LMarker,
                Tool::Marker,
                Tool::Eraser,
                Tool::FloodFill,
                Tool::Blur,
                Tool::Magnifier,
            ] {
                tool_button(ui, &mut traced, &mut self.board, t, self.trace_io);
            }
            ui.separator();
            // Insert Image (spec 07 §11.1 `BntWatermark`) and Expand
            // Canvas (spec 07 §12) live with the tools: they place/modify
            // content, they are not page actions.
            if ui
                .button("Insert Image")
                .on_hover_text("Place an image file on the canvas")
                .clicked()
            {
                self.insert_image();
            }
            if ui
                .button("Expand Canvas")
                .on_hover_text("Add or remove canvas border")
                .clicked()
            {
                self.show_expand = !self.show_expand;
            }
        });
        // Action zone: right-aligned, pinned inside the same band. Two
        // horizontal rows (the child layout is right_to_left, so a
        // vertical container stacks top-down): primary actions on top,
        // undo/redo + zoom below. The zoom row carries a flexible spacer
        // so it right-aligns within the zone.
        let mut action_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        action_ui.vertical(|ui| {
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() {
                    accepted = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
            ui.horizontal(|ui| {
                ui.add_space(ui.available_width());
                if ui
                    .add_enabled(self.board.can_undo(), egui::Button::new("Undo"))
                    .clicked()
                {
                    self.board.undo_step();
                    self.dirty = true;
                }
                if ui
                    .add_enabled(self.board.can_redo(), egui::Button::new("Redo"))
                    .clicked()
                {
                    self.board.redo_step();
                    self.dirty = true;
                }
                ui.separator();
                // Zoom controls (issue #2 3-level: a bare "73%" label is
                // not an affordance). +/- step by 25 % like the wheel.
                if ui
                    .button("−")
                    .on_hover_text("Zoom out 25%")
                    .clicked()
                {
                    self.board.zoom_to((self.board.zoom - 25.0).max(10.0));
                }
                ui.label(format!("{:.0}%", self.board.zoom));
                if ui.button("+").on_hover_text("Zoom in 25%").clicked() {
                    self.board.zoom_to((self.board.zoom + 25.0).min(800.0));
                }
                if ui
                    .button("Fit")
                    .on_hover_text("Fit image to window")
                    .clicked()
                {
                    if let Some(b) = self.base.as_ref() {
                        // The canvas size, not the action zone's own
                        // (tiny) `available_size` -- the old version
                        // zoomed to near-nothing (issue #2
                        // re-verification). The canvas takes the viewport
                        // minus the toolbar band and the status line.
                        self.board.fit(
                            b.width as u32,
                            b.height as u32,
                            egui::vec2(vp0.width(), vp0.height() - full.height() - STATUS_H),
                        );
                    }
                }
                if ui.button("1:1").on_hover_text("Zoom to 100%").clicked() {
                    self.board.zoom_to(100.0);
                }
            });
        });
        ui.separator();

        // --- option panel (spec 06 §1.4/§10) -----------------------------
        // The panel edits the current tool's template, or the selected
        // object's style when exactly one object is selected. Every change
        // goes through board.apply_option, which writes the selected
        // objects + the template (spec 06 §10.1).
        let mut opt_changed = false;
        let mut style = self.board.option_style();
        // Traced control rects for the e2e harness (FSC_RS_TRACE), same
        // mechanism as the toolbar buttons.
        let mut opt_traced: Vec<(&'static str, egui::Rect)> = Vec::new();
        // Panel buttons traced every frame: the selection panel appears only
        // once the Select image tool is active, long after the one-shot
        // toolbar trace has fired.
        let mut btn_traced: Vec<(&'static str, egui::Rect)> = Vec::new();

        // Which option rows the active tool actually uses (issue #2
        // 3-level #1: a flat panel made every tool look the same and hid
        // which controls matter). Rows are grouped into families in the
        // order: shared | shapes | lines | pixel. Each row shows when it
        // is in the family *and* carries a value: `outline_width > 0` is
        // a deliberate outline even for a tool that does not consume the
        // row, and `eraser_size`/`blur_*` differ from their defaults, so
        // editing a selected object keeps working for every family.
        let tool = self.board.tool;
        let shape_tool = matches!(
            tool,
            Tool::Rectangle1
                | Tool::Rectangle2
                | Tool::Ellipse1
                | Tool::Ellipse2
                | Tool::Polygon
        );
        let line_tool = matches!(
            tool,
            Tool::Line | Tool::Line2 | Tool::Polyline | Tool::LLine | Tool::PLine | Tool::Bracket
        );
        // A selected object must keep every row reachable: `option_style`
        // returns the selected object's style, and Fill/Outline/Dash/End
        // are legal writes for it regardless of the active tool's family
        // (review B3 -- gating on the merged style alone hid the rows
        // for a hollow rectangle selected while a non-shape tool armed).
        let has_selection = !self.board.selected.is_empty();
        let show_shape =
            shape_tool || has_selection || style.fill.is_some() || style.outline_width > 0;
        let show_line =
            line_tool || has_selection || style.dash != Dash::Solid || style.end_style != 0;

        ui.horizontal_wrapped(|ui| {
            ui.strong("Style");
            ui.separator();

            // Pen width: 0..60, 0 = hairline (spec 06 §10.5).
            let mut w = style.pen_width;
            ui.label("Width");
            let wv = ui.add(egui::DragValue::new(&mut w).range(0.0..=60.0).speed(0.5));
            if self.trace_ui {
                opt_traced.push(("opt width", wv.rect));
            }
            if wv.changed() {
                opt_changed = true;
                OptionChange::PenWidth(w).apply(&mut style);
            }

            // Pen colour (object record +0x2c). Compare against the
            // previous value, not `Response::changed`: the palette popup
            // edits `pc` from inside its own Area, and the swatch's own
            // response never reports that change.
            ui.label("Color");
            let pc_prev = style.pen_color;
            let mut pc = pc_prev;
            let sw = color_swatch(ui, &mut pc, "opt pen color");
            if self.trace_ui {
                opt_traced.push(("opt color", sw.rect));
            }
            if pc != pc_prev {
                opt_changed = true;
                OptionChange::PenColor(pc).apply(&mut style);
            }

            // Fill colour (+0x3c). Unchecked = hollow (brush style 1).
            if show_shape {
            ui.label("Fill");
            let mut solid = style.fill.is_some();
            let solid_resp = ui.checkbox(&mut solid, "solid");
            if solid_resp.changed() {
                opt_changed = true;
                let fill = style.fill.unwrap_or(Color32::WHITE);
                OptionChange::Fill(if solid { Some(fill) } else { None }).apply(&mut style);
            }
            if let Some(fill) = style.fill.as_mut() {
                let f_prev = *fill;
                let mut f = f_prev;
                color_swatch(ui, &mut f, "opt fill color");
                if f != f_prev {
                    opt_changed = true;
                    OptionChange::Fill(Some(f)).apply(&mut style);
                }
            }
            }

            if show_line {
            // Dash: 5 items in the original's display order (spec 06 §3.2;
            // code->pattern is a [U] hypothesis, see model::DASH_ORDER).
            ui.label("Dash");
            let dash_idx = DASH_ORDER.iter().position(|d| *d == style.dash).unwrap_or(0);
            egui::ComboBox::from_id_salt("dash")
                .selected_text(dash_label(style.dash))
                .show_ui(ui, |ui| {
                    for (i, d) in DASH_ORDER.iter().enumerate() {
                        if ui.selectable_label(i == dash_idx, dash_label(*d)).clicked() {
                            opt_changed = true;
                            OptionChange::Dash(*d).apply(&mut style);
                        }
                    }
                });

            // End style: 10 combo items (spec 06 §3.1 [C]). Each index is
            // a (start, end) permutation of the three real cap shapes the
            // renderer draws: 0 = flat, 1 = square block, 2 = dot
            // (raster::stroke_cap). The glyphs' exact look is [U]; the
            // label names the permutation, not a bare index (issue #2
            // 4-level #4). Labels are derived from `model::END_STYLES`
            // via `end_label`, never hand-written (a hand-written table
            // drifted 8/10 and no test caught it).
            ui.label("End");
            let end_idx = style.end_style.min(9);
            egui::ComboBox::from_id_salt("end_style")
                .selected_text(end_label(end_idx))
                .width(140.0)
                .show_ui(ui, |ui| {
                    for i in 0..10 {
                        let lab = end_label(i);
                        if ui.selectable_label(i == end_idx, &lab).clicked() {
                            opt_changed = true;
                            OptionChange::EndStyle(i).apply(&mut style);
                        }
                    }
                });
            }

            // Transparency 0..100 % (spec 06 §10.2).
            ui.label("Opacity");
            let mut tr = 100u8.saturating_sub(style.transparency);
            if ui.add(egui::Slider::new(&mut tr, 0..=100).text("%")).changed() {
                opt_changed = true;
                OptionChange::Transparency(100u8.saturating_sub(tr)).apply(&mut style);
            }

            // Outline width 0..10 (spec 06 §10.5).
            if show_shape {
            ui.label("Outline");
            let mut ow = style.outline_width;
            if ui.add(egui::DragValue::new(&mut ow).range(0..=10)).changed() {
                opt_changed = true;
                OptionChange::OutlineWidth(ow).apply(&mut style);
            }
            if style.outline_width > 0 {
                let oc_prev = style.outline_color;
                let mut oc = oc_prev;
                color_swatch(ui, &mut oc, "opt outline color");
                if oc != oc_prev {
                    opt_changed = true;
                    OptionChange::OutlineColor(oc).apply(&mut style);
                }
            }
            }
        });

        // --- text options (spec 07 §2.3/§2.4/§13.5) -----------------------
        // Shown for text-family tools or a single selected text object.
        // Text options live on TextSpec, so they travel through
        // apply_text_option, not apply_option.
        let text_tool = matches!(
            self.board.tool,
            Tool::Text | Tool::TextRectBox | Tool::TextOvalBox
        );
        let single_text = self.board.selected.len() == 1
            && self.board.objects.get(self.board.selected[0]).map(
                |o| matches!(o.kind, Kind::Text | Kind::TextBox),
            ).unwrap_or(false);
        if text_tool || single_text {
            ui.separator();
            let mut ts = self.board.option_text();
            let ts_prev = ts.clone();
            ui.horizontal_wrapped(|ui| {
                ui.strong("Text");
                ui.separator();

                // Text colour.
                ui.label("Color");
                let c_prev = ts.color;
                let mut c = c_prev;
                color_swatch(ui, &mut c, "opt text color");
                if c != c_prev {
                    TextOption::Color(c).apply(&mut ts);
                }

                // Background on/off + colour (page 1).
                ui.checkbox(&mut ts.bg, "bg");
                if ts.bg {
                    let bc_prev = ts.bg_color;
                    let mut bc = bc_prev;
                    color_swatch(ui, &mut bc, "opt text bg color");
                    if bc != bc_prev {
                        ts.bg_color = bc;
                    }
                }

                // Border / outline width 0..10 (page 20 PTextBorder).
                ui.label("Outline");
                let ow_prev = ts.outline_width;
                let mut ow = ow_prev;
                if ui.add(egui::DragValue::new(&mut ow).range(0.0..=10.0)).changed() {
                    ts.outline_width = ow;
                }
                if ts.outline_width > 0.0 {
                    let oc_prev = ts.outline_color;
                    let mut oc = oc_prev;
                    color_swatch(ui, &mut oc, "opt text outline color");
                    if oc != oc_prev {
                        ts.outline_color = oc;
                    }
                }

                // Font family (spec 07 §13.5 FontNameList): a drop-down
                // list, not editable (the original swallows KeyPress), and
                // selecting an entry applies the name immediately through
                // the same dispatcher path as every other text option.
                // The list is refreshed when the panel opens (the original's
                // DropDown handler refreshes before dropping); here that is
                // the first paint of the text-tool panel, cached per frame
                // batch via egui's memory so it is not rebuilt every frame.
                ui.label("Font");
                // Enumerating the installed families is a GDI round trip;
                // do it once per process and keep the list in egui's
                // memory (the original refreshes on DropDown, which for a
                // static install set is indistinguishable from caching).
                let families: Vec<String> = ui.ctx().memory_mut(|m| {
                    let slot = m
                        .data
                        .get_temp_mut_or_default::<Vec<String>>(egui::Id::unique(
                            "fsc-rs-font-families",
                        ));
                    if slot.is_empty() {
                        *slot = raster::font_families();
                    }
                    slot.clone()
                });
                let mut cur = ts.font.clone();
                let preview = if cur.is_empty() { "(default)".to_string() } else { cur.clone() };
                egui::ComboBox::from_id_salt("text font family")
                    .selected_text(preview)
                    .width(160.0)
                    .show_ui(ui, |ui| {
                        for f in families.iter() {
                            if ui.selectable_label(*f == ts.font, f).clicked() {
                                cur = f.clone();
                            }
                        }
                    });
                if cur != ts.font {
                    ts.font = cur;
                }

                // Font size (page 20 PTextFontSize, default 10).
                ui.label("Size");
                let mut sz = ts.size;
                if ui.add(egui::DragValue::new(&mut sz).range(6.0..=72.0).speed(1.0)).changed() {
                    ts.size = sz;
                }

                // Bold / italic.
                if ui.checkbox(&mut ts.bold, "B").changed() {}
                if ui.checkbox(&mut ts.italic, "I").changed() {}

                // Alignment (font strip L/C/R).
                ui.label("Align");
                for (label, a) in [
                    ("L", Align::Left),
                    ("C", Align::Center),
                    ("R", Align::Right),
                ] {
                    if ui.selectable_label(ts.align == a, label).clicked() {
                        ts.align = a;
                    }
                }

                // Corner radius (page 1 TextRoundCorner, rectangular boxes).
                if matches!(self.board.tool, Tool::TextRectBox) || !single_text {
                    ui.label("Round");
                    let mut r = ts.round;
                    if ui.add(egui::DragValue::new(&mut r).range(0.0..=40.0).speed(0.5)).changed() {
                        ts.round = r;
                    }
                }

                // Line spacing (page 1 TextSpace, 0..60).
                ui.label("Spacing");
                let mut ls = ts.line_spacing;
                if ui.add(egui::DragValue::new(&mut ls).range(0.0..=60.0).speed(0.5)).changed() {
                    ts.line_spacing = ls;
                }
            });
            if ts != ts_prev {
                self.board.apply_text_option(&ts);
                self.dirty = true;
            }
        }

        // --- step-badge options (spec 07 §3.7) -----------------------------
        // Shown for the Number tool or a single selected Number object.
        let number_tool = self.board.tool == Tool::Number;
        let single_number = self.board.selected.len() == 1
            && self.board.objects.get(self.board.selected[0])
                .map(|o| o.kind == Kind::Number)
                .unwrap_or(false);
        if number_tool || single_number {
            ui.separator();
            let mut bs = self.board.option_badge();
            let bs_prev = bs.clone();
            ui.horizontal_wrapped(|ui| {
                ui.strong("Step");
                ui.separator();

                // Variant: numeric vs alphabetic (spec 07 §3.2).
                if ui.selectable_label(!bs.is_letter, "123").clicked() {
                    bs.is_letter = false;
                }
                if ui.selectable_label(bs.is_letter, "ABC").clicked() {
                    bs.is_letter = true;
                }

                // Value: number 0..99 or letter A..Z.
                if bs.is_letter {
                    ui.label("Letter");
                    let mut idx = bs.letter as u32;
                    if ui
                        .add(egui::DragValue::new(&mut idx).range(0..=25u32).speed(1.0))
                        .changed()
                    {
                        bs.letter = (b'A' as u32 + idx) as u8 as char;
                    }
                } else {
                    ui.label("Value");
                    let mut v = bs.value;
                    if ui.add(egui::DragValue::new(&mut v).range(0..=99u32).speed(1.0)).changed()
                    {
                        bs.value = v;
                    }
                }

                // Size level 0..2 (spec 07 §3.7 NumberSize).
                ui.label("Size");
                for (label, lvl) in [("S", 0u8), ("M", 1), ("L", 2)] {
                    if ui.selectable_label(bs.size_level == lvl, label).clicked() {
                        bs.size_level = lvl;
                    }
                }

                // Shape: round or square (spec 07 §3.7 NumberStyle).
                if ui.selectable_label(bs.round, "Round").clicked() {
                    bs.round = true;
                }
                if ui.selectable_label(!bs.round, "Square").clicked() {
                    bs.round = false;
                }

                // Three colours: border / background / glyph (spec 07 §3.7).
                ui.label("Border");
                let mut bc = bs.border;
                color_swatch(ui, &mut bc, "opt badge border");
                if bc != bs.border {
                    bs.border = bc;
                }
                ui.label("BG");
                let mut bgc = bs.bg;
                color_swatch(ui, &mut bgc, "opt badge bg");
                if bgc != bs.bg {
                    bs.bg = bgc;
                }
                ui.label("Glyph");
                let mut fc = bs.font;
                color_swatch(ui, &mut fc, "opt badge glyph");
                if fc != bs.font {
                    bs.font = fc;
                }

                // Shadow toggle.
                if ui.checkbox(&mut bs.shadow.on, "Shadow").changed() {}
            });
            if bs != bs_prev {
                self.board.apply_badge_option(&bs);
                self.dirty = true;
            }
        }

        // --- picture options (spec 07 §11.1) ---------------------------------
        // Shown when a single picture object is selected. The options are
        // the shared style record: background (the matte behind a
        // transparent PNG), transparency and shadow.
        let single_picture = self.board.selected.len() == 1
            && self.board.objects.get(self.board.selected[0])
                .map(|o| o.kind == Kind::Picture)
                .unwrap_or(false);
        if single_picture {
            ui.separator();
            let mut ps = self.board.option_style();
            let ps_prev = ps.clone();
            ui.horizontal_wrapped(|ui| {
                ui.strong("Picture");
                ui.separator();
                // Background colour (WatermarkBackground): the matte
                // behind a transparent PNG.
                ui.label("BG");
                let mut bg = ps.fill.unwrap_or(Color32::WHITE);
                color_swatch(ui, &mut bg, "opt picture bg");
                if bg != ps.fill.unwrap_or(Color32::WHITE) {
                    ps.fill = Some(bg);
                }
                // Opacity (WatermarkTrans, 0..100 % transparent).
                ui.label("Trans");
                let mut tr = ps.transparency;
                if ui
                    .add(egui::DragValue::new(&mut tr).range(0..=100u8).speed(1.0))
                    .changed()
                {
                    ps.transparency = tr;
                }
                // Shadow.
                if ui.checkbox(&mut ps.shadow.on, "Shadow").changed() {}
            });
            if ps != ps_prev {
                self.board.apply_option(&ps);
                self.dirty = true;
            }
        }

        // --- expand canvas (spec 07 §12) ------------------------------------
        // A modeless panel (the original's `TExpandCanvas`): the user can
        // keep working while it is open, and it applies live.
        if self.show_expand {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.strong("Expand");
                ui.separator();
                // "Expand by: Width x Height (pixels)" (spec 07 §12).
                ui.label("Width");
                if ui
                    .add(egui::DragValue::new(&mut self.expand.width).range(-4000..=4000).speed(1.0))
                    .changed()
                {
                    self.apply_expand();
                }
                ui.label("Height");
                if ui
                    .add(egui::DragValue::new(&mut self.expand.height).range(-4000..=4000).speed(1.0))
                    .changed()
                {
                    self.apply_expand();
                }
                // Live readout of the resulting size.
                let nw = (self.board.pixel_w as i64 + self.expand.width).max(0);
                let nh = (self.board.pixel_h as i64 + self.expand.height).max(0);
                ui.label(format!("New Canvas Size: {} x {}", nw, nh));
                // Nine-anchor grid (spec 07 §12 Tag 444): which edge/corner
                // stays fixed while the canvas grows.
                ui.label("Anchor");
                let grid = egui::Grid::new("expand_anchor").min_col_width(28.0).max_col_width(28.0);
                grid.show(ui, |ui| {
                    for row in 0..3 {
                        for col in 0..3 {
                            let idx = row * 3 + col;
                            let selected = self.expand.anchor == idx;
                            let label = if selected { "*" } else { "." };
                            if ui
                                .selectable_label(selected, label)
                                .on_hover_text(format!("anchor {idx}"))
                                .clicked()
                            {
                                self.expand.anchor = idx;
                                self.apply_expand();
                            }
                        }
                    }
                });
                // Fill colour for the new area (ExpandCanvasColor).
                ui.label("BG");
                let mut bg = self.expand.color;
                color_swatch(ui, &mut bg, "opt expand bg");
                if bg != self.expand.color {
                    self.expand.color = bg;
                    self.apply_expand();
                }
                // The edge-effect frame (UseDropShadow) is not implemented;
                // the spec's observable behaviour is re-alloc + anchored
                // paste + fill, which is what the panel drives.
            });
        }

        // --- eraser options (spec 07 §6) -----------------------------------
        // Shown for the eraser tool. Size 1..60, blur/pixelate radio.
        if self.board.tool == Tool::Eraser {
            ui.separator();
            let mut es = self.board.template(self.board.tool);
            let es_prev = es.clone();
            ui.horizontal_wrapped(|ui| {
                ui.strong("Eraser");
                ui.separator();
                ui.label("Size");
                let mut sz = es.eraser_size;
                if ui
                    .add(egui::DragValue::new(&mut sz).range(1.0..=60.0).speed(1.0))
                    .changed()
                {
                    es.eraser_size = sz;
                }
                // Blur / pixelate radio (spec 07 §6.1).
                if ui.selectable_label(es.eraser_blur, "Blur").clicked() {
                    es.eraser_blur = true;
                }
                if ui.selectable_label(!es.eraser_blur, "Pixelate").clicked() {
                    es.eraser_blur = false;
                }
            });
            if es != es_prev {
                self.board.apply_option(&es);
                self.dirty = true;
            }
        }

        // --- blur options (spec 07 §8) --------------------------------------
        // Shown for the blur tool: smooth/pixelated radio, 25/50/75/100
        // strength, rectangle/rounded/oval shape.
        if self.board.tool == Tool::Blur {
            ui.separator();
            let mut bs = self.board.option_blur();
            let bs_prev = bs.clone();
            ui.horizontal_wrapped(|ui| {
                ui.strong("Blur");
                ui.separator();
                if ui.selectable_label(bs.blur_style, "Smooth").clicked() {
                    bs.blur_style = true;
                }
                if ui.selectable_label(!bs.blur_style, "Pixelated").clicked() {
                    bs.blur_style = false;
                }
                ui.label("Strength");
                // 25% / 50% / 75% / 100% (spec 07 §8.2), level 0..3.
                let names = ["25%", "50%", "75%", "100%"];
                egui::ComboBox::from_id_salt("blur_strength")
                    .selected_text(names[bs.blur_strength.min(3) as usize])
                    .show_ui(ui, |ui| {
                        for (i, n) in names.iter().enumerate() {
                            if ui.selectable_label(bs.blur_strength as usize == i, *n).clicked() {
                                bs.blur_strength = i as u8;
                            }
                        }
                    });
                // Shape group: absent-first-two means oval (spec 07 §8.3).
                ui.label("Shape");
                if ui.selectable_label(bs.blur_shape == 0, "Rect").clicked() {
                    bs.blur_shape = 0;
                }
                if ui.selectable_label(bs.blur_shape == 1, "Round").clicked() {
                    bs.blur_shape = 1;
                }
                if ui.selectable_label(bs.blur_shape == 2, "Oval").clicked() {
                    bs.blur_shape = 2;
                }
            });
            if bs != bs_prev {
                if bs.blur_style != bs_prev.blur_style {
                    // Style toggles apply to every blur object on the page
                    // (spec 07 §8.2), then the template follows.
                    self.board.apply_blur_style(bs.blur_style);
                    let mut t = self.board.template(Tool::Blur);
                    t.blur_style = bs.blur_style;
                    self.board.set_template(Tool::Blur, &t);
                } else {
                    // Strength / shape: write the selection when one exists,
                    // else the template; re-apply live to a selected region.
                    self.board.apply_option(&bs);
                    if self.board.selected.len() == 1
                        && self.board.objects[self.board.selected[0]].kind == Kind::Blur
                    {
                        if let Some(o) = self.board.objects.get(self.board.selected[0]) {
                            let (style, geom) = (o.style.clone(), o.geom.clone());
                            if let Geom::Box { l, t, r, b, .. } = geom {
                                self.board.blur_rect(
                                    (l.floor() as i64).max(0),
                                    (t.floor() as i64).max(0),
                                    (r.ceil() as i64).min(self.board.pixel_w as i64 - 1),
                                    (b.ceil() as i64).min(self.board.pixel_h as i64 - 1),
                                    &style,
                                );
                            }
                        }
                    }
                }
                self.dirty = true;
            }
        }

        // --- flood-fill options (spec 07 §7.2) ------------------------------
        if self.board.tool == Tool::FloodFill {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.strong("Fill");
                ui.separator();
                ui.label("Color");
                let mut fc = self.board.fill_color;
                color_swatch(ui, &mut fc, "opt shadow color");
                if fc != self.board.fill_color {
                    self.board.fill_color = fc;
                }
                ui.label("Tolerance");
                let mut tol = self.board.fill_tolerance;
                if ui
                    .add(egui::DragValue::new(&mut tol).range(0..=255u8).speed(1.0))
                    .changed()
                {
                    self.board.fill_tolerance = tol;
                }
                // Reset is enabled only when the tolerance differs from the
                // default 32 (spec 07 §7.2 ToleranceReset).
                if ui.add_enabled(
                    self.board.fill_tolerance != 32,
                    egui::Button::new("Reset"),
                ).clicked() {
                    self.board.fill_tolerance = 32;
                }
            });
        }

        // --- select-canvas + spotlight (spec 07 §9-§10) --------------------
        // The Select Canvas tool draws the selection in the chosen shape;
        // the selection commands operate on it.
        if self.board.tool == Tool::SelectImage {
            ui.separator();
            // Shape picker (spec 07 §10.1 SelectionMenu tags).
            ui.horizontal_wrapped(|ui| {
                ui.strong("Shape");
                ui.separator();
                let shapes = [
                    (crate::editor::model::SelShape::Rectangle, "Rect"),
                    (crate::editor::model::SelShape::Oval, "Oval"),
                    (crate::editor::model::SelShape::Freehand, "Freehand"),
                    (crate::editor::model::SelShape::Polygon, "Polygon"),
                    (crate::editor::model::SelShape::RoundRect, "Round"),
                ];
                for (shape, label) in shapes {
                    if ui
                        .selectable_label(self.board.sel_shape == shape, label)
                        .clicked()
                    {
                        self.board.sel_shape = shape;
                    }
                }
            });
            // Spotlight parameters (spec 07 §9).
            ui.horizontal_wrapped(|ui| {
                ui.strong("Spotlight");
                ui.separator();
                ui.label("Dark");
                let mut d = self.board.spotlight_dark;
                if ui
                    .add(egui::DragValue::new(&mut d).range(0..=100u8).speed(1.0))
                    .changed()
                {
                    self.board.spotlight_dark = d;
                }
                ui.label("Blur");
                let mut b = self.board.spotlight_blur;
                if ui
                    .add(egui::DragValue::new(&mut b).range(0..=100u8).speed(1.0))
                    .changed()
                {
                    self.board.spotlight_blur = b;
                }
                ui.label("Edge");
                let mut e = self.board.spotlight_edge;
                if ui
                    .add(egui::DragValue::new(&mut e).range(0..=100u8).speed(1.0))
                    .changed()
                {
                    self.board.spotlight_edge = e;
                }
                if ui.checkbox(&mut self.board.spotlight_gray, "Gray").changed() {}
                // Reset returns the parameters to their defaults.
                if ui.button("Reset").clicked() {
                    self.board.spotlight_dark = 50;
                    self.board.spotlight_blur = 0;
                    self.board.spotlight_edge = 0;
                    self.board.spotlight_gray = false;
                }
            });
            // Selection commands (spec 07 §10.2).
            let has_sel = self
                .board
                .canvas_selection
                .as_ref()
                .map(|r| !r.is_empty())
                .unwrap_or(false);
            let polygon_sel = self
                .board
                .canvas_selection
                .as_ref()
                .map(|r| r.iter().any(|x| x.shape == crate::editor::model::SelShape::Polygon))
                .unwrap_or(false);
            ui.horizontal_wrapped(|ui| {
                ui.strong("Selection");
                ui.separator();
                let mut needs_layer = false;
                let crop_resp = ui.add_enabled(has_sel, egui::Button::new("Crop"));
                if self.trace_io {
                    btn_traced.push(("Crop", crop_resp.rect));
                }
                if crop_resp.clicked() {
                    if let Some(b) = self.base.as_ref() {
                        self.board.init_pixel_layer(&b.data, b.width, b.height);
                    }
                    if self.board.crop_selection() {
                        self.dirty = true;
                        if self.trace_io {
                            eprintln!(
                                "[draw] crop -> {}x{}",
                                self.board.pixel_w, self.board.pixel_h
                            );
                        }
                    }
                }
                if ui.add_enabled(has_sel, egui::Button::new("Delete")).clicked() {
                    if let Some(b) = self.base.as_ref() {
                        self.board.init_pixel_layer(&b.data, b.width, b.height);
                    }
                    needs_layer = true;
                    if self.board.clear_selection() {
                        self.dirty = true;
                    }
                }
                if ui.add_enabled(has_sel, egui::Button::new("Fill")).clicked() {
                    if let Some(b) = self.base.as_ref() {
                        self.board.init_pixel_layer(&b.data, b.width, b.height);
                    }
                    needs_layer = true;
                    let c = self.board.fill_color;
                    if self.board.fill_selection(c) {
                        self.dirty = true;
                    }
                }
                let _ = needs_layer;
                // The spotlight / crop commands refuse the polygon shape.
                let spot_ok = has_sel && !polygon_sel;
                if ui.add_enabled(spot_ok, egui::Button::new("Spot Light")).clicked() {
                    if let Some(b) = self.base.as_ref() {
                        self.board.init_pixel_layer(&b.data, b.width, b.height);
                    }
                    if self.board.spotlight() {
                        self.dirty = true;
                    }
                }
                if ui.add_enabled(has_sel, egui::Button::new("Clear Sel")).clicked() {
                    self.board.canvas_selection = None;
                }
                if ui.add_enabled(has_sel, egui::Button::new("Copy")).clicked() {
                    if self.board.copy_selection() {
                        self.status = "Selection copied".into();
                    }
                }
                if ui.add_enabled(has_sel, egui::Button::new("Cut")).clicked() {
                    if let Some(b) = self.base.as_ref() {
                        self.board.init_pixel_layer(&b.data, b.width, b.height);
                    }
                    if self.board.cut_selection() {
                        self.dirty = true;
                        self.status = "Selection cut".into();
                    }
                }
            });
            // Paste / Flatten do not need a selection.
            let has_clip = crate::editor::clipboard::get_image().is_some();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(has_clip, egui::Button::new("Paste"))
                    .clicked()
                {
                    if let Some(img) = crate::editor::clipboard::get_image() {
                        if let Some(b) = self.base.as_ref() {
                            self.board.init_pixel_layer(&b.data, b.width, b.height);
                        }
                        // "Current position": centre of the canvas.
                        let x = (self.board.pixel_w as i64 - img.width as i64) / 2;
                        let y = (self.board.pixel_h as i64 - img.height as i64) / 2;
                        if self.board.paste_at(&img, x.max(0), y.max(0)) {
                            self.dirty = true;
                            self.status = "Pasted".into();
                        }
                    }
                }
                let has_obj = !self.board.objects.is_empty();
                if ui
                    .add_enabled(has_obj, egui::Button::new("Flatten All"))
                    .clicked()
                {
                    if let (Some(b), Some(font)) = (self.base.as_ref(), self.font.as_ref()) {
                        self.board.init_pixel_layer(&b.data, b.width, b.height);
                        if self.board.flatten_objects(font, None) {
                            self.dirty = true;
                            self.status = "Objects flattened".into();
                        }
                    }
                }
            });
        }

        if self.trace_ui {
            for (label, r) in &opt_traced {
                eprintln!(
                    "[draw] opt {label} {:.2} {:.2} {:.2} {:.2}",
                    r.min.x, r.min.y, r.max.x, r.max.y
                );
            }
        }
        if self.trace_io {
            for (label, r) in &btn_traced {
                eprintln!(
                    "[draw] btn {label} {:.2} {:.2} {:.2} {:.2}",
                    r.min.x, r.min.y, r.max.x, r.max.y
                );
            }
        }

        if opt_changed {
            self.board.apply_option(&style);
            self.dirty = true;
        }

        // --- canvas ------------------------------------------------------
        // The old layout gave the canvas the full remaining height via
        // `allocate_at_least`, and egui laid every later panel out *below*
        // that rect -- off-screen. The panels only appeared to "wrap"
        // because they were drawn outside the viewport (issue #2
        // re-verification). The canvas is now a viewport child pinned
        // below the panels, so the panels keep the parent's flow and the
        // canvas fills whatever is left.
        //
        // The child's geometry, computed once per frame here so the
        // pointer handling below and the painter agree on one rect.
        // `canvas_rect` was computed in the toolbar block (the action
        // zone's "Fit" needs it too); recompute from the flow cursor,
        // which now sits below every panel.
        let vp = ctx.viewport_rect();
        // Clamp the top edge so a long panel flow (the window has no
        // min size) can never invert the rect: the canvas shrinks to the
        // status-line strip instead of silently anchoring elsewhere.
        let canvas_top = (ui.min_rect().max.y).min(vp.max.y - STATUS_H);
        let canvas_rect = Rect::from_two_pos(
            egui::pos2(vp.min.x, canvas_top),
            egui::pos2(vp.max.x, vp.max.y - STATUS_H),
        );

        if self.trace_ui {
            self.trace_ui = false;
            for (label, r) in &traced {
                eprintln!(
                    "[draw] btn {label} {:.2} {:.2} {:.2} {:.2}",
                    r.min.x, r.min.y, r.max.x, r.max.y
                );
            }
        }
        // Canvas geometry every frame under `FSC_RS_TRACE`: the e2e
        // harness needs it to map image coordinates to screen coordinates
        // (zoom and scroll change as the user pans/zooms, and the
        // one-shot trace above fires before the first image is drawn).
        if self.trace_io && self.base.is_some() {
            eprintln!(
                "[draw] canvas {:.2} {:.2} {:.2} {:.2} @ {:.2} zoom={:.2}",
                canvas_rect.min.x,
                canvas_rect.min.y,
                canvas_rect.max.x,
                canvas_rect.max.y,
                ctx.pixels_per_point(),
                self.board.zoom
            );
        }

        if self.base.is_some() {
            let shift = ctx.input(|i| i.modifiers.shift);
            let ctrl = ctx.input(|i| i.modifiers.ctrl);

            // The canvas is a viewport child, so its pointer events arrive
            // through its own response, not the parent's.
            let mut canvas_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(canvas_rect)
                    .layout(egui::Layout::top_down(egui::Align::LEFT)),
            );
            let (c_rect, c_resp) =
                canvas_ui.allocate_exact_size(canvas_rect.size(), egui::Sense::drag());

            // Double-click = apply the current selection as a crop
            // (spec 07 §10.2, `ImageEnVDblClick`).
            {
                if self.board.tool == Tool::SelectImage
                    && self.board.canvas_selection.is_some()
                    && c_resp.double_clicked()
                {
                    if let Some(b) = self.base.as_ref() {
                        self.board.init_pixel_layer(&b.data, b.width, b.height);
                    }
                    if self.board.crop_selection() {
                        self.dirty = true;
                    }
                }

                if let Some(p) = c_resp.interact_pointer_pos() {
                    let local = (p - c_rect.min).to_pos2();
                    if c_resp.drag_started() {
                        if self.trace_io {
                            eprintln!(
                                "[draw] down at ({:.0},{:.0}) tool={:?} objects={}",
                                local.x,
                                local.y,
                                self.board.tool,
                                self.board.objects.len()
                            );
                        }
                        // Pixel tools need the editable layer; create it from
                        // the base grab on first use (spec 07 §6).
                        if matches!(
                            self.board.tool,
                            Tool::Eraser | Tool::FloodFill | Tool::Blur
                        ) {
                            if let Some(b) = self.base.as_ref() {
                                self.board.init_pixel_layer(&b.data, b.width, b.height);
                            }
                        }
                        self.board.on_pointer_down(local, shift || ctrl);
                        self.dirty = true;
                    } else if c_resp.dragged() {
                        if self.board.on_pointer_drag(local) {
                            self.dirty = true;
                        }
                    } else if c_resp.drag_stopped() {
                        if self.trace_io {
                            eprintln!(
                                "[draw] up at ({:.0},{:.0}) objects={}",
                                local.x,
                                local.y,
                                self.board.objects.len()
                            );
                        }
                        self.board.on_pointer_up(local);
                        self.dirty = true;
                    }
                }
            }

            // `smooth_scroll_delta` is already in points, so the 1/120
            // conversion a raw wheel count needs does not apply here.
            let wheel = ctx.input(|i| i.smooth_scroll_delta.y);
            if wheel != 0.0 {
                if ctrl {
                    self.board
                        .zoom_to(self.board.zoom * if wheel > 0.0 { 1.2 } else { 1.0 / 1.2 });
                } else {
                    self.board.wheel_scroll(-wheel / 40.0);
                }
            }

            if self.dirty {
                self.retexture(&ctx);
            }
            self.draw_canvas(&mut canvas_ui, &ctx, canvas_rect);
        } else {
            ui.centered_and_justified(|ui| {
                ui.label("No image loaded.");
            });
        }

        // --- status line --------------------------------------------------
        // Pinned to the very bottom of the viewport: the canvas above is
        // `allocate_at_least`, so a plain `ui.horizontal` here would be
        // laid out below the canvas rect -- off-screen once the canvas
        // takes the remaining height (issue #2 re-verification). A child
        // Ui with an explicit max_rect is placed independently of the
        // parent's cursor.
        let vp = ctx.viewport_rect();
        let mut status_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_two_pos(
                    egui::pos2(vp.min.x, vp.max.y - STATUS_H),
                    vp.max,
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        status_ui.horizontal(|ui| {
            if let Some((w, h)) = self.board.size_readout {
                ui.label(format!("{w} x {h}"));
                ui.separator();
            }
            let nobj = self.board.objects.len();
            ui.label(format!("{nobj} object(s)"));
            // Traced every frame under `FSC_RS_TRACE`: the e2e harness
            // watches the object count to know when a placement landed.
            if self.trace_io {
                eprintln!("[draw] objects {nobj}");
            }
            if !self.status.is_empty() {
                ui.separator();
                ui.label(&self.status);
            }
        });

        // --- D-to-first-paint measurement ---------------------------------
        if let Some(t) = self.opened_at {
            if !self.reported_first_paint && self.base_tex.is_some() {
                self.reported_first_paint = true;
                eprintln!(
                    "[draw] Open -> first canvas paint: {:.1} ms",
                    t.elapsed().as_secs_f64() * 1000.0
                );
            }
        }

        // --- report back --------------------------------------------------
        if accepted {
            if let Some((pixels, w, h)) = self.flatten_current() {
                let _ = self.tx.send(Result::Accepted { pixels: pixels.clone(), width: w, height: h });
                // Bake the result in as the new base and drop the vector
                // layer. Spec 04 §6.4's in-place contract means the page's
                // buffer *is* the image after an OK: pressing D again must
                // show the annotated result, not the grab as it arrived.
                // Without this the second D would silently discard the edits.
                if let Some(img) = crate::image::RgbaImage::from_raw(w as usize, h as usize, pixels) {
                    self.base_tex = Some(upload(&ctx, "base", &img));
                    self.base = Some(img);
                    self.board = Board::new();
                }
                self.dirty = false;
            }
            self.visible = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        if cancel {
            let _ = self.tx.send(Result::Cancelled);
            self.visible = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        // Heartbeat. While hidden the page only needs to notice a `D`, so a
        // slow tick is enough and keeps an idle process from burning a core;
        // while visible egui repaints on input anyway and this is just a
        // safety net for a drag that ended outside the window.
        let tick = if self.visible { 16 } else { 80 };
        ctx.request_repaint_after(std::time::Duration::from_millis(tick));
    }
}

#[cfg(test)]
mod tests {
    use super::end_label;
    use crate::editor::model::END_STYLES;

    /// Review B1: the End combo labels must be derived from the
    /// authoritative `END_STYLES` table, never a hand-written second
    /// list (the hand-written one drifted 8/10 with no test catching
    /// it). Pin the full expected table explicitly: if someone edits
    /// `END_STYLES` or `cap_name` without checking the rendered combo,
    /// this test fails.
    #[test]
    fn end_labels_match_end_styles_table() {
        // Expanded from `END_STYLES` (model.rs) with cap_name:
        // 0=Flat, 1=Block, 2=Dot; index 9 carries the special bit.
        let expected = [
            "Flat / Flat",   // (0,0)
            "Flat / Dot",    // (0,2)
            "Dot / Dot",     // (2,2)
            "Flat / Block",  // (0,1)
            "Dot / Block",   // (2,1)
            "Block / Dot",   // (1,2)
            "Dot / Flat",    // (2,0)
            "Block / Block", // (1,1)
            "Block / Flat",  // (1,0)
            "Block / Flat *", // (1,0) + special
        ];
        for (i, e) in END_STYLES.iter().enumerate() {
            assert_eq!(end_label(i), expected[i], "END_STYLES index {i}");
            // The label must carry the same a/b as the table entry.
            let lab = end_label(i);
            assert!(lab.starts_with(&cap_word(e.a)));
            assert!(lab.contains(&cap_word(e.b)));
        }
        // Out-of-range clamps to the last entry instead of panicking.
        assert_eq!(end_label(99), end_label(9));
    }

    fn cap_word(v: u8) -> String {
        match v {
            0 => "Flat".into(),
            1 => "Block".into(),
            _ => "Dot".into(),
        }
    }
}
