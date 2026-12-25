//! Vector object model for the Draw page (spec 05 §2).
//!
//! An annotation is a `TDrawBoardObject`-equivalent living in one flat
//! list; **list order is paint order** (last = front), and selection is a
//! separate index array so multi-select is independent of z-order
//! (spec 05 §2.2).
//!
//! Shape kinds follow the ImageEn enum the original uses (1 line/text,
//! 2 rectangle, 3 ellipse, 5 polyline/polygon, 0x0A text box) plus the
//! two FSC-specific types it adds on top (100 Text, 200 Number/step
//! marker).

use egui::{Color32, Pos2, Rect, Vec2};

/// One annotation object.
#[derive(Clone, Debug)]
pub struct DrawObject {
    /// Monotonic id, assigned by the board (spec 05 §2.1 `OnNewObject`).
    pub id: u64,
    pub kind: Kind,
    pub geom: Geom,
    pub style: Style,
    pub text: TextSpec,
    /// Step-marker number (kind == Number only).
    pub number: u32,
    /// Step-badge appearance (kind == Number only, spec 07 §3).
    pub badge: BadgeSpec,
    /// Picture bitmap (kind == Picture only, spec 07 §11.1): top-down
    /// RGBA at the object's natural size, scaled to the geom box when
    /// painted.
    pub picture: Option<Picture>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// ImageEn kind 1: a 2-point line. FSC extends it with arrow heads.
    Line,
    /// ImageEn kind 2.
    Rect,
    /// ImageEn kind 3.
    Ellipse,
    /// ImageEn kind 5: polyline (closed == false) or polygon (true).
    Polygon,
    /// ImageEn 0x0A: text inside a rectangle or an ellipse.
    TextBox,
    /// FSC custom 100: free text.
    Text,
    /// FSC custom 200: step / marker number.
    Number,
    /// FSC extension of kind 1: line with an arrow head.
    Arrow,
    /// FSC eraser stroke (spec 07 §6): a pixel-edit stroke recorded as an
    /// object for undo / re-styling; the effect itself is applied to the
    /// pixel layer, not rendered as a shape.
    Eraser,
    /// FSC blur region (spec 07 §8): a rectangular drag creates a region
    /// that blurs / pixelates the pixels beneath it. Like the eraser, the
    /// effect is applied to the pixel layer; the object keeps the
    /// parameters so re-styling is possible.
    Blur,
    /// FSC picture object (spec 07 §11.1 Insert Image): a loaded image
    /// placed on the board as an object. Like the eraser and blur, the
    /// effect is rasterised, but unlike them the object keeps its bitmap
    /// (`picture`) so it can be moved / resized / re-styled until flatten.
    Picture,
    /// FSC Highlighter (DFM page 8, `BntMarker`): a translucent block
    /// with optional border, indent and pixelation. Drawn as a box.
    Highlighter,
    /// FSC Line Highlighter (DFM page 10, `BntLMarker`): a translucent
    /// two-point stroke with flat/round caps.
    LineMarker,
    /// FSC Bracket (DFM `BntBracket`): an L-shaped pair of arms around a
    /// box; `Style::style_index` selects one of the eight arm layouts.
    Bracket,
    /// FSC Magnifier (DFM `BntMagnifier`): a screen-lens object that
    /// renders the pixels under its box at 2x..4x.
    Magnifier,
    /// FSC Emoji object (DFM `BntEmoji`): one Unicode emoji scaled to
    /// the object box.
    Emoji,
    /// FSC Cursor object (DFM `CursorPopupMenu`): one of the 19 cursor
    /// glyphs drawn at the object box.
    Cursor,
}

