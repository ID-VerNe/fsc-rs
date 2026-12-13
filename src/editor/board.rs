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
    handle_at, BadgeSpec, DrawObject, Geom, Kind, Picture, SelShape, Style, TextSpec,
};
use crate::editor::raster::{self, Canvas};
use ab_glyph::FontArc;
use egui::{Color32, Pos2, Rect, Vec2};

/// Printable character of a plain (non-modifier, non-control) key press,
/// or `None` for navigation/editing keys. US-layout letters and digits;
/// punctuation covers the common ones. Shift handling is left to the host
/// (it passes the raw key here), so shifted letters come back lowercase.
/// This covers the ASCII the inline editor accepts; IME / dead keys are
/// out of scope for now.
pub fn egui_key_to_char(key: egui::Key) -> Option<char> {
    Some(match key {
        egui::Key::A => 'a',
        egui::Key::B => 'b',
        egui::Key::C => 'c',
        egui::Key::D => 'd',
        egui::Key::E => 'e',
        egui::Key::F => 'f',
        egui::Key::G => 'g',
        egui::Key::H => 'h',
        egui::Key::I => 'i',
        egui::Key::J => 'j',
        egui::Key::K => 'k',
        egui::Key::L => 'l',
        egui::Key::M => 'm',
        egui::Key::N => 'n',
        egui::Key::O => 'o',
        egui::Key::P => 'p',
        egui::Key::Q => 'q',
        egui::Key::R => 'r',
        egui::Key::S => 's',
        egui::Key::T => 't',
        egui::Key::U => 'u',
        egui::Key::V => 'v',
        egui::Key::W => 'w',
        egui::Key::X => 'x',
        egui::Key::Y => 'y',
        egui::Key::Z => 'z',
        egui::Key::Num0 => '0',
        egui::Key::Num1 => '1',
        egui::Key::Num2 => '2',
        egui::Key::Num3 => '3',
        egui::Key::Num4 => '4',
        egui::Key::Num5 => '5',
        egui::Key::Num6 => '6',
        egui::Key::Num7 => '7',
        egui::Key::Num8 => '8',
        egui::Key::Num9 => '9',
        egui::Key::Space => ' ',
        egui::Key::Minus => '-',
        egui::Key::Plus => '+',
        egui::Key::Comma => ',',
        egui::Key::Period => '.',
        egui::Key::Colon => ':',
        egui::Key::Semicolon => ';',
        egui::Key::Slash => '/',
        egui::Key::Backslash => '\\',
        egui::Key::OpenBracket => '[',
        egui::Key::CloseBracket => ']',
        egui::Key::Quote => '\'',
        egui::Key::Equals => '=',
        egui::Key::Exclamationmark => '!',
        egui::Key::Questionmark => '?',
        egui::Key::Pipe => '|',
        egui::Key::Backtick => '`',
        egui::Key::OpenCurlyBracket => '{',
        egui::Key::CloseCurlyBracket => '}',
        _ => return None,
    })
}

/// Toolbar / `LastDrawTool` ids (spec 05 §3.1 table A). Id 0 is the idle
/// select mode and is deliberately absent: the original keeps
/// `BntSelectObject` outside the persisted 1…0x16 range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select = 0,
    SelectImage = 1,
    Text = 2,
    TextOvalBox = 3,
    TextRectBox = 4,
    Number = 5,
    Line = 6,
    Line2 = 7,
    Polyline = 8,
    Eraser = 9,
    LLine = 0xA,
    PLine = 0xB,
    Rectangle1 = 0xC,
    Rectangle2 = 0xD,
    Ellipse1 = 0xE,
    Ellipse2 = 0xF,
    LMarker = 0x10,
    Marker = 0x11,
    FloodFill = 0x12,
    Blur = 0x13,
    Bracket = 0x14,
    Magnifier = 0x15,
    Polygon = 0x16,
}

impl Tool {
    /// Total tool count including Select (id 0). Used to size the
    /// per-tool template array.
    pub const COUNT: usize = 23;

    /// The 22 persisted tool ids, in `LastDrawTool` order.
    pub const ALL: [Tool; 22] = [
        Tool::SelectImage,
        Tool::Text,
        Tool::TextOvalBox,
        Tool::TextRectBox,
        Tool::Number,
        Tool::Line,
        Tool::Line2,
        Tool::Polyline,
        Tool::Eraser,
        Tool::LLine,
        Tool::PLine,
        Tool::Rectangle1,
        Tool::Rectangle2,
        Tool::Ellipse1,
        Tool::Ellipse2,
        Tool::LMarker,
        Tool::Marker,
        Tool::FloodFill,
        Tool::Blur,
        Tool::Bracket,
        Tool::Magnifier,
        Tool::Polygon,
    ];

    pub fn setting_id(self) -> u32 {
        self as u32
    }

    /// Out-of-range falls back to Select (spec 05 §12).
    pub fn from_setting_id(id: u32) -> Tool {
        Tool::ALL
            .iter()
            .copied()
            .find(|t| *t as u32 == id)
            .unwrap_or(Tool::Select)
    }

    /// The object kind this tool drags out on empty canvas.
    pub fn creates(self) -> Option<Kind> {
        match self {
            Tool::Line | Tool::LLine | Tool::PLine => Some(Kind::Arrow),
            Tool::Line2 => Some(Kind::Line),
            Tool::Rectangle1 | Tool::Rectangle2 => Some(Kind::Rect),
            Tool::Ellipse1 | Tool::Ellipse2 => Some(Kind::Ellipse),
            Tool::Polyline | Tool::Polygon => Some(Kind::Polygon),
            Tool::Text => Some(Kind::Text),
            Tool::TextRectBox | Tool::TextOvalBox => Some(Kind::TextBox),
            Tool::Number => Some(Kind::Number),
            Tool::Blur => Some(Kind::Blur),
            Tool::LMarker => Some(Kind::LineMarker),
            Tool::Marker => Some(Kind::Highlighter),
            Tool::Bracket => Some(Kind::Bracket),
            Tool::Magnifier => Some(Kind::Magnifier),
            Tool::Select | Tool::SelectImage | Tool::Eraser | Tool::FloodFill => None,
        }
    }

    /// Tools whose finished object opens a text editor (spec 05 §4.1).
    /// Number is deliberately absent: the stamp face is a baked bitmap and
    /// cannot be re-edited as text (spec 07 §3.1).
    pub fn edits_text(self) -> bool {
        matches!(self, Tool::Text | Tool::TextRectBox | Tool::TextOvalBox)
    }

    /// Toolbar label. Every label in `Tool::ALL` is unique (issue #2
    /// 4-level #3): the original's paired tools differ in fill mode or
    /// gesture, and the label says which (spec 06 §2.3/§2.4/§2.7-§2.9/
    /// §2.11/§2.12). A label must never promise behaviour the code does
    /// not implement (review B2); every label below now matches a real
    /// gesture or object kind.
    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::SelectImage => "Select image",
            Tool::Text => "Text",
            Tool::TextOvalBox => "Oval text box",
            Tool::TextRectBox => "Rect text box",
            Tool::Number => "Number",
            Tool::Line => "Arrow line",
            Tool::Line2 => "Fancy line",
            Tool::Polyline => "Polygon (2-point drag)",
            Tool::Eraser => "Eraser",
            Tool::LLine => "Line (2-point)",
            Tool::PLine => "Arrow (2-point)",
            Tool::Rectangle1 => "Rectangle",
            Tool::Rectangle2 => "Filled Rectangle",
            Tool::Ellipse1 => "Ellipse",
            Tool::Ellipse2 => "Filled Ellipse",
            Tool::LMarker => "Line Highlighter",
            Tool::Marker => "Highlighter",
            Tool::FloodFill => "Flood fill",
            Tool::Blur => "Blur",
            Tool::Bracket => "Bracket",
            Tool::Magnifier => "Magnifier",
            Tool::Polygon => "Polygon",
        }
    }

    /// One-line human description for the tooltip (issue #2 3-level:
    /// `tool id 12` leaked an internal language into the UI). Gesture
    /// plus product, no internal ids; never promises unimplemented
    /// behaviour (review B2).
    /// Resource key for the rail one-line description.
    fn tooltip_key(self) -> &'static str {
        match self {
            Tool::Select => "tool.tip.select",
            Tool::SelectImage => "tool.tip.select_image",
            Tool::Text => "tool.tip.text",
            Tool::TextOvalBox => "tool.tip.text_oval_box",
            Tool::TextRectBox => "tool.tip.text_rect_box",
            Tool::Number => "tool.tip.number",
            Tool::Line => "tool.tip.line",
            Tool::Line2 => "tool.tip.line2",
            Tool::Polyline => "tool.tip.polyline",
            Tool::Eraser => "tool.tip.eraser",
            Tool::LLine => "tool.tip.lline",
            Tool::PLine => "tool.tip.pline",
            Tool::Rectangle1 => "tool.tip.rectangle1",
            Tool::Rectangle2 => "tool.tip.rectangle2",
            Tool::Ellipse1 => "tool.tip.ellipse1",
            Tool::Ellipse2 => "tool.tip.ellipse2",
            Tool::LMarker => "tool.tip.lmarker",
            Tool::Marker => "tool.tip.marker",
            Tool::FloodFill => "tool.tip.flood_fill",
            Tool::Blur => "tool.tip.blur",
            Tool::Bracket => "tool.tip.bracket",
            Tool::Magnifier => "tool.tip.magnifier",
            Tool::Polygon => "tool.tip.polygon",
        }
    }

    /// One-line description for the tooltip, resolved through i18n.
    pub fn tooltip(self) -> &'static str {
        crate::i18n::t(self.tooltip_key())
    }

    /// True when the tool has a working gesture or object kind. Every
    /// rail tool now creates either an object or a pixel edit; the rail
    /// still dims selection verbs when their precondition is missing.
    pub fn implemented(self) -> bool {
        match self {
            Tool::Select | Tool::SelectImage | Tool::Eraser | Tool::FloodFill => true,
            t => t.creates().is_some(),
        }
    }

    /// Short caption for the rail tooltip header (DFM `Hint` vocabulary,
    /// spec 06 §1.4). Kept separate from `label()`: the latter is the
    /// stable `FSC_RS_TRACE` button id the e2e harness parses.
    /// Resource key for the rail short caption.
    fn short_name_key(self) -> &'static str {
        match self {
            Tool::Select => "tool.short.select",
            Tool::SelectImage => "tool.short.select_image",
            Tool::Text => "tool.short.text",
            Tool::TextOvalBox => "tool.short.text_oval_box",
            Tool::TextRectBox => "tool.short.text_rect_box",
            Tool::Number => "tool.short.number",
            Tool::Line => "tool.short.line",
            Tool::Line2 => "tool.short.line2",
            Tool::Polyline => "tool.short.polyline",
            Tool::Eraser => "tool.short.eraser",
            Tool::LLine => "tool.short.lline",
            Tool::PLine => "tool.short.pline",
            Tool::Rectangle1 => "tool.short.rectangle1",
            Tool::Rectangle2 => "tool.short.rectangle2",
            Tool::Ellipse1 => "tool.short.ellipse1",
            Tool::Ellipse2 => "tool.short.ellipse2",
            Tool::LMarker => "tool.short.lmarker",
            Tool::Marker => "tool.short.marker",
            Tool::FloodFill => "tool.short.flood_fill",
            Tool::Blur => "tool.short.blur",
            Tool::Bracket => "tool.short.bracket",
            Tool::Magnifier => "tool.short.magnifier",
            Tool::Polygon => "tool.short.polygon",
        }
    }

    /// Short caption for the rail tooltip header, resolved through i18n.
    pub fn short_name(self) -> &'static str {
        crate::i18n::t(self.short_name_key())
    }

    /// Keyboard shortcut from the DFM `Hint` suffixes (F1…F12, Ctrl+F3/6/
    /// 7/8/9/10). `""` = the original declares none.
    pub fn shortcut(self) -> &'static str {
        match self {
            Tool::Select => "F1",
            Tool::SelectImage => "F2",
            Tool::TextRectBox => "F3",
            Tool::Text => "F4",
            Tool::Number => "F5",
            Tool::Line => "F6",
            Tool::Polyline => "F7",
            Tool::PLine => "F8",
            Tool::Rectangle1 => "F9",
            Tool::Rectangle2 => "Ctrl+F9",
            Tool::Ellipse1 => "F10",
            Tool::Ellipse2 => "Ctrl+F10",
            Tool::LMarker => "F11",
            Tool::Marker => "F12",
            Tool::Line2 => "Ctrl+F6",
            Tool::Eraser => "Ctrl+F7",
            Tool::Polygon => "Ctrl+F8",
            Tool::TextOvalBox => "Ctrl+F3",
            Tool::LLine | Tool::FloodFill | Tool::Blur | Tool::Bracket | Tool::Magnifier => "",
        }
    }
}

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
}

/// Drag threshold in screen px (spec 05 §3.2: "< 3 px movement is a click").
pub const DRAG_THRESHOLD: f32 = 3.0;
/// Handle visual box edge length in logical points. The host draws the same
/// 7x7 box around each handle (host.rs `draw_canvas`); the hit region covers
/// the whole box plus [`HANDLE_GRAB`] so the nine drawn points are all
/// clickable instead of a fixed 5 px spot (issue #12).
pub const HANDLE_BOX: f32 = 7.0;
/// Extra grab margin beyond the drawn handle box, points.
pub const HANDLE_GRAB: f32 = 1.0;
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
    pub modified: bool,

    // --- interaction scratch ---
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
}

/// One history entry. Vector edits snapshot the object list (cheap, and it
/// makes undo trivially correct); pixel edits snapshot the RGBA buffer.
#[derive(Clone)]
pub enum UndoSnapshot {
    Objects(Vec<DrawObject>),
    Pixels(Vec<u8>),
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
    /// A crop (spec 07 §10.2): pixels, canvas dimensions and the object
    /// list all change; one undo step must restore all three.
    Crop {
        pixels: Vec<u8>,
        w: usize,
        h: usize,
        objects: Vec<DrawObject>,
    },
}

impl std::fmt::Debug for UndoSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UndoSnapshot::Objects(v) => write!(f, "Objects({})", v.len()),
            UndoSnapshot::Pixels(_) => f.write_str("Pixels"),
            UndoSnapshot::Text { .. } => f.write_str("Text"),
            UndoSnapshot::Composite { objects, .. } => {
                write!(f, "Composite({})", objects.len())
            }
            UndoSnapshot::Crop { .. } => f.write_str("Crop"),
        }
    }
}

impl Board {
    pub fn new() -> Self {
        Board {
            objects: Vec::new(),
            selected: Vec::new(),
            tool: Tool::Select,
            templates: std::array::from_fn(|_| Style::default()),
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
            origin: Pos2::ZERO,
            pixels_per_point: 1.0,
            next_id: 1,
            undo: Vec::new(),
            redo: Vec::new(),
            modified: false,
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
        }
    }

    // --- coordinate conversion -------------------------------------------

    /// Image px → canvas-local points, using the shared canvas origin.
    pub fn to_screen(&self, p: Pos2) -> Pos2 {
        let z = self.zoom / 100.0;
        Pos2::new(
            self.origin.x + (p.x - self.scroll.x) * z,
            self.origin.y + (p.y - self.scroll.y) * z,
        )
    }

    /// Canvas-local points → image px, inverse of [`Self::to_screen`].
    pub fn to_image(&self, p: Pos2) -> Pos2 {
        let z = self.zoom / 100.0;
        Pos2::new(
            (p.x - self.origin.x) / z + self.scroll.x,
            (p.y - self.origin.y) / z + self.scroll.y,
        )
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

    fn push_undo(&mut self, entry: UndoSnapshot) {
        self.undo.push(entry);
        self.redo.clear();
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
                self.redo
                    .push(UndoSnapshot::Pixels(now.unwrap_or_default()));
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
                self.redo.push(UndoSnapshot::Composite {
                    objects: now_objects,
                    pixels: now_pixels.unwrap_or_default(),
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
                self.redo.push(UndoSnapshot::Crop {
                    pixels: now_pixels.unwrap_or_default(),
                    w: nw,
                    h: nh,
                    objects: now_objects,
                });
            }
        }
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
                self.undo
                    .push(UndoSnapshot::Pixels(now.unwrap_or_default()));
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
                self.undo.push(UndoSnapshot::Composite {
                    objects: now_objects,
                    pixels: now_pixels.unwrap_or_default(),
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
                self.undo.push(UndoSnapshot::Crop {
                    pixels: now_pixels.unwrap_or_default(),
                    w: nw,
                    h: nh,
                    objects: now_objects,
                });
            }
        }
        self.clamp_selection();
        self.modified = !self.objects.is_empty();
    }

    fn clamp_selection(&mut self) {
        self.selected.retain(|i| *i < self.objects.len());
        self.selected.sort_unstable();
        self.selected.dedup();
    }

    // --- selection --------------------------------------------------------

    /// Screen-space origin of the rubber band in flight, for painting.
    pub fn rubber_from_screen(&self) -> Option<egui::Pos2> {
        self.rubber_from
    }

    /// True while a press-started-in-canvas gesture is in flight. The host
    /// reads this on the release frame so the gesture is closed exactly once,
    /// even for a plain click that never crosses the drag threshold.
    pub fn is_pointer_held(&self) -> bool {
        self.pointer_held
    }

    /// Canvas-local position recorded at the press; release fallback when the
    /// pointer left the widget rect before lifting.
    pub fn press_local(&self) -> Pos2 {
        self.press_local
    }

    pub fn clear_object_selection(&mut self) {
        self.selected.clear();
    }

    /// Topmost object under `p` (widget coordinates). List order is paint
    /// order, so the *last* hit is the frontmost (spec 05 §2.2). The point
    /// goes through the shared `to_image` basis so hit-testing and painting
    /// never drift apart (issue #10 / #12).
    pub fn object_at(&self, p: Pos2) -> Option<usize> {
        let ip = self.to_image(p);
        let tol = OBJECT_TOL / (self.zoom / 100.0);
        self.objects.iter().rposition(|o| o.hit_test(ip, tol))
    }

    /// Handle hit tolerance in widget points: half the drawn box plus the
    /// grab margin. The handle box stays a constant screen size, so this
    /// does not scale with zoom.
    fn handle_tol(&self) -> f32 {
        HANDLE_BOX / 2.0 + HANDLE_GRAB
    }

    /// Click-select (spec 05 §3.2): exclusive by default; Ctrl/Shift keeps
    /// the current selection and toggles the hit.
    pub fn select_at(&mut self, p: Pos2, extend: bool) -> Option<usize> {
        let hit = self.object_at(p);
        match hit {
            None => {
                if !extend {
                    self.clear_object_selection();
                }
                None
            }
            Some(i) => {
                if extend {
                    match self.selected.iter().position(|x| *x == i) {
                        Some(pos) => {
                            self.selected.remove(pos);
                        }
                        None => {
                            self.selected.push(i);
                            self.selected.sort_unstable();
                        }
                    }
                } else if self.selected != vec![i] {
                    self.selected = vec![i];
                }
                Some(i)
            }
        }
    }

    /// Bounding box of the whole selection, image px.
    pub fn selection_rect(&self) -> Option<Rect> {
        let mut out: Option<Rect> = None;
        for i in &self.selected {
            if let Some(o) = self.objects.get(*i) {
                let r = o.geom.bounding();
                out = Some(match out {
                    None => r,
                    Some(cur) => Rect::from_two_pos(
                        Pos2::new(cur.min.x.min(r.min.x), cur.min.y.min(r.min.y)),
                        Pos2::new(cur.max.x.max(r.max.x), cur.max.y.max(r.max.y)),
                    ),
                });
            }
        }
        out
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
        self.push_undo(UndoSnapshot::Composite {
            objects: self.objects.clone(),
            pixels: self.pixels.clone().unwrap_or_default(),
        });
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
        self.push_undo(UndoSnapshot::Pixels(before));
        let Some(pixels) = self.pixels.as_mut() else {
            return false;
        };
        // Iterative 4-connected flood fill.
        let mut stack = vec![(x, y)];
        let mut visited = vec![false; self.pixel_w * self.pixel_h];
        while let Some((cx, cy)) = stack.pop() {
            if cx < 0 || cy < 0 || cx >= w || cy >= h {
                continue;
            }
            let vi = (cy as usize) * self.pixel_w + (cx as usize);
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
            stack.push((cx + 1, cy));
            stack.push((cx - 1, cy));
            stack.push((cx, cy + 1));
            stack.push((cx, cy - 1));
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
        c.blur_region(l, t, r, b, k, style.blur_style, style.blur_shape, None);
        *pixels = c.data;
        self.modified = true;
    }

    // --- canvas selection (spec 07 §10) ------------------------------------

    /// Build the region for the drag that just ended, from `sel_draw_start`
    /// / `sel_draw_pts` / the release point, in the current `sel_shape`.
    fn build_sel_region(&self, up: Pos2) -> SelRegion {
        let start = self.sel_draw_start;
        let end = self.to_image(up);
        match self.sel_shape {
            SelShape::Rectangle | SelShape::Oval | SelShape::RoundRect => {
                let mut region = SelRegion::new_rect(Rect::from_two_pos(start, end));
                region.shape = self.sel_shape;
                region
            }
            SelShape::Freehand | SelShape::Polygon => {
                let mut pts = self.sel_draw_pts.clone();
                pts.push(end);
                let mut rect = Rect::from_two_pos(pts[0], pts[0]);
                for &p in &pts {
                    let mn = egui::pos2(rect.min.x.min(p.x), rect.min.y.min(p.y));
                    let mx = egui::pos2(rect.max.x.max(p.x), rect.max.y.max(p.y));
                    rect = Rect::from_two_pos(mn, mx);
                }
                SelRegion::new_lasso(self.sel_shape, pts, rect)
            }
        }
    }

    /// Rasterise the whole canvas selection into one pixel-layer-wide mask
    /// (`true` = inside the selection). Shape-specific math lives in
    /// `raster::selection_mask`; the rectangle is the identity.
    pub fn selection_mask(&self) -> Vec<bool> {
        let w = self.pixel_w;
        let h = self.pixel_h;
        let mut mask = vec![false; w * h];
        let Some(regions) = self.canvas_selection.as_ref() else {
            return mask;
        };
        for region in regions {
            let l = (region.rect.min.x.floor() as i64).max(0) as usize;
            let t = (region.rect.min.y.floor() as i64).max(0) as usize;
            let r = (region.rect.max.x.ceil() as i64).min(w as i64 - 1) as usize;
            let b = (region.rect.max.y.ceil() as i64).min(h as i64 - 1) as usize;
            if r < l || b < t {
                continue;
            }
            let rw = r - l + 1;
            let rh = b - t + 1;
            let shape = match region.shape {
                SelShape::Oval => 2,
                SelShape::Freehand | SelShape::Polygon => 3,
                SelShape::RoundRect => 1,
                SelShape::Rectangle => 0,
            };
            let pts: Vec<(f32, f32)> = region
                .pts
                .iter()
                .map(|p| (p.x - l as f32, p.y - t as f32))
                .collect();
            let sub = raster::selection_mask(shape, &pts, rw, rh);
            for y in 0..rh {
                for x in 0..rw {
                    if sub[y * rw + x] {
                        mask[(t + y) * w + (l + x)] = true;
                    }
                }
            }
        }
        mask
    }

    /// Per-pixel distance from the nearest unmasked pixel, for the
    /// spotlight edge feather. Only masked pixels are read back; the
    /// propagation itself runs over the whole region bbox so a 0 seed
    /// travelling in from the bottom-right (or any diagonal) is not lost.
    fn feather_dist(&self, region: &SelRegion, mask: &[bool], dist: &mut [i64]) {
        let w = self.pixel_w;
        let h = self.pixel_h;
        let l = (region.rect.min.x.floor() as i64).max(0) as usize;
        let t = (region.rect.min.y.floor() as i64).max(0) as usize;
        let r = (region.rect.max.x.ceil() as i64).min(w as i64 - 1) as usize;
        let b = (region.rect.max.y.ceil() as i64).min(h as i64 - 1) as usize;
        if r < l || b < t {
            return;
        }
        // Two-pass chamfer distance over the region bbox. Seeds: every
        // pixel adjacent to unmasked background (including the canvas
        // border and anything outside the region bbox) is 0; deeper
        // masked pixels are BIG. Pass 1 sweeps forward reading the
        // left/up neighbours, pass 2 sweeps backward reading the
        // right/down neighbours — the pairing must match the sweep
        // direction or diagonal seeds never propagate (the earlier bug:
        // a reverse sweep reading left/up neighbours lost the 0 coming
        // in from the bottom-right, so the selection centre measured 2
        // instead of 3). `saturating_add` keeps the sentinel from
        // overflowing.
        const BIG: i64 = i64::MAX / 4;
        for y in t..=b {
            for x in l..=r {
                let i = y * w + x;
                let edge = x == 0
                    || y == 0
                    || x + 1 >= w
                    || y + 1 >= h
                    || !mask[i]
                    || (x > 0 && !mask[i - 1])
                    || (x + 1 < w && !mask[i + 1])
                    || (y > 0 && !mask[i - w])
                    || (y + 1 < h && !mask[i + w]);
                dist[i] = if edge { 0 } else { BIG };
            }
        }
        for y in t..=b {
            for x in l..=r {
                let i = y * w + x;
                let mut d = dist[i];
                if x > l {
                    d = d.min(dist[i - 1].saturating_add(1));
                }
                if y > t {
                    d = d.min(dist[i - w].saturating_add(1));
                }
                dist[i] = d;
            }
        }
        for y in (t..=b).rev() {
            for x in (l..=r).rev() {
                let i = y * w + x;
                let mut d = dist[i];
                if x < r {
                    d = d.min(dist[i + 1].saturating_add(1));
                }
                if y < b {
                    d = d.min(dist[i + w].saturating_add(1));
                }
                dist[i] = d;
            }
        }
    }

    /// Clear (erase to transparent) the canvas selection. One undo
    /// checkpoint. No-op without a selection or pixel layer.
    pub fn clear_selection(&mut self) -> bool {
        let Some(regions) = self.canvas_selection.as_ref() else {
            return false;
        };
        if regions.is_empty() {
            return false;
        }
        if self.pixels.is_none() {
            return false;
        }
        let mask = self.selection_mask();
        let before = self.pixels.clone().unwrap_or_default();
        self.push_undo(UndoSnapshot::Pixels(before));
        let pixels = self.pixels.as_mut().unwrap();
        let mut c = raster::Canvas::from_rgba(self.pixel_w, self.pixel_h, std::mem::take(pixels));
        c.clear_region(
            0,
            0,
            self.pixel_w as i64 - 1,
            self.pixel_h as i64 - 1,
            Some(&mask),
        );
        *pixels = c.data;
        self.modified = true;
        true
    }

    /// Fill the canvas selection with `fill_color` (spec 07 §7.1
    /// `FillSelColor`). One undo checkpoint. No-op without a selection or
    /// pixel layer.
    pub fn fill_selection(&mut self, color: Color32) -> bool {
        let Some(regions) = self.canvas_selection.as_ref() else {
            return false;
        };
        if regions.is_empty() {
            return false;
        }
        if self.pixels.is_none() {
            return false;
        }
        let mask = self.selection_mask();
        let before = self.pixels.clone().unwrap_or_default();
        self.push_undo(UndoSnapshot::Pixels(before));
        let pixels = self.pixels.as_mut().unwrap();
        let fill = [color.r(), color.g(), color.b(), color.a()];
        for (i, &inside) in mask.iter().enumerate() {
            if inside {
                let di = i * 4;
                pixels[di..di + 4].copy_from_slice(&fill);
            }
        }
        self.modified = true;
        true
    }

    /// Crop the canvas to the selection (spec 07 §10.2 `Crop1Click`, and
    /// double-click = crop). The selected regions survive; everything else
    /// is cut away. One undo checkpoint (objects + pixels). No-op without
    /// a selection or pixel layer.
    pub fn crop_selection(&mut self) -> bool {
        let Some(regions) = self.canvas_selection.as_ref() else {
            return false;
        };
        if regions.is_empty() {
            return false;
        }
        // The original refuses the crop for the polygon shape.
        if regions.iter().any(|r| r.shape == SelShape::Polygon) {
            return false;
        }
        let (w, h) = (self.pixel_w, self.pixel_h);
        if w == 0 || h == 0 {
            return false;
        }
        // New canvas bounds = the union of the region rects, clipped to
        // the pixel layer.
        let mut cl = i64::MAX;
        let mut ct = i64::MAX;
        let mut cr = i64::MIN;
        let mut cb = i64::MIN;
        for r in regions {
            cl = cl.min((r.rect.min.x.floor() as i64).max(0));
            ct = ct.min((r.rect.min.y.floor() as i64).max(0));
            cr = cr.max((r.rect.max.x.ceil() as i64).min(w as i64 - 1));
            cb = cb.max((r.rect.max.y.ceil() as i64).min(h as i64 - 1));
        }
        if cr < cl || cb < ct {
            return false;
        }
        let nw = (cr - cl + 1) as usize;
        let nh = (cb - ct + 1) as usize;
        // `regions` borrow ends here; the rest only touches self.pixels.
        let before = self.pixels.clone().unwrap_or_default();
        let before_objects = self.objects.clone();
        self.push_undo(UndoSnapshot::Crop {
            pixels: before,
            w: self.pixel_w,
            h: self.pixel_h,
            objects: before_objects,
        });
        let pixels = self.pixels.as_mut().unwrap();
        let mut out = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                let si = ((ct + y as i64) as usize * w + (cl + x as i64) as usize) * 4;
                let di = (y * nw + x) * 4;
                out[di..di + 4].copy_from_slice(&pixels[si..si + 4]);
            }
        }
        *pixels = out;
        // Objects move with the canvas so annotations stay on their pixels.
        let (dx, dy) = (cl as f32, ct as f32);
        for o in self.objects.iter_mut() {
            o.geom.translate(Vec2::new(-dx, -dy));
        }
        self.pixel_w = nw;
        self.pixel_h = nh;
        self.canvas_selection = None;
        self.modified = true;
        true
    }

