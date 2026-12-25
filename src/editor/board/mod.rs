//! The Draw canvas: tool state machine, interaction, rendering.
//!
//! Port of spec 05 §3 (interaction) and §6 (zoom/view). The original drives
//! all of this through `TImageEnVect`'s closed-source kernel, so this is a
//! reimplementation against the spec's observable contract, not a
//! transcription.
//!
//! **Rendering model.** Every annotation is rasterised on the CPU into one
//! RGBA buffer at *image* resolution (`raster::Canvas`), which is then
//! uploaded to egui as a texture. Zoom and scroll are applied by egui when
//! the texture is displayed, so the canvas never needs re-rasterising when
//! the view changes — that is what keeps `D` under its 100 ms budget.
//!
//! The cost of that choice: at zoom > 100 % the texture is interpolated, so
//! annotation edges (and glyph shapes) soften. The original re-rasterises
//! vectors at the current zoom and stays crisp. Recorded as a known gap for
//! the user rather than silently accepted — see spec 05 §6.

use crate::editor::model::{
    flip_handle_x, flip_handle_y, handle_at, BadgeSpec, DrawObject, Geom, Kind, Picture, SelShape,
    Style, TextSpec,
};
pub(super) use crate::editor::raster::{self, Canvas};
use ab_glyph::FontArc;
use egui::{Color32, Pos2, Rect, Vec2};

mod paint;
mod pixel_ops;
mod selection;
#[cfg(test)]
mod tests;
mod tool;

use paint::{apply_create, paint_object, rects_intersect, resolve_object_font};
pub use tool::Tool;

/// Interaction state (spec 05 §3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Creating,
    Dragging,
    Resizing,
    RubberBand,
    TextEditing,
    /// Drawing a canvas selection (spec 07 §10, Select Canvas).
    SelDraw,
}

/// A text object mid-edit.
#[derive(Clone, Debug)]
pub struct TextEdit {
    pub object_id: u64,
    pub before: Box<DrawObject>,
    pub draft: String,
    /// UTF-8 byte offset into `draft` (always clamped to a char boundary).
    pub cursor: usize,
}

impl TextEdit {
    /// Clamp `self.cursor` to a valid UTF-8 character boundary within `self.draft`.
    pub fn clamped_cursor(&self) -> usize {
        let mut pos = self.cursor.min(self.draft.len());
        while pos > 0 && !self.draft.is_char_boundary(pos) {
            pos -= 1;
        }
        pos
    }

    /// Insert `s` at the current cursor position and advance the cursor past it.
    pub fn insert_str(&mut self, s: &str) -> bool {
        if s.is_empty() {
            return false;
        }
        let pos = self.clamped_cursor();
        self.draft.insert_str(pos, s);
        self.cursor = pos + s.len();
        true
    }

    /// Insert a single character at the current cursor position and advance the cursor.
    pub fn insert_char(&mut self, ch: char) {
        let pos = self.clamped_cursor();
        self.draft.insert(pos, ch);
        self.cursor = pos + ch.len_utf8();
    }

    /// Delete the character immediately before the cursor.
    pub fn backspace(&mut self) -> bool {
        let pos = self.clamped_cursor();
        if let Some((prev, _)) = self.draft[..pos].char_indices().next_back() {
            self.draft.drain(prev..pos);
            self.cursor = prev;
            true
        } else {
            self.cursor = pos;
            false
        }
    }

    /// Delete the character immediately after the cursor.
    pub fn delete_forward(&mut self) -> bool {
        let pos = self.clamped_cursor();
        if let Some(ch) = self.draft[pos..].chars().next() {
            self.draft.drain(pos..pos + ch.len_utf8());
            self.cursor = pos;
            true
        } else {
            self.cursor = pos;
            false
        }
    }

    /// Move the cursor one Unicode scalar value to the left.
    pub fn move_left(&mut self) -> bool {
        let pos = self.clamped_cursor();
        if let Some((prev, _)) = self.draft[..pos].char_indices().next_back() {
            self.cursor = prev;
            true
        } else {
            self.cursor = pos;
            false
        }
    }

    /// Move the cursor one Unicode scalar value to the right.
    pub fn move_right(&mut self) -> bool {
        let pos = self.clamped_cursor();
        if let Some(ch) = self.draft[pos..].chars().next() {
            self.cursor = pos + ch.len_utf8();
            true
        } else {
            self.cursor = pos;
            false
        }
    }

    /// Move the cursor to the start of the current line.
    pub fn move_home(&mut self) -> bool {
        let pos = self.clamped_cursor();
        let line_start = self.draft[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let changed = line_start != self.cursor;
        self.cursor = line_start;
        changed
    }

    /// Move the cursor to the end of the current line.
    pub fn move_end(&mut self) -> bool {
        let pos = self.clamped_cursor();
        let line_end = self.draft[pos..]
            .find('\n')
            .map(|rel| pos + rel)
            .unwrap_or(self.draft.len());
        let changed = line_end != self.cursor;
        self.cursor = line_end;
        changed
    }

    /// Return `(line_idx, text_before_cursor_on_line, full_line_text)` for caret layout.
    pub fn caret_line_context(&self) -> (usize, &str, &str) {
        let pos = self.clamped_cursor();
        let prefix = &self.draft[..pos];
        let line_idx = prefix.bytes().filter(|&b| b == b'\n').count();
        let line_start = prefix.rfind('\n').map(|i| i + 1).unwrap_or(0);
        let line_end = self.draft[pos..]
            .find('\n')
            .map(|rel| pos + rel)
            .unwrap_or(self.draft.len());
        (
            line_idx,
            &self.draft[line_start..pos],
            &self.draft[line_start..line_end],
        )
    }
}

/// Drag threshold in screen px (spec 05 §3.2: "< 3 px movement is a click").
pub const DRAG_THRESHOLD: f32 = 3.0;
/// Handle visual box edge length in logical points. The host draws the same
/// 7x7 box around each handle (host.rs `draw_canvas`); the hit region covers
/// the whole box plus [`HANDLE_GRAB`] so every handle exposes at least a
/// 24×24 logical px hit target (WCAG 2.2 SC 2.5.8).
pub const HANDLE_BOX: f32 = 7.0;
/// Extra grab margin beyond the drawn handle box, logical points
/// (`HANDLE_BOX / 2.0 + HANDLE_GRAB == 12.0` -> 24×24 logical px hit box).
pub const HANDLE_GRAB: f32 = crate::dpi::MIN_HANDLE_TOL_F32 - HANDLE_BOX / 2.0;
/// Object hit tolerance, screen px.
pub const OBJECT_TOL: f32 = 4.0;

/// One disjoint region of the canvas selection (spec 07 §10). Shapes 0/1/4
/// carry a `Rect`; shapes 2/3 carry their lasso `pts` (pixel coords). The
/// mask is derived on demand from `SelShape`, so it is not stored here.
#[derive(Clone, Debug)]
pub struct SelRegion {
    pub shape: SelShape,
    pub rect: Rect,
    pub pts: Vec<Pos2>,
}

impl SelRegion {
    pub fn new_rect(rect: Rect) -> Self {
        SelRegion {
            shape: SelShape::Rectangle,
            rect,
            pts: Vec::new(),
        }
    }