impl Kind {
    /// The ImageEn kind number this maps to (spec 05 §2.1).
    #[cfg(test)]
    pub fn image_en_kind(self) -> u32 {
        match self {
            Kind::Line | Kind::Arrow => 1,
            Kind::Rect => 2,
            Kind::Ellipse => 3,
            Kind::Polygon => 5,
            Kind::TextBox => 0x0A,
            Kind::Text => 100,
            Kind::Number => 200,
            // The eraser stroke, the blur region and the picture object
            // are app-side records, not ImageEn shapes; 0 marks "no
            // vector face".
            Kind::Eraser | Kind::Blur | Kind::Picture => 0,
            // Highlighter / bracket / magnifier / emoji / cursor are
            // app-side annotation faces with no ImageEn vector kind.
            Kind::Highlighter
            | Kind::LineMarker
            | Kind::Bracket
            | Kind::Magnifier
            | Kind::Emoji
            | Kind::Cursor => 0,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Geom {
    /// Axis-aligned box. `round` is the corner radius, `oval` selects the
    /// ellipse variant of a text box (spec 05 §2.1, `0x599FC8`).
    Box {
        l: f32,
        t: f32,
        r: f32,
        b: f32,
        round: f32,
        oval: bool,
    },
    /// Point list. `closed` distinguishes polygon from polyline.
    Points { pts: Vec<Pos2>, closed: bool },
}

impl Geom {
    pub fn bounding(&self) -> Rect {
        match self {
            Geom::Box { l, t, r, b, .. } => {
                Rect::from_two_pos(Pos2::new(*l, *t), Pos2::new(*r, *b))
            }
            Geom::Points { pts, .. } => {
                let mut it = pts.iter();
                let Some(first) = it.next() else {
                    return Rect::NOTHING;
                };
                let mut rect = Rect::from_two_pos(*first, *first);
                for p in it {
                    rect.extend_with(*p);
                }
                rect
            }
        }
    }

    /// Move every point by `d`.
    pub fn translate(&mut self, d: Vec2) {
        match self {
            Geom::Box { l, t, r, b, .. } => {
                *l += d.x;
                *t += d.y;
                *r += d.x;
                *b += d.y;
            }
            Geom::Points { pts, .. } => {
                for p in pts.iter_mut() {
                    *p = Pos2::new(p.x + d.x, p.y + d.y);
                }
            }
        }
    }

    /// Resize by dragging handle `h` (0..8, see `handles`) by `d`.
    ///
    /// Deltas are already divided by zoom by the caller (spec 05 §3.2:
    /// "converts the pixel delta by 100/zoom"). Corner handles take both
    /// deltas, edge handles one.
    pub fn resize(&mut self, h: usize, d: Vec2) {
        let _ = self.resize_with_flip(h, d);
    }

    /// Resize by dragging handle `h` (0..8) by `d`, returning
    /// `(flipped_x, flipped_y)` when the dragged edge crossed the opposite
    /// edge so the caller can mirror `resize_handle` and keep dragging
    /// smoothly in the cursor's direction.
    pub fn resize_with_flip(&mut self, h: usize, d: Vec2) -> (bool, bool) {
        match self {
            Geom::Box { l, t, r, b, .. } => {
                match h {
                    0 => {
                        *l += d.x;
                        *t += d.y;
                    }
                    1 => {
                        *t += d.y;
                    }
                    2 => {
                        *r += d.x;
                        *t += d.y;
                    }
                    3 => {
                        *r += d.x;
                    }
                    4 => {
                        *r += d.x;
                        *b += d.y;
                    }
                    5 => {
                        *b += d.y;
                    }
                    6 => {
                        *l += d.x;
                        *b += d.y;
                    }
                    7 => {
                        *l += d.x;
                    }
                    _ => {}
                }
                let mut fx = false;
                let mut fy = false;
                // Keep the box sane: never let min cross max.
                if *l > *r {
                    std::mem::swap(l, r);
                    fx = true;
                }
                if *t > *b {
                    std::mem::swap(t, b);
                    fy = true;
                }
                (fx, fy)
            }
            Geom::Points { pts, .. } => {
                if pts.is_empty() {
                    return (false, false);
                }
                let old = {
                    let mut it = pts.iter();
                    let first = *it.next().unwrap();
                    let mut rect = Rect::from_two_pos(first, first);
                    for p in it {
                        rect.extend_with(*p);
                    }
                    rect
                };
                let (mut nl, mut nt, mut nr, mut nb) = (old.min.x, old.min.y, old.max.x, old.max.y);
                match h {
                    0 => {
                        nl += d.x;
                        nt += d.y;
                    }
                    1 => {
                        nt += d.y;
                    }
                    2 => {
                        nr += d.x;
                        nt += d.y;
                    }
                    3 => {
                        nr += d.x;
                    }
                    4 => {
                        nr += d.x;
                        nb += d.y;
                    }
                    5 => {
                        nb += d.y;
                    }
                    6 => {
                        nl += d.x;
                        nb += d.y;
                    }
                    7 => {
                        nl += d.x;
                    }
                    _ => {}
                }
                let old_w = old.width();
                let old_h = old.height();
                let new_w = nr - nl;
                let new_h = nb - nt;
                let n = pts.len();
                for (i, p) in pts.iter_mut().enumerate() {
                    let nx = if old_w.abs() > 1e-4 {
                        let tx = (p.x - old.min.x) / old_w;
                        nl + tx * new_w
                    } else if new_w.abs() > 1e-4 {
                        let tx = if n > 1 {
                            i as f32 / (n - 1) as f32
                        } else {
                            0.0
                        };
                        nl + tx * new_w
                    } else {
                        nl
                    };
                    let ny = if old_h.abs() > 1e-4 {
                        let ty = (p.y - old.min.y) / old_h;
                        nt + ty * new_h
                    } else if new_h.abs() > 1e-4 {
                        let ty = if n > 1 {
                            i as f32 / (n - 1) as f32
                        } else {
                            0.0
                        };
                        nt + ty * new_h
                    } else {
                        nt
                    };
                    *p = Pos2::new(nx, ny);
                }
                (nr < nl, nb < nt)
            }
        }
    }
}

/// Mirror a handle index across the vertical axis (left <-> right).
pub fn flip_handle_x(h: usize) -> usize {
    match h {
        0 => 2,
        2 => 0,
        3 => 7,
        7 => 3,
        4 => 6,
        6 => 4,
        other => other,
    }
}

/// Mirror a handle index across the horizontal axis (top <-> bottom).
pub fn flip_handle_y(h: usize) -> usize {
    match h {
        0 => 6,
        6 => 0,
        1 => 5,
        5 => 1,
        2 => 4,
        4 => 2,
        other => other,
    }
}

/// Canvas-selection shape (spec 07 §10.1 `SelectionMenu`): the global
/// shape tag `+0x15ac` decides how a Select Canvas drag draws and how
/// every selection operation (crop / fill / spotlight) interprets the
/// region. `Polygon` refuses the crop and spotlight operations in the
/// original, matched here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelShape {
    #[default]
    Rectangle,
    Oval,
    Freehand,
    Polygon,
    RoundRect,
}

/// The eight resize handles, in the order the original numbers them
/// (spec 05 §3.2: `0x5AFA14` returns the handle id).
pub const HANDLES: [(f32, f32); 8] = [
    (0.0, 0.0), // top-left
    (0.5, 0.0), // top
    (1.0, 0.0), // top-right
    (1.0, 0.5), // right
    (1.0, 1.0), // bottom-right
    (0.5, 1.0), // bottom
    (0.0, 1.0), // bottom-left
    (0.0, 0.5), // left
];

/// Which of the eight handles is under `p`, if any. `tol` is in screen px.
/// When multiple handle hit boxes overlap (e.g. rects smaller than `2 * tol`
/// on an axis), resolves deterministically to the nearest handle center.
pub fn handle_at(rect: Rect, p: Pos2, tol: f32) -> Option<usize> {
    let w = rect.width().max(1.0);
    let h = rect.height().max(1.0);
    let mut best: Option<(usize, f32)> = None;
    for (i, &(fx, fy)) in HANDLES.iter().enumerate() {
        let hx = rect.min.x + fx * w;
        let hy = rect.min.y + fy * h;
        let dx = p.x - hx;
        let dy = p.y - hy;
        if dx.abs() <= tol && dy.abs() <= tol {
            let d2 = dx * dx + dy * dy;
            if best.is_none_or(|(_, best_d2)| d2 < best_d2) {
                best = Some((i, d2));
            }
        }
    }
    best.map(|(i, _)| i)
}

// Variant names mirror Delphi TPenStyle dash patterns (Dash, DashDot, DashDotDot).
#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dash {
    Solid,
    Dot,
    Dash,
    DashDot,
    DashDotDot,
}

impl Dash {
    /// Segment pattern in units of the pen width; empty = solid.
    pub fn pattern(self) -> &'static [f32] {
        match self {
            Dash::Solid => &[],
            Dash::Dot => &[1.0, 2.0],
            Dash::Dash => &[4.0, 3.0],
            Dash::DashDot => &[4.0, 3.0, 1.0, 3.0],
            Dash::DashDotDot => &[4.0, 3.0, 1.0, 3.0, 1.0, 3.0],
        }
    }