    /// Expand (or shrink) the canvas by `(dw, dh)` px (spec 07 §12
    /// `BntExpandCanvas`): the old image is pasted at the anchored
    /// position and the new area is filled with `color`. One undo
    /// checkpoint (Crop restores pixels + dimensions + objects).
    ///
    /// `anchor` is one of the nine grid positions, row-major:
    /// 0 = top-left, 1 = top-centre, 2 = top-right, 3 = middle-left,
    /// 4 = centre, 5 = middle-right, 6 = bottom-left, 7 = bottom-centre,
    /// 8 = bottom-right. It decides which edge/corner stays fixed while
    /// the canvas grows.
    ///
    /// The edge-effect frame (UseDropShadow) is not implemented; the
    /// contract's observable behaviour is the re-alloc + anchored paste +
    /// fill, which is what this does.
    pub fn expand_canvas(&mut self, dw: i64, dh: i64, anchor: usize, color: Color32) -> bool {
        let (w, h) = (self.pixel_w as i64, self.pixel_h as i64);
        if w == 0 || h == 0 {
            return false;
        }
        let nw = w + dw;
        let nh = h + dh;
        if nw <= 0 || nh <= 0 {
            return false;
        }
        if self.pixels.is_none() {
            return false;
        }
        // Anchor position of the old image inside the new canvas.
        // Row-major grid: row 0 = top, row 2 = bottom; column 0 = left.
        let (ax, ay) = match anchor.min(8) {
            0 => (0, 0),
            1 => ((nw - w) / 2, 0),
            2 => (nw - w, 0),
            3 => (0, (nh - h) / 2),
            4 => ((nw - w) / 2, (nh - h) / 2),
            5 => (nw - w, (nh - h) / 2),
            6 => (0, nh - h),
            7 => ((nw - w) / 2, nh - h),
            _ => (nw - w, nh - h),
        };
        let before = self.pixels.clone().unwrap_or_default();
        let before_objects = self.objects.clone();
        self.push_undo(UndoSnapshot::Crop {
            pixels: before,
            w: self.pixel_w,
            h: self.pixel_h,
            objects: before_objects,
        });
        let fill = [color.r(), color.g(), color.b(), color.a()];
        let pixels = self.pixels.as_mut().unwrap();
        let mut out = vec![0u8; (nw * nh * 4) as usize];
        // Fill the whole new canvas with the background colour.
        for p in out.chunks_exact_mut(4) {
            p.copy_from_slice(&fill);
        }
        // Paste the old image at the anchored position, clipped to the new
        // canvas (a shrink crops the part that falls outside).
        for y in 0..h {
            let dy = ay + y;
            if dy < 0 || dy >= nh {
                continue;
            }
            let src = ((y as usize) * w as usize) * 4;
            let dst = ((dy as usize) * nw as usize) * 4;
            // Clip the row horizontally too.
            let mut x = 0i64;
            while x < w {
                let dx = ax + x;
                if dx < 0 {
                    x += 1;
                    continue;
                }
                if dx >= nw {
                    break;
                }
                let si = src + (x as usize) * 4;
                let di = dst + (dx as usize) * 4;
                out[di..di + 4].copy_from_slice(&pixels[si..si + 4]);
                x += 1;
            }
        }
        *pixels = out;
        // Objects move with the canvas so annotations stay on their pixels.
        let d = Vec2::new(ax as f32, ay as f32);
        for o in self.objects.iter_mut() {
            o.geom.translate(d);
        }
        self.pixel_w = nw as usize;
        self.pixel_h = nh as usize;
        self.modified = true;
        true
    }

    /// Copy the canvas selection to the clipboard (spec 07 §10.2
    /// `Copy1Click`). The selection's bounding box is copied with its
    /// transparency preserved; pixels outside the selection inside the box
    /// are copied as-is (the original copies the selection bitmap, which
    /// for non-rectangular shapes keeps the box).
    pub fn copy_selection(&self) -> bool {
        let Some(regions) = self.canvas_selection.as_ref() else {
            return false;
        };
        if regions.is_empty() {
            return false;
        }
        if self.pixels.is_none() {
            return false;
        }
        let Some(((l, t, r, b), rgba)) = self.selection_bbox_rgba() else {
            return false;
        };
        crate::editor::clipboard::set_image(&rgba, (r - l + 1) as usize, (b - t + 1) as usize)
    }

    /// Cut the canvas selection: copy it to the clipboard and clear it
    /// (spec 07 §10.2 `Cut1Click`). One undo checkpoint for the clear.
    pub fn cut_selection(&mut self) -> bool {
        if !self.copy_selection() {
            return false;
        }
        self.clear_selection()
    }

    /// Overlay a clipboard bitmap onto the pixel layer at `(x, y)`
    /// (spec 07 §10.2 `Paste1Click`). Source-over blend. One undo
    /// checkpoint. The canvas grows only if the paste would extend past
    /// the current edge — in that case it is clipped, matching the
    /// original's "overlay at the current position" contract.
    pub fn paste_at(&mut self, img: &crate::editor::clipboard::ClipImage, x: i64, y: i64) -> bool {
        if self.pixels.is_none() || img.width == 0 || img.height == 0 {
            return false;
        }
        let before = self.pixels.clone().unwrap_or_default();
        self.push_undo(UndoSnapshot::Pixels(before));
        let pixels = self.pixels.as_mut().unwrap();
        let (w, h) = (self.pixel_w as i64, self.pixel_h as i64);
        for py in 0..img.height as i64 {
            for px in 0..img.width as i64 {
                let dx = x + px;
                let dy = y + py;
                if dx < 0 || dy < 0 || dx >= w || dy >= h {
                    continue;
                }
                let si = ((py as usize) * img.width + (px as usize)) * 4;
                let di = ((dy as usize) * self.pixel_w + (dx as usize)) * 4;
                let a = img.rgba[si + 3] as f32 / 255.0;
                if a >= 0.999 {
                    pixels[di..di + 4].copy_from_slice(&img.rgba[si..si + 4]);
                } else if a > 0.0 {
                    let inv = 1.0 - a;
                    for ch in 0..3 {
                        pixels[di + ch] = (img.rgba[si + ch] as f32 * a
                            + pixels[di + ch] as f32 * inv)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    }
                    pixels[di + 3] = (img.rgba[si + 3] as f32 * a + pixels[di + 3] as f32)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
        }
        self.modified = true;
        true
    }

    /// Rasterise the vector objects into the pixel layer (spec 07 §10.2
    /// Flatten). `index` selects which object to flatten: `None` = all
    /// objects (Flatten1), `Some(i)` = object `i` (Flatten2). The objects
    /// are removed afterwards; the pixel layer keeps their rasterised
    /// result. One undo checkpoint (Composite).
    pub fn flatten_objects(&mut self, font: &FontArc, index: Option<usize>) -> bool {
        if self.pixels.is_none() {
            return false;
        }
        let targets: Vec<usize> = match index {
            None => (0..self.objects.len()).collect(),
            Some(i) if i < self.objects.len() => vec![i],
            _ => return false,
        };
        if targets.is_empty() {
            return false;
        }
        let before = self.pixels.clone().unwrap_or_default();
        let before_objects = self.objects.clone();
        self.push_undo(UndoSnapshot::Composite {
            objects: before_objects.clone(),
            pixels: before,
        });
        // Rasterise the target objects onto the pixel layer.
        let pixels = self.pixels.as_mut().unwrap();
        let mut canvas = Canvas::from_rgba(self.pixel_w, self.pixel_h, std::mem::take(pixels));
        for &i in &targets {
            let face = resolve_object_font(font, &before_objects[i].text.font);
            paint_object(&mut canvas, &face, &before_objects[i], None);
        }
        *pixels = canvas.data;
        // Remove the flattened objects, highest index first.
        let mut sorted = targets.clone();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        for i in sorted {
            self.objects.remove(i);
        }
        self.selected.clear();
        self.modified = true;
        true
    }

    /// The selection's bounding box and its pixels, top-down RGBA, or
    /// `None` when there is no selection / pixel layer.
    fn selection_bbox_rgba(&self) -> Option<((i64, i64, i64, i64), Vec<u8>)> {
        let regions = self.canvas_selection.as_ref()?;
        let pixels = self.pixels.as_ref()?;
        let (w, h) = (self.pixel_w as i64, self.pixel_h as i64);
        let mut l = i64::MAX;
        let mut t = i64::MAX;
        let mut r = i64::MIN;
        let mut b = i64::MIN;
        for reg in regions {
            l = l.min((reg.rect.min.x.floor() as i64).max(0));
            t = t.min((reg.rect.min.y.floor() as i64).max(0));
            r = r.max((reg.rect.max.x.ceil() as i64).min(w - 1));
            b = b.max((reg.rect.max.y.ceil() as i64).min(h - 1));
        }
        if r < l || b < t {
            return None;
        }
        let nw = (r - l + 1) as usize;
        let nh = (b - t + 1) as usize;
        let mut out = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                let si = (((t + y as i64) as usize) * self.pixel_w + ((l + x as i64) as usize)) * 4;
                let di = (y * nw + x) * 4;
                out[di..di + 4].copy_from_slice(&pixels[si..si + 4]);
            }
        }
        Some(((l, t, r, b), out))
    }

    /// Destructive spotlight of the canvas selection (spec 07 §9): the
    /// area inside the selection stays lit while the rest is darkened
    /// (and optionally blurred / greyscaled) per the parameters. One undo
    /// checkpoint for the whole edit.
    ///
    /// The original's filter (`func_0x005f4088`, both args -85) is
    /// ImageEn's closed-source kernel; the darkening / blur / greyscale
    /// maths here is a behavioural reimplementation, flagged [U].
    pub fn spotlight(&mut self) -> bool {
        let Some(regions) = self.canvas_selection.as_ref() else {
            return false;
        };
        // The original refuses the spotlight for the polygon shape
        // (spec 07 §10.2).
        if regions.iter().any(|r| r.shape == SelShape::Polygon) {
            return false;
        }
        let (w, h) = (self.pixel_w, self.pixel_h);
        if w == 0 || h == 0 {
            return false;
        }
        if self.pixels.is_none() {
            return false;
        }
        let mask = self.selection_mask();
        // Distance from each masked pixel to the nearest unmasked pixel,
        // for the feather blend. Computed per-region on the region's bbox.
        let mut dist = vec![i64::MAX; mask.len()];
        for region in regions {
            self.feather_dist(region, &mask, &mut dist);
        }
        // `regions` borrow ends here; the rest only touches self.pixels.
        let l = 0i64;
        let t = 0i64;
        let r = w as i64 - 1;
        let b = h as i64 - 1;
        let before = self.pixels.clone().unwrap_or_default();
        self.push_undo(UndoSnapshot::Pixels(before));
        let Some(pixels) = self.pixels.as_mut() else {
            return false;
        };
        // Dark factor: 0 % dark = unchanged, 100 % dark = black. The
        // original's constant -85 maps to roughly half brightness [U].
        let dark = self.spotlight_dark.min(100) as f32 / 100.0;
        let keep = 1.0 - dark;
        // Background blur kernel: 0..100 maps to 0..12 px [U].
        let k = (self.spotlight_blur.min(100) as i64 * 12 / 100).max(0);
        // Edge feather: pixels near the selection edge blend toward the
        // darkened background over this many px [U].
        let feather = (self.spotlight_edge.min(100) as i64 * 12 / 100).max(0);
        for y in t..=b {
            for x in l..=r {
                let i = ((y as usize) * w + (x as usize)) * 4;
                let mi = (y as usize) * w + (x as usize);
                let inside = mask[mi];
                if inside {
                    // Inside the selection: unchanged (lit). With feather,
                    // blend toward dark near the edge.
                    if feather > 0 {
                        let d = dist[mi].min(feather);
                        if d < i64::MAX {
                            let f = d as f32 / feather as f32;
                            for ch in 0..3 {
                                let v = pixels[i + ch] as f32;
                                pixels[i + ch] = (v * (keep + (1.0 - keep) * f)) as u8;
                            }
                        }
                    }
                    continue;
                }
                // Outside: darken (and optionally greyscale).
                let (mut rr, mut gg, mut bb) =
                    (pixels[i] as f32, pixels[i + 1] as f32, pixels[i + 2] as f32);
                if self.spotlight_gray {
                    let g = 0.299 * rr + 0.587 * gg + 0.114 * bb;
                    rr = g;
                    gg = g;
                    bb = g;
                }
                pixels[i] = (rr * keep) as u8;
                pixels[i + 1] = (gg * keep) as u8;
                pixels[i + 2] = (bb * keep) as u8;
            }
        }
        // Optional background blur, applied after the darkening so the
        // kernel sees the final values.
        if k > 0 {
            let mut c = raster::Canvas::from_rgba(w, h, std::mem::take(pixels));
            c.blur_region(0, 0, w as i64 - 1, h as i64 - 1, k, true, 0, None);
            *pixels = c.data;
        }
        self.modified = true;
        true
    }

    /// Arm a tool. Arming the Number tool re-seeds the step counter to
    /// `count + 1` (spec 07 §3.3 step 7): `count` is the total object
    /// count, which is the reading the spec records as definite for the
    /// clamp `0..99` but leaves the *semantic* (all objects vs stamp
    /// objects only) open — flagged for human verification.
    pub fn set_tool(&mut self, t: Tool) {
        if t == Tool::Number {
            self.number_seed = (self.objects.len() as u32 + 1).min(99);
        }
        self.tool = t;
    }

    /// Spec 07 §3.4 `NumberValueChange`, literal behaviour: typing a value
    /// renumbers **every** stamp in the document to that same value (the
    /// loop does not filter by selection), writes the template for the
    /// next stamp, and re-renders. One undo checkpoint for the whole edit.
    ///
    /// Non-Number objects are untouched — the original's loop also resets
    /// their flags (number=1, letter=0), which in this model are simply
    /// absent, so the observable behaviour is identical.
    pub fn renumber_all(&mut self, value: u32) {
        let value = value.min(99);
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        for o in self.objects.iter_mut() {
            if o.kind == Kind::Number {
                o.badge.value = value;
                o.number = value;
            }
        }
        // Template for the next stamp (spec 07 §3.4 tail).
        self.badge_templates[Tool::Number as usize].value = value;
        self.modified = true;
    }

    /// The badge spec the option panel should show and edit: the single
    /// selected Number object's badge when there is exactly one, otherwise
    /// the Number tool's badge template.
    pub fn option_badge(&self) -> BadgeSpec {
        if self.selected.len() == 1 {
            if let Some(o) = self.objects.get(self.selected[0]) {
                if o.kind == Kind::Number {
                    return o.badge.clone();
                }
            }
        }
        self.badge_template(Tool::Number)
    }

    /// Spec 07 §1.3 pattern for badge options: write the selected Number
    /// objects (one undo checkpoint, only when something differs) **and**
    /// the Number tool's badge template.
    pub fn apply_badge_option(&mut self, s: &BadgeSpec) {
        if !self.option_badge_dirty(s) {
            return;
        }
        if !self.selected.is_empty() {
            self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
            for i in &self.selected {
                if let Some(o) = self.objects.get_mut(*i) {
                    if o.kind == Kind::Number {
                        o.badge = s.clone();
                        o.number = s.value;
                    }
                }
            }
        }
        self.set_badge_template(Tool::Number, s);
        self.modified = true;
    }

    /// Does a badge-option change actually alter anything?
    pub fn option_badge_dirty(&self, s: &BadgeSpec) -> bool {
        if self.selected.is_empty() {
            return &self.badge_template(Tool::Number) != s;
        }
        self.selected.iter().any(|i| {
            self.objects
                .get(*i)
                .map(|o| o.kind == Kind::Number && &o.badge != s)
                .unwrap_or(false)
        }) || &self.badge_template(Tool::Number) != s
    }

    // --- mutation ---------------------------------------------------------

    pub fn add_object(&mut self, mut o: DrawObject) -> usize {
        o.id = self.next_id;
        self.next_id += 1;
        self.objects.push(o);
        self.objects.len() - 1
    }

    /// Insert a picture object at the canvas centre (spec 07 §11.1
    /// `BntWatermarkClick`): the loaded bitmap becomes a vector object
    /// (icon family with a custom image index), freely movable / resizable
    /// like any other object, with the object's style supplying the matte
    /// (background), transparency and shadow. One undo checkpoint.
    ///
    /// `x, y` is the centre in image px; the object is placed so its
    /// centre lands there. The geom box is the bitmap's natural size, so
    /// the first paint is 1:1.
    pub fn insert_picture(&mut self, pic: Picture, x: f32, y: f32) -> usize {
        let l = x - pic.width as f32 / 2.0;
        let t = y - pic.height as f32 / 2.0;
        let mut o = DrawObject::new(
            0,
            Kind::Picture,
            Geom::Box {
                l,
                t,
                r: l + pic.width as f32,
                b: t + pic.height as f32,
                round: 0.0,
                oval: false,
            },
        );
        o.picture = Some(pic);
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        self.add_object(o)
    }