    pub fn new_lasso(shape: SelShape, pts: Vec<Pos2>, rect: Rect) -> Self {
        SelRegion { shape, rect, pts }
    }
}

/// Axis constraint state for Ctrl-locked Eraser strokes (spec 07 §6.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EraserAxisLock {
    Pending,
    Horizontal,
    Vertical,
}

pub struct Board {
    pub objects: Vec<DrawObject>,
    /// Indices into `objects`, ascending. Selection is independent of
    /// z-order (spec 05 §2.2).
    pub selected: Vec<usize>,
    pub tool: Tool,
    /// The "template object" of spec 06 §1.2 (object `-1`): the current
    /// tool state. Option-panel changes write it, and every new shape
    /// clones it, so a style set once is inherited by all following
    /// shapes. One template per tool: switching tools swaps it for that
    /// tool's own, which is what the original's per-tool template blocks
    /// in `FUN_007a08d8` do.
    pub templates: [Style; Tool::COUNT],
    /// Per-tool text template (spec 07 §2.3/§13.5): the text options the
    /// panel edits for text-family tools. Created text objects clone it,
    /// the same way shapes clone `templates` (spec 06 §1.2).
    pub text_templates: [TextSpec; Tool::COUNT],
    /// Per-tool badge template (spec 07 §3.7): the Number tool's stamp
    /// appearance the panel edits; new Number objects clone it.
    pub badge_templates: [BadgeSpec; Tool::COUNT],
    /// Step counter seed (spec 07 §3.3): re-seeded to `count + 1` every
    /// time the Number tool is armed, so separately armed stamps advance
    /// 1, 2, 3 … without any per-object increment.
    pub number_seed: u32,
    /// The editable pixel layer (spec 07 §6-§9): a copy of the base grab
    /// that pixel tools (eraser, fill, blur, spotlight) edit in place.
    /// `None` until the first pixel edit; the base grab stays untouched so
    /// the layer can be re-created from it.
    pub pixels: Option<Vec<u8>>,
    /// Pixel-layer dimensions, set by `init_pixel_layer`.
    pub pixel_w: usize,
    pub pixel_h: usize,
    /// Flood-fill colour (spec 07 §7.2 `FillWithColor`, default clRed).
    pub fill_color: Color32,
    /// Flood-fill match tolerance 0..255 (spec 07 §7.2 `FillWithTolerance`,
    /// default 32).
    pub fill_tolerance: u8,
    /// The canvas selection, in image px (spec 07 §10, Select Canvas).
    /// `None` = no selection. The original keeps a full selection shape
    /// (rectangle / oval / freehand / polygon / rounded) in a global
    /// `+0x15ac`; the regions are the disjoint Shift-multi-selection set.
    pub canvas_selection: Option<Vec<SelRegion>>,
    /// Current selection shape (spec 07 §10.1 `SelectionMenu` tag). The
    /// original stores it in a global; the board owns it here.
    pub sel_shape: SelShape,
    /// Spotlight parameters (spec 07 §9 `TSpotlightOptions`): background
    /// darkness 0..100, background blur 0..100, edge feather 0..100,
    /// greyscale flag. The original's filter maths is ImageEn's; the
    /// values here drive a behavioural reimplementation.
    pub spotlight_dark: u8,
    pub spotlight_blur: u8,
    pub spotlight_edge: u8,
    pub spotlight_gray: bool,
    pub state: State,
    /// Zoom percent; 100 = 100 % (spec 05 §6, `ImageEnV+0x3F8`).
    pub zoom: f32,
    /// View origin in image px.
    pub scroll: Vec2,
    /// Fit mode: the whole image is scaled to the live canvas and stays
    /// fitted across resizes until a manual zoom (button, key, Ctrl+wheel)
    /// takes over.
    pub fit: bool,
    /// Canvas-local offset of image pixel (0,0), recorded from the host's
    /// shared layout each frame. Painting and hit-testing must share this
    /// origin (issue #10). Default `ZERO` keeps the pre-fix behaviour for
    /// any caller that does not set it.
    origin: Pos2,
    /// Display scale in pixels per logical point. Pointer positions and
    /// widget rects already arrive in logical points; this is recorded
    /// explicitly so the conversion boundary does not guess a scale.
    pub pixels_per_point: f32,
    next_id: u64,

    pub undo: Vec<UndoSnapshot>,
    pub redo: Vec<UndoSnapshot>,
    /// Memory budget for the undo stack (defaults to `UNDO_MEMORY_BUDGET_BYTES`).
    pub undo_budget_bytes: usize,
    /// Monotonically incremented whenever `self.pixels` changes, allowing the
    /// host to skip re-uploading the `"base"` texture on vector-only edits.
    pub pixel_version: u64,
    pub modified: bool,