    /// The original's object record stores a dash *code* 0..4 (`+0x38`,
    /// spec 06 §1.1). The display order is `0,1,3,4,2` (spec 06 §3.2 [C]).
    #[cfg(test)]
    pub fn code(self) -> u8 {
        match self {
            Dash::Solid => 0,
            Dash::Dash => 1,
            Dash::DashDot => 3,
            Dash::DashDotDot => 4,
            Dash::Dot => 2,
        }
    }

    /// Inverse of `code`.
    #[cfg(test)]
    pub fn from_code(code: u8) -> Dash {
        match code {
            0 => Dash::Solid,
            1 => Dash::Dash,
            3 => Dash::DashDot,
            4 => Dash::DashDotDot,
            _ => Dash::Dot,
        }
    }
}

/// The 5 dash items in the original's *display* order (spec 06 §3.2:
/// combo index 0..4 maps to codes 0,1,3,4,2).
///
/// code->pattern is a **[U] hypothesis** (the classic Delphi `TPenStyle`
/// order read as Solid, Dash, DashDot, DashDotDot, Dot); the pattern
/// *shape* values live in `Dash::pattern`. Listed for human verification,
/// not presented as fact.
pub const DASH_ORDER: [Dash; 5] = [
    Dash::Solid,
    Dash::Dash,
    Dash::DashDot,
    Dash::DashDotDot,
    Dash::Dot,
];