    /// Insert an emoji object centred on `(x, y)` image px (DFM
    /// `BntEmoji`). `Style::pen_width` is the point size, `pen_color` the
    /// tint, `transparency` the opacity.
    pub fn insert_emoji(&mut self, ch: char, x: f32, y: f32) -> usize {
        let mut st = self.template(Tool::Marker);
        if st.pen_width < 8.0 {
            st.pen_width = 64.0;
        }
        let half = st.pen_width / 2.0;
        let mut o = DrawObject::new(
            0,
            Kind::Emoji,
            Geom::Box {
                l: x - half,
                t: y - half,
                r: x + half,
                b: y + half,
                round: 0.0,
                oval: false,
            },
        );
        o.style = st;
        o.text.text = ch.to_string();
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        let idx = self.add_object(o);
        self.selected = vec![idx];
        self.modified = true;
        idx
    }

    /// Insert one of the 19 cursor glyphs centred on `(x, y)` image px
    /// (DFM `CursorPopupMenu`). `id` is the menu tag 1..19.
    pub fn insert_cursor(&mut self, id: u8, x: f32, y: f32) -> usize {
        let mut st = self.template(Tool::Select);
        if st.pen_width < 8.0 {
            st.pen_width = 48.0;
        }
        let half = st.pen_width / 2.0;
        let mut o = DrawObject::new(
            0,
            Kind::Cursor,
            Geom::Box {
                l: x - half,
                t: y - half,
                r: x + half,
                b: y + half,
                round: 0.0,
                oval: false,
            },
        );
        st.style_index = id.saturating_sub(1) as u32;
        o.style = st;
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        let idx = self.add_object(o);
        self.selected = vec![idx];
        self.modified = true;
        idx
    }

    /// Delete the current selection (spec 05 §3.2, `Del`).
    ///
    /// Indices are removed back to front so the ones still to come stay
    /// valid.
    pub fn delete_selected(&mut self) {
        if self.selected.is_empty() {
            return;
        }
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        let mut idx = self.selected.clone();
        idx.sort_unstable();
        for i in idx.iter().rev() {
            if *i < self.objects.len() {
                self.objects.remove(*i);
            }
        }
        self.selected.clear();
        self.modified = true;
    }

    pub fn move_selection(&mut self, d: Vec2) {
        let idx = self.selected.clone();
        for i in idx {
            if let Some(o) = self.objects.get_mut(i) {
                o.geom.translate(d);
            }
        }
    }

    /// Resize through handle `h` by a *screen* delta. The 100/zoom
    /// correction lives here (spec 05 §3.2).
    pub fn resize_selection(&mut self, h: usize, screen_delta: Vec2) {
        let z = self.zoom / 100.0;
        let d = Vec2::new(screen_delta.x / z, screen_delta.y / z);
        let idx = self.selected.clone();
        for i in idx {
            if let Some(o) = self.objects.get_mut(i) {
                o.geom.resize(h, d);
            }
        }
    }

    // --- interaction ------------------------------------------------------

    /// Mouse-down on the canvas, `p` in widget coordinates.
    ///
    /// The press only decides the gesture (handle / object / rubber band);
    /// geometry is not written until the drag passes [`DRAG_THRESHOLD`], and
    /// the undo checkpoint for a move / resize is taken at that first
    /// threshold-crossing frame, not on press (issue #12).
    pub fn on_pointer_down(&mut self, p: Pos2, extend: bool) {
        // A second press while a gesture is already in flight is a stray
        // event; do not reset the active drag/resize/create state.
        if matches!(
            self.state,
            State::Creating
                | State::Dragging
                | State::Resizing
                | State::RubberBand
                | State::SelDraw
        ) {
            return;
        }
        self.drag_origin_screen = p;
        self.drag_last_screen = p;
        self.drag_origin_image = self.to_image(p);
        self.threshold_passed = false;
        self.size_readout = None;
        self.pointer_held = true;
        self.press_local = p;

        // 1. A handle on the current selection beats everything else.
        if let Some(r) = self.selection_rect() {
            let sr = self.to_screen_rect(r);
            if let Some(h) = handle_at(sr, p, self.handle_tol()) {
                self.resize_handle = h;
                self.resize_start_bbox = Some(r);
                self.state = State::Resizing;
                return;
            }
        }

        // 2. The eraser paints on the pixel layer (spec 07 §6): the stroke
        // is recorded as an object for undo / re-styling, the effect is
        // applied to the pixels as the drag proceeds.
        if self.tool == Tool::Eraser {
            let mut o = DrawObject::new(
                0,
                Kind::Eraser,
                Geom::Points {
                    pts: vec![self.drag_origin_image],
                    closed: false,
                },
            );
            o.style = self.template(self.tool);
            self.push_undo(UndoSnapshot::Composite {
                objects: self.objects.clone(),
                pixels: self.pixels.clone().unwrap_or_default(),
            });
            let idx = self.add_object(o);
            self.creating_index = Some(idx);
            self.state = State::Creating;
            return;
        }

        // 3. Flood fill: a click fills the connected region (spec 07 §7.1).
        // The original deliberately deselects first so a canvas fill never
        // fills only inside a selection.
        if self.tool == Tool::FloodFill {
            self.selected.clear();
            let ip = self.to_image(p);
            self.flood_fill(ip.x as i64, ip.y as i64);
            self.state = State::Idle;
            return;
        }

        // 3b. Select Canvas (spec 07 §10): a drag draws the canvas
        // selection in the current shape. Shift extends the selection to
        // several disjoint regions instead of replacing it.
        if self.tool == Tool::SelectImage {
            self.sel_draw_start = self.to_image(p);
            self.sel_draw_pts = vec![self.sel_draw_start];
            self.state = State::SelDraw;
            return;
        }

        // 4. An armed tool creates.
        if let Some(kind) = self.tool.creates() {
            // The blur region blurs as the drag proceeds, so its pixel
            // edits and its object record must undo together (Composite).
            let blur = kind == Kind::Blur;
            if blur {
                self.push_undo(UndoSnapshot::Composite {
                    objects: self.objects.clone(),
                    pixels: self.pixels.clone().unwrap_or_default(),
                });
            }
            let mut o = DrawObject::new(
                0,
                kind,
                Geom::Points {
                    pts: vec![self.drag_origin_image, self.drag_origin_image],
                    closed: false,
                },
            );
            // Spec 06 §1.2: a new shape clones the template (object -1),
            // so option-panel settings are inherited. Text-family tools
            // additionally clone the per-tool text template (spec 07 §2.3).
            o.style = self.template(self.tool);
            if matches!(kind, Kind::Text | Kind::TextBox) {
                o.text = self.text_template(self.tool);
            }
            if kind == Kind::Number {
                // Spec 07 §3.2/§3.3: the stamp clones the badge template
                // and carries the seeded counter value.
                let mut b = self.badge_template(self.tool);
                b.value = self.number_seed;
                o.badge = b;
                o.number = self.number_seed;
            }
            // Snapshot *before* the mutation: undo must restore the state
            // the user was looking at, not the state after the create.
            // The blur region already pushed its Composite checkpoint; a
            // plain object create needs the Objects snapshot.
            if !blur {
                self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
            }
            let idx = self.add_object(o);
            self.creating_index = Some(idx);
            self.state = State::Creating;
            return;
        }

        // 3. Otherwise select, or start a rubber band. The selection itself
        // is not an undoable edit; the Dragging checkpoint is deferred to
        // the first threshold-crossing drag frame.
        let hit = self.select_at(p, extend);
        match hit {
            Some(_) => {
                self.state = State::Dragging;
            }
            None => {
                self.rubber_from = Some(p);
                self.state = State::RubberBand;
            }
        }
    }