    // --- interaction scratch ---
    /// Dirty pixel bounding box `(min_x, min_y, max_x, max_y)` accumulated
    /// during an in-flight Eraser or Blur drag so `on_pointer_up` can compact
    /// the full-image undo snapshot into a compact `PixelPatch`.
    stroke_dirty_bbox: Option<(usize, usize, usize, usize)>,
    drag_origin_screen: Pos2,
    drag_last_screen: Pos2,
    drag_origin_image: Pos2,
    threshold_passed: bool,
    resize_handle: usize,
    /// Selection bbox in image px captured when a resize gesture starts, so
    /// the anchor / snap-back has a stable reference to work from.
    resize_start_bbox: Option<Rect>,
    rubber_from: Option<Pos2>,
    pub text_edit: Option<TextEdit>,
    creating_index: Option<usize>,
    /// Canvas-selection drag scratch (spec 07 §10): the drag start in
    /// image px, and the lasso points collected so far for freehand /
    /// polygon shapes.
    sel_draw_start: Pos2,
    sel_draw_pts: Vec<Pos2>,
    /// Live dimensions while dragging, for the size readout (spec 05 §3.2
    /// "size buttons pop up near the cursor").
    pub size_readout: Option<(i32, i32)>,
    /// Whether a pointer gesture this Board services is in flight. Set on
    /// the press, cleared on the release, so the host can close the gesture
    /// on the release frame even when egui never raises `drag_stopped()`
    /// for a plain click (issue #12). Without this the Board stayed in
    /// `Dragging` / `RubberBand` and the next press was swallowed by the
    /// in-flight guard below.
    pointer_held: bool,
    /// Canvas-local position recorded at the press; the release fallback when
    /// the pointer has left the widget rect by the time it lifts.
    press_local: Pos2,
    /// True while building a multi-point `PLine` or `Polygon` click-by-click.
    multipoint_active: bool,
    /// First-click origin in image coordinates for non-drag two-click creation
    /// of rectangular, ellipse, line, arrow, and text shapes (WCAG 2.2 SC 2.5.7).
    two_click_origin: Option<Pos2>,
    /// True after a plain click on a resize handle (click-to-grab resize mode).
    handle_grab_active: bool,
    /// Tracks whether an undo snapshot has already been pushed for the active
    /// click-to-grab handle resize.
    handle_grab_undo_pushed: bool,
    /// Optional Ctrl axis-lock for an in-flight Eraser stroke (spec 07 §6.3).
    eraser_axis_lock: Option<EraserAxisLock>,
}

/// Maximum memory retained in `Board::undo` before oldest entries are evicted
/// (256 MiB), preventing OOM during repeated 4K pixel edits.
pub const UNDO_MEMORY_BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// Cropped RGBA rectangle saved before a localized pixel operation so undo/redo
/// stores only the dirty region instead of cloning the entire 4K canvas.
#[derive(Clone, Debug)]
pub struct PixelPatch {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

impl PixelPatch {
    /// Capture the `[x..x+w, y..y+h)` rectangle from a full `img_w`-wide RGBA buffer.
    pub fn capture(pixels: &[u8], img_w: usize, x: usize, y: usize, w: usize, h: usize) -> Self {
        let mut rgba = vec![0u8; w * h * 4];
        for row in 0..h {
            let src_off = ((y + row) * img_w + x) * 4;
            let dst_off = row * w * 4;
            rgba[dst_off..dst_off + w * 4].copy_from_slice(&pixels[src_off..src_off + w * 4]);
        }
        PixelPatch { x, y, w, h, rgba }
    }

    /// Swap this patch's RGBA bytes in-place with the corresponding rectangle in
    /// `pixels`, turning an undo patch into a redo patch (and vice versa) with
    /// zero extra allocations.
    pub fn swap_with(&mut self, pixels: &mut [u8], img_w: usize) {
        for row in 0..self.h {
            let dst_off = ((self.y + row) * img_w + self.x) * 4;
            let patch_off = row * self.w * 4;
            let len = self.w * 4;
            if dst_off + len <= pixels.len() && patch_off + len <= self.rgba.len() {
                pixels[dst_off..dst_off + len]
                    .swap_with_slice(&mut self.rgba[patch_off..patch_off + len]);
            }
        }
    }

    pub fn approx_bytes(&self) -> usize {
        self.rgba.len() + std::mem::size_of::<Self>()
    }
}

/// One history entry. Vector edits snapshot the object list (cheap, and it
/// makes undo trivially correct); pixel edits snapshot either a full RGBA
/// buffer or a localized dirty-rectangle `PixelPatch`.
#[derive(Clone)]
pub enum UndoSnapshot {
    Objects(Vec<DrawObject>),
    Pixels(Vec<u8>),
    PixelPatch(PixelPatch),
    Text {
        before: Box<DrawObject>,
        after: Box<DrawObject>,
    },
    /// A pixel-tool stroke (spec 07 §6): the object list *and* the pixel
    /// layer both change, and one undo step must restore both.
    Composite {
        objects: Vec<DrawObject>,
        pixels: Vec<u8>,
    },
    /// Localized variant of `Composite` storing only the dirty pixel rectangle.
    CompositePatch {
        objects: Vec<DrawObject>,
        patch: PixelPatch,
    },
    /// A crop (spec 07 §10.2): pixels, canvas dimensions and the object
    /// list all change; one undo step must restore all three.
    Crop {
        pixels: Vec<u8>,
        w: usize,
        h: usize,
        objects: Vec<DrawObject>,
    },
}

impl UndoSnapshot {
    /// Approximate heap memory footprint of this undo entry in bytes.
    pub fn approx_bytes(&self) -> usize {
        let obj_bytes = |objs: &[DrawObject]| {
            objs.len()
                .saturating_mul(std::mem::size_of::<DrawObject>() + 64)
        };
        match self {
            UndoSnapshot::Objects(v) => obj_bytes(v),
            UndoSnapshot::Pixels(p) => p.len(),
            UndoSnapshot::PixelPatch(patch) => patch.approx_bytes(),
            UndoSnapshot::Text { .. } => std::mem::size_of::<DrawObject>() * 2 + 128,
            UndoSnapshot::Composite { objects, pixels } => obj_bytes(objects) + pixels.len(),
            UndoSnapshot::CompositePatch { objects, patch } => {
                obj_bytes(objects) + patch.approx_bytes()
            }
            UndoSnapshot::Crop {
                pixels, objects, ..
            } => obj_bytes(objects) + pixels.len(),
        }
    }
}

impl std::fmt::Debug for UndoSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UndoSnapshot::Objects(v) => write!(f, "Objects({})", v.len()),
            UndoSnapshot::Pixels(_) => f.write_str("Pixels"),
            UndoSnapshot::PixelPatch(p) => write!(f, "PixelPatch({}x{})", p.w, p.h),
            UndoSnapshot::Text { .. } => f.write_str("Text"),
            UndoSnapshot::Composite { objects, .. } => {
                write!(f, "Composite({})", objects.len())
            }
            UndoSnapshot::CompositePatch { objects, patch } => {
                write!(
                    f,
                    "CompositePatch({}, {}x{})",
                    objects.len(),
                    patch.w,
                    patch.h
                )
            }
            UndoSnapshot::Crop { .. } => f.write_str("Crop"),
        }
    }
}