/// End-style combo item: the 10 entries of the original's end-style
/// dropdown. A/B are the object record's `+0x18`/`+0x19` bytes
/// (spec 06 §3.1, mapping verified [C]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndStyle {
    pub a: u8,
    pub b: u8,
    /// The `+0x194` special bit: only combo index 9 sets it.
    pub special: bool,
}

/// Spec 06 §3.1's verified mapping, in combo order.
pub const END_STYLES: [EndStyle; 10] = [
    EndStyle {
        a: 0,
        b: 0,
        special: false,
    }, // 0
    EndStyle {
        a: 0,
        b: 2,
        special: false,
    }, // 1
    EndStyle {
        a: 2,
        b: 2,
        special: false,
    }, // 2
    EndStyle {
        a: 0,
        b: 1,
        special: false,
    }, // 3
    EndStyle {
        a: 2,
        b: 1,
        special: false,
    }, // 4
    EndStyle {
        a: 1,
        b: 2,
        special: false,
    }, // 5
    EndStyle {
        a: 2,
        b: 0,
        special: false,
    }, // 6
    EndStyle {
        a: 1,
        b: 1,
        special: false,
    }, // 7
    EndStyle {
        a: 1,
        b: 0,
        special: false,
    }, // 8
    EndStyle {
        a: 1,
        b: 0,
        special: true,
    }, // 9
];

/// Spec 06's shadow block. The exact render maths is one of the eleven
/// open questions in spec 06 §14, so this stores the parameters and the
/// renderer applies a plain offset copy — flagged for the user to confirm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub on: bool,
    pub dx: f32,
    pub dy: f32,
    pub color: Color32,
    /// Softening radius in px (0 = hard copy). `TShadowSettings` exposes
    /// a blur control; the reverse spec keeps the exact kernel [U].
    pub blur: f32,
    /// Shadow opacity 0..100 (100 = the colour's own alpha).
    pub opacity: u8,
}