    /// Mouse-move. Returns true when something changed.
    pub fn on_pointer_drag(&mut self, p: Pos2) -> bool {
        if !self.threshold_passed {
            if (p - self.drag_origin_screen).length() <= DRAG_THRESHOLD {
                return false;
            }
            self.threshold_passed = true;
            // First frame past the threshold: take the undo checkpoint for
            // the move / resize gesture (issue #12). Below the threshold the
            // gesture is a plain click and records nothing.
            if matches!(self.state, State::Dragging | State::Resizing) {
                self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
            }
        }
        let delta = p - self.drag_last_screen;
        self.drag_last_screen = p;

        match self.state {
            State::Creating => {
                let ip = self.to_image(p);
                if let Some(i) = self.creating_index {
                    if self.objects.get(i).map(|o| o.kind == Kind::Eraser) == Some(true) {
                        // Eraser stroke: append the point, then erase a
                        // disc along the segment from the last point so
                        // fast drags do not leave gaps.
                        let (radius, blur) = self
                            .objects
                            .get(i)
                            .map(|o| {
                                (
                                    (o.style.eraser_size / 2.0).round().max(1.0) as i64,
                                    o.style.eraser_blur,
                                )
                            })
                            .unwrap_or((1, true));
                        let last = self.objects.get(i).and_then(|o| match &o.geom {
                            Geom::Points { pts, .. } => pts.last().copied(),
                            _ => None,
                        });
                        if let Some(o) = self.objects.get_mut(i) {
                            if let Geom::Points { pts, .. } = &mut o.geom {
                                pts.push(ip);
                            }
                        }
                        if let (Some(a), Some(pixels)) = (last, self.pixels.as_mut()) {
                            let steps = ((ip - a).length() as i64).max(1);
                            let mut c = raster::Canvas::from_rgba(
                                self.pixel_w,
                                self.pixel_h,
                                std::mem::take(pixels),
                            );
                            for s in 0..=steps {
                                let t = s as f32 / steps as f32;
                                let px = (a.x + (ip.x - a.x) * t) as i64;
                                let py = (a.y + (ip.y - a.y) * t) as i64;
                                c.erase_disc(px, py, radius, blur);
                            }
                            *pixels = c.data;
                        }
                    } else {
                        let blur = self.objects.get(i).map(|o| o.kind == Kind::Blur) == Some(true);
                        if let Some(o) = self.objects.get_mut(i) {
                            apply_create(o, self.drag_origin_image, ip, self.tool);
                        }
                        // The blur region keeps its live box updated and
                        // blurs the pixels beneath it on the fly, so the
                        // user sees the effect while dragging.
                        if blur {
                            if let Some(o) = self.objects.get(i) {
                                let style = o.style.clone();
                                let geom = o.geom.clone();
                                if let Geom::Box { l, t, r, b, .. } = geom {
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
                        if let Some(o) = self.objects.get(i) {
                            let r = o.geom.bounding();
                            self.size_readout =
                                Some((r.width().round() as i32, r.height().round() as i32));
                        }
                    }
                }
                true
            }
            State::Dragging => {
                let z = self.zoom / 100.0;
                self.move_selection(Vec2::new(delta.x / z, delta.y / z));
                if let Some(r) = self.selection_rect() {
                    self.size_readout = Some((r.width().round() as i32, r.height().round() as i32));
                }
                true
            }
            State::Resizing => {
                self.resize_selection(self.resize_handle, delta);
                if let Some(r) = self.selection_rect() {
                    self.size_readout = Some((r.width().round() as i32, r.height().round() as i32));
                }
                true
            }
            State::RubberBand => true,
            State::SelDraw => {
                // Freehand / polygon lassos collect the drag path.
                if matches!(self.sel_shape, SelShape::Freehand | SelShape::Polygon) {
                    let ip = self.to_image(p);
                    if self.sel_draw_pts.last().map(|q| (*q - ip).length() > 1.0) != Some(false) {
                        self.sel_draw_pts.push(ip);
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// Mouse-up, `p` in widget coordinates.
    pub fn on_pointer_up(&mut self, p: Pos2) {
        let was_click = !self.threshold_passed;
        match self.state {
            State::Creating => {
                if let Some(i) = self.creating_index {
                    // A < 3 px drag is a click, not a create (spec 05 §3.2).
                    let too_small = self
                        .objects
                        .get(i)
                        .map(|o| {
                            let r = o.geom.bounding();
                            r.width() < 1.0 && r.height() < 1.0
                        })
                        .unwrap_or(true);
                    if too_small {
                        self.objects.remove(i);
                        // The entry pushed at mouse-down is now stale; drop
                        // it so undo cannot resurrect a phantom object.
                        self.undo.pop();
                    } else {
                        self.selected = vec![i];
                        if std::env::var_os("FSC_RS_TRACE").is_some() {
                            eprintln!(
                                "[board] created idx={i} kind={:?} tool={:?} edits_text={}",
                                self.objects[i].kind,
                                self.tool,
                                self.tool.edits_text()
                            );
                        }
                        if self.tool.edits_text() {
                            self.begin_text_edit(i);
                        }
                        // Spec 07 §3.3: after a stamp is placed the tool
                        // disarms back to Select, so the next armed stamp
                        // re-seeds the counter from the object count.
                        if self.tool == Tool::Number {
                            self.tool = Tool::Select;
                        }
                        // Spec 07 §8.2: the drag already applied the blur
                        // live; a final pass with the final box and style
                        // makes the result deterministic.
                        if self.objects[i].kind == Kind::Blur {
                            let o = &self.objects[i];
                            let style = o.style.clone();
                            let geom = o.geom.clone();
                            if let Geom::Box { l, t, r, b, .. } = geom {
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
                }
                self.creating_index = None;
                // begin_text_edit may have armed the editor; do not clobber
                // TextEditing here (the branch below stays out of the way).
                if self.state == State::Creating {
                    self.state = State::Idle;
                }
            }
            State::Dragging | State::Resizing => {
                self.resize_start_bbox = None;
                self.state = State::Idle;
            }
            State::RubberBand => {
                if let Some(from) = self.rubber_from {
                    if !was_click {
                        let band = Rect::from_two_pos(self.to_image(from), self.to_image(p));
                        self.selected = self
                            .objects
                            .iter()
                            .enumerate()
                            .filter(|(_, o)| rects_intersect(o.geom.bounding(), band))
                            .map(|(i, _)| i)
                            .collect();
                    }
                }
                self.rubber_from = None;
                self.state = State::Idle;
            }
            State::SelDraw => {
                if !was_click {
                    let region = self.build_sel_region(p);
                    // Spec 07 §10: Shift keeps the previous regions and
                    // adds this one (toggle when already covered).
                    let covered = self
                        .canvas_selection
                        .as_ref()
                        .map(|rs| {
                            rs.iter()
                                .any(|r| r.rect == region.rect && r.shape == region.shape)
                        })
                        .unwrap_or(false);
                    match self.canvas_selection.as_mut() {
                        Some(rs) if covered => {
                            rs.retain(|r| !(r.rect == region.rect && r.shape == region.shape));
                        }
                        Some(rs) => rs.push(region),
                        None => self.canvas_selection = Some(vec![region]),
                    }
                }
                self.state = State::Idle;
            }
            State::TextEditing => {
                self.commit_text_edit();
                self.state = State::Idle;
            }
            State::Idle => {}
        }
        self.pointer_held = false;
        self.size_readout = None;
    }

    // --- text editing -----------------------------------------------------

    pub fn begin_text_edit(&mut self, index: usize) {
        let Some(o) = self.objects.get(index) else {
            return;
        };
        if !matches!(o.kind, Kind::Text | Kind::TextBox) {
            return;
        }
        self.text_edit = Some(TextEdit {
            object_id: o.id,
            before: Box::new(o.clone()),
            draft: o.text.text.clone(),
        });
        self.state = State::TextEditing;
    }

    pub fn commit_text_edit(&mut self) {
        let Some(edit) = self.text_edit.take() else {
            return;
        };
        let changed = self
            .objects
            .iter()
            .find(|o| o.id == edit.object_id)
            .map(|o| o.text.text != edit.draft)
            .unwrap_or(false);
        if changed {
            if let Some(o) = self.objects.iter_mut().find(|o| o.id == edit.object_id) {
                o.text.text = edit.draft.clone();
            }
            let after = self
                .objects
                .iter()
                .find(|o| o.id == edit.object_id)
                .map(|o| Box::new(o.clone()));
            if let Some(after) = after {
                self.push_undo(UndoSnapshot::Text {
                    before: edit.before,
                    after,
                });
            }
        }
        if self.state == State::TextEditing {
            self.state = State::Idle;
        }
    }

    pub fn cancel_text_edit(&mut self) {
        if let Some(edit) = self.text_edit.take() {
            if let Some(o) = self.objects.iter_mut().find(|o| o.id == edit.object_id) {
                *o = *edit.before;
            }
        }
        if self.state == State::TextEditing {
            self.state = State::Idle;
        }
    }

    // --- keyboard ---------------------------------------------------------

    /// Arrows, PageUp/PageDown, Home/End (spec 05 §3.2).
    ///
    /// With no selection these scroll: one step for arrows, a page for
    /// PageUp/PageDown, and to the top-left / bottom-right corner for
    /// Home/End. With a selection, plain arrows move it 1 image px,
    /// Ctrl+arrows move it 10 image px, and Shift+arrows resize it
    /// through the bottom-right handle.
    ///
    /// `viewport` is the canvas size in widget px; it only matters for
    /// Home/End, which need to know how far "the bottom-right" is.
    pub fn on_nav_key(&mut self, key: egui::Key, shift: bool, ctrl: bool, viewport: Vec2) {
        let z = self.zoom / 100.0;
        let d = match key {
            egui::Key::ArrowLeft => Vec2::new(-1.0, 0.0),
            egui::Key::ArrowRight => Vec2::new(1.0, 0.0),
            egui::Key::ArrowUp => Vec2::new(0.0, -1.0),
            egui::Key::ArrowDown => Vec2::new(0.0, 1.0),
            egui::Key::PageUp => Vec2::new(0.0, -viewport.y / z),
            egui::Key::PageDown => Vec2::new(0.0, viewport.y / z),
            egui::Key::Home => {
                self.scroll = Vec2::ZERO;
                return;
            }
            egui::Key::End => {
                // Bottom-right: clamp so the view cannot scroll past the
                // image into empty space.
                self.scroll = Vec2::new(viewport.x / z, viewport.y / z);
                return;
            }
            _ => return,
        };
        if self.selected.is_empty() {
            self.scroll += d;
            return;
        }
        self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
        let arrow = matches!(
            key,
            egui::Key::ArrowLeft
                | egui::Key::ArrowRight
                | egui::Key::ArrowUp
                | egui::Key::ArrowDown
        );
        if shift && arrow {
            let idx = self.selected.clone();
            for i in idx {
                if let Some(o) = self.objects.get_mut(i) {
                    o.geom.resize(4, d);
                }
            }
        } else if ctrl && arrow {
            // 10 image px per press (zoom-independent); one undo checkpoint
            // per keypress, including key auto-repeat.
            self.move_selection(d * 10.0);
        } else {
            self.move_selection(d);
        }
    }

    /// Esc (spec 05 §3.2): close text editing, then cancel an in-flight
    /// create/selection. Returns false when there was nothing to cancel, so
    /// the caller can run the close-confirm path.
    pub fn on_escape(&mut self) -> bool {
        if self.text_edit.is_some() {
            self.cancel_text_edit();
            return true;
        }
        if self.state != State::Idle {
            if let Some(i) = self.creating_index {
                if i < self.objects.len() {
                    self.objects.remove(i);
                }
                self.undo.pop();
            }
            self.creating_index = None;
            self.rubber_from = None;
            self.state = State::Idle;
            self.pointer_held = false;
            return true;
        }
        false
    }

    // --- zoom / view (spec 05 §6) ----------------------------------------

    pub fn zoom_to(&mut self, percent: f32) {
        self.zoom = percent.clamp(1.0, 1600.0);
    }

    pub fn fit(&mut self, iw: u32, ih: u32, viewport: Vec2) {
        if iw == 0 || ih == 0 || viewport.x <= 0.0 || viewport.y <= 0.0 {
            return;
        }
        let z = (viewport.x / iw as f32).min(viewport.y / ih as f32) * 100.0;
        self.zoom = z.clamp(1.0, 1600.0);
        self.scroll = Vec2::ZERO;
    }

    /// Ctrl+wheel toggles Fit <-> 100 % (spec 05 §6).
    pub fn toggle_fit_100(&mut self, iw: u32, ih: u32, viewport: Vec2) {
        if (self.zoom - 100.0).abs() < 0.5 {
            self.fit(iw, ih, viewport);
        } else {
            self.zoom_to(100.0);
        }
    }

    pub fn wheel_scroll(&mut self, lines: f32) {
        self.scroll.y += lines * 40.0 / (self.zoom / 100.0);
    }

    // --- rasterisation ----------------------------------------------------

    /// Draw every object onto `canvas`, which already holds the base image.
    /// Coordinates are image px, so the canvas must be image-sized.
    ///
    /// `font` is the fallback face. Each object is painted with its own
    /// `TextSpec::font` when that family is installed (spec 07 §13.5
    /// `FontNameList` writes the name back through the dispatcher); the
    /// per-frame cache keeps the file lookup off the hot path.
    pub fn paint(&self, canvas: &mut Canvas, font: &FontArc) {
        for o in &self.objects {
            let face = resolve_object_font(font, &o.text.font);
            paint_object(canvas, &face, o, self.text_edit.as_ref());
        }
    }

    /// Flatten objects onto a copy of the base pixels (spec 05 §2.4 / §7).
    ///
    /// The original's exact Flatten blending is an open question in spec
    /// 05 §11.14, so this is straightforward source-over; flagged for the
    /// user to confirm against the original.
    pub fn flatten(
        &self,
        base_rgba: &[u8],
        width: usize,
        height: usize,
        font: &FontArc,
    ) -> Vec<u8> {
        let mut canvas = Canvas::from_rgba(width, height, base_rgba.to_vec());
        self.paint(&mut canvas, font);
        canvas.data
    }
}

fn rects_intersect(a: Rect, b: Rect) -> bool {
    !(a.max.x < b.min.x || a.min.x > b.max.x || a.max.y < b.min.y || a.min.y > b.max.y)
}

/// Shape the object takes while it is being dragged out.
///
/// Switches on the *kind* the tool creates, not on the tool id: several
/// tool ids share a kind (Rectangle1/Rectangle2, Ellipse1/Ellipse2,
/// Line/LLine/PLine), and switching on the tool made the second variant of
/// each pair fall through to the point-list branch.
fn apply_create(o: &mut DrawObject, from: Pos2, to: Pos2, tool: Tool) {
    match o.kind {
        Kind::Rect
        | Kind::Ellipse
        | Kind::Text
        | Kind::TextBox
        | Kind::Number
        | Kind::Blur
        | Kind::Highlighter
        | Kind::Bracket
        | Kind::Magnifier => {
            o.geom = Geom::Box {
                l: from.x.min(to.x),
                t: from.y.min(to.y),
                r: from.x.max(to.x),
                b: from.y.max(to.y),
                round: if o.kind == Kind::Highlighter && o.style.style_index & 0x03 == 1 {
                    8.0
                } else {
                    0.0
                },
                oval: matches!(o.kind, Kind::Ellipse)
                    || matches!(tool, Tool::TextOvalBox)
                    || (o.kind == Kind::Highlighter && o.style.style_index & 0x03 == 2)
                    || (o.kind == Kind::Magnifier && o.style.style_index & 0x10 != 0),
            };
        }
        Kind::Polygon => {
            // The original builds these click-by-click; a two-point drag
            // produces the same shape for the two-point case.
            o.geom = Geom::Points {
                pts: vec![from, Pos2::new(to.x, from.y), to, Pos2::new(from.x, to.y)],
                closed: matches!(tool, Tool::Polygon),
            };
        }
        Kind::Line | Kind::Arrow | Kind::LineMarker => {
            o.geom = Geom::Points {
                pts: vec![from, to],
                closed: false,
            };
        }
        // The eraser accumulates its stroke points in the drag handler,
        // not here.
        Kind::Eraser => {}
        // Picture / emoji / cursor are inserted, never drag-created.
        Kind::Picture | Kind::Emoji | Kind::Cursor => {}
    }
}

/// The object's own font face when its family name resolves, else the
/// fallback. Process-lifetime cache: font files never change under a
/// running process, and the name set is small.
fn resolve_object_font(fallback: &FontArc, name: &str) -> FontArc {
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<String, FontArc>> =
            Default::default();
    }
    if name.is_empty() {
        return fallback.clone();
    }
    CACHE.with(|cache| {
        if let Some(f) = cache.borrow().get(name) {
            return f.clone();
        }
        let face = raster::font_by_name(name).unwrap_or_else(|| fallback.clone());
        cache.borrow_mut().insert(name.to_string(), face.clone());
        face
    })
}

/// Paint one object into the canvas.
fn paint_object(canvas: &mut Canvas, font: &FontArc, o: &DrawObject, edit: Option<&TextEdit>) {
    // Transparency is 0-100 % "transparent", so coverage is its complement.
    let alpha = (100u8.saturating_sub(o.style.transparency) as f32 / 100.0).clamp(0.0, 1.0);
    let to_ab = |c: Color32| [c.r(), c.g(), c.b(), c.a()];

    if o.kind == Kind::Magnifier {
        paint_magnifier(canvas, o, alpha);
        return;
    }

    match &o.geom {
        Geom::Box {
            l,
            t,
            r,
            b,
            round,
            oval,
        } => {
            let (li, ti) = (l.floor() as i64, t.floor() as i64);
            let (ri, bi) = (r.ceil() as i64, b.ceil() as i64);
            // Picture objects (spec 07 §11.1): optional matte behind the
            // bitmap, then the bitmap itself. No border / text.
            if o.kind == Kind::Picture {
                let bg = o.style.fill.unwrap_or(Color32::WHITE);
                if o.style.shadow.on {
                    fill_soft_shadow(canvas, li, ti, ri, bi, o, alpha);
                }
                canvas.fill_rect(li, ti, ri, bi, to_ab(bg), alpha, 0.0, false);
                if let Some(pic) = &o.picture {
                    canvas.blit(li, ti, ri, bi, &pic.rgba, pic.width, pic.height, alpha);
                }
                return;
            }
            // Step badges are a distinct face (spec 07 §3.1): background,
            // border and centred glyph from the badge record, not the
            // object's style box.
            if o.kind == Kind::Number {
                let scale = (canvas.width.max(1) as f32 / 800.0).max(0.5);
                let shadow = if o.badge.shadow.on {
                    Some((
                        [
                            o.badge.shadow.color.r(),
                            o.badge.shadow.color.g(),
                            o.badge.shadow.color.b(),
                            o.badge.shadow.color.a(),
                        ],
                        o.badge.shadow.dx,
                        o.badge.shadow.dy,
                    ))
                } else {
                    None
                };
                canvas.draw_badge(
                    font,
                    *l,
                    *t,
                    *r,
                    *b,
                    &o.badge.glyph(),
                    o.badge.font_size() * scale,
                    o.badge.round,
                    to_ab(o.badge.border),
                    to_ab(o.badge.bg),
                    to_ab(o.badge.font),
                    2.0,
                    shadow,
                    alpha,
                );
                return;
            }
            if o.kind == Kind::Highlighter {
                // DFM page 8: translucent block, optional border, optional
                // indent and pixelation. The exact ImageEn matte maths is
                // [U]; this is the behaviour the DFM exposes.
                let fill = o.style.fill.unwrap_or(o.style.pen_color);
                canvas.fill_rect(li, ti, ri, bi, to_ab(fill), alpha, *round, *oval);
                if o.style.style_index & 0x10 != 0 || o.style.outline_width > 0 {
                    canvas.stroke_rect(
                        li,
                        ti,
                        ri,
                        bi,
                        to_ab(o.style.pen_color),
                        alpha,
                        o.style.outline_width.max(1) as f32,
                        &[],
                        *round,
                        *oval,
                    );
                }
                if o.style.style_index & 0x20 != 0 {
                    // Indent: an inset second edge, as the DFM's Indent
                    // toggle draws.
                    let d = 4.0_f32;
                    canvas.stroke_rect(
                        li + d as i64,
                        ti + d as i64,
                        ri - d as i64,
                        bi - d as i64,
                        to_ab(o.style.pen_color),
                        alpha,
                        1.0,
                        &[],
                        *round,
                        *oval,
                    );
                }
                return;
            }
            if o.kind == Kind::Bracket {
                paint_bracket(canvas, o, li, ti, ri, bi, alpha);
                return;
            }
            if o.kind == Kind::Emoji {
                let glyph = o.text.text.chars().next().unwrap_or('\u{1F642}');
                let size = (bi - ti).min(ri - li).max(8) as f32;
                let face = crate::editor::raster::emoji_font().unwrap_or_else(|| font.clone());
                canvas.draw_text_block(
                    &face,
                    li as f32,
                    ti as f32,
                    &glyph.to_string(),
                    size,
                    to_ab(o.style.pen_color),
                    alpha,
                    0.0,
                    0.0,
                    0.0,
                    to_ab(o.style.outline_color),
                    crate::editor::model::Align::Center,
                    (ri - li) as f32,
                );
                return;
            }
            if o.kind == Kind::Cursor {
                paint_cursor(
                    canvas,
                    o.style.style_index.min(18) as u8 + 1,
                    li,
                    ti,
                    ri,
                    bi,
                    to_ab(o.style.pen_color),
                    alpha,
                );
                return;
            }
            if o.style.shadow.on {
                fill_soft_shadow(canvas, li, ti, ri, bi, o, alpha);
            }
            if let Some(fill) = o.style.fill {
                canvas.fill_rect(li, ti, ri, bi, to_ab(fill), alpha, *round, *oval);
            }
            let width = o.style.effective_width();
            if width > 0.0 {
                if o.style.outline_width > 0 {
                    // Outline first, stroke on top (spec 06 §4 / FUN_005a0a38
                    // order: outer contour then the line itself).
                    canvas.stroke_rect(
                        li - o.style.outline_width as i64,
                        ti - o.style.outline_width as i64,
                        ri + o.style.outline_width as i64,
                        bi + o.style.outline_width as i64,
                        to_ab(o.style.outline_color),
                        alpha,
                        o.style.outline_width as f32,
                        &[],
                        *round,
                        *oval,
                    );
                }
                canvas.stroke_rect(
                    li,
                    ti,
                    ri,
                    bi,
                    to_ab(o.style.pen_color),
                    alpha,
                    width,
                    o.style.dash.pattern(),
                    *round,
                    *oval,
                );
            }
            // While the inline editor is open on this object, the draft
            // replaces the committed text so the typing is visible live.
            let text = match edit {
                Some(e) if e.object_id == o.id => e.draft.clone(),
                _ => o.text.text.clone(),
            };
            if !text.is_empty() {
                let size = (o.text.size * (canvas.width.max(1) as f32 / 800.0).max(0.5)).max(6.0);
                let bw = (ri - li) as f32;
                // Background first, then the text block on top.
                if o.text.bg {
                    canvas.fill_rect(li, ti, ri, bi, to_ab(o.text.bg_color), alpha, *round, *oval);
                }
                let pad = 2.0;
                canvas.draw_text_block(
                    font,
                    li as f32 + pad,
                    ti as f32 + pad,
                    &text,
                    size,
                    to_ab(o.text.color),
                    alpha,
                    o.text.letter_spacing,
                    o.text.line_spacing,
                    o.text.outline_width,
                    to_ab(o.text.outline_color),
                    o.text.align,
                    bw - 2.0 * pad,
                );
            }
        }
        Geom::Points { pts, closed } => {
            if pts.len() < 2 {
                return;
            }
            let flat: Vec<(f32, f32)> = pts.iter().map(|p| (p.x, p.y)).collect();
            if o.kind == Kind::LineMarker {
                // DFM page 10: translucent stroke, width 1..60, flat or
                // round caps. Flat is the default (ANDrew "Flat" glyph).
                let w = o.style.pen_width.max(1.0);
                canvas.stroke_polyline(&flat, false, to_ab(o.style.pen_color), alpha, w, &[]);
                if o.style.style_index & 0x01 != 0 {
                    // Round caps: the shared cap glyph 2 is a disc.
                    if let (Some(a), Some(b)) = (pts.first(), pts.last()) {
                        canvas.stroke_cap(2, a.x, a.y, w, to_ab(o.style.pen_color), alpha);
                        canvas.stroke_cap(2, b.x, b.y, w, to_ab(o.style.pen_color), alpha);
                    }
                }
                return;
            }
            if o.kind == Kind::Polygon && !o.text.text.is_empty() {
                // Filled polygons keep their fill if the style has one.
                if let Some(fill) = o.style.fill {
                    canvas.fill_polygon(&flat, to_ab(fill), alpha);
                }
            }
            let width = o.style.effective_width();
            if o.style.outline_width > 0 {
                // Outline underlay: same polyline, wider, drawn first.
                canvas.stroke_polyline(
                    &flat,
                    *closed,
                    to_ab(o.style.outline_color),
                    alpha,
                    width + 2.0 * o.style.outline_width as f32,
                    &[],
                );
            }
            canvas.stroke_polyline(
                &flat,
                *closed,
                to_ab(o.style.pen_color),
                alpha,
                width,
                o.style.dash.pattern(),
            );
            // End-style caps (spec 06 §3.1). Only line-family kinds carry
            // them; closed shapes ignore the combo. Glyph geometry is [U]
            // (see raster::stroke_cap).
            if matches!(o.kind, Kind::Line | Kind::Arrow) && !*closed {
                if let (Some(first), Some(last)) = (pts.first(), pts.last()) {
                    let e = o.style.end();
                    canvas.stroke_cap(
                        e.a,
                        first.x,
                        first.y,
                        width,
                        to_ab(o.style.pen_color),
                        alpha,
                    );
                    canvas.stroke_cap(e.b, last.x, last.y, width, to_ab(o.style.pen_color), alpha);
                }
            }
            if o.kind == Kind::Arrow {
                if let (Some(last), Some(prev)) = (pts.last(), pts.get(pts.len().saturating_sub(2)))
                {
                    canvas.stroke_arrow(
                        (prev.x, prev.y),
                        (last.x, last.y),
                        to_ab(o.style.pen_color),
                        alpha,
                        width,
                    );
                }
            }
        }
    }
}

/// Soft shadow: expand the box by `blur` px in `steps` rings, fading the
/// alpha towards the outside. The reverse spec marks the exact kernel [U];
/// this gives the same visible falloff without inventing a pixel formula.
fn fill_soft_shadow(
    canvas: &mut Canvas,
    l: i64,
    t: i64,
    r: i64,
    b: i64,
    o: &DrawObject,
    alpha: f32,
) {
    let sh = &o.style.shadow;
    let base = alpha * (sh.opacity as f32 / 100.0);
    let c = [sh.color.r(), sh.color.g(), sh.color.b(), sh.color.a()];
    let dx = sh.dx as i64;
    let dy = sh.dy as i64;
    let blur = sh.blur.max(0.0).round() as i64;
    let steps = blur.clamp(1, 24);
    let round = match &o.geom {
        Geom::Box { round, .. } => *round,
        _ => 0.0,
    };
    let oval = matches!(&o.geom, Geom::Box { oval: true, .. });
    for i in (0..steps).rev() {
        let grow = i;
        let a = base * (1.0 - i as f32 / (steps + 1) as f32).powi(2);
        canvas.fill_rect(
            l + dx - grow,
            t + dy - grow,
            r + dx + grow,
            b + dy + grow,
            c,
            a,
            round + grow as f32,
            oval,
        );
    }
}

/// Draw the bracket arms. `Style::style_index` selects one of the eight
/// DFM layouts (both sides, left, right, top, bottom, corners, top+bottom,
/// full frame). Arm length follows the shorter side.
fn paint_bracket(canvas: &mut Canvas, o: &DrawObject, l: i64, t: i64, r: i64, b: i64, alpha: f32) {
    let c = [
        o.style.pen_color.r(),
        o.style.pen_color.g(),
        o.style.pen_color.b(),
        o.style.pen_color.a(),
    ];
    let w = o.style.effective_width();
    let arm = ((r - l).min(b - t) as f32 * 0.28).max(6.0);
    let mode = o.style.style_index & 0x07;
    let (left, right, top, bottom) = match mode {
        0 => (true, true, false, false),
        1 => (true, false, false, false),
        2 => (false, true, false, false),
        3 => (false, false, true, false),
        4 => (false, false, false, true),
        5 => (true, true, true, true),
        6 => (false, false, true, true),
        _ => (true, true, true, true),
    };
    let (lf, tf, rf, bf) = (l as f32, t as f32, r as f32, b as f32);
    let seg = |canvas: &mut Canvas, x1: f32, y1: f32, x2: f32, y2: f32| {
        canvas.stroke_line(x1, y1, x2, y2, c, alpha, w, &[]);
    };
    if left {
        seg(canvas, lf, tf, lf, tf + arm);
        seg(canvas, lf, bf, lf, bf - arm);
    }
    if right {
        seg(canvas, rf, tf, rf, tf + arm);
        seg(canvas, rf, bf, rf, bf - arm);
    }
    if top {
        seg(canvas, lf, tf, lf + arm, tf);
        seg(canvas, rf, tf, rf - arm, tf);
    }
    if bottom {
        seg(canvas, lf, bf, lf + arm, bf);
        seg(canvas, rf, bf, rf - arm, bf);
    }
}

/// DFM `CursorPopupMenu` tag -> cell in the 20-cell `RCMOUSECURSORS` row.
/// Cell 1 is a second arrow variant the menu never selects.
fn cursor_cell(id: u8) -> usize {
    match id {
        1 => 0,
        2 => 2,
        3 => 3,
        4 => 4,
        5 => 5,
        6 => 6,
        7 => 7,
        8 => 9,
        9 => 8,
        10 => 10,
        11 => 11,
        12 => 12,
        13 => 13,
        14 => 14,
        15 => 15,
        16 => 16,
        17 => 17,
        18 => 18,
        19 => 19,
        _ => 0,
    }
}

/// The 19 cursor glyphs of the DFM `CursorPopupMenu`, drawn as compact
/// vector silhouettes. `id` is 1..19 in menu order.
fn paint_cursor(
    canvas: &mut Canvas,
    id: u8,
    l: i64,
    t: i64,
    r: i64,
    b: i64,
    c: [u8; 4],
    alpha: f32,
) {
    // Prefer the original resource: `RCMOUSECURSORS` is the same sheet the
    // DFM picker renders, and it keeps the click/slash overlays intact.
    if let Some(sheet) = crate::editor::raster::cursor_sheet() {
        let cell_w = sheet.width() as f32 / 20.0;
        let sx0 = cursor_cell(id) as f32 * cell_w;
        canvas.blit_region(
            l,
            t,
            r,
            b,
            sheet.as_raw(),
            sheet.width() as usize,
            sheet.height() as usize,
            sx0,
            0.0,
            sx0 + cell_w,
            sheet.height() as f32,
            alpha,
        );
        return;
    }
    let x = l as f32;
    let y = t as f32;
    let w = (r - l) as f32;
    let h = (b - t) as f32;
    let line = |canvas: &mut Canvas, x1: f32, y1: f32, x2: f32, y2: f32, width: f32| {
        canvas.stroke_line(x1, y1, x2, y2, c, alpha, width, &[]);
    };
    let bar = 2.0_f32.max(w.min(h) * 0.06);
    match id {
        1 | 18 | 19 => {
            // Arrow, optionally with a click-button highlight.
            line(
                canvas,
                x + w * 0.18,
                y + h * 0.10,
                x + w * 0.18,
                y + h * 0.78,
                bar,
            );
            line(
                canvas,
                x + w * 0.18,
                y + h * 0.10,
                x + w * 0.72,
                y + h * 0.52,
                bar,
            );
            line(
                canvas,
                x + w * 0.18,
                y + h * 0.78,
                x + w * 0.40,
                y + h * 0.62,
                bar,
            );
            line(
                canvas,
                x + w * 0.40,
                y + h * 0.62,
                x + w * 0.66,
                y + h * 0.90,
                bar,
            );
            if id == 18 {
                line(
                    canvas,
                    x + w * 0.72,
                    y + h * 0.10,
                    x + w * 0.92,
                    y + h * 0.10,
                    bar * 2.0,
                );
            } else if id == 19 {
                line(
                    canvas,
                    x + w * 0.62,
                    y + h * 0.10,
                    x + w * 0.92,
                    y + h * 0.10,
                    bar * 2.0,
                );
            }
        }
        2 => {
            // Hand: palm plus four fingers.
            canvas.fill_rect(
                (x + w * 0.28) as i64,
                (y + h * 0.45) as i64,
                (x + w * 0.72) as i64,
                (y + h * 0.86) as i64,
                c,
                alpha,
                3.0,
                false,
            );
            for i in 0..4 {
                let fx = x + w * (0.30 + i as f32 * 0.12);
                line(
                    canvas,
                    fx,
                    y + h * 0.45,
                    fx,
                    y + h * (0.20 + i as f32 * 0.03),
                    bar,
                );
            }
        }
        3 => {
            // Text I-beam.
            line(
                canvas,
                x + w * 0.30,
                y + h * 0.18,
                x + w * 0.70,
                y + h * 0.18,
                bar,
            );
            line(
                canvas,
                x + w * 0.50,
                y + h * 0.18,
                x + w * 0.50,
                y + h * 0.82,
                bar,
            );
            line(
                canvas,
                x + w * 0.30,
                y + h * 0.82,
                x + w * 0.70,
                y + h * 0.82,
                bar,
            );
        }
        4 => {
            line(
                canvas,
                x + w * 0.50,
                y + h * 0.12,
                x + w * 0.50,
                y + h * 0.88,
                bar,
            );
            line(
                canvas,
                x + w * 0.12,
                y + h * 0.50,
                x + w * 0.88,
                y + h * 0.50,
                bar,
            );
        }
        5 => {
            // Busy hourglass.
            line(
                canvas,
                x + w * 0.22,
                y + h * 0.15,
                x + w * 0.78,
                y + h * 0.15,
                bar,
            );
            line(
                canvas,
                x + w * 0.22,
                y + h * 0.85,
                x + w * 0.78,
                y + h * 0.85,
                bar,
            );
            line(
                canvas,
                x + w * 0.22,
                y + h * 0.15,
                x + w * 0.78,
                y + h * 0.85,
                bar,
            );
            line(
                canvas,
                x + w * 0.78,
                y + h * 0.15,
                x + w * 0.22,
                y + h * 0.85,
                bar,
            );
        }
        6 | 7 => {
            let horizontal = id == 6;
            let (a1, a2, b1, b2) = if horizontal {
                (0.12, 0.50, 0.88, 0.50)
            } else {
                (0.50, 0.12, 0.50, 0.88)
            };
            line(canvas, x + w * a1, y + h * a2, x + w * b1, y + h * b2, bar);
            let (hx, hy) = (x + w * b1, y + h * b2);
            if horizontal {
                line(canvas, hx, hy, hx - w * 0.16, hy - h * 0.12, bar);
                line(canvas, hx, hy, hx - w * 0.16, hy + h * 0.12, bar);
                line(
                    canvas,
                    x + w * a1,
                    y + h * a2,
                    x + w * a1 + w * 0.16,
                    y + h * a2 - h * 0.12,
                    bar,
                );
                line(
                    canvas,
                    x + w * a1,
                    y + h * a2,
                    x + w * a1 + w * 0.16,
                    y + h * a2 + h * 0.12,
                    bar,
                );
            } else {
                line(canvas, hx, hy, hx - w * 0.12, hy - h * 0.16, bar);
                line(canvas, hx, hy, hx + w * 0.12, hy - h * 0.16, bar);
                line(
                    canvas,
                    x + w * a1,
                    y + h * a2,
                    x + w * a1 - w * 0.12,
                    y + h * a2 + h * 0.16,
                    bar,
                );
                line(
                    canvas,
                    x + w * a1,
                    y + h * a2,
                    x + w * a1 + w * 0.12,
                    y + h * a2 + h * 0.16,
                    bar,
                );
            }
        }
        8 | 9 => {
            let (dx, dy) = if id == 8 { (-1.0, 1.0) } else { (1.0, 1.0) };
            let (ax, ay) = if dx < 0.0 { (0.15, 0.85) } else { (0.85, 0.85) };
            let (bx, by) = if dx < 0.0 { (0.82, 0.18) } else { (0.18, 0.18) };
            line(canvas, x + w * ax, y + h * ay, x + w * bx, y + h * by, bar);
            line(
                canvas,
                x + w * bx,
                y + h * by,
                x + w * bx - w * 0.14 * dx,
                y + h * by,
                bar,
            );
            line(
                canvas,
                x + w * bx,
                y + h * by,
                x + w * bx,
                y + h * by - h * 0.14 * dy,
                bar,
            );
        }
        10 => {
            line(
                canvas,
                x + w * 0.50,
                y + h * 0.10,
                x + w * 0.50,
                y + h * 0.90,
                bar,
            );
            line(
                canvas,
                x + w * 0.10,
                y + h * 0.50,
                x + w * 0.90,
                y + h * 0.50,
                bar,
            );
            for (px, py, sx, sy) in [
                (0.50, 0.10, 0.0, -1.0),
                (0.50, 0.90, 0.0, 1.0),
                (0.10, 0.50, -1.0, 0.0),
                (0.90, 0.50, 1.0, 0.0),
            ] {
                line(
                    canvas,
                    x + w * px,
                    y + h * py,
                    x + w * (px - sx * 0.12 + sy * 0.10),
                    y + h * (py - sy * 0.12 + sx * 0.10),
                    bar,
                );
                line(
                    canvas,
                    x + w * px,
                    y + h * py,
                    x + w * (px - sx * 0.12 - sy * 0.10),
                    y + h * (py - sy * 0.12 - sx * 0.10),
                    bar,
                );
            }
        }
        11 | 15 => {
            canvas.stroke_rect(
                (x + w * 0.15) as i64,
                (y + h * 0.15) as i64,
                (x + w * 0.85) as i64,
                (y + h * 0.85) as i64,
                c,
                alpha,
                bar,
                &[],
                2.0,
                true,
            );
            line(
                canvas,
                x + w * 0.32,
                y + h * 0.32,
                x + w * 0.68,
                y + h * 0.68,
                bar,
            );
            line(
                canvas,
                x + w * 0.68,
                y + h * 0.32,
                x + w * 0.32,
                y + h * 0.68,
                bar,
            );
        }
        12 => {
            canvas.stroke_rect(
                (x + w * 0.18) as i64,
                (y + h * 0.18) as i64,
                (x + w * 0.82) as i64,
                (y + h * 0.82) as i64,
                c,
                alpha,
                bar,
                &[],
                4.0,
                true,
            );
            line(
                canvas,
                x + w * 0.46,
                y + h * 0.32,
                x + w * 0.62,
                y + h * 0.40,
                bar,
            );
            line(
                canvas,
                x + w * 0.62,
                y + h * 0.40,
                x + w * 0.50,
                y + h * 0.56,
                bar,
            );
            line(
                canvas,
                x + w * 0.50,
                y + h * 0.56,
                x + w * 0.50,
                y + h * 0.62,
                bar,
            );
            line(
                canvas,
                x + w * 0.50,
                y + h * 0.74,
                x + w * 0.50,
                y + h * 0.76,
                bar,
            );
        }
        13 => {
            canvas.stroke_rect(
                (x + w * 0.18) as i64,
                (y + h * 0.18) as i64,
                (x + w * 0.82) as i64,
                (y + h * 0.82) as i64,
                c,
                alpha,
                bar,
                &[],
                4.0,
                true,
            );
            line(
                canvas,
                x + w * 0.48,
                y + h * 0.28,
                x + w * 0.54,
                y + h * 0.28,
                bar * 2.0,
            );
            line(
                canvas,
                x + w * 0.51,
                y + h * 0.28,
                x + w * 0.51,
                y + h * 0.72,
                bar,
            );
            line(
                canvas,
                x + w * 0.40,
                y + h * 0.72,
                x + w * 0.62,
                y + h * 0.72,
                bar,
            );
        }
        14 => {
            line(
                canvas,
                x + w * 0.18,
                y + h * 0.52,
                x + w * 0.42,
                y + h * 0.76,
                bar * 1.4,
            );
            line(
                canvas,
                x + w * 0.42,
                y + h * 0.76,
                x + w * 0.84,
                y + h * 0.26,
                bar * 1.4,
            );
        }
        16 => {
            canvas.fill_rect(
                (x + w * 0.12) as i64,
                (y + h * 0.18) as i64,
                (x + w * 0.88) as i64,
                (y + h * 0.66) as i64,
                c,
                alpha,
                3.0,
                false,
            );
            line(
                canvas,
                x + w * 0.30,
                y + h * 0.66,
                x + w * 0.22,
                y + h * 0.86,
                bar,
            );
            line(
                canvas,
                x + w * 0.30,
                y + h * 0.66,
                x + w * 0.40,
                y + h * 0.82,
                bar,
            );
        }
        17 => {
            canvas.stroke_rect(
                (x + w * 0.14) as i64,
                (y + h * 0.14) as i64,
                (x + w * 0.86) as i64,
                (y + h * 0.86) as i64,
                c,
                alpha,
                bar,
                &[],
                6.0,
                true,
            );
            line(
                canvas,
                x + w * 0.34,
                y + h * 0.38,
                x + w * 0.36,
                y + h * 0.40,
                bar * 2.0,
            );
            line(
                canvas,
                x + w * 0.64,
                y + h * 0.38,
                x + w * 0.66,
                y + h * 0.40,
                bar * 2.0,
            );
            line(
                canvas,
                x + w * 0.34,
                y + h * 0.64,
                x + w * 0.50,
                y + h * 0.72,
                bar,
            );
            line(
                canvas,
                x + w * 0.50,
                y + h * 0.72,
                x + w * 0.66,
                y + h * 0.64,
                bar,
            );
        }
        _ => {}
    }
}

/// Render a magnifier lens. `style_index` low nibble selects the zoom
/// step (2.0 + 0.5 * n, capped at 4x); bit 0x10 selects an oval lens.
fn paint_magnifier(canvas: &mut Canvas, o: &DrawObject, alpha: f32) {
    let Geom::Box {
        l, t, r, b, oval, ..
    } = &o.geom
    else {
        return;
    };
    let (li, ti, ri, bi) = (*l as i64, *t as i64, *r as i64, *b as i64);
    if ri <= li || bi <= ti {
        return;
    }
    let zoom = (2.0 + (o.style.style_index & 0x0F) as f32 * 0.5).min(4.0);
    let cx = (li + ri) as f32 / 2.0;
    let cy = (ti + bi) as f32 / 2.0;
    let sw = (ri - li) as f32 / zoom;
    let sh = (bi - ti) as f32 / zoom;
    let src = canvas.data.clone();
    let (cw, ch) = (canvas.width, canvas.height);
    canvas.blit_region(
        li,
        ti,
        ri,
        bi,
        &src,
        cw,
        ch,
        cx - sw / 2.0,
        cy - sh / 2.0,
        cx + sw / 2.0,
        cy + sh / 2.0,
        alpha,
    );
    let ring = [
        o.style.pen_color.r(),
        o.style.pen_color.g(),
        o.style.pen_color.b(),
        o.style.pen_color.a(),
    ];
    canvas.stroke_rect(
        li,
        ti,
        ri,
        bi,
        ring,
        alpha,
        o.style.effective_width().max(2.0),
        &[],
        8.0,
        *oval,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::model::{Style, TextSpec};

    fn rect_obj(l: f32, t: f32, r: f32, b: f32) -> DrawObject {
        DrawObject {
            id: 1,
            kind: Kind::Rect,
            geom: Geom::Box {
                l,
                t,
                r,
                b,
                round: 0.0,
                oval: false,
            },
            style: Style::default(),
            text: TextSpec::default(),
            number: 1,
            badge: crate::editor::model::BadgeSpec::default(),
            picture: None,
        }
    }

    #[test]
    fn conversion_roundtrip_with_nonzero_canvas_origin() {
        // Issue #10: a non-zero canvas offset (window not at origin, or a
        // fitted image centred in the view) must round-trip through
        // to_screen/to_image within 0.01 pt.
        let mut b = Board::new();
        b.zoom = 100.0;
        b.scroll = Vec2::ZERO;
        b.set_canvas_layout(egui::pos2(12.5, 8.25), 1.0);
        for img in [
            egui::pos2(0.0, 0.0),
            egui::pos2(37.0, 59.0),
            egui::pos2(200.0, 140.0),
        ] {
            let screen = b.to_screen(img);
            let back = b.to_image(screen);
            assert!(
                (back.x - img.x).abs() <= 0.01 && (back.y - img.y).abs() <= 0.01,
                "image {img:?} -> screen {screen:?} -> image {back:?}"
            );
        }
    }

    #[test]
    fn conversion_roundtrip_across_dpi_scales() {
        for &ppp in &[1.0_f32, 1.25, 1.5] {
            let mut b = Board::new();
            b.zoom = 100.0;
            b.scroll = egui::vec2(4.0, 6.0);
            b.set_canvas_layout(egui::pos2(12.5, 8.25), ppp);
            let img = egui::pos2(80.0, 120.0);
            let back = b.to_image(b.to_screen(img));
            assert!(
                (back.x - img.x).abs() <= 0.01 && (back.y - img.y).abs() <= 0.01,
                "ppp {ppp}: {img:?} -> {back:?}"
            );
        }
    }

    #[test]
    fn conversion_roundtrip_at_nonunit_zoom() {
        for &zoom in &[75.0_f32, 150.0] {
            let mut b = Board::new();
            b.zoom = zoom;
            b.scroll = egui::vec2(10.0, -4.0);
            b.set_canvas_layout(egui::pos2(20.0, 12.0), 1.25);
            let img = egui::pos2(64.0, 96.0);
            let back = b.to_image(b.to_screen(img));
            assert!(
                (back.x - img.x).abs() <= 0.01 && (back.y - img.y).abs() <= 0.01,
                "zoom {zoom}: {img:?} -> {back:?}"
            );
        }
    }

    #[test]
    fn hit_and_paint_share_one_canvas_origin() {
        // The shared layout helper is the single source for both the paint
        // rect and the hit origin. The recorded origin must equal the
        // helper's offset, and the image's top-left local point must map
        // back to image pixel (0,0).
        let rect = Rect::from_min_size(egui::pos2(61.0, 0.0), egui::vec2(900.0, 479.0));
        let image_size = egui::vec2(600.0, 300.0);
        let (off, img_rect) = Board::image_layout(image_size, 100.0, rect.size(), Vec2::ZERO);
        let mut b = Board::new();
        b.set_canvas_layout(off.to_pos2(), 1.0);

        let local_tl = off.to_pos2();
        let hit = b.to_image(local_tl);
        assert!(
            hit.x.abs() <= 0.01 && hit.y.abs() <= 0.01,
            "top-left maps to image origin: {hit:?}"
        );
        assert_eq!(img_rect.min, off.to_pos2());
    }

    #[test]
    fn centered_image_hit_maps_to_image_origin() {
        // Behavioral green counterpart of the base-baseline red (issue #10):
        // image smaller than the viewport, centered with a non-zero off.
        // The pointer on the image's top-left (canvas-local) must map to image
        // pixel (0, 0). On base 637a7f8 this returned the raw center offset
        // ([140.0, 110.0] instead of [0.0, 0.0]).
        let view = Vec2::new(400.0, 300.0);
        let image_size = Vec2::new(120.0, 80.0);
        let (off, _) = Board::image_layout(image_size, 100.0, view, Vec2::ZERO);
        let mut b = Board::new();
        b.set_canvas_layout(off.to_pos2(), 1.0);
        let got = b.to_image(off.to_pos2());
        let expected = Pos2::ZERO;
        assert!(
            (got.x - expected.x).abs() < 0.01 && (got.y - expected.y).abs() < 0.01,
            "centered image top-left should map to image origin, got {got:?}, expected {expected:?}"
        );
    }

    #[test]
    fn paint_and_hit_use_one_absolute_rect() {
        // The host paints texture, 1px border, selection outline and hit-tests
        // from one absolute rect: absolute = canvas_rect.min + helper off
        // (host.rs draw_canvas). The Painter takes absolute screen points
        // (egui-0.38.0/src/painter.rs:17, :212); Ui::new_child only clones
        // the parent Painter without a local translate (ui.rs:241).
        let rect = Rect::from_min_size(egui::pos2(61.0, 0.0), egui::vec2(900.0, 479.0));
        let image_size = egui::vec2(600.0, 300.0);
        let (off, img_rel) = Board::image_layout(image_size, 100.0, rect.size(), Vec2::ZERO);

        // Paint-side absolute rect, exactly as the host translates the helper's
        // relative rect before handing it to the Painter.
        let img_abs = Rect::from_min_size(rect.min + off, img_rel.size());
        assert_eq!(img_abs.min, rect.min + off);

        // Hit-side: the recorded Board origin is the helper's relative off.
        let mut b = Board::new();
        b.set_canvas_layout(off.to_pos2(), 1.0);
        // Screen point at the absolute image top-left -> local -> image px.
        let local = img_abs.min - rect.min;
        let hit = b.to_image(local.to_pos2());
        assert!(
            hit.x.abs() <= 0.01 && hit.y.abs() <= 0.01,
            "absolute top-left must round-trip to image origin: {hit:?}"
        );
        // Selection outline derives the same `rect.min + off` basis.
        let sel_abs_min = rect.min + off;
        assert_eq!(sel_abs_min, img_abs.min);
    }

    #[test]
    fn overlay_image_rect_matches_layout_formula() {
        // Issue #10: the selection outline, canvas selection and rubber band
        // must all map image px → absolute screen through one transform.
        // Absolute = img_rect.min + (r - scroll) * zoom/100, where img_rect is
        // the shared layout rect. Check the Cartesian product of zoom, scroll
        // and pixels-per-point, plus the to_screen/to_image round trip.
        let zooms = [50.0_f32, 100.0, 250.0];
        let scrolls = [Vec2::ZERO, Vec2::new(37.0, 53.0)];
        let ppps = [1.0_f32, 1.25];
        let image_size = Vec2::new(640.0, 480.0);
        let view = Vec2::new(900.0, 600.0);
        let rect_min = Pos2::new(61.0, 12.0);
        let r = Rect::from_min_size(Pos2::new(40.0, 30.0), Vec2::new(120.0, 90.0));

        for &zoom in &zooms {
            for &scroll in &scrolls {
                for &ppp in &ppps {
                    let (off, img_rel) = Board::image_layout(image_size, zoom, view, scroll);
                    let mut b = Board::new();
                    b.zoom = zoom;
                    b.scroll = scroll;
                    b.set_canvas_layout(off.to_pos2(), ppp);

                    let z = zoom / 100.0;
                    let off_min = Vec2::new((r.min.x - scroll.x) * z, (r.min.y - scroll.y) * z);
                    let off_max = Vec2::new((r.max.x - scroll.x) * z, (r.max.y - scroll.y) * z);
                    let expected_min = img_rel.min + off_min;
                    let expected_max = img_rel.min + off_max;
                    let got_local = b.to_screen_rect(r);
                    assert!(
                        (got_local.min - expected_min).length() <= 0.01
                            && (got_local.max - expected_max).length() <= 0.01,
                        "zoom={zoom} scroll={scroll:?} ppp={ppp}: local {got_local:?} vs {expected_min:?}..{expected_max:?}"
                    );

                    let got_abs = b.image_rect_to_screen(rect_min, r);
                    let exp_abs_min = rect_min + expected_min.to_vec2();
                    let exp_abs_max = rect_min + expected_max.to_vec2();
                    assert!(
                        (got_abs.min - exp_abs_min).length() <= 0.01
                            && (got_abs.max - exp_abs_max).length() <= 0.01,
                        "zoom={zoom} scroll={scroll:?} ppp={ppp}: abs {got_abs:?} vs {exp_abs_min:?}..{exp_abs_max:?}"
                    );

                    // Round trip: to_screen(to_image(p)) == p for the corners.
                    for p in [r.min, r.max, Pos2::new(0.0, 0.0)] {
                        let back = b.to_image(b.to_screen(p));
                        assert!(
                            back.distance(p) <= 0.01,
                            "zoom={zoom} scroll={scroll:?} ppp={ppp}: {p:?} -> {back:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn rubber_band_lifts_local_start_to_absolute() {
        // Issue #10: the rubber band mixes a canvas-local start (`rubber_from`)
        // with an egui absolute `to`. The host lifts the local start onto the
        // same `rect.min` absolute basis as the image rect and selection
        // outline. Verify the lifted absolute point agrees with the Board's
        // local ↔ image round trip.
        let rect_min = egui::pos2(61.0, 12.0);
        let image_size = egui::vec2(600.0, 300.0);
        let view = egui::vec2(900.0, 479.0);
        let (off, _) = Board::image_layout(image_size, 100.0, view, Vec2::ZERO);
        let mut b = Board::new();
        b.zoom = 100.0;
        b.scroll = Vec2::ZERO;
        b.set_canvas_layout(off.to_pos2(), 1.0);

        let from_local = egui::pos2(140.0, 90.0);
        // Host: band.min = rect.min + from (local lifted to absolute).
        let band_min = rect_min + from_local.to_vec2();
        // Board round trip: local -> image px -> local returns the same point.
        let img = b.to_image(from_local);
        let back = b.to_image(b.to_screen(img));
        assert!(
            back.distance(img) <= 0.01,
            "round trip: {back:?} vs {img:?}"
        );
        // The image-px point re-mapped to absolute lands on the lifted band min.
        let abs_from = b.image_point_to_screen(rect_min, img);
        assert!(
            (abs_from - band_min).length() <= 0.01,
            "abs {abs_from:?} vs {band_min:?}"
        );
    }

    #[test]
    fn text_tool_up_stays_in_text_editing() {
        // The Creating branch of on_pointer_up used to clear the state
        // unconditionally, wiping the TextEditing flag begin_text_edit had
        // just set; the host's Enter then treated the page as finished.
        let mut b = Board::new();
        b.tool = Tool::Text;
        b.on_pointer_down(egui::pos2(10.0, 10.0), false);
        b.on_pointer_drag(egui::pos2(60.0, 40.0));
        b.on_pointer_up(egui::pos2(60.0, 40.0));
        assert_eq!(b.state, State::TextEditing);
        assert!(b.text_edit.is_some());
        b.commit_text_edit();
        assert_eq!(b.state, State::Idle);
        assert!(b.text_edit.is_none());
    }

    #[test]
    fn click_under_threshold_does_not_create() {
        let mut b = Board::new();
        b.tool = Tool::Rectangle1;
        b.on_pointer_down(egui::pos2(10.0, 10.0), false);
        b.on_pointer_drag(egui::pos2(11.0, 11.0)); // 1.4 px < 3 px
        b.on_pointer_up(egui::pos2(11.0, 11.0));
        assert!(
            b.objects.is_empty(),
            "a sub-threshold drag must not leave an object"
        );
        assert!(b.undo.is_empty(), "and must not leave an undo entry");
    }

    #[test]
    fn drag_over_threshold_creates_and_selects() {
        let mut b = Board::new();
        b.tool = Tool::Rectangle1;
        b.on_pointer_down(egui::pos2(10.0, 10.0), false);
        b.on_pointer_drag(egui::pos2(60.0, 40.0));
        b.on_pointer_up(egui::pos2(60.0, 40.0));
        assert_eq!(b.objects.len(), 1);
        assert_eq!(b.selected, vec![0]);
        let r = b.objects[0].geom.bounding();
        assert!(r.width() > 40.0 && r.height() > 25.0);
    }

    #[test]
    fn escape_discards_an_in_flight_create() {
        let mut b = Board::new();
        b.tool = Tool::Ellipse1;
        b.on_pointer_down(egui::pos2(5.0, 5.0), false);
        b.on_pointer_drag(egui::pos2(50.0, 50.0));
        assert!(b.on_escape());
        assert!(b.objects.is_empty());
        assert!(b.undo.is_empty());
        assert_eq!(b.state, State::Idle);
    }

    #[test]
    fn escape_on_idle_returns_false_so_caller_can_close() {
        let mut b = Board::new();
        assert!(!b.on_escape());
    }

    #[test]
    fn ctrl_click_extends_selection() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
        b.objects.push(rect_obj(50.0, 50.0, 60.0, 60.0));
        b.select_at(egui::pos2(5.0, 5.0), false);
        assert_eq!(b.selected, vec![0]);
        b.select_at(egui::pos2(55.0, 55.0), true);
        assert_eq!(b.selected, vec![0, 1]);
        // Toggling the same object removes it.
        b.select_at(egui::pos2(5.0, 5.0), true);
        assert_eq!(b.selected, vec![1]);
    }

    #[test]
    fn plain_click_replaces_selection() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
        b.objects.push(rect_obj(50.0, 50.0, 60.0, 60.0));
        b.selected = vec![0, 1];
        b.select_at(egui::pos2(55.0, 55.0), false);
        assert_eq!(b.selected, vec![1]);
    }

    #[test]
    fn click_inside_object_selects_without_geometry_change() {
        // Issue #12: a plain click inside an existing object must select it,
        // leave its bbox untouched, and must not push an undo checkpoint
        // (selection alone is not an undoable geometry edit).
        let mut b = Board::new();
        b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
        let before = b.objects[0].geom.bounding();
        b.on_pointer_down(egui::pos2(30.0, 25.0), false);
        assert_eq!(b.selected, vec![0], "click inside an object must select it");
        b.on_pointer_up(egui::pos2(30.0, 25.0));
        assert_eq!(b.objects[0].geom.bounding(), before);
        assert!(
            b.undo.is_empty(),
            "a pure click must not leave an undo entry"
        );
    }

    #[test]
    fn sub_threshold_drag_on_object_does_not_move_or_commit() {
        // Issue #12: below the drag threshold the gesture is a click; the
        // object must stay put and no undo checkpoint may be recorded.
        let mut b = Board::new();
        b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
        b.on_pointer_down(egui::pos2(30.0, 25.0), false);
        b.on_pointer_drag(egui::pos2(31.0, 26.0)); // ~1.4 pt < 3 pt
        let r = b.objects[0].geom.bounding();
        assert_eq!(r, rect_obj(10.0, 10.0, 60.0, 40.0).geom.bounding());
        b.on_pointer_up(egui::pos2(31.0, 26.0));
        assert!(b.undo.is_empty());
    }

    #[test]
    fn drag_object_translates_then_undo_restores() {
        // Issue #12: dragging the interior moves the object by the drag
        // delta; one undo step restores the original bbox.
        let mut b = Board::new();
        b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
        b.on_pointer_down(egui::pos2(30.0, 25.0), false);
        b.on_pointer_drag(egui::pos2(80.0, 55.0)); // +50, +30
        let r = b.objects[0].geom.bounding();
        assert!((r.min.x - 60.0).abs() < 0.01, "min.x {}", r.min.x);
        assert!((r.min.y - 40.0).abs() < 0.01, "min.y {}", r.min.y);
        assert!((r.max.x - 110.0).abs() < 0.01, "max.x {}", r.max.x);
        assert!((r.max.y - 70.0).abs() < 0.01, "max.y {}", r.max.y);
        b.on_pointer_up(egui::pos2(80.0, 55.0));
        b.undo_step();
        let r = b.objects[0].geom.bounding();
        assert!((r.min.x - 10.0).abs() < 0.01, "undo min.x {}", r.min.x);
        assert!((r.max.x - 60.0).abs() < 0.01, "undo max.x {}", r.max.x);
        assert!((r.min.y - 10.0).abs() < 0.01, "undo min.y {}", r.min.y);
        assert!((r.max.y - 40.0).abs() < 0.01, "undo max.y {}", r.max.y);
    }

    #[test]
    fn drag_bottom_right_handle_resizes_then_undo_restores() {
        // Issue #12: the bottom-right handle (id 4) resizes the bbox; one
        // undo step restores it.
        let mut b = Board::new();
        b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
        b.selected = vec![0];
        // Press a couple of pt inside the bottom-right handle at (60, 40).
        b.on_pointer_down(egui::pos2(61.0, 41.0), false);
        assert_eq!(b.state, State::Resizing);
        b.on_pointer_drag(egui::pos2(80.0, 55.0));
        let r = b.objects[0].geom.bounding();
        assert!((r.max.x - 79.0).abs() < 0.01, "max.x {}", r.max.x);
        assert!((r.max.y - 54.0).abs() < 0.01, "max.y {}", r.max.y);
        b.on_pointer_up(egui::pos2(80.0, 55.0));
        b.undo_step();
        let r = b.objects[0].geom.bounding();
        assert!((r.max.x - 60.0).abs() < 0.01, "undo max.x {}", r.max.x);
        assert!((r.max.y - 40.0).abs() < 0.01, "undo max.y {}", r.max.y);
    }

    #[test]
    fn handle_hit_tolerance_covers_the_visual_handle_box() {
        // The host draws a 7x7 pt box centred on each handle; the hit region
        // must cover that box, so a press at the box edge still hits.
        let mut b = Board::new();
        b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
        b.selected = vec![0];
        // Bottom-right handle centre (60, 40); 3.5 pt out along the diagonal.
        let edge = egui::pos2(60.0 + 2.47, 40.0 + 2.47);
        b.on_pointer_down(edge, false);
        assert_eq!(
            b.state,
            State::Resizing,
            "press at the drawn box edge must still grab the handle"
        );
    }

    #[test]
    fn blank_click_clears_selection_and_enters_rubber_band() {
        // Issue #12: pressing empty canvas clears the object selection and
        // starts a rubber band; a release without drag keeps it cleared.
        let mut b = Board::new();
        b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
        b.selected = vec![0];
        b.on_pointer_down(egui::pos2(200.0, 200.0), false);
        assert_eq!(b.state, State::RubberBand);
        assert!(b.selected.is_empty(), "blank press must clear selection");
        b.on_pointer_up(egui::pos2(200.0, 200.0));
        assert!(b.selected.is_empty());
    }

    #[test]
    fn hit_test_follows_shared_layout_at_zoom_and_ppp() {
        // Issue #12 / #10: hit-testing and painting share one origin; at
        // zoom 150 % and ppp 1.25 the reported hit must not drift.
        let mut b = Board::new();
        b.zoom = 150.0;
        b.scroll = Vec2::ZERO;
        b.set_canvas_layout(egui::pos2(40.0, 30.0), 1.25);
        b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
        // Object centre in image px is (35, 25); screen position under the
        // recorded origin and 1.5 scale.
        let screen = egui::pos2(40.0 + 35.0 * 1.5, 30.0 + 25.0 * 1.5);
        b.on_pointer_down(screen, false);
        assert_eq!(b.selected, vec![0], "hit must not drift under zoom/ppp");
        b.on_pointer_up(screen);
    }

    #[test]
    fn click_blank_click_reselects_the_same_object() {
        // Issue #12: select → click blank to deselect → click the same object
        // again must re-select it. Every press ends in a clean Idle state; a
        // residual Dragging/RubberBand would make the next press a no-op.
        let mut b = Board::new();
        b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));

        // First click selects.
        b.on_pointer_down(egui::pos2(30.0, 25.0), false);
        assert_eq!(b.selected, vec![0]);
        assert!(b.is_pointer_held());
        b.on_pointer_up(egui::pos2(30.0, 25.0));
        assert_eq!(b.state, State::Idle);
        assert!(!b.is_pointer_held());

        // Blank click clears the selection.
        b.on_pointer_down(egui::pos2(200.0, 200.0), false);
        assert!(b.selected.is_empty());
        b.on_pointer_up(egui::pos2(200.0, 200.0));
        assert_eq!(b.state, State::Idle);
        assert!(!b.is_pointer_held());

        // Re-click the same object selects it again.
        b.on_pointer_down(egui::pos2(30.0, 25.0), false);
        assert_eq!(b.selected, vec![0]);
        b.on_pointer_up(egui::pos2(30.0, 25.0));
        assert_eq!(b.selected, vec![0]);
        assert_eq!(b.state, State::Idle);
    }

    #[test]
    fn plain_click_leaves_no_drag_state_or_undo_entry() {
        // Issue #12: a press-and-release without movement must settle back to
        // Idle, keep the geometry untouched, and record no undo checkpoint.
        let mut b = Board::new();
        b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
        let before = b.objects[0].geom.bounding();
        b.on_pointer_down(egui::pos2(30.0, 25.0), false);
        assert!(b.is_pointer_held());
        b.on_pointer_up(egui::pos2(30.0, 25.0));
        assert_eq!(b.state, State::Idle);
        assert!(!b.is_pointer_held());
        assert_eq!(b.objects[0].geom.bounding(), before);
        assert!(b.undo.is_empty());
    }

    #[test]
    fn all_eight_handles_resize_their_expected_edges() {
        // Issue #12: each of the eight handles grabs the edge it is drawn on;
        // a corner moves both axes, an edge midpoint one axis only. The
        // handle hit is checked before the object body, which is checked
        // before the rubber band.
        use crate::editor::model::HANDLES;
        // (moved min.x, moved max.x, moved min.y, moved max.y) per handle id.
        let expected: [(bool, bool, bool, bool); 8] = [
            (true, false, true, false),  // 0 top-left
            (false, false, true, false), // 1 top
            (false, true, true, false),  // 2 top-right
            (false, true, false, false), // 3 right
            (false, true, false, true),  // 4 bottom-right
            (false, false, false, true), // 5 bottom
            (true, false, false, true),  // 6 bottom-left
            (true, false, false, false), // 7 left
        ];
        let dx = 10.0;
        let dy = 8.0;
        for (id, &(ml, mr, mt, mb)) in expected.iter().enumerate() {
            let mut b = Board::new();
            b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
            b.selected = vec![0];
            let r = b.selection_rect().unwrap();
            let (fx, fy) = HANDLES[id];
            let center = egui::pos2(r.min.x + fx * r.width(), r.min.y + fy * r.height());
            b.on_pointer_down(center, false);
            assert_eq!(b.state, State::Resizing, "handle {id} must grab on press");
            let drag = egui::pos2(center.x + dx, center.y + dy);
            b.on_pointer_drag(drag);
            let after = b.objects[0].geom.bounding();
            let before = rect_obj(10.0, 10.0, 60.0, 40.0).geom.bounding();
            let approx = |a: f32, e: f32| (a - e).abs() < 0.01;
            assert!(
                approx(after.min.x, before.min.x + if ml { dx } else { 0.0 }),
                "handle {id} min.x: {after:?}"
            );
            assert!(
                approx(after.max.x, before.max.x + if mr { dx } else { 0.0 }),
                "handle {id} max.x: {after:?}"
            );
            assert!(
                approx(after.min.y, before.min.y + if mt { dy } else { 0.0 }),
                "handle {id} min.y: {after:?}"
            );
            assert!(
                approx(after.max.y, before.max.y + if mb { dy } else { 0.0 }),
                "handle {id} max.y: {after:?}"
            );
            b.on_pointer_up(drag);
            assert_eq!(b.state, State::Idle, "handle {id} release must settle Idle");
        }
    }

    #[test]
    fn rubber_band_selects_what_it_covers() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
        b.objects.push(rect_obj(500.0, 500.0, 510.0, 510.0));
        b.on_pointer_down(egui::pos2(0.0, 0.0), false);
        b.on_pointer_drag(egui::pos2(30.0, 30.0));
        b.on_pointer_up(egui::pos2(30.0, 30.0));
        assert_eq!(b.selected, vec![0]);
    }

    #[test]
    fn resize_delta_is_zoom_corrected() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 100.0, 100.0));
        b.selected = vec![0];
        b.zoom = 200.0;
        // 20 screen px at 200 % is 10 image px.
        b.resize_selection(3, egui::vec2(20.0, 0.0));
        let r = b.objects[0].geom.bounding();
        assert!((r.width() - 110.0).abs() < 0.01, "width {}", r.width());
    }

    #[test]
    fn arrow_moves_selection_and_escapes_shift_resize() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
        b.selected = vec![0];
        b.on_nav_key(
            egui::Key::ArrowRight,
            false,
            false,
            egui::vec2(100.0, 100.0),
        );
        let r = b.objects[0].geom.bounding();
        assert!((r.min.x - 1.0).abs() < 0.01);
        b.on_nav_key(egui::Key::ArrowDown, true, false, egui::vec2(100.0, 100.0));
        let r = b.objects[0].geom.bounding();
        assert!(
            (r.height() - 11.0).abs() < 0.01,
            "shift+arrow should resize, got {}",
            r.height()
        );
    }

    #[test]
    fn ctrl_arrow_nudges_10px_and_undo_checkpoints() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
        b.selected = vec![0];

        // Ctrl+Right moves 10 image px (independent of zoom).
        b.zoom = 200.0;
        b.on_nav_key(egui::Key::ArrowRight, false, true, egui::vec2(100.0, 100.0));
        let r = b.objects[0].geom.bounding();
        assert!(
            (r.min.x - 10.0).abs() < 0.01 && (r.max.x - 20.0).abs() < 0.01,
            "ctrl+right: {:?}",
            r
        );

        // Ctrl+Down moves another 10 image px.
        b.on_nav_key(egui::Key::ArrowDown, false, true, egui::vec2(100.0, 100.0));
        let r = b.objects[0].geom.bounding();
        assert!(
            (r.min.y - 10.0).abs() < 0.01 && (r.max.y - 20.0).abs() < 0.01,
            "ctrl+down: {:?}",
            r
        );

        // One undo checkpoint per keypress: undo once reverts only the down move.
        b.undo_step();
        let r = b.objects[0].geom.bounding();
        assert!((r.min.x - 10.0).abs() < 0.01, "x after undo: {:?}", r);
        assert!((r.min.y - 0.0).abs() < 0.01, "y after undo: {:?}", r);

        // Undo again returns to the original bbox.
        b.undo_step();
        let r = b.objects[0].geom.bounding();
        assert!(
            (r.min.x - 0.0).abs() < 0.01 && (r.min.y - 0.0).abs() < 0.01,
            "original: {:?}",
            r
        );

        // Ctrl+Left and Ctrl+Up also cover 10 image px from the original bbox.
        b.on_nav_key(egui::Key::ArrowLeft, false, true, egui::vec2(100.0, 100.0));
        let r = b.objects[0].geom.bounding();
        assert!((r.min.x + 10.0).abs() < 0.01, "ctrl+left: {:?}", r);
        b.on_nav_key(egui::Key::ArrowUp, false, true, egui::vec2(100.0, 100.0));
        let r = b.objects[0].geom.bounding();
        assert!((r.min.y + 10.0).abs() < 0.01, "ctrl+up: {:?}", r);
    }

    #[test]
    fn arrow_without_selection_scrolls() {
        let mut b = Board::new();
        b.on_nav_key(egui::Key::ArrowDown, false, false, egui::vec2(100.0, 100.0));
        assert_eq!(b.scroll.y, 1.0);
        // A page is a viewport height in image px: 100 widget px at 100 %.
        b.on_nav_key(egui::Key::PageDown, false, false, egui::vec2(100.0, 100.0));
        assert_eq!(b.scroll.y, 101.0);
        b.on_nav_key(egui::Key::Home, false, false, egui::vec2(100.0, 100.0));
        assert_eq!(b.scroll, egui::vec2(0.0, 0.0));
    }

    #[test]
    fn undo_redo_round_trips_objects() {
        let mut b = Board::new();
        b.tool = Tool::Rectangle1;
        b.on_pointer_down(egui::pos2(0.0, 0.0), false);
        b.on_pointer_drag(egui::pos2(20.0, 20.0));
        b.on_pointer_up(egui::pos2(20.0, 20.0));
        assert_eq!(b.objects.len(), 1);
        b.undo_step();
        assert!(b.objects.is_empty());
        assert!(b.can_redo());
        b.redo_step();
        assert_eq!(b.objects.len(), 1);
    }

    #[test]
    fn shadow_blur_softens_the_edge() {
        let mut b = Board::new();
        b.objects.push(rect_obj(6.0, 6.0, 14.0, 14.0));
        b.objects[0].style.shadow.on = true;
        b.objects[0].style.shadow.blur = 6.0;
        b.objects[0].style.shadow.opacity = 100;
        b.objects[0].style.fill = Some(egui::Color32::WHITE);
        let base = vec![255u8; 20 * 20 * 4];
        let Some(font) = raster::default_font() else {
            return;
        };
        let flat = b.flatten(&base, 20, 20, &font);
        // A blurred shadow must reach outside the hard 6..14 box while the
        // inner pixel stays the object's own colour (transparent).
        let outside = (18 * 20 + 18) * 4;
        assert_ne!(&flat[outside..outside + 3], &[255, 255, 255]);
        let inside = (10 * 20 + 10) * 4;
        assert_eq!(
            &flat[inside..inside + 3],
            &[255, 255, 255],
            "shadow must stay behind the object"
        );
    }

    #[test]
    fn marker_tool_creates_a_translucent_highlighter_block() {
        let mut b = Board::new();
        b.tool = Tool::Marker;
        b.set_template(Tool::Marker, &{
            let mut s = Style::default();
            s.fill = Some(egui::Color32::YELLOW);
            s.transparency = 50;
            s
        });
        b.on_pointer_down(egui::pos2(2.0, 2.0), false);
        b.on_pointer_drag(egui::pos2(18.0, 18.0));
        b.on_pointer_up(egui::pos2(18.0, 18.0));
        assert_eq!(b.objects.len(), 1);
        assert_eq!(b.objects[0].kind, Kind::Highlighter);
        let base = vec![255u8; 20 * 20 * 4];
        let Some(font) = raster::default_font() else {
            return;
        };
        let flat = b.flatten(&base, 20, 20, &font);
        let i = (10 * 20 + 10) * 4;
        assert!(flat[i + 2] < 255, "yellow must reduce the blue channel");
        assert_ne!(&flat[i..i + 3], &[255, 255, 255]);
    }

    #[test]
    fn line_marker_tool_creates_a_stroke() {
        let mut b = Board::new();
        b.tool = Tool::LMarker;
        b.set_template(Tool::LMarker, &{
            let mut s = Style::default();
            s.pen_color = egui::Color32::BLUE;
            s.pen_width = 6.0;
            s
        });
        b.on_pointer_down(egui::pos2(2.0, 10.0), false);
        b.on_pointer_drag(egui::pos2(18.0, 10.0));
        b.on_pointer_up(egui::pos2(18.0, 10.0));
        assert_eq!(b.objects.len(), 1);
        assert_eq!(b.objects[0].kind, Kind::LineMarker);
    }

    #[test]
    fn bracket_and_magnifier_create_objects() {
        for tool in [Tool::Bracket, Tool::Magnifier] {
            let mut b = Board::new();
            b.tool = tool;
            b.on_pointer_down(egui::pos2(2.0, 2.0), false);
            b.on_pointer_drag(egui::pos2(30.0, 30.0));
            b.on_pointer_up(egui::pos2(30.0, 30.0));
            assert_eq!(b.objects.len(), 1, "{tool:?} did not create");
            assert!(tool.implemented());
        }
    }

    #[test]
    fn cursor_sheet_is_the_dfm_resource() {
        let sheet = crate::editor::raster::cursor_sheet().expect("RCMOUSECURSORS decodes");
        assert_eq!(sheet.width(), 981);
        assert_eq!(sheet.height(), 116);
    }

    #[test]
    fn emoji_and_cursor_insert_at_the_requested_centre() {
        let mut b = Board::new();
        b.insert_emoji('🎯', 50.0, 40.0);
        b.insert_cursor(1, 80.0, 60.0);
        assert_eq!(b.objects.len(), 2);
        assert_eq!(b.objects[0].kind, Kind::Emoji);
        assert_eq!(b.objects[1].kind, Kind::Cursor);
        assert_eq!(
            b.objects[0].geom.bounding().center(),
            egui::pos2(50.0, 40.0)
        );
        assert_eq!(
            b.objects[1].geom.bounding().center(),
            egui::pos2(80.0, 60.0)
        );
    }

    #[test]
    fn flatten_produces_the_same_bytes_as_paint() {
        let mut b = Board::new();
        b.objects.push(rect_obj(2.0, 2.0, 8.0, 8.0));
        b.objects[0].style.fill = Some(egui::Color32::from_rgb(255, 0, 0));
        let base = vec![0u8; 20 * 20 * 4];
        let Some(font) = raster::default_font() else {
            return;
        };
        let flat = b.flatten(&base, 20, 20, &font);
        let mut canvas = Canvas::from_rgba(20, 20, base);
        b.paint(&mut canvas, &font);
        assert_eq!(
            flat, canvas.data,
            "flatten and paint must agree byte for byte"
        );
        // The fill landed.
        let i = (5 * 20 + 5) * 4;
        assert_eq!(&flat[i..i + 3], &[255, 0, 0]);
    }

    #[test]
    fn number_badge_flattens_visible_pixels() {
        let mut b = Board::new();
        b.objects.push(DrawObject::new(
            1,
            Kind::Number,
            Geom::Box {
                l: 2.0,
                t: 2.0,
                r: 18.0,
                b: 18.0,
                round: 0.0,
                oval: false,
            },
        ));
        let base = vec![255u8; 40 * 40 * 4];
        let Some(font) = raster::default_font() else {
            return;
        };
        let flat = b.flatten(&base, 40, 40, &font);
        let changed = flat
            .chunks_exact(4)
            .zip(base.chunks_exact(4))
            .filter(|(a, c)| a != c)
            .count();
        assert!(changed > 20, "number badge painted only {changed} px");
    }

    #[test]
    fn tool_labels_and_tooltips_are_unique_and_nonempty() {
        // Issue #2 (4-level #3): the two same-named Rectangle/Ellipse
        // tools used to share one label. The e2e harness and users rely on
        // labels being distinguishable, and every tool must have a
        // hover tooltip.
        let mut labels: Vec<&'static str> = Tool::ALL.iter().map(|t| t.label()).collect();
        let before = labels.len();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), before, "every Tool::ALL label must be unique");
        for t in Tool::ALL {
            assert!(
                !t.tooltip().is_empty(),
                "tool {} needs a tooltip",
                t.label()
            );
        }
        // The e2e scripts match the `[draw] btn Rectangle ` prefix; the
        // outline tool keeps that exact label, the filled one is distinct.
        assert_eq!(Tool::Rectangle1.label(), "Rectangle");
        assert_eq!(Tool::Rectangle2.label(), "Filled Rectangle");
    }

    #[test]
    fn tool_labels_match_created_kind() {
        // Issue #6 (R1): the Polyline/PLine labels both said "Polyline",
        // even though Polyline drags out a two-point Polygon and PLine
        // drags out a two-point Arrow. A label / short name / tooltip must
        // name the kind the tool actually creates, in both languages, and
        // must not swap their object words.
        use crate::i18n::{self, Lang};

        // label uniqueness / non-empty
        for t in Tool::ALL {
            assert!(!t.label().is_empty(), "tool {t:?} has an empty label");
        }
        let mut labels: Vec<&'static str> = Tool::ALL.iter().map(|t| t.label()).collect();
        let before = labels.len();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(
            labels.len(),
            before,
            "every Tool::ALL label must stay unique"
        );

        // Wrong-shape nouns that must never appear next to a tool creating a
        // different kind (checked for both EN and ZH text).
        fn forbidden(kind: Kind) -> &'static [&'static str] {
            match kind {
                Kind::Arrow | Kind::Line => &["polyline", "折线", "polygon", "多边形"],
                Kind::Rect => &["polyline", "折线", "ellipse", "椭圆", "polygon", "多边形"],
                Kind::Ellipse => &["polyline", "折线", "rectangle", "矩形", "polygon", "多边形"],
                Kind::Polygon => &["polyline", "折线"],
                _ => &[],
            }
        }

        for t in Tool::ALL {
            let Some(kind) = t.creates() else { continue };
            for lang in Lang::ALL {
                let texts = [
                    t.label(),
                    i18n::tr(lang, t.short_name_key()),
                    i18n::tr(lang, t.tooltip_key()),
                ];
                for text in texts {
                    for bad in forbidden(kind) {
                        assert!(
                            !text.to_lowercase().contains(&bad.to_lowercase()),
                            "tool {t:?} ({kind:?}) {lang:?} text {text:?} must not name {bad:?}"
                        );
                    }
                }
            }
        }

        // Polyline -> two-point drag polygon: label/short/tooltip name the
        // Polygon kind in both languages.
        assert_eq!(Tool::Polyline.creates(), Some(Kind::Polygon));
        for lang in Lang::ALL {
            let texts = [
                Tool::Polyline.label(),
                i18n::tr(lang, Tool::Polyline.short_name_key()),
                i18n::tr(lang, Tool::Polyline.tooltip_key()),
            ];
            for text in texts {
                let lower = text.to_lowercase();
                assert!(
                    lower.contains("polygon") || text.contains("多边形"),
                    "Polyline {lang:?} text {text:?} must name Polygon"
                );
            }
        }

        // PLine -> two-point arrow line: label/short/tooltip name the Arrow
        // kind in both languages.
        assert_eq!(Tool::PLine.creates(), Some(Kind::Arrow));
        for lang in Lang::ALL {
            let texts = [
                Tool::PLine.label(),
                i18n::tr(lang, Tool::PLine.short_name_key()),
                i18n::tr(lang, Tool::PLine.tooltip_key()),
            ];
            for text in texts {
                let lower = text.to_lowercase();
                assert!(
                    lower.contains("arrow") || text.contains("箭头"),
                    "PLine {lang:?} text {text:?} must name Arrow"
                );
            }
        }
    }

    #[test]
    fn tool_ids_round_trip_through_settings() {
        for t in Tool::ALL {
            assert_eq!(Tool::from_setting_id(t.setting_id()), t);
        }
        // Out of range falls back to Select.
        assert_eq!(Tool::from_setting_id(999), Tool::Select);
        assert_eq!(Tool::from_setting_id(0), Tool::Select);
    }

    #[test]
    fn fit_picks_the_smaller_axis() {
        let mut b = Board::new();
        b.fit(200, 100, egui::vec2(100.0, 100.0));
        // Width-limited: 100/200 = 50 %.
        assert!((b.zoom - 50.0).abs() < 0.01, "zoom {}", b.zoom);
        b.fit(100, 100, egui::vec2(500.0, 50.0));
        // Height-limited: 50/100 = 50 %.
        assert!((b.zoom - 50.0).abs() < 0.01, "zoom {}", b.zoom);
    }

    #[test]
    fn new_shape_clones_the_tool_template() {
        let mut b = Board::new();
        let mut s = Style::default();
        s.pen_color = egui::Color32::from_rgb(0, 0, 255);
        s.pen_width = 7.0;
        b.set_template(Tool::Rectangle1, &s);
        b.tool = Tool::Rectangle1;
        b.on_pointer_down(egui::pos2(0.0, 0.0), false);
        b.on_pointer_drag(egui::pos2(40.0, 40.0));
        b.on_pointer_up(egui::pos2(40.0, 40.0));
        assert_eq!(b.objects.len(), 1);
        assert_eq!(b.objects[0].style.pen_color, s.pen_color);
        assert_eq!(b.objects[0].style.pen_width, 7.0);
        // The template survives the clone.
        assert_eq!(b.template(Tool::Rectangle1).pen_width, 7.0);
    }

    #[test]
    fn templates_are_per_tool() {
        let mut b = Board::new();
        let mut s = Style::default();
        s.pen_width = 9.0;
        b.set_template(Tool::Rectangle2, &s);
        assert_eq!(b.template(Tool::Rectangle2).pen_width, 9.0);
        // A different tool keeps the default.
        assert_eq!(b.template(Tool::Ellipse1).pen_width, 2.0);
    }

    /// Review B3 premise: with exactly one object selected, the option
    /// panel edits that object's style regardless of the armed tool's
    /// family. The host gates the Fill/Outline/Dash/End rows on
    /// `!selected.is_empty()` for exactly this reason -- without the
    /// selection term, a hollow rectangle selected while a non-shape
    /// tool was armed would lose its Fill/Outline rows.
    #[test]
    fn option_style_returns_selected_object_style_for_any_tool() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
        b.selected = vec![0];
        // A non-shape, non-line tool: Pencil (Polyline).
        b.tool = Tool::Polyline;
        let mut s = Style::default();
        s.fill = Some(egui::Color32::from_rgb(0, 128, 255));
        s.outline_width = 3;
        b.apply_option(&s);
        // The write landed on the selected object even though the armed
        // tool is not a shape tool.
        assert_eq!(b.objects[0].style.fill, s.fill);
        assert_eq!(b.objects[0].style.outline_width, 3);
        // And the panel reads it back for editing.
        let shown = b.option_style();
        assert_eq!(shown.fill, s.fill);
        assert_eq!(shown.outline_width, 3);
    }

    #[test]
    fn apply_option_writes_selection_and_template() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
        b.objects.push(rect_obj(20.0, 20.0, 30.0, 30.0));
        b.selected = vec![0, 1];
        b.tool = Tool::Rectangle1;
        let mut s = Style::default();
        s.pen_color = egui::Color32::from_rgb(0, 255, 0);
        b.apply_option(&s);
        assert_eq!(b.objects[0].style.pen_color, s.pen_color);
        assert_eq!(b.objects[1].style.pen_color, s.pen_color);
        assert_eq!(b.template(Tool::Rectangle1).pen_color, s.pen_color);
        // One undo checkpoint for the whole change.
        assert_eq!(b.undo.len(), 1);
    }

    #[test]
    fn apply_option_without_selection_only_writes_template() {
        let mut b = Board::new();
        b.tool = Tool::Ellipse2;
        let mut s = Style::default();
        s.transparency = 40;
        b.apply_option(&s);
        assert_eq!(b.template(Tool::Ellipse2).transparency, 40);
        // Nothing to undo: no objects were touched.
        assert!(b.undo.is_empty());
    }

    #[test]
    fn apply_option_skips_checkpoint_when_nothing_differs() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
        b.selected = vec![0];
        // Same style as the object already has (template starts default,
        // which is what rect_obj carries).
        let same = b.objects[0].style.clone();
        b.apply_option(&same);
        assert!(
            b.undo.is_empty(),
            "no-op change must not create a checkpoint"
        );
    }