impl Board {
    pub fn new() -> Self {
        let mut templates: [Style; Tool::COUNT] = std::array::from_fn(|_| Style::default());
        // Filled shape tools default to a visible yellow fill (E-P0-6).
        for t in [Tool::Rectangle2, Tool::Ellipse2, Tool::Polygon] {
            templates[t as usize].fill = Some(Color32::YELLOW);
        }
        // Highlighter tools default to semi-transparent yellow instead of
        // opaque red (E-P0-6).
        templates[Tool::Marker as usize].pen_color = Color32::YELLOW;
        templates[Tool::Marker as usize].fill = Some(Color32::YELLOW);
        templates[Tool::Marker as usize].transparency = 60;
        templates[Tool::LMarker as usize].pen_color = Color32::YELLOW;
        templates[Tool::LMarker as usize].pen_width = 12.0;
        templates[Tool::LMarker as usize].transparency = 60;

        Board {
            objects: Vec::new(),
            selected: Vec::new(),
            tool: Tool::Select,
            templates,
            text_templates: std::array::from_fn(|_| TextSpec::default()),
            badge_templates: std::array::from_fn(|_| BadgeSpec::default()),
            number_seed: 1,
            pixels: None,
            pixel_w: 0,
            pixel_h: 0,
            fill_color: Color32::from_rgb(255, 0, 0),
            fill_tolerance: 32,
            canvas_selection: None,
            sel_shape: SelShape::default(),
            // Spec 07 §9: the DFM's slider defaults are not published; the
            // behavioural contract is "background darkened, inside lit".
            // These are placeholder defaults, flagged [U] for verification.
            spotlight_dark: 50,
            spotlight_blur: 0,
            spotlight_edge: 0,
            spotlight_gray: false,
            state: State::Idle,
            zoom: 100.0,
            scroll: Vec2::ZERO,
            fit: false,
            origin: Pos2::ZERO,
            pixels_per_point: 1.0,
            next_id: 1,
            undo: Vec::new(),
            redo: Vec::new(),
            undo_budget_bytes: UNDO_MEMORY_BUDGET_BYTES,
            pixel_version: 0,
            modified: false,
            stroke_dirty_bbox: None,
            drag_origin_screen: egui::pos2(0.0, 0.0),
            drag_last_screen: egui::pos2(0.0, 0.0),
            drag_origin_image: Pos2::ZERO,
            threshold_passed: false,
            resize_handle: 0,
            resize_start_bbox: None,
            rubber_from: None,
            text_edit: None,
            creating_index: None,
            sel_draw_start: Pos2::ZERO,
            sel_draw_pts: Vec::new(),
            size_readout: None,
            pointer_held: false,
            press_local: Pos2::ZERO,
            multipoint_active: false,
            two_click_origin: None,
            handle_grab_active: false,
            handle_grab_undo_pushed: false,
            eraser_axis_lock: None,
        }
    }

    // --- coordinate conversion -------------------------------------------

    /// Image px → canvas-local points, using the shared canvas origin.
    /// `self.origin` already incorporates centering and clamped `-scroll * z`
    /// from [`Self::image_layout`], matching `draw_canvas()` (issue #10 / #12).
    pub fn to_screen(&self, p: Pos2) -> Pos2 {
        let z = self.zoom / 100.0;
        Pos2::new(self.origin.x + p.x * z, self.origin.y + p.y * z)
    }

    /// Canvas-local points → image px, inverse of [`Self::to_screen`].
    pub fn to_image(&self, p: Pos2) -> Pos2 {
        let z = self.zoom / 100.0;
        Pos2::new((p.x - self.origin.x) / z, (p.y - self.origin.y) / z)
    }

    /// Record the canvas layout computed by the host this frame: where image
    /// pixel (0,0) lands in canvas-local points, and the display scale.
    /// Painting and hit-testing must share this origin (issue #10).
    pub fn set_canvas_layout(&mut self, origin: Pos2, pixels_per_point: f32) {
        self.origin = origin;
        self.pixels_per_point = pixels_per_point;
    }