impl Default for Shadow {
    fn default() -> Self {
        Shadow {
            on: false,
            dx: 2.0,
            dy: 2.0,
            color: Color32::from_gray(96),
            blur: 0.0,
            opacity: 100,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    /// Pen width in image px. 0 is allowed: it selects hairline mode
    /// (object record `+0x30 = 5`, spec 06 §10.5 — the original's
    /// `PenWidthChange` maps width 0 to a 1-px hairline).
    pub pen_width: f32,
    /// Primary colour (object record `+0x2c`, "Color" swatch).
    pub pen_color: Color32,
    /// Fill colour (object record `+0x3c`, "Fill" swatch for filled
    /// shapes, "Outline" swatch for lines). `None` = hollow (brush style
    /// 1, `+0x40 = 1`).
    pub fill: Option<Color32>,
    pub dash: Dash,
    /// 0-100 % transparency (spec 05 §2.1). Object record `+0x14` stores
    /// the same value as 0..255 (`Round(pos/100*255)`, spec 06 §10.2);
    /// conversion happens at the boundary.
    pub transparency: u8,
    pub shadow: Shadow,
    /// Style index: "which of N variants" (line style, arrow-head style,
    /// marker style …), interpreted per tool page.
    pub style_index: u32,
    /// End-style combo index 0..9 (spec 06 §3.1). Only line-family
    /// objects consume it; the glyph geometry is [U] and rendered with
    /// placeholder caps.
    pub end_style: usize,
    /// Outline width in device px (object record `+0x1a0`, the "Outline"
    /// spin, 0..10). 0 = no outline.
    pub outline_width: u8,
    /// Outline colour (object record `+0x1a4`). The original's template
    /// reset writes `0x00ffffff` = white, so that is the default here.
    pub outline_color: Color32,
    /// Eraser brush diameter 1..60 (spec 07 §6.3 `EraserSize`). Only the
    /// eraser tool reads it.
    pub eraser_size: f32,
    /// Eraser effect: `true` = blur, `false` = pixelate. The two are a
    /// mutually exclusive radio group (spec 07 §6.1).
    pub eraser_blur: bool,
    /// Blur style: `true` = smooth, `false` = pixelated. Per-object bool
    /// (object record `+0x6b8`, spec 07 §8.2); the toolbar button glyph
    /// reflects the template's value.
    pub blur_style: bool,
    /// Blur strength level 0..3, rendered as 25% / 50% / 75% / 100%
    /// (object record `+0x6bc`, spec 07 §8.2). Maps to a kernel width in
    /// the rasteriser; the exact kernel maths is ImageEn's ([U]).
    pub blur_strength: u8,
    /// Blur shape: 0 = rectangle, 1 = rounded rectangle, 2 = oval
    /// (spec 07 §8.3, object record `+0x2e0`).
    pub blur_shape: u8,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            pen_width: 2.0,
            pen_color: Color32::from_rgb(255, 0, 0),
            fill: None,
            dash: Dash::Solid,
            transparency: 0,
            shadow: Shadow::default(),
            style_index: 0,
            end_style: 0,
            outline_width: 0,
            outline_color: Color32::WHITE,
            eraser_size: 8.0,
            eraser_blur: true,
            // Spec 07 §8.2: the DFM has no ItemIndex, so the code's
            // fallback clamps to 1 (= 50%) — the default follows suit.
            blur_style: true,
            blur_strength: 1,
            blur_shape: 0,
        }
    }
}

impl Style {
    /// Transparency 0..255 for the object record (`+0x14`), spec 06 §10.2.
    #[cfg(test)]
    pub fn transparency255(&self) -> u8 {
        (self.transparency as f32 / 100.0 * 255.0).round() as u8
    }

    /// Transparency percent from an object record value.
    #[cfg(test)]
    pub fn from_transparency255(v: u8) -> u8 {
        (v as f32 / 255.0 * 100.0).round() as u8
    }

    /// Does the width select hairline pen mode (spec 06 §10.5)?
    pub fn hairline(&self) -> bool {
        self.pen_width <= 0.5
    }

