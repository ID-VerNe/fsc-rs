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
}

impl Kind {
    /// The ImageEn kind number this maps to (spec 05 §2.1).
    pub fn image_en_kind(self) -> u32 {
        match self {
            Kind::Line | Kind::Arrow => 1,
            Kind::Rect => 2,
            Kind::Ellipse => 3,
            Kind::Polygon => 5,
            Kind::TextBox => 0x0A,
            Kind::Text => 100,
            Kind::Number => 200,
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
        match self {
            Geom::Box { l, t, r, b, .. } => {
                match h {
                    0 => { *l += d.x; *t += d.y; }
                    1 => { *t += d.y; }
                    2 => { *r += d.x; *t += d.y; }
                    3 => { *r += d.x; }
                    4 => { *r += d.x; *b += d.y; }
                    5 => { *b += d.y; }
                    6 => { *l += d.x; *b += d.y; }
                    7 => { *l += d.x; }
                    _ => {}
                }
                // Keep the box sane: never let min cross max.
                if *l > *r {
                    std::mem::swap(l, r);
                }
                if *t > *b {
                    std::mem::swap(t, b);
                }
            }
            Geom::Points { pts, .. } => {
                let idx = h.min(pts.len().saturating_sub(1));
                if let Some(p) = pts.get_mut(idx) {
                    *p = Pos2::new(p.x + d.x, p.y + d.y);
                }
            }
        }
    }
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
pub fn handle_at(rect: Rect, p: Vec2, tol: f32) -> Option<usize> {
    let w = rect.width().max(1.0);
    let h = rect.height().max(1.0);
    for (i, &(fx, fy)) in HANDLES.iter().enumerate() {
        let hx = rect.min.x + fx * w;
        let hy = rect.min.y + fy * h;
        if (p.x - hx).abs() <= tol && (p.y - hy).abs() <= tol {
            return Some(i);
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dash {
    Solid,
    Dot,
    Dash,
    DashDot,
    LongDash,
}

impl Dash {
    /// Segment pattern in units of the pen width; empty = solid.
    pub fn pattern(self) -> &'static [f32] {
        match self {
            Dash::Solid => &[],
            Dash::Dot => &[1.0, 2.0],
            Dash::Dash => &[4.0, 3.0],
            Dash::DashDot => &[4.0, 3.0, 1.0, 3.0],
            Dash::LongDash => &[8.0, 4.0],
        }
    }
}

/// Spec 06's shadow block. The exact render maths is one of the eleven
/// open questions in spec 06 §14, so this stores the parameters and the
/// renderer applies a plain offset copy — flagged for the user to confirm.
#[derive(Clone, Copy, Debug)]
pub struct Shadow {
    pub on: bool,
    pub dx: f32,
    pub dy: f32,
    pub color: Color32,
}

impl Default for Shadow {
    fn default() -> Self {
        Shadow { on: false, dx: 2.0, dy: 2.0, color: Color32::from_gray(96) }
    }
}

#[derive(Clone, Debug)]
pub struct Style {
    pub pen_width: f32,
    pub pen_color: Color32,
    pub fill: Option<Color32>,
    pub dash: Dash,
    /// 0-100 % (spec 05 §2.1).
    pub transparency: u8,
    pub shadow: Shadow,
    /// Style index: "which of N variants" (line style, arrow-head style,
    /// marker style …), interpreted per tool page.
    pub style_index: u32,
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
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug)]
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
            round: 0.0,
        }
    }
}

impl DrawObject {
    pub fn new(id: u64, kind: Kind, geom: Geom) -> Self {
        DrawObject { id, kind, geom, style: Style::default(), text: TextSpec::default(), number: 1 }
    }

    /// Does `p` land on this object? Used for hit-testing (spec 05 §3.3).
    ///
    /// The original's hit maths lives in the closed-source ImageEn DLL, so
    /// this is a behavioural reimplementation: bbox test for filled shapes,
    /// distance-to-segment for lines/polylines, bbox for text.
    pub fn hit_test(&self, p: Vec2, tol: f32) -> bool {
        let p = Pos2::new(p.x, p.y);
        match &self.geom {
            Geom::Box { .. } => {
                let r = self.geom.bounding();
                r.expand(tol).contains(p)
            }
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

/// One undo entry (spec 05 §5.2).
///
/// Vector mutations snapshot the whole object list — small, and it makes
/// undo/redo trivially correct. Pixel operations snapshot the base bitmap,
/// which is what the spec asks for ("bitmap snapshots for pixel ops").
#[derive(Clone)]
pub enum UndoEntry {
    Objects(Vec<DrawObject>),
    Pixels(Vec<u8>),
    /// Text editing is one entry per *session*, not per keystroke.
    TextSession { before: Box<DrawObject>, after: Box<DrawObject> },
}

impl std::fmt::Debug for UndoEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UndoEntry::Objects(v) => write!(f, "Objects({})", v.len()),
            UndoEntry::Pixels(_) => write!(f, "Pixels"),
            UndoEntry::TextSession { .. } => write!(f, "TextSession"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_bounding_normalises_reversed_corners() {
        let g = Geom::Box { l: 10.0, t: 20.0, r: 4.0, b: 8.0, round: 0.0, oval: false };
        let r = g.bounding();
        assert_eq!(r.min, Pos2::new(4.0, 8.0));
        assert_eq!(r.max, Pos2::new(10.0, 20.0));
    }

    #[test]
    fn resize_swaps_inverted_box() {
        let mut g = Geom::Box { l: 0.0, t: 0.0, r: 10.0, b: 10.0, round: 0.0, oval: false };
        // Drag the right edge far past the left edge.
        g.resize(3, Vec2::new(-30.0, 0.0));
        let r = g.bounding();
        assert!(r.width() >= 0.0);
        assert!(r.min.x <= r.max.x);
    }

    #[test]
    fn handle_at_finds_corners_and_edges() {
        let r = Rect::from_two_pos(Pos2::new(0.0, 0.0), Pos2::new(100.0, 50.0));
        assert_eq!(handle_at(r, Vec2::new(0.0, 0.0), 5.0), Some(0));
        assert_eq!(handle_at(r, Vec2::new(100.0, 0.0), 5.0), Some(2));
        assert_eq!(handle_at(r, Vec2::new(100.0, 50.0), 5.0), Some(4));
        assert_eq!(handle_at(r, Vec2::new(0.0, 50.0), 5.0), Some(6));
        assert_eq!(handle_at(r, Vec2::new(50.0, 0.0), 5.0), Some(1));
        assert_eq!(handle_at(r, Vec2::new(50.0, 25.0), 5.0), None);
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
        let mut o = DrawObject::new(1, Kind::Rect, Geom::Box {
            l: 0.0, t: 0.0, r: 10.0, b: 10.0, round: 0.0, oval: false,
        });
        assert!(o.hit_test(Vec2::new(5.0, 5.0), 0.0));
        assert!(!o.hit_test(Vec2::new(15.0, 5.0), 0.0));
        assert!(o.hit_test(Vec2::new(15.0, 5.0), 6.0));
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
}