    /// Placement of the base image inside the canvas viewport, in
    /// canvas-local points. Returns the offset of image pixel (0,0) and the
    /// placed image rect (relative to the canvas rect top-left). This is the
    /// single source the renderer and the hit-test path both derive from; the
    /// centering and scroll/clamp rules mirror the original renderer exactly.
    pub fn image_layout(image_size: Vec2, zoom: f32, view: Vec2, scroll: Vec2) -> (Vec2, Rect) {
        let z = zoom / 100.0;
        let iw = image_size.x * z;
        let ih = image_size.y * z;
        let max_off_x = (iw - view.x).max(0.0);
        let max_off_y = (ih - view.y).max(0.0);
        let off = if iw <= view.x {
            Vec2::new((view.x - iw) / 2.0, -scroll.y * z)
        } else {
            Vec2::new(
                (-scroll.x * z).clamp(-max_off_x + 1.0, max_off_x - 1.0),
                -scroll.y * z,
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
        let img_rect = Rect::from_min_size(off.to_pos2(), Vec2::new(iw, ih));
        (off, img_rect)
    }

    /// Image-px rect → canvas-local screen rect, on the shared recorded
    /// origin. This is the single image→screen transform the host's overlay
    /// painters (selection outline, canvas selection, rubber band) must use
    /// so they never fall back to treating image px as screen px (issue #10).
    pub fn to_screen_rect(&self, r: Rect) -> Rect {
        Rect::from_two_pos(self.to_screen(r.min), self.to_screen(r.max))
    }

    /// Image-px point → absolute screen point for the host Painter:
    /// `canvas_min + self.to_screen(p)`. The Painter has no translate
    /// transform; `canvas_min` is the canvas rect's top-left (issue #10).
    pub fn image_point_to_screen(&self, canvas_min: Pos2, p: Pos2) -> Pos2 {
        canvas_min + self.to_screen(p).to_vec2()
    }

    /// Image-px rect → absolute screen rect. This is the conversion every
    /// overlay painter in the host must use, instead of adding image px
    /// straight onto `rect.min + off` (issue #10).
    pub fn image_rect_to_screen(&self, canvas_min: Pos2, r: Rect) -> Rect {
        Rect::from_two_pos(
            self.image_point_to_screen(canvas_min, r.min),
            self.image_point_to_screen(canvas_min, r.max),
        )
    }

    // --- history ----------------------------------------------------------

    pub(super) fn bump_pixel_version(&mut self) {
        self.pixel_version = self.pixel_version.wrapping_add(1);
    }

    pub(super) fn record_stroke_dirty(&mut self, l: i64, t: i64, r: i64, b: i64) {
        if self.pixel_w == 0 || self.pixel_h == 0 || r < l || b < t {
            return;
        }
        let cl = l.max(0).min(self.pixel_w as i64 - 1) as usize;
        let ct = t.max(0).min(self.pixel_h as i64 - 1) as usize;
        let cr = r.max(0).min(self.pixel_w as i64 - 1) as usize;
        let cb = b.max(0).min(self.pixel_h as i64 - 1) as usize;
        if cr < cl || cb < ct {
            return;
        }
        self.stroke_dirty_bbox = Some(match self.stroke_dirty_bbox {
            Some((ml, mt, mr, mb)) => (ml.min(cl), mt.min(ct), mr.max(cr), mb.max(cb)),
            None => (cl, ct, cr, cb),
        });
    }

    /// Compact the most recent `UndoSnapshot::Composite` (captured at drag start)
    /// into a `CompositePatch` cropped to `stroke_dirty_bbox`, freeing the full
    /// 4K pixel clone as soon as the stroke finishes.
    pub(super) fn compact_last_stroke_undo(&mut self) {
        let Some((l, t, r, b)) = self.stroke_dirty_bbox.take() else {
            return;
        };
        let w = r - l + 1;
        let h = b - t + 1;
        if let Some(last) = self.undo.last_mut() {
            if let UndoSnapshot::Composite { objects, pixels } = last {
                if pixels.len() == self.pixel_w * self.pixel_h * 4 {
                    let patch = PixelPatch::capture(pixels, self.pixel_w, l, t, w, h);
                    let objs = std::mem::take(objects);
                    *last = UndoSnapshot::CompositePatch {
                        objects: objs,
                        patch,
                    };
                }
            }
        }
        self.enforce_undo_budget();
    }

    /// Total approximate memory currently used by the undo stack.
    pub fn undo_memory_bytes(&self) -> usize {
        self.undo.iter().map(UndoSnapshot::approx_bytes).sum()
    }

    fn enforce_undo_budget(&mut self) {
        let mut total = self.undo_memory_bytes();
        while self.undo.len() > 1 && total > self.undo_budget_bytes {
            let evicted = self.undo.remove(0);
            total = total.saturating_sub(evicted.approx_bytes());
        }
    }

    fn push_undo(&mut self, entry: UndoSnapshot) {
        self.undo.push(entry);
        self.redo.clear();
        self.enforce_undo_budget();
        self.modified = true;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_step(&mut self) {
        let Some(entry) = self.undo.pop() else { return };
        match entry {
            UndoSnapshot::Objects(next) => {
                let now = self.objects.clone();
                self.objects = next;
                self.redo.push(UndoSnapshot::Objects(now));
            }
            UndoSnapshot::Pixels(next) => {
                let now = self.pixels.take();
                self.pixels = Some(next);
                self.bump_pixel_version();
                self.redo
                    .push(UndoSnapshot::Pixels(now.unwrap_or_default()));
            }
            UndoSnapshot::PixelPatch(mut patch) => {
                if let Some(pixels) = self.pixels.as_mut() {
                    patch.swap_with(pixels, self.pixel_w);
                    self.bump_pixel_version();
                }
                self.redo.push(UndoSnapshot::PixelPatch(patch));
            }
            UndoSnapshot::Text { before, after } => {
                let id = before.id;
                if let Some(o) = self.objects.iter_mut().find(|o| o.id == id) {
                    *o = (*before).clone();
                }
                self.redo.push(UndoSnapshot::Text { before, after });
            }
            UndoSnapshot::Composite { objects, pixels } => {
                let now_objects = self.objects.clone();
                let now_pixels = self.pixels.take();
                self.objects = objects;
                self.pixels = Some(pixels);
                self.bump_pixel_version();
                self.redo.push(UndoSnapshot::Composite {
                    objects: now_objects,
                    pixels: now_pixels.unwrap_or_default(),
                });
            }
            UndoSnapshot::CompositePatch { objects, mut patch } => {
                let now_objects = self.objects.clone();
                self.objects = objects;
                if let Some(pixels) = self.pixels.as_mut() {
                    patch.swap_with(pixels, self.pixel_w);
                    self.bump_pixel_version();
                }
                self.redo.push(UndoSnapshot::CompositePatch {
                    objects: now_objects,
                    patch,
                });
            }
            UndoSnapshot::Crop {
                pixels,
                w,
                h,
                objects,
            } => {
                let now_objects = self.objects.clone();
                let now_pixels = self.pixels.take();
                let (nw, nh) = (self.pixel_w, self.pixel_h);
                self.objects = objects;
                self.pixels = Some(pixels);
                self.pixel_w = w;
                self.pixel_h = h;
                self.bump_pixel_version();
                self.redo.push(UndoSnapshot::Crop {
                    pixels: now_pixels.unwrap_or_default(),
                    w: nw,
                    h: nh,
                    objects: now_objects,
                });
            }
        }
        self.text_edit = None;
        self.creating_index = None;
        self.multipoint_active = false;
        self.two_click_origin = None;
        self.handle_grab_active = false;
        self.handle_grab_undo_pushed = false;
        self.eraser_axis_lock = None;
        self.stroke_dirty_bbox = None;
        self.state = State::Idle;
        self.clamp_selection();
        self.modified = !self.objects.is_empty();
    }

    pub fn redo_step(&mut self) {
        let Some(entry) = self.redo.pop() else { return };
        match entry {
            UndoSnapshot::Objects(next) => {
                let now = self.objects.clone();
                self.objects = next;
                self.undo.push(UndoSnapshot::Objects(now));
            }
            UndoSnapshot::Pixels(next) => {
                let now = self.pixels.take();
                self.pixels = Some(next);
                self.bump_pixel_version();
                self.undo
                    .push(UndoSnapshot::Pixels(now.unwrap_or_default()));
            }
            UndoSnapshot::PixelPatch(mut patch) => {
                if let Some(pixels) = self.pixels.as_mut() {
                    patch.swap_with(pixels, self.pixel_w);
                    self.bump_pixel_version();
                }
                self.undo.push(UndoSnapshot::PixelPatch(patch));
            }
            UndoSnapshot::Text { before, after } => {
                let id = after.id;
                if let Some(o) = self.objects.iter_mut().find(|o| o.id == id) {
                    *o = (*after).clone();
                }
                self.undo.push(UndoSnapshot::Text { before, after });
            }
            UndoSnapshot::Composite { objects, pixels } => {
                let now_objects = self.objects.clone();
                let now_pixels = self.pixels.take();
                self.objects = objects;
                self.pixels = Some(pixels);
                self.bump_pixel_version();
                self.undo.push(UndoSnapshot::Composite {
                    objects: now_objects,
                    pixels: now_pixels.unwrap_or_default(),
                });
            }
            UndoSnapshot::CompositePatch { objects, mut patch } => {
                let now_objects = self.objects.clone();
                self.objects = objects;
                if let Some(pixels) = self.pixels.as_mut() {
                    patch.swap_with(pixels, self.pixel_w);
                    self.bump_pixel_version();
                }
                self.undo.push(UndoSnapshot::CompositePatch {
                    objects: now_objects,
                    patch,
                });
            }
            UndoSnapshot::Crop {
                pixels,
                w,
                h,
                objects,
            } => {
                let now_objects = self.objects.clone();
                let now_pixels = self.pixels.take();
                let (nw, nh) = (self.pixel_w, self.pixel_h);
                self.objects = objects;
                self.pixels = Some(pixels);
                self.pixel_w = w;
                self.pixel_h = h;
                self.bump_pixel_version();
                self.undo.push(UndoSnapshot::Crop {
                    pixels: now_pixels.unwrap_or_default(),
                    w: nw,
                    h: nh,
                    objects: now_objects,
                });
            }
        }
        self.text_edit = None;
        self.creating_index = None;
        self.multipoint_active = false;
        self.two_click_origin = None;
        self.handle_grab_active = false;
        self.handle_grab_undo_pushed = false;
        self.eraser_axis_lock = None;
        self.stroke_dirty_bbox = None;
        self.state = State::Idle;
        self.clamp_selection();
        self.modified = !self.objects.is_empty();
    }

    fn clamp_selection(&mut self) {
        self.selected.retain(|i| *i < self.objects.len());
        self.selected.sort_unstable();
        self.selected.dedup();
    }

    // --- template / options (spec 06 §1.2, §10.1) --------------------------

    /// The template style of tool `t`.
    pub fn template(&self, t: Tool) -> Style {
        self.templates[t as usize].clone()
    }

    /// Write `s` as the template of tool `t` (the original writes object
    /// `-1`; Select gets its own slot so switching away never touches it).
    pub fn set_template(&mut self, t: Tool, s: &Style) {
        self.templates[t as usize] = s.clone();
    }

    /// Spec 06 §10.1 skeleton: an option change is written to the selected
    /// objects (one undo checkpoint, only when something actually changes)
    /// **and** to the current tool's template. The live object (`-2`) is the
    /// in-flight create, which already carries the template's style, so it
    /// needs no separate write here.
    pub fn apply_option(&mut self, s: &Style) {
        if !self.option_dirty(s) {
            return;
        }
        if !self.selected.is_empty() {
            // One checkpoint only when at least one selected object differs
            // (spec 06 §10.3: "creates one undo checkpoint only if any differ").
            self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
            for i in &self.selected {
                if let Some(o) = self.objects.get_mut(*i) {
                    o.style = s.clone();
                }
            }
        }
        self.set_template(self.tool, s);
        self.modified = true;
    }

    /// The style the option panel should show and edit: the single
    /// selected object's style when there is exactly one, otherwise the
    /// current tool's template.
    pub fn option_style(&self) -> Style {
        if self.selected.len() == 1 {
            if let Some(o) = self.objects.get(self.selected[0]) {
                return o.style.clone();
            }
        }
        self.template(self.tool)
    }

    /// Does an option change actually alter anything? Mirrors the original's
    /// "no checkpoint when nothing differs" rule (spec 06 §10.1/§10.3).
    pub fn option_dirty(&self, s: &Style) -> bool {
        if self.selected.is_empty() {
            return &self.template(self.tool) != s;
        }
        self.selected
            .iter()
            .any(|i| self.objects.get(*i).map(|o| &o.style != s).unwrap_or(true))
            || &self.template(self.tool) != s
    }

    // --- text options (spec 07 §2.3/§2.4/§13.5) ---------------------------

    /// The text template of tool `t`.
    pub fn text_template(&self, t: Tool) -> TextSpec {
        self.text_templates[t as usize].clone()
    }

    /// Write `t` as the text template of tool `t`.
    pub fn set_text_template(&mut self, t: Tool, s: &TextSpec) {
        self.text_templates[t as usize] = s.clone();
    }

    /// The text spec the option panel should show and edit: the single
    /// selected text object's spec when there is exactly one, otherwise the
    /// current tool's text template.
    pub fn option_text(&self) -> TextSpec {
        if self.selected.len() == 1 {
            if let Some(o) = self.objects.get(self.selected[0]) {
                if matches!(o.kind, Kind::Text | Kind::TextBox) {
                    return o.text.clone();
                }
            }
        }
        self.text_template(self.tool)
    }

    /// Spec 07 §1.3 pattern for text options: write the selected text
    /// objects (one undo checkpoint, only when something differs) **and**
    /// the current tool's text template. Only text-family objects are
    /// touched; a selection mixing text and non-text still gets the
    /// template write (the original applies to the page's objects).
    pub fn apply_text_option(&mut self, s: &TextSpec) {
        if !self.option_text_dirty(s) {
            return;
        }
        if !self.selected.is_empty() {
            self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
            for i in &self.selected {
                if let Some(o) = self.objects.get_mut(*i) {
                    if matches!(o.kind, Kind::Text | Kind::TextBox) {
                        o.text = s.clone();
                    }
                }
            }
        }
        self.set_text_template(self.tool, s);
        self.modified = true;
    }

    /// Re-style every blur object on the page (spec 07 §8.2
    /// `BlurStyle1Click`: "applies to **all** objects of the page", not
    /// just the selection) and rewrite the blur objects' pixel effect in
    /// place. One undo checkpoint for the whole edit.
    ///
    /// The original's exact re-application semantics (whether an existing
    /// region blurs from the original pixels or the already-blurred ones)
    /// is ImageEn's; here each region re-blurs from the current pixels —
    /// the simplest behaviour, flagged [U].
    pub fn apply_blur_style(&mut self, smooth: bool) {
        if self.objects.iter().all(|o| o.kind != Kind::Blur) {
            return;
        }
        let mut bl = i64::MAX;
        let mut bt = i64::MAX;
        let mut br = i64::MIN;
        let mut bb = i64::MIN;
        for o in &self.objects {
            if o.kind == Kind::Blur {
                if let Geom::Box { l, t, r, b, .. } = o.geom {
                    bl = bl.min((l.floor() as i64).max(0));
                    bt = bt.min((t.floor() as i64).max(0));
                    br = br.max((r.ceil() as i64).min(self.pixel_w as i64 - 1));
                    bb = bb.max((b.ceil() as i64).min(self.pixel_h as i64 - 1));
                }
            }
        }
        if let Some(pixels) = self.pixels.as_ref() {
            if br >= bl && bb >= bt && self.pixel_w > 0 && self.pixel_h > 0 {
                let patch = PixelPatch::capture(
                    pixels,
                    self.pixel_w,
                    bl as usize,
                    bt as usize,
                    (br - bl + 1) as usize,
                    (bb - bt + 1) as usize,
                );
                self.push_undo(UndoSnapshot::CompositePatch {
                    objects: self.objects.clone(),
                    patch,
                });
            } else {
                self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
            }
        } else {
            self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        }
        let mut style = self.template(self.tool);
        style.blur_style = smooth;
        for i in 0..self.objects.len() {
            if self.objects[i].kind == Kind::Blur {
                self.objects[i].style = style.clone();
                if let Geom::Box { l, t, r, b, .. } = self.objects[i].geom {
                    self.blur_rect(
                        (l.floor() as i64).max(0),
                        (t.floor() as i64).max(0),
                        (r.ceil() as i64).min(self.pixel_w as i64 - 1),
                        (b.ceil() as i64).min(self.pixel_h as i64 - 1),
                        &style,
                    );
                }
            }
        }
        self.templates[Tool::Blur as usize] = style;
        self.modified = true;
    }

    /// The blur options the panel shows: the single selected blur object's
    /// style when there is exactly one, otherwise the blur template.
    /// (Spec 07 §8.2/§8.3: style and shape are per-object, strength is
    /// read from the page's template.)
    pub fn option_blur(&self) -> Style {
        if self.selected.len() == 1 {
            if let Some(o) = self.objects.get(self.selected[0]) {
                if o.kind == Kind::Blur {
                    return o.style.clone();
                }
            }
        }
        self.template(Tool::Blur)
    }

    /// Does a text-option change actually alter anything?
    pub fn option_text_dirty(&self, s: &TextSpec) -> bool {
        if self.selected.is_empty() {
            return &self.text_template(self.tool) != s;
        }
        self.selected.iter().any(|i| {
            self.objects
                .get(*i)
                .map(|o| matches!(o.kind, Kind::Text | Kind::TextBox) && &o.text != s)
                .unwrap_or(false)
        }) || &self.text_template(self.tool) != s
    }

    // --- step / number tool (spec 07 §3) -----------------------------------

    /// The badge template of tool `t`.
    pub fn badge_template(&self, t: Tool) -> BadgeSpec {
        self.badge_templates[t as usize].clone()
    }

    /// Write the badge template of tool `t`.
    pub fn set_badge_template(&mut self, t: Tool, s: &BadgeSpec) {
        self.badge_templates[t as usize] = s.clone();
    }

    /// Create the pixel layer from the base grab (spec 07 §6). Idempotent:
    /// once a layer exists, pixel tools edit it in place and the base grab
    /// is never touched.
    pub fn init_pixel_layer(&mut self, base_rgba: &[u8], w: usize, h: usize) {
        if self.pixels.is_none() {
            self.pixels = Some(base_rgba.to_vec());
            self.pixel_w = w;
            self.pixel_h = h;
            self.bump_pixel_version();
        }
    }

    /// Flood fill the pixel layer from `(x, y)` (spec 07 §7.1). 4-connected
    /// region of pixels within `fill_tolerance` colour distance of the
    /// seed's colour, replaced with `fill_color`. The original's flood
    /// algorithm (connectivity, tolerance metric, anti-aliasing) is
    /// ImageEn's closed-source kernel; this is a behavioural
    /// reimplementation, flagged for human verification.
    ///
    /// Returns false when there is no pixel layer or the seed colour is
    /// already the fill colour.
    pub fn flood_fill(&mut self, x: i64, y: i64) -> bool {
        let (w, h) = (self.pixel_w as i64, self.pixel_h as i64);
        if x < 0 || y < 0 || x >= w || y >= h {
            return false;
        }
        let seed_i = ((y as usize) * self.pixel_w + (x as usize)) * 4;
        let seed = match self.pixels.as_ref() {
            Some(pixels) => [
                pixels[seed_i],
                pixels[seed_i + 1],
                pixels[seed_i + 2],
                pixels[seed_i + 3],
            ],
            None => return false,
        };
        let fill = [
            self.fill_color.r(),
            self.fill_color.g(),
            self.fill_color.b(),
            self.fill_color.a(),
        ];
        if seed == fill {
            return false;
        }
        let tol = self.fill_tolerance as i32;
        let before = self.pixels.clone().unwrap();
        let Some(pixels) = self.pixels.as_mut() else {
            return false;
        };
        // Iterative 4-connected flood fill; track dirty bbox to store a compact PixelPatch.
        let mut stack = vec![(x, y)];
        let mut visited = vec![false; self.pixel_w * self.pixel_h];
        let mut min_x = self.pixel_w;
        let mut min_y = self.pixel_h;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut filled_any = false;
        while let Some((cx, cy)) = stack.pop() {
            if cx < 0 || cy < 0 || cx >= w || cy >= h {
                continue;
            }
            let ux = cx as usize;
            let uy = cy as usize;
            let vi = uy * self.pixel_w + ux;
            if visited[vi] {
                continue;
            }
            visited[vi] = true;
            let i = vi * 4;
            let d = (pixels[i] as i32 - seed[0] as i32).abs()
                + (pixels[i + 1] as i32 - seed[1] as i32).abs()
                + (pixels[i + 2] as i32 - seed[2] as i32).abs();
            if d > tol {
                continue;
            }
            pixels[i..i + 4].copy_from_slice(&fill);
            filled_any = true;
            min_x = min_x.min(ux);
            min_y = min_y.min(uy);
            max_x = max_x.max(ux);
            max_y = max_y.max(uy);
            stack.push((cx + 1, cy));
            stack.push((cx - 1, cy));
            stack.push((cx, cy + 1));
            stack.push((cx, cy - 1));
        }
        if filled_any {
            let patch = PixelPatch::capture(
                &before,
                self.pixel_w,
                min_x,
                min_y,
                max_x - min_x + 1,
                max_y - min_y + 1,
            );
            self.push_undo(UndoSnapshot::PixelPatch(patch));
            self.bump_pixel_version();
        }
        self.modified = true;
        true
    }

    /// Blur (or pixelate) a rectangle of the pixel layer per the object
    /// style (spec 07 §8): `blur_style` picks smooth vs pixelated,
    /// `blur_strength` 0..3 maps to kernel widths 2/4/6/8, `blur_shape`
    /// picks rectangle / rounded / oval. No-op without a pixel layer.
    ///
    /// The kernel maths is ImageEn's closed-source code (spec 07 §8.5);
    /// this mapping is a behavioural reimplementation, flagged [U].
    pub fn blur_rect(&mut self, l: i64, t: i64, r: i64, b: i64, style: &Style) {
        if r < l || b < t {
            return;
        }
        let Some(pixels) = self.pixels.as_mut() else {
            return;
        };
        let k = match style.blur_strength.min(3) {
            0 => 2,
            1 => 4,
            2 => 6,
            _ => 8,
        };
        let mut c = raster::Canvas::from_rgba(self.pixel_w, self.pixel_h, std::mem::take(pixels));
        c.blur_region((l, t, r, b), k, style.blur_style, style.blur_shape, None);
        *pixels = c.data;
        self.bump_pixel_version();
        self.modified = true;
    }

    // --- zoom / view (spec 05 §6) ----------------------------------------

    /// Zoom percent that makes an `iw × ih` image fully visible inside
    /// `viewport`, capped at 100 % so a small image is never upscaled (the
    /// same rule as the preview window's Fit). `None` for a degenerate
    /// image or viewport.
    pub fn fit_percent(iw: u32, ih: u32, viewport: Vec2) -> Option<f32> {
        if iw == 0 || ih == 0 || viewport.x <= 0.0 || viewport.y <= 0.0 {
            return None;
        }
        let z = (viewport.x / iw as f32)
            .min(viewport.y / ih as f32)
            .min(1.0)
            * 100.0;
        Some(z.clamp(ZOOM_MIN, ZOOM_MAX))
    }

    /// Fit the whole image into `viewport`, centred, and enter Fit mode.
    /// The host re-runs this every frame while `fit` is set, so the image
    /// stays fitted across window resizes and crop/expand until the user
    /// zooms manually.
    pub fn fit(&mut self, iw: u32, ih: u32, viewport: Vec2) {
        let Some(z) = Self::fit_percent(iw, ih, viewport) else {
            return;
        };
        self.zoom = z;
        self.fit = true;
        self.scroll = Vec2::ZERO;
    }

    /// Change the zoom to `percent` while keeping the image point under
    /// `anchor` (canvas-local points) fixed on screen. Leaves Fit mode.
    pub fn zoom_at(&mut self, percent: f32, iw: u32, ih: u32, view: Vec2, anchor: Vec2) {
        let new_zoom = percent.clamp(ZOOM_MIN, ZOOM_MAX);
        let old_z = (self.zoom / 100.0).max(f32::EPSILON);
        let new_z = new_zoom / 100.0;
        // Image pixel currently under `anchor`, via the shared layout so
        // Fit's centring offset on the non-binding axis is accounted for.
        let (off, _) = Self::image_layout(
            Vec2::new(iw as f32, ih as f32),
            self.zoom,
            view,
            self.scroll,
        );
        let anchor_img = (anchor - off) / old_z;
        self.zoom = new_zoom;
        self.fit = false;
        self.scroll = anchor_img - anchor / new_z;
        self.clamp_scroll(iw, ih, view);
    }

    /// Continuous zoom by `factor` (Ctrl+wheel / pinch) around `anchor`.
    pub fn zoom_by(&mut self, factor: f32, iw: u32, ih: u32, view: Vec2, anchor: Vec2) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        self.zoom_at(self.zoom * factor, iw, ih, view, anchor);
    }

    /// Step to the next (`dir > 0`) or previous (`dir < 0`) standard zoom
    /// stop around `anchor`; does nothing at the bounds.
    pub fn zoom_step(&mut self, dir: i32, iw: u32, ih: u32, view: Vec2, anchor: Vec2) {
        let Some(target) = next_zoom_step(self.zoom, dir) else {
            return;
        };
        self.zoom_at(target, iw, ih, view, anchor);
    }

    /// Clamp `scroll` so the view stays over the image: `scroll` is the
    /// image-px coordinate at the canvas' top-left, and an axis that fits
    /// entirely inside the canvas has no scroll (it is centred by
    /// [`Self::image_layout`]).
    pub fn clamp_scroll(&mut self, iw: u32, ih: u32, view: Vec2) {
        let z = (self.zoom / 100.0).max(f32::EPSILON);
        let max_x = (iw as f32 - view.x / z).max(0.0);
        let max_y = (ih as f32 - view.y / z).max(0.0);
        self.scroll.x = self.scroll.x.clamp(0.0, max_x);
        self.scroll.y = self.scroll.y.clamp(0.0, max_y);
    }

    /// Wheel scrolling in notches: `dx_lines` / `dy_lines` move the view
    /// horizontally / vertically (positive = towards the image end).
    pub fn wheel_scroll(&mut self, dx_lines: f32, dy_lines: f32) {
        let z = (self.zoom / 100.0).max(f32::EPSILON);
        self.scroll.x += dx_lines * 40.0 / z;
        self.scroll.y += dy_lines * 40.0 / z;
    }
}

/// Zoom bounds, percent. Fit is clamped to the same range.
pub const ZOOM_MIN: f32 = 1.0;
pub const ZOOM_MAX: f32 = 1600.0;

/// Standard zoom stops walked by `+` / `-` and the rail zoom buttons.
pub const ZOOM_STEPS: [f32; 15] = [
    10.0, 25.0, 33.0, 50.0, 67.0, 75.0, 100.0, 125.0, 150.0, 200.0, 300.0, 400.0, 600.0, 800.0,
    1600.0,
];

/// Next (`dir > 0`) or previous (`dir < 0`) standard zoom stop relative to
/// `current`; `None` at the bound in that direction.
pub fn next_zoom_step(current: f32, dir: i32) -> Option<f32> {
    if dir > 0 {
        ZOOM_STEPS.iter().copied().find(|&s| s > current + 0.5)
    } else if dir < 0 {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|&s| s < current - 0.5)
    } else {
        None
    }
}