    /// Effective stroke width: hairline collapses to 1 px.
    pub fn effective_width(&self) -> f32 {
        if self.hairline() {
            1.0
        } else {
            self.pen_width.max(1.0)
        }
    }

    /// The end-style entry this style selects (spec 06 §3.1 table).
    pub fn end(&self) -> EndStyle {
        END_STYLES[self.end_style.min(9)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextSpec {
    pub text: String,
    pub font: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub color: Color32,
    pub outline_width: f32,
    pub outline_color: Color32,
    pub bg: bool,
    pub bg_color: Color32,
    pub align: Align,
    pub letter_spacing: f32,
    /// Line spacing in px between baselines (spec 07 §2.4 `TextSpace`,
    /// 0..60). 0 = font-driven line height.
    pub line_spacing: f32,
    /// Rectangular text box corner radius (spec 05 §2.1 `TextRoundCorner`).
    pub round: f32,
}

impl Default for TextSpec {
    fn default() -> Self {
        TextSpec {
            text: String::new(),
            font: "Tahoma".into(),
            size: 16.0,
            bold: false,
            italic: false,
            underline: false,
            color: Color32::from_rgb(255, 0, 0),
            outline_width: 0.0,
            outline_color: Color32::BLACK,
            bg: false,
            bg_color: Color32::WHITE,
            align: Align::Left,
            letter_spacing: 0.0,
            line_spacing: 0.0,
            round: 0.0,
        }
    }
}

/// Step-badge appearance (spec 07 §3.7). The stamp face is a glyph baked
/// into a bitmap; the renderer (`FUN_007be3b0`) receives three colours —
/// border, background, glyph — plus the shadow record.
#[derive(Clone, Debug, PartialEq)]
pub struct BadgeSpec {
    /// `true` = alphabetic variant (A..Z), `false` = numeric (0..99).
    /// The two record flags are mutually exclusive (spec 07 §3.2).
    pub is_letter: bool,
    /// Numeric value 0..99 (spec 07 §3.2 `NumberValue.Max`).
    pub value: u32,
    /// Letter 'A'..='Z' for the alphabetic variant (spec 07 §3.5).
    pub letter: char,
    /// Size level 0..2 (Small/Medium/Large, spec 07 §3.7 `NumberSize`).
    pub size_level: u8,
    /// Badge shape: circle or square (spec 07 §3.7 `NumberStyle`).
    pub round: bool,
    pub border: Color32,
    pub bg: Color32,
    pub font: Color32,
    pub shadow: Shadow,
}

impl Default for BadgeSpec {
    fn default() -> Self {
        BadgeSpec {
            is_letter: false,
            value: 1,
            letter: 'A',
            size_level: 1,
            round: true,
            border: Color32::WHITE,
            bg: Color32::from_rgb(0, 0, 255),
            font: Color32::WHITE,
            shadow: Shadow::default(),
        }
    }
}

impl BadgeSpec {
    /// The glyph the badge renders: the number or the letter.
    pub fn glyph(&self) -> String {
        if self.is_letter {
            self.letter.to_string()
        } else {
            self.value.to_string()
        }
    }

    /// Glyph font size for the given size level, in px at 100 % zoom.
    /// The original's three scale sets are emoji/stamp sizes; these are
    /// placeholder values pending human verification (spec 07 §3.7).
    pub fn font_size(&self) -> f32 {
        match self.size_level {
            0 => 12.0,
            2 => 28.0,
            _ => 18.0,
        }
    }
}

/// A picture object's bitmap (spec 07 §11.1). Kept separate from the
/// pixel layer so the object stays vector-ish until flatten: it can be
/// moved, resized (aspect-preserving on corners) and re-styled.
#[derive(Clone, Debug)]
pub struct Picture {
    /// Natural width in px.
    pub width: usize,
    /// Natural height in px.
    pub height: usize,
    /// Top-down RGBA, row-major, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl Picture {
    pub fn new(width: usize, height: usize, rgba: Vec<u8>) -> Self {
        Picture {
            width,
            height,
            rgba,
        }
    }
}

impl DrawObject {
    pub fn new(id: u64, kind: Kind, geom: Geom) -> Self {
        DrawObject {
            id,
            kind,
            geom,
            style: Style::default(),
            text: TextSpec::default(),
            number: 1,
            badge: BadgeSpec::default(),
            picture: None,
        }
    }

    /// Does `p` land on this object? Used for hit-testing (spec 05 §3.3).
    ///
    /// The original's hit maths lives in the closed-source ImageEn DLL, so
    /// this is a behavioural reimplementation: bbox test for filled shapes,
    /// distance-to-segment for lines/polylines, bbox for text.
    pub fn hit_test(&self, p: Pos2, tol: f32) -> bool {
        match &self.geom {
            Geom::Box { .. } => {
                let r = self.geom.bounding();
                r.expand(tol).contains(p)
            }
            // Picture objects carry a bitmap; the same bbox test as boxes.
            Geom::Points { pts, closed } => {
                let n = pts.len();
                if n == 0 {
                    return false;
                }
                let mut i = 0;
                loop {
                    let a = Pos2::new(pts[i].x, pts[i].y);
                    let b = Pos2::new(pts[(i + 1) % n].x, pts[(i + 1) % n].y);
                    if dist_to_segment(p, a, b) <= tol {
                        return true;
                    }
                    let last = if *closed { n } else { n - 1 };
                    i += 1;
                    if i >= last {
                        return false;
                    }
                }
            }
        }
    }
}

/// Distance from `p` to segment `a..b`.
pub fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 <= 1e-6 {
        return (p - a).length();
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_bounding_normalises_reversed_corners() {
        let g = Geom::Box {
            l: 10.0,
            t: 20.0,
            r: 4.0,
            b: 8.0,
            round: 0.0,
            oval: false,
        };
        let r = g.bounding();
        assert_eq!(r.min, Pos2::new(4.0, 8.0));
        assert_eq!(r.max, Pos2::new(10.0, 20.0));
    }

    #[test]
    fn resize_swaps_inverted_box() {
        let mut g = Geom::Box {
            l: 0.0,
            t: 0.0,
            r: 10.0,
            b: 10.0,
            round: 0.0,
            oval: false,
        };
        // Drag the right edge far past the left edge.
        g.resize(3, Vec2::new(-30.0, 0.0));
        let r = g.bounding();
        assert!(r.width() >= 0.0);
        assert!(r.min.x <= r.max.x);
    }

    #[test]
    fn handle_at_finds_corners_and_edges() {
        let r = Rect::from_two_pos(Pos2::new(0.0, 0.0), Pos2::new(100.0, 50.0));
        assert_eq!(handle_at(r, Pos2::new(0.0, 0.0), 5.0), Some(0));
        assert_eq!(handle_at(r, Pos2::new(100.0, 0.0), 5.0), Some(2));
        assert_eq!(handle_at(r, Pos2::new(100.0, 50.0), 5.0), Some(4));
        assert_eq!(handle_at(r, Pos2::new(0.0, 50.0), 5.0), Some(6));
        assert_eq!(handle_at(r, Pos2::new(50.0, 0.0), 5.0), Some(1));
        assert_eq!(handle_at(r, Pos2::new(50.0, 25.0), 5.0), None);
    }

    #[test]
    fn handle_at_prefers_nearest_center_on_small_rects() {
        // 20x20 rect (< 48 logical px): adjacent handles are 10 px apart while
        // tol is 12 px, so hit boxes overlap; every handle center must still
        // resolve to itself deterministically.
        let r = Rect::from_two_pos(Pos2::new(0.0, 0.0), Pos2::new(20.0, 20.0));
        let tol = crate::dpi::MIN_HANDLE_TOL_F32;
        for (i, &(fx, fy)) in HANDLES.iter().enumerate() {
            let c = Pos2::new(fx * 20.0, fy * 20.0);
            assert_eq!(handle_at(r, c, tol), Some(i), "handle {i} center");
        }
        // Slightly closer to top-midpoint (10, 0) than top-left (0, 0).
        assert_eq!(handle_at(r, Pos2::new(7.0, 0.0), tol), Some(1));
        // Slightly closer to top-left (0, 0) than top-midpoint (10, 0).
        assert_eq!(handle_at(r, Pos2::new(3.0, 0.0), tol), Some(0));
    }

    #[test]
    fn segment_hit_test() {
        let a = Pos2::new(0.0, 0.0);
        let b = Pos2::new(10.0, 0.0);
        assert!(dist_to_segment(Pos2::new(5.0, 1.0), a, b) < 1.1);
        assert!(dist_to_segment(Pos2::new(5.0, 5.0), a, b) > 4.9);
        // Degenerate segment falls back to point distance.
        assert!((dist_to_segment(Pos2::new(3.0, 4.0), a, a) - 5.0).abs() < 1e-3);
    }

    #[test]
    fn object_hit_test_respects_tolerance() {
        let mut o = DrawObject::new(
            1,
            Kind::Rect,
            Geom::Box {
                l: 0.0,
                t: 0.0,
                r: 10.0,
                b: 10.0,
                round: 0.0,
                oval: false,
            },
        );
        assert!(o.hit_test(Pos2::new(5.0, 5.0), 0.0));
        assert!(!o.hit_test(Pos2::new(15.0, 5.0), 0.0));
        assert!(o.hit_test(Pos2::new(15.0, 5.0), 6.0));
        let _ = &mut o;
    }

    #[test]
    fn image_en_kinds_match_spec() {
        assert_eq!(Kind::Line.image_en_kind(), 1);
        assert_eq!(Kind::Rect.image_en_kind(), 2);
        assert_eq!(Kind::Ellipse.image_en_kind(), 3);
        assert_eq!(Kind::Polygon.image_en_kind(), 5);
        assert_eq!(Kind::TextBox.image_en_kind(), 0x0A);
        assert_eq!(Kind::Text.image_en_kind(), 100);
        assert_eq!(Kind::Number.image_en_kind(), 200);
    }

    /// Spec 06 §3.1's verified table, index -> (A, B).
    #[test]
    fn end_style_table_matches_spec_06_3_1() {
        let expect: [(u8, u8); 10] = [
            (0, 0),
            (0, 2),
            (2, 2),
            (0, 1),
            (2, 1),
            (1, 2),
            (2, 0),
            (1, 1),
            (1, 0),
            (1, 0),
        ];
        for (i, e) in END_STYLES.iter().enumerate() {
            assert_eq!((e.a, e.b), expect[i], "combo index {i}");
        }
        // Only index 9 carries the special bit.
        for (i, e) in END_STYLES.iter().enumerate() {
            assert_eq!(e.special, i == 9, "special bit at index {i}");
        }
    }

    /// Spec 06 §3.2: display order is codes 0,1,3,4,2.
    #[test]
    fn dash_order_and_code_round_trip() {
        let expect: [u8; 5] = [0, 1, 3, 4, 2];
        for (i, d) in DASH_ORDER.iter().enumerate() {
            assert_eq!(d.code(), expect[i], "display slot {i}");
        }
        for d in DASH_ORDER {
            assert_eq!(Dash::from_code(d.code()), d);
        }
    }

    #[test]
    fn hairline_collapses_width_to_one() {
        let mut s = Style::default();
        assert!(!s.hairline());
        s.pen_width = 0.0;
        assert!(s.hairline());
        assert_eq!(s.effective_width(), 1.0);
        s.pen_width = 6.0;
        assert_eq!(s.effective_width(), 6.0);
    }

    #[test]
    fn transparency_round_trips_through_255() {
        // Spec 06 §10.2: Round(pos / 100 * 255).
        let mut s = Style {
            transparency: 50,
            ..Default::default()
        };
        assert_eq!(s.transparency255(), 128); // 127.5 rounds to 128
        assert_eq!(Style::from_transparency255(128), 50);
        s.transparency = 0;
        assert_eq!(s.transparency255(), 0);
        s.transparency = 100;
        assert_eq!(s.transparency255(), 255);
        assert_eq!(Style::from_transparency255(255), 100);
    }
}