    #[test]
    fn selection_rect_unions_members() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
        b.objects.push(rect_obj(40.0, 5.0, 50.0, 15.0));
        b.selected = vec![0, 1];
        let r = b.selection_rect().unwrap();
        assert_eq!(r.min, egui::pos2(0.0, 0.0));
        assert_eq!(r.max, egui::pos2(50.0, 15.0));
    }

    // --- text options (spec 07 §2) ----------------------------------------

    fn text_obj(kind: Kind) -> DrawObject {
        let mut o = DrawObject::new(
            0,
            kind,
            Geom::Box {
                l: 0.0,
                t: 0.0,
                r: 40.0,
                b: 20.0,
                round: 0.0,
                oval: false,
            },
        );
        o.text.text = "hi".into();
        o
    }

    #[test]
    fn new_text_object_clones_the_text_template() {
        let mut b = Board::new();
        let mut ts = TextSpec::default();
        ts.color = egui::Color32::from_rgb(0, 0, 255);
        ts.size = 24.0;
        ts.bg = true;
        b.set_text_template(Tool::TextRectBox, &ts);
        b.tool = Tool::TextRectBox;
        b.on_pointer_down(egui::pos2(0.0, 0.0), false);
        b.on_pointer_drag(egui::pos2(50.0, 30.0));
        b.on_pointer_up(egui::pos2(50.0, 30.0));
        assert_eq!(b.objects.len(), 1);
        assert_eq!(b.objects[0].text.color, ts.color);
        assert_eq!(b.objects[0].text.size, 24.0);
        assert!(b.objects[0].text.bg);
        // The template survives the clone.
        assert_eq!(b.text_template(Tool::TextRectBox).size, 24.0);
    }

    #[test]
    fn resolve_object_font_falls_back_for_unknown_family() {
        use ab_glyph::Font;
        let Some(fallback) = raster::default_font() else {
            return;
        };
        // Unknown family -> fallback clone, never a panic.
        let f = resolve_object_font(&fallback, "NoSuchFontFace12345");
        assert_eq!(f.glyph_id('A'), fallback.glyph_id('A'));
        // A resolved family must differ from the Tahoma fallback when the
        // machine has Arial installed; if it does not, the resolve path is
        // still exercised and the fallback is an acceptable outcome.
        let _ = resolve_object_font(&fallback, "");
        // Sanity: the returned face measures text.
        assert!(raster::measure(&f, "Ag", 16.0, 0.0).x > 0.0);
    }

    #[test]
    fn apply_text_option_writes_selection_and_template() {
        let mut b = Board::new();
        b.objects.push(text_obj(Kind::TextBox));
        b.objects.push(text_obj(Kind::Text));
        b.selected = vec![0, 1];
        b.tool = Tool::Text;
        let mut ts = TextSpec::default();
        ts.color = egui::Color32::from_rgb(0, 255, 0);
        ts.line_spacing = 4.0;
        b.apply_text_option(&ts);
        assert_eq!(b.objects[0].text.color, ts.color);
        assert_eq!(b.objects[1].text.color, ts.color);
        assert_eq!(b.objects[0].text.line_spacing, 4.0);
        assert_eq!(b.text_template(Tool::Text).color, ts.color);
        // One undo checkpoint for the whole change.
        assert_eq!(b.undo.len(), 1);
    }

    #[test]
    fn apply_text_option_skips_checkpoint_when_nothing_differs() {
        let mut b = Board::new();
        b.tool = Tool::Text;
        b.objects.push(text_obj(Kind::Text));
        b.selected = vec![0];
        // Make the template match the object too, so the change is a true
        // no-op on both write targets (object + template).
        let obj_text = b.objects[0].text.clone();
        b.set_text_template(Tool::Text, &obj_text);
        let same = b.objects[0].text.clone();
        b.apply_text_option(&same);
        assert!(
            b.undo.is_empty(),
            "no-op text change must not create a checkpoint"
        );
    }

    #[test]
    fn apply_text_option_ignores_non_text_objects() {
        let mut b = Board::new();
        b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0)); // not text
        b.selected = vec![0];
        b.tool = Tool::Text;
        let mut ts = TextSpec::default();
        ts.color = egui::Color32::from_rgb(9, 9, 9);
        b.apply_text_option(&ts);
        // The rectangle's style is untouched; only the template changed.
        assert_eq!(b.objects[0].style.pen_color, Style::default().pen_color);
        assert_eq!(b.text_template(Tool::Text).color, ts.color);
    }

    // --- step / number tool (spec 07 §3) -----------------------------------

    fn number_obj(value: u32) -> DrawObject {
        let mut o = DrawObject::new(
            0,
            Kind::Number,
            Geom::Box {
                l: 0.0,
                t: 0.0,
                r: 20.0,
                b: 20.0,
                round: 0.0,
                oval: false,
            },
        );
        o.number = value;
        o.badge.value = value;
        o
    }

    /// Place a Number stamp through the full create gesture.
    fn place_number(b: &mut Board, at: egui::Pos2) {
        b.set_tool(Tool::Number);
        b.on_pointer_down(at, false);
        b.on_pointer_drag(egui::pos2(at.x + 30.0, at.y + 30.0));
        b.on_pointer_up(egui::pos2(at.x + 30.0, at.y + 30.0));
    }

    #[test]
    fn arming_number_seeds_counter_from_object_count() {
        let mut b = Board::new();
        // Spec 07 §3.3 step 7: seed = count + 1, clamped to 0..99.
        b.objects.push(rect_obj(0.0, 0.0, 5.0, 5.0));
        b.objects.push(rect_obj(0.0, 0.0, 5.0, 5.0));
        b.set_tool(Tool::Number);
        assert_eq!(b.number_seed, 3);
    }

    #[test]
    fn placed_number_carries_the_seed_and_disarms_to_select() {
        let mut b = Board::new();
        b.set_tool(Tool::Number);
        assert_eq!(b.number_seed, 1);
        place_number(&mut b, egui::pos2(10.0, 10.0));
        assert_eq!(b.objects.len(), 1);
        assert_eq!(b.objects[0].kind, Kind::Number);
        assert_eq!(b.objects[0].badge.value, 1);
        // Spec 07 §3.3: the tool disarms after placement.
        assert_eq!(b.tool, Tool::Select);
    }

    #[test]
    fn separately_armed_stamps_advance_the_counter() {
        let mut b = Board::new();
        place_number(&mut b, egui::pos2(10.0, 10.0));
        place_number(&mut b, egui::pos2(50.0, 10.0));
        place_number(&mut b, egui::pos2(90.0, 10.0));
        let values: Vec<u32> = b.objects.iter().map(|o| o.badge.value).collect();
        assert_eq!(values, vec![1, 2, 3]);
    }

    #[test]
    fn renumber_all_rewrites_every_stamp_to_one_value() {
        let mut b = Board::new();
        place_number(&mut b, egui::pos2(10.0, 10.0));
        place_number(&mut b, egui::pos2(50.0, 10.0));
        b.renumber_all(7);
        // Spec 07 §3.4 literal behaviour: every stamp gets the typed value.
        assert!(b.objects.iter().all(|o| o.badge.value == 7));
        assert_eq!(b.badge_template(Tool::Number).value, 7);
        // One undo checkpoint for the whole edit.
        assert_eq!(b.undo.len(), 3); // 2 placements + 1 renumber
    }

    #[test]
    fn renumber_all_clamps_to_99() {
        let mut b = Board::new();
        place_number(&mut b, egui::pos2(10.0, 10.0));
        b.renumber_all(200);
        assert_eq!(b.objects[0].badge.value, 99);
    }

    #[test]
    fn new_number_clones_the_badge_template() {
        let mut b = Board::new();
        let mut bs = BadgeSpec::default();
        bs.round = false;
        bs.size_level = 2;
        bs.font = egui::Color32::from_rgb(255, 0, 0);
        b.set_badge_template(Tool::Number, &bs);
        place_number(&mut b, egui::pos2(10.0, 10.0));
        assert!(!b.objects[0].badge.round);
        assert_eq!(b.objects[0].badge.size_level, 2);
        assert_eq!(b.objects[0].badge.font, egui::Color32::from_rgb(255, 0, 0));
    }

    #[test]
    fn letter_variant_renders_its_letter_instead_of_the_number() {
        let Some(font) = crate::editor::raster::default_font() else {
            eprintln!("no system font, skipping");
            return;
        };
        let mut b = Board::new();
        let mut o = number_obj(3);
        o.badge.is_letter = true;
        o.badge.letter = 'Q';
        b.objects.push(o);
        // White board; the badge face is the default blue. Only the glyph
        // (white) can deviate from it, so any non-blue pixel is glyph ink.
        let mut canvas = raster::Canvas::from_rgba(12, 12, vec![255u8; 12 * 12 * 4]);
        b.paint(&mut canvas, &font);
        // The badge face is the default blue, so any pixel that is not
        // blue is glyph ink.
        let blue = [0, 0, 255];
        let ink = canvas.data.chunks(4).any(|p| [p[0], p[1], p[2]] != blue);
        assert!(ink, "the letter glyph must paint on the badge face");
        // The glyph is the letter, not the number: the numeric face for
        // value 3 must render to something different.
        let mut num = raster::Canvas::from_rgba(12, 12, vec![255u8; 12 * 12 * 4]);
        let mut o2 = number_obj(3);
        o2.badge.is_letter = false;
        b.objects[0] = o2;
        b.paint(&mut num, &font);
        assert_ne!(
            canvas.data, num.data,
            "letter and numeric faces must differ"
        );
    }

    #[test]
    fn apply_badge_option_writes_selection_and_template() {
        let mut b = Board::new();
        b.objects.push(number_obj(1));
        b.objects.push(number_obj(2));
        b.selected = vec![0, 1];
        let mut bs = b.option_badge();
        bs.value = 5;
        bs.round = false;
        b.apply_badge_option(&bs);
        assert_eq!(b.objects[0].badge.value, 5);
        assert_eq!(b.objects[1].badge.value, 5);
        assert_eq!(b.objects[0].number, 5);
        assert!(!b.objects[0].badge.round);
        assert_eq!(b.badge_template(Tool::Number).value, 5);
        assert_eq!(b.undo.len(), 1);
    }

    #[test]
    fn apply_badge_option_skips_checkpoint_when_nothing_differs() {
        let mut b = Board::new();
        b.objects.push(number_obj(3));
        b.selected = vec![0];
        let same = b.objects[0].badge.clone();
        b.set_badge_template(Tool::Number, &same);
        b.apply_badge_option(&same);
        assert!(
            b.undo.is_empty(),
            "no-op badge change must not create a checkpoint"
        );
    }

    // --- eraser (spec 07 §6) ------------------------------------------------

    /// A 10x10 pixel layer filled with a known colour.
    fn pixel_board() -> Board {
        let mut b = Board::new();
        let base = vec![120u8; 10 * 10 * 4]; // grey, alpha 0
                                             // Give it an opaque alpha so erase_disc has something to average.
        let mut base = base;
        for p in base.chunks_mut(4) {
            p[3] = 255;
        }
        b.init_pixel_layer(&base, 10, 10);
        b
    }

    #[test]
    fn eraser_stroke_records_an_object_and_edits_pixels() {
        let mut b = pixel_board();
        b.set_tool(Tool::Eraser);
        b.on_pointer_down(egui::pos2(2.0, 2.0), false);
        b.on_pointer_drag(egui::pos2(6.0, 2.0));
        b.on_pointer_up(egui::pos2(6.0, 2.0));
        // The stroke is recorded as an eraser object.
        assert_eq!(b.objects.len(), 1);
        assert_eq!(b.objects[0].kind, Kind::Eraser);
        // The pixel layer changed along the stroke.
        let pixels = b.pixels.as_ref().unwrap();
        let before = vec![120u8; 10 * 10 * 4];
        assert_ne!(pixels, &before, "eraser must alter the pixel layer");
    }

    #[test]
    fn eraser_click_without_drag_creates_nothing() {
        let mut b = pixel_board();
        b.set_tool(Tool::Eraser);
        b.on_pointer_down(egui::pos2(5.0, 5.0), false);
        b.on_pointer_up(egui::pos2(5.0, 5.0));
        // A < 3 px drag is a click: no object, no undo entry.
        assert!(b.objects.is_empty());
        assert!(b.undo.is_empty());
    }

    #[test]
    fn eraser_undo_restores_objects_and_pixels() {
        let mut b = pixel_board();
        let pixels_before = b.pixels.clone().unwrap();
        b.set_tool(Tool::Eraser);
        b.on_pointer_down(egui::pos2(2.0, 2.0), false);
        b.on_pointer_drag(egui::pos2(6.0, 2.0));
        b.on_pointer_up(egui::pos2(6.0, 2.0));
        assert!(!b.objects.is_empty());
        b.undo_step();
        assert!(b.objects.is_empty(), "undo must remove the stroke object");
        assert_eq!(b.pixels.as_ref().unwrap(), &pixels_before);
    }

    #[test]
    fn erase_disc_blur_smooths_a_uniform_region() {
        let mut c = Canvas::from_rgba(10, 10, vec![0u8; 10 * 10 * 4]);
        // Paint a hard edge: left half black, right half white.
        for y in 0..10 {
            for x in 0..10 {
                let v = if x < 5 { 0 } else { 255 };
                let i = (y * 10 + x) * 4;
                c.data[i] = v;
                c.data[i + 1] = v;
                c.data[i + 2] = v;
                c.data[i + 3] = 255;
            }
        }
        c.erase_disc(5, 5, 4, true);
        // After a box blur the edge pixel is no longer pure black/white.
        let i = (5 * 10 + 5) * 4;
        let v = c.data[i];
        assert!(v > 0 && v < 255, "blur must soften the edge, got {v}");
    }

    #[test]
    fn erase_disc_pixelate_produces_block_averages() {
        let mut c = Canvas::from_rgba(12, 12, vec![0u8; 12 * 12 * 4]);
        for y in 0..12 {
            for x in 0..12 {
                let v = if x < 6 { 0 } else { 255 };
                let i = (y * 12 + x) * 4;
                c.data[i] = v;
                c.data[i + 1] = v;
                c.data[i + 2] = v;
                c.data[i + 3] = 255;
            }
        }
        // Centre the disc off the edge so a block straddles it: with
        // radius 4 the region origin is x=4 and blocks land on 4, 8, 12,
        // so the block [4, 8) mixes black (4, 5) with white (6, 7).
        c.erase_disc(8, 6, 4, false);
        let mixed = c.data[(6 * 12 + 5) * 4];
        assert!(
            mixed > 0 && mixed < 255,
            "pixelate must average a straddling block, got {mixed}"
        );
        // Pixels outside the disc are untouched.
        let outside = c.data[(6 * 12) * 4];
        assert_eq!(outside, 0);
    }

    // --- flood fill (spec 07 §7) --------------------------------------------

    #[test]
    fn flood_fill_replaces_a_connected_region() {
        let mut b = pixel_board();
        b.fill_color = egui::Color32::from_rgb(0, 255, 0);
        b.fill_tolerance = 0;
        // The whole layer is one uniform grey region; fill from the centre.
        assert!(b.flood_fill(5, 5));
        let pixels = b.pixels.as_ref().unwrap();
        let i = (5 * 10 + 5) * 4;
        assert_eq!(&pixels[i..i + 3], &[0, 255, 0]);
        // Every pixel was uniform, so the whole layer changed.
        assert!(pixels.chunks(4).all(|p| p[1] == 255));
    }

    #[test]
    fn flood_fill_respects_tolerance() {
        let mut b = Board::new();
        // Left half near-grey, right half far-away; a 200 seed colour.
        let mut base = vec![0u8; 10 * 10 * 4];
        for y in 0..10 {
            for x in 0..10 {
                let v = if x < 5 { 100 } else { 200 };
                let i = (y * 10 + x) * 4;
                base[i] = v;
                base[i + 1] = v;
                base[i + 2] = v;
                base[i + 3] = 255;
            }
        }
        b.init_pixel_layer(&base, 10, 10);
        b.fill_color = egui::Color32::from_rgb(0, 0, 0);
        b.fill_tolerance = 20;
        // Seed at (2, 5) is 100; the 200 half is 100 away, outside tol 20.
        assert!(b.flood_fill(2, 5));
        let pixels = b.pixels.as_ref().unwrap();
        assert_eq!(pixels[(5 * 10 + 2) * 4], 0, "seed side fills");
        assert_eq!(pixels[(5 * 10 + 7) * 4], 200, "far side stays");
    }

    #[test]
    fn flood_fill_no_op_when_seed_is_already_fill_colour() {
        let mut b = pixel_board();
        // pixel_board is uniform grey 120; fill with the same colour.
        b.fill_color = egui::Color32::from_gray(120);
        assert!(!b.flood_fill(5, 5));
        assert!(b.undo.is_empty(), "no-op fill must not create a checkpoint");
    }

    #[test]
    fn flood_fill_undo_restores_pixels() {
        let mut b = pixel_board();
        let before = b.pixels.clone().unwrap();
        b.fill_color = egui::Color32::from_rgb(0, 255, 0);
        b.fill_tolerance = 0;
        b.flood_fill(5, 5);
        b.undo_step();
        assert_eq!(b.pixels.as_ref().unwrap(), &before);
    }

    // --- blur region (spec 07 §8) ------------------------------------------

    /// A pixel board with a hard vertical edge: left half grey 0, right
    /// half grey 255. Blur across the edge must smear the boundary.
    fn edge_board() -> Board {
        let mut b = Board::new();
        let mut base = vec![0u8; 12 * 12 * 4];
        for y in 0..12 {
            for x in 0..12 {
                let v = if x < 6 { 0 } else { 255 };
                let i = (y * 12 + x) * 4;
                base[i] = v;
                base[i + 1] = v;
                base[i + 2] = v;
                base[i + 3] = 255;
            }
        }
        b.init_pixel_layer(&base, 12, 12);
        b
    }

    /// The blur region records a Blur object with a box geometry.
    #[allow(dead_code)]
    fn place_blur(b: &mut Board) {
        b.set_tool(Tool::Blur);
        b.on_pointer_down(egui::pos2(2.0, 2.0), false);
        b.on_pointer_drag(egui::pos2(10.0, 10.0));
        b.on_pointer_up(egui::pos2(10.0, 10.0));
    }

    #[test]
    fn blur_drag_creates_object_and_blurs_pixels() {
        let mut b = edge_board();
        let before = b.pixels.clone().unwrap();
        // Sanity: the create gesture itself works for the blur tool.
        b.set_tool(Tool::Blur);
        b.on_pointer_down(egui::pos2(2.0, 2.0), false);
        b.on_pointer_drag(egui::pos2(10.0, 10.0));
        assert_eq!(b.objects.len(), 1, "down+drag must create the blur object");
        assert_eq!(b.objects[0].kind, Kind::Blur);
        b.on_pointer_up(egui::pos2(10.0, 10.0));
        assert_ne!(b.pixels.as_ref().unwrap(), &before, "the region must blur");
        // The hard edge at x=6 must be smoothed: the pixel just left of it
        // is no longer 0.
        let pixels = b.pixels.as_ref().unwrap();
        let mid = pixels[(6 * 12 + 5) * 4];
        assert!(mid > 0, "edge pixel must smear, got {}", mid);
    }

    #[test]
    fn blur_undo_restores_pixels_and_object() {
        let mut b = edge_board();
        let before = b.pixels.clone().unwrap();
        place_blur(&mut b);
        assert!(!b.objects.is_empty());
        b.undo_step();
        assert!(b.objects.is_empty(), "undo must remove the blur object");
        assert_eq!(
            b.pixels.as_ref().unwrap(),
            &before,
            "undo must restore pixels"
        );
    }

    #[test]
    fn blur_click_is_a_no_op() {
        let mut b = edge_board();
        b.set_tool(Tool::Blur);
        b.on_pointer_down(egui::pos2(5.0, 5.0), false);
        b.on_pointer_drag(egui::pos2(5.5, 5.5)); // sub-threshold
        b.on_pointer_up(egui::pos2(5.5, 5.5));
        assert!(
            b.objects.is_empty(),
            "a click must not create a blur object"
        );
        assert!(b.undo.is_empty(), "and must not leave an undo entry");
    }

    #[test]
    fn blur_style_toggle_restyles_every_region() {
        let mut b = edge_board();
        place_blur(&mut b);
        // A second region, placed away from the first so the gesture is a
        // create (not a handle-resize of the selected first region).
        b.set_tool(Tool::Blur);
        b.on_pointer_down(egui::pos2(30.0, 30.0), false);
        b.on_pointer_drag(egui::pos2(38.0, 38.0));
        b.on_pointer_up(egui::pos2(38.0, 38.0));
        assert_eq!(b.objects.len(), 2);
        // Toggle the style: every blur object flips.
        b.apply_blur_style(false);
        assert!(b
            .objects
            .iter()
            .all(|o| o.kind != Kind::Blur || !o.style.blur_style));
        // And the template follows.
        assert!(!b.template(Tool::Blur).blur_style);
    }

    #[test]
    fn blur_region_shape_oval_leaves_corners() {
        // Half black, half white, split at x=6. An oval blur of the whole
        // canvas must leave the corners black while the centre smears.
        let mut data = vec![0u8; 12 * 12 * 4];
        for y in 0..12 {
            for x in 0..12 {
                let v = if x >= 6 { 255 } else { 0 };
                let i = (y * 12 + x) * 4;
                data[i] = v;
                data[i + 1] = v;
                data[i + 2] = v;
                data[i + 3] = 255;
            }
        }
        let mut c = raster::Canvas::from_rgba(12, 12, data);
        c.blur_region(0, 0, 11, 11, 4, true, 2, None);
        let corner = c.data[0];
        assert_eq!(corner, 0, "oval shape must leave the corner alone");
        let centre = c.data[(6 * 12 + 6) * 4];
        assert!(
            centre > 0 && centre < 255,
            "centre must smear, got {}",
            centre
        );
    }

    #[test]
    fn blur_strength_maps_to_kernel_widths() {
        // Strength 0..3 -> k 2/4/6/8; a larger k smears further. Use a
        // 1-px white dot on black: k=2 must change the dot's neighbours.
        let mut c = raster::Canvas::from_rgba(8, 8, vec![0u8; 8 * 8 * 4]);
        let i = (3 * 8 + 3) * 4;
        c.data[i] = 255;
        c.data[i + 1] = 255;
        c.data[i + 2] = 255;
        for alpha in c.data.chunks_mut(4) {
            alpha[3] = 255;
        }
        c.blur_region(0, 0, 7, 7, 2, true, 0, None);
        let nb = c.data[(4 * 8 + 3) * 4];
        assert!(nb > 0, "neighbour must pick up the dot's light, got {}", nb);
    }

    // --- spotlight (spec 07 §9) ---------------------------------------------

    /// A uniform grey board, opaque, for spotlight tests.
    fn grey_board() -> Board {
        let mut b = Board::new();
        let mut base = vec![120u8; 12 * 12 * 4];
        for p in base.chunks_mut(4) {
            p[3] = 255;
        }
        b.init_pixel_layer(&base, 12, 12);
        b
    }

    #[test]
    fn spotlight_darkens_outside_the_selection() {
        let mut b = grey_board();
        b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
            egui::pos2(3.0, 3.0),
            egui::pos2(8.0, 8.0),
        ))]);
        b.spotlight_dark = 100; // fully black outside
        assert!(b.spotlight());
        let pixels = b.pixels.as_ref().unwrap();
        // Inside stays lit.
        assert_eq!(pixels[(5 * 12 + 5) * 4], 120);
        // Outside is darkened to black. 角点 (row 0, col 0) 的 R 通道即字节 0。
        assert_eq!(pixels[0], 0);
        assert_eq!(pixels[(11 * 12 + 11) * 4], 0);
    }

    #[test]
    fn spotlight_greyscale_option_desaturates() {
        let mut b = grey_board();
        // Give it some colour to desaturate.
        let pixels = b.pixels.as_mut().unwrap();
        // 角点 (row 0, col 0) 的 R 通道即字节 0。
        let i = 0;
        pixels[i] = 255; // pure red corner
        b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
            egui::pos2(3.0, 3.0),
            egui::pos2(8.0, 8.0),
        ))]);
        b.spotlight_dark = 0; // no darkening, only greyscale
        b.spotlight_gray = true;
        assert!(b.spotlight());
        let pixels = b.pixels.as_ref().unwrap();
        // Red 255 greyscales to ~76 (0.299 * 255), not 255. 角点 R 通道即字节 0。
        let v = pixels[0];
        assert!(v < 200, "red must desaturate, got {}", v);
    }

    #[test]
    fn spotlight_undo_restores_pixels() {
        let mut b = grey_board();
        let before = b.pixels.clone().unwrap();
        b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
            egui::pos2(3.0, 3.0),
            egui::pos2(8.0, 8.0),
        ))]);
        b.spotlight();
        b.undo_step();
        assert_eq!(b.pixels.as_ref().unwrap(), &before);
    }

    #[test]
    fn spotlight_edge_feather_darkens_near_the_selection_edge() {
        let mut b = grey_board();
        b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
            egui::pos2(3.0, 3.0),
            egui::pos2(8.0, 8.0),
        ))]);
        // The feather bends the *inside* edge toward the darkened
        // background, so a real darkness is needed to make it observable
        // (with dark = 0 the inside blend interpolates toward 1.0 = no
        // change).
        b.spotlight_dark = 100;
        b.spotlight_edge = 100; // max feather band
        assert!(b.spotlight());
        let pixels = b.pixels.as_ref().unwrap();
        let px = |x: usize, y: usize| pixels[(y * 12 + x) * 4];
        // Feather gradient inside the selection: the edge pixel (dist 0)
        // is fully darkened, and brightness grows monotonically toward
        // the centre (dist 1, then 2). With the 12 px band a 6x6
        // selection's centre still sits at dist 2, so it is not fully
        // lit — that is the linear blend, not a bug.
        assert_eq!(px(3, 3), 0, "selection edge is fully feathered dark");
        assert!(px(4, 4) > px(3, 3), "dist 1 brighter than the edge");
        assert!(px(5, 5) > px(4, 4), "dist 2 brighter still");
        // Far outside is fully black as usual.
        assert_eq!(px(0, 0), 0);
    }

    #[test]
    fn spotlight_without_selection_is_a_no_op() {
        let mut b = grey_board();
        assert!(!b.spotlight(), "no selection must refuse");
        assert!(b.undo.is_empty(), "and must not create a checkpoint");
    }

    // --- canvas selection (spec 07 §10) ------------------------------------

    /// Drag a rectangle selection on a grey board.
    fn drag_rect_selection(b: &mut Board, from: Pos2, to: Pos2) {
        b.tool = Tool::SelectImage;
        b.on_pointer_down(from, false);
        b.on_pointer_drag(to);
        b.on_pointer_up(to);
    }

    #[test]
    fn rectangle_selection_captures_the_band() {
        let mut b = grey_board();
        drag_rect_selection(&mut b, egui::pos2(2.0, 2.0), egui::pos2(8.0, 8.0));
        let regions = b.canvas_selection.as_ref().unwrap();
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].shape, SelShape::Rectangle);
        assert!(regions[0].rect.contains(egui::pos2(5.0, 5.0)));
        assert!(!regions[0].rect.contains(egui::pos2(0.0, 0.0)));
    }

    #[test]
    fn shift_extends_the_selection() {
        let mut b = grey_board();
        drag_rect_selection(&mut b, egui::pos2(2.0, 2.0), egui::pos2(5.0, 5.0));
        // Shift-drag a second, disjoint region.
        b.tool = Tool::SelectImage;
        b.on_pointer_down(egui::pos2(7.0, 7.0), true);
        b.on_pointer_drag(egui::pos2(10.0, 10.0));
        b.on_pointer_up(egui::pos2(10.0, 10.0));
        let regions = b.canvas_selection.as_ref().unwrap();
        assert_eq!(regions.len(), 2, "shift must keep both regions");
        assert!(regions
            .iter()
            .any(|r| r.rect.contains(egui::pos2(3.0, 3.0))));
        assert!(regions
            .iter()
            .any(|r| r.rect.contains(egui::pos2(9.0, 9.0))));
    }

    #[test]
    fn shift_on_an_existing_region_toggles_it_off() {
        let mut b = grey_board();
        drag_rect_selection(&mut b, egui::pos2(2.0, 2.0), egui::pos2(5.0, 5.0));
        b.tool = Tool::SelectImage;
        b.on_pointer_down(egui::pos2(2.0, 2.0), true);
        b.on_pointer_drag(egui::pos2(5.0, 5.0));
        b.on_pointer_up(egui::pos2(5.0, 5.0));
        assert!(b.canvas_selection.as_ref().unwrap().is_empty());
    }

    #[test]
    fn oval_selection_mask_excludes_the_corners() {
        let mut b = grey_board();
        b.sel_shape = SelShape::Oval;
        drag_rect_selection(&mut b, egui::pos2(1.0, 1.0), egui::pos2(10.0, 10.0));
        let mask = b.selection_mask();
        // Centre inside, corner outside.
        assert!(mask[5 * 12 + 5]);
        assert!(!mask[12 + 1]);
    }

    #[test]
    fn freehand_selection_captures_the_lasso() {
        let mut b = grey_board();
        b.sel_shape = SelShape::Freehand;
        b.tool = Tool::SelectImage;
        b.on_pointer_down(egui::pos2(2.0, 2.0), false);
        b.on_pointer_drag(egui::pos2(6.0, 2.0));
        b.on_pointer_drag(egui::pos2(6.0, 6.0));
        b.on_pointer_drag(egui::pos2(2.0, 6.0));
        b.on_pointer_up(egui::pos2(2.0, 6.0));
        let regions = b.canvas_selection.as_ref().unwrap();
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].shape, SelShape::Freehand);
        // The lasso covers the square-ish region.
        let mask = b.selection_mask();
        assert!(mask[4 * 12 + 4]);
        assert!(!mask[0]); // 角点 (row 0, col 0)
    }

    #[test]
    fn polygon_selection_is_refused_by_crop_and_spotlight() {
        let mut b = grey_board();
        b.sel_shape = SelShape::Polygon;
        b.tool = Tool::SelectImage;
        b.on_pointer_down(egui::pos2(2.0, 2.0), false);
        b.on_pointer_drag(egui::pos2(6.0, 2.0));
        b.on_pointer_drag(egui::pos2(6.0, 6.0));
        b.on_pointer_up(egui::pos2(2.0, 2.0));
        assert!(!b.crop_selection(), "polygon must refuse the crop");
        assert!(!b.spotlight(), "polygon must refuse the spotlight");
    }

    #[test]
    fn crop_keeps_the_selection_and_drops_the_rest() {
        let mut b = grey_board();
        drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
        assert!(b.crop_selection());
        assert_eq!((b.pixel_w, b.pixel_h), (6, 6), "crop to the 6x6 selection");
        assert!(b.canvas_selection.is_none());
        // The kept region is still grey.
        let pixels = b.pixels.as_ref().unwrap();
        assert_eq!(pixels[(2 * 6 + 2) * 4], 120);
    }

    #[test]
    fn crop_moves_objects_with_the_canvas() {
        let mut b = grey_board();
        // Place an object inside the selection.
        let mut o = DrawObject::new(
            0,
            Kind::Rect,
            Geom::Box {
                l: 4.0,
                t: 4.0,
                r: 6.0,
                b: 6.0,
                round: 0.0,
                oval: false,
            },
        );
        o.style = Style::default();
        b.objects.push(o);
        drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
        assert!(b.crop_selection());
        // The object moved by the crop origin (3, 3).
        if let Geom::Box { l, t, .. } = b.objects[0].geom {
            assert_eq!((l, t), (1.0, 1.0));
        } else {
            panic!("expected a box");
        }
    }

    #[test]
    fn clear_selection_erases_to_transparent() {
        let mut b = grey_board();
        drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
        assert!(b.clear_selection());
        let pixels = b.pixels.as_ref().unwrap();
        // Inside is transparent, outside keeps its grey.
        assert_eq!(pixels[(5 * 12 + 5) * 4 + 3], 0);
        assert_eq!(pixels[3], 255); // 角点 (row 0, col 0) 的 A 通道即字节 3
    }

    #[test]
    fn fill_selection_paints_the_region() {
        let mut b = grey_board();
        drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
        let red = Color32::from_rgb(255, 0, 0);
        assert!(b.fill_selection(red));
        let pixels = b.pixels.as_ref().unwrap();
        let i = (5 * 12 + 5) * 4;
        assert_eq!(&pixels[i..i + 3], &[255, 0, 0]);
        // Outside untouched. 角点 R 通道即字节 0。
        let j = 0;
        assert_eq!(pixels[j], 120);
    }

    #[test]
    fn selection_operations_need_a_selection() {
        let mut b = grey_board();
        assert!(!b.clear_selection());
        assert!(!b.fill_selection(Color32::RED));
        assert!(!b.crop_selection());
        assert!(b.undo.is_empty());
    }

    #[test]
    fn crop_undo_restores_pixels() {
        let mut b = grey_board();
        let before = b.pixels.clone().unwrap();
        drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
        b.crop_selection();
        b.undo_step();
        assert_eq!(b.pixels.as_ref().unwrap(), &before);
        assert_eq!((b.pixel_w, b.pixel_h), (12, 12));
    }

    // --- selection clipboard + flatten (spec 07 §10.2) ---------------------

    #[test]
    fn copy_selection_extracts_the_bbox() {
        let mut b = grey_board();
        drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
        let ((l, t, r, bb), rgba) = b.selection_bbox_rgba().unwrap();
        assert_eq!((l, t, r, bb), (3, 3, 8, 8));
        assert_eq!(rgba.len(), 6 * 6 * 4);
        // Grey 120 preserved.
        assert_eq!(rgba[(2 * 6 + 2) * 4], 120);
    }

    #[test]
    fn paste_overlays_at_the_position() {
        let mut b = grey_board();
        let mut rgba = Vec::new();
        for _ in 0..16 {
            rgba.extend_from_slice(&[255, 0, 0, 255]);
        }
        let img = crate::editor::clipboard::ClipImage {
            width: 4,
            height: 4,
            rgba,
        };
        assert!(b.paste_at(&img, 2, 2));
        let pixels = b.pixels.as_ref().unwrap();
        // Pasted red at (2, 2)..(5, 5).
        let i = (3 * 12 + 3) * 4;
        assert_eq!(&pixels[i..i + 3], &[255, 0, 0]);
        // Outside untouched. 角点 R 通道即字节 0。
        let j = 0;
        assert_eq!(pixels[j], 120);
    }

    #[test]
    fn paste_blends_transparency() {
        let mut b = grey_board();
        let img = crate::editor::clipboard::ClipImage {
            width: 2,
            height: 2,
            // 50 % red over the grey.
            rgba: vec![
                255, 0, 0, 128, 255, 0, 0, 128, 255, 0, 0, 128, 255, 0, 0, 128,
            ],
        };
        assert!(b.paste_at(&img, 0, 0));
        let pixels = b.pixels.as_ref().unwrap();
        let i = 0;
        // Red channel rises toward 255, green falls toward 0.
        assert!(pixels[i] > 120, "red must rise, got {}", pixels[i]);
        assert!(
            pixels[i + 1] < 120,
            "green must fall, got {}",
            pixels[i + 1]
        );
    }

    #[test]
    fn paste_undo_restores_pixels() {
        let mut b = grey_board();
        let before = b.pixels.clone().unwrap();
        let img = crate::editor::clipboard::ClipImage {
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
            ],
        };
        b.paste_at(&img, 0, 0);
        b.undo_step();
        assert_eq!(b.pixels.as_ref().unwrap(), &before);
    }

    #[test]
    fn flatten_all_rasterises_and_removes_objects() {
        let mut b = grey_board();
        // A red rectangle object over the grey.
        let mut o = DrawObject::new(
            0,
            Kind::Rect,
            Geom::Box {
                l: 2.0,
                t: 2.0,
                r: 6.0,
                b: 6.0,
                round: 0.0,
                oval: false,
            },
        );
        o.style = Style::default();
        o.style.pen_color = Color32::from_rgb(255, 0, 0);
        o.style.pen_width = 2.0;
        b.objects.push(o);
        let font = raster::default_font().unwrap();
        assert!(b.flatten_objects(&font, None));
        assert!(b.objects.is_empty(), "flattened objects are removed");
        let pixels = b.pixels.as_ref().unwrap();
        // The rectangle's top edge is now pixels around (2, 2).
        let i = (2 * 12 + 2) * 4;
        assert!(pixels[i] > 200, "red edge must land, got {}", pixels[i]);
    }

    #[test]
    fn flatten_undo_restores_objects_and_pixels() {
        let mut b = grey_board();
        let mut o = DrawObject::new(
            0,
            Kind::Rect,
            Geom::Box {
                l: 2.0,
                t: 2.0,
                r: 6.0,
                b: 6.0,
                round: 0.0,
                oval: false,
            },
        );
        o.style = Style::default();
        b.objects.push(o);
        let before_pixels = b.pixels.clone().unwrap();
        let font = raster::default_font().unwrap();
        b.flatten_objects(&font, None);
        b.undo_step();
        assert_eq!(b.objects.len(), 1, "undo restores the object");
        assert_eq!(b.pixels.as_ref().unwrap(), &before_pixels);
    }

    #[test]
    fn flatten_without_objects_is_a_no_op() {
        let mut b = grey_board();
        let font = raster::default_font().unwrap();
        assert!(!b.flatten_objects(&font, None));
        assert!(b.undo.is_empty());
    }

    // --- insert image (spec 07 §11.1) --------------------------------------

    /// A 4x4 picture with a known RGBA pattern: red top-left quadrant,
    /// blue top-right, green bottom-left, transparent bottom-right.
    fn test_picture() -> Picture {
        let mut rgba = vec![0u8; 4 * 4 * 4];
        for (i, c) in [
            [255, 0, 0, 255],
            [0, 0, 255, 255],
            [0, 255, 0, 255],
            [0, 0, 0, 0],
        ]
        .iter()
        .enumerate()
        {
            let (qx, qy) = (i % 2, i / 2);
            for y in 0..2 {
                for x in 0..2 {
                    let idx = ((qy * 2 + y) * 4 + (qx * 2 + x)) * 4;
                    rgba[idx..idx + 4].copy_from_slice(c);
                }
            }
        }
        Picture::new(4, 4, rgba)
    }

    #[test]
    fn insert_picture_places_the_object_at_the_canvas_centre() {
        let mut b = Board::new();
        b.pixel_w = 20;
        b.pixel_h = 20;
        let idx = b.insert_picture(test_picture(), 10.0, 10.0);
        assert_eq!(idx, 0);
        assert_eq!(b.objects.len(), 1);
        let o = &b.objects[0];
        assert_eq!(o.kind, Kind::Picture);
        // The geom box is centred on (10, 10) at the natural size.
        let r = o.geom.bounding();
        assert!((r.min.x - 8.0).abs() < 0.01 && (r.min.y - 8.0).abs() < 0.01);
        assert!((r.max.x - 12.0).abs() < 0.01 && (r.max.y - 12.0).abs() < 0.01);
        assert!(o.picture.is_some());
        // One undo checkpoint.
        assert_eq!(b.undo.len(), 1);
    }

    #[test]
    fn picture_paints_its_bitmap_and_matte() {
        let mut b = Board::new();
        b.pixel_w = 20;
        b.pixel_h = 20;
        b.insert_picture(test_picture(), 10.0, 10.0);
        // White matte, no shadow.
        b.objects[0].style.fill = Some(Color32::from_rgb(255, 255, 255));
        let font = raster::default_font().unwrap();
        let mut canvas = Canvas::from_rgba(20, 20, vec![0u8; 20 * 20 * 4]);
        b.paint(&mut canvas, &font);
        // The bitmap's red quadrant lands at the object's top-left.
        let i = (8 * 20 + 8) * 4;
        assert_eq!(&canvas.data[i..i + 3], &[255, 0, 0]);
        // The transparent quadrant leaves the matte white.
        let j = (11 * 20 + 11) * 4;
        assert_eq!(&canvas.data[j..j + 3], &[255, 255, 255]);
        assert_eq!(canvas.data[j + 3], 255, "matte is opaque");
    }

    #[test]
    fn picture_transparency_blends_with_the_matte() {
        let mut b = Board::new();
        b.pixel_w = 20;
        b.pixel_h = 20;
        b.insert_picture(test_picture(), 10.0, 10.0);
        // A black matte, 50 % transparent object.
        b.objects[0].style.fill = Some(Color32::from_rgb(0, 0, 0));
        b.objects[0].style.transparency = 50;
        let font = raster::default_font().unwrap();
        let mut canvas = Canvas::from_rgba(20, 20, vec![0u8; 20 * 20 * 4]);
        b.paint(&mut canvas, &font);
        // Red over a black matte at 50 % coverage is a dark red.
        let i = (8 * 20 + 8) * 4;
        assert!(
            canvas.data[i] > 100 && canvas.data[i] < 160,
            "got {}",
            canvas.data[i]
        );
        // The transparent quadrant is pure matte black.
        let j = (11 * 20 + 11) * 4;
        assert_eq!(&canvas.data[j..j + 3], &[0, 0, 0]);
    }

    #[test]
    fn picture_shadow_lands_behind_the_object() {
        let mut b = Board::new();
        b.pixel_w = 20;
        b.pixel_h = 20;
        b.insert_picture(test_picture(), 10.0, 10.0);
        b.objects[0].style.shadow.on = true;
        b.objects[0].style.shadow.dx = 1.0;
        b.objects[0].style.shadow.dy = 1.0;
        let font = raster::default_font().unwrap();
        let mut canvas = Canvas::from_rgba(20, 20, vec![0u8; 20 * 20 * 4]);
        b.paint(&mut canvas, &font);
        // The shadow is an offset copy: pixel (9, 9) is inside the object
        // but also covered by the shadow shifted by (1, 1). The matte at
        // the shadow position (9, 9) is white-ish, and (13, 13) is the
        // bottom-right shadow corner.
        let i = (9 * 20 + 9) * 4;
        assert_eq!(canvas.data[i + 3], 255, "shadow must be opaque");
        // Outside the shadow's reach stays transparent.
        let j = (15 * 20 + 15) * 4;
        assert_eq!(canvas.data[j + 3], 0);
    }

    #[test]
    fn picture_undo_removes_the_object() {
        let mut b = Board::new();
        b.pixel_w = 20;
        b.pixel_h = 20;
        b.insert_picture(test_picture(), 10.0, 10.0);
        b.undo_step();
        assert!(b.objects.is_empty());
        assert!(b.can_redo());
        b.redo_step();
        assert_eq!(b.objects.len(), 1);
    }

    // --- expand canvas (spec 07 §12) ---------------------------------------

    /// A board with a 12x12 grey pixel layer and one red object.
    fn expand_board() -> Board {
        let mut b = grey_board();
        let mut o = DrawObject::new(
            0,
            Kind::Rect,
            Geom::Box {
                l: 2.0,
                t: 2.0,
                r: 6.0,
                b: 6.0,
                round: 0.0,
                oval: false,
            },
        );
        o.style.fill = Some(Color32::from_rgb(255, 0, 0));
        b.objects.push(o);
        b
    }

    #[test]
    fn expand_grows_the_canvas_and_fills_the_new_area() {
        let mut b = expand_board();
        // Grow by 4x4 anchored top-left: the new area is on the right / bottom.
        assert!(b.expand_canvas(4, 4, 0, Color32::from_rgb(0, 255, 0)));
        assert_eq!(b.pixel_w, 16);
        assert_eq!(b.pixel_h, 16);
        let pixels = b.pixels.as_ref().unwrap();
        // The old image stays at (0, 0): pixel (5, 5) is still grey.
        let i = (5 * 16 + 5) * 4;
        assert_eq!(pixels[i], 120, "old image must stay put");
        // The new area is filled green: pixel (13, 13).
        let j = (13 * 16 + 13) * 4;
        assert_eq!(&pixels[j..j + 3], &[0, 255, 0]);
    }

    #[test]
    fn expand_anchor_moves_the_old_image() {
        let mut b = expand_board();
        // Grow by 4x4 anchored bottom-right: the old image lands at (4, 4).
        assert!(b.expand_canvas(4, 4, 8, Color32::from_rgb(0, 0, 0)));
        assert_eq!(b.pixel_w, 16);
        assert_eq!(b.pixel_h, 16);
        let pixels = b.pixels.as_ref().unwrap();
        // The old image's top-left is now at (4, 4): grey.
        let i = (4 * 16 + 4) * 4;
        assert_eq!(pixels[i], 120);
        // The new area at (0, 0) is black.
        let j = 0;
        assert_eq!(&pixels[j..j + 3], &[0, 0, 0]);
        // The object moved with the canvas.
        let r = b.objects[0].geom.bounding();
        assert!((r.min.x - 6.0).abs() < 0.01 && (r.min.y - 6.0).abs() < 0.01);
    }

    #[test]
    fn expand_undo_restores_pixels_dimensions_and_objects() {
        let mut b = expand_board();
        let before_pixels = b.pixels.clone().unwrap();
        let before_objects = b.objects.clone();
        b.expand_canvas(4, 4, 4, Color32::WHITE);
        b.undo_step();
        assert_eq!(b.pixels.as_ref().unwrap(), &before_pixels);
        assert_eq!(b.pixel_w, 12);
        assert_eq!(b.pixel_h, 12);
        assert_eq!(b.objects.len(), before_objects.len());
    }

    #[test]
    fn expand_to_zero_is_refused() {
        let mut b = expand_board();
        assert!(!b.expand_canvas(-12, -12, 4, Color32::WHITE));
        assert_eq!(b.pixel_w, 12);
        assert!(b.undo.is_empty());
    }

    #[test]
    fn shrink_clips_the_old_image() {
        let mut b = expand_board();
        // Shrink by 4x4 anchored top-left: the old image keeps its
        // top-left 8x8, the rest is cropped.
        assert!(b.expand_canvas(-4, -4, 0, Color32::WHITE));
        assert_eq!(b.pixel_w, 8);
        assert_eq!(b.pixel_h, 8);
        let pixels = b.pixels.as_ref().unwrap();
        // Pixel (3, 3) is still the old grey.
        let i = (3 * 8 + 3) * 4;
        assert_eq!(pixels[i], 120);
        // The object moved out of the way: nothing to assert beyond no panic.
    }
}
