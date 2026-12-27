//! The Draw page's UI shell, aligned with `dfm/TTEXTBOARD.json`:
//!
//! ```text
//! +--------------------------------------------------------------+
//! | rail |                    canvas                    | action |
//! |  60  |                                            |  205   |
//! |      +--------------------------------------------+         |
//! |      |            option page (80 high)           |         |
//! +--------------------------------------------------------------+
//! ```
//!
//! `TTextBoard` is 1182x572 at 96 dpi; `ToolbarPanel` is the 60-px left
//! rail, `ImageEnV` the 916x479 canvas, `PagesPanel` the 1119x80 bottom
//! page control, and the OK/Cancel column sits at x=997 (spec 04 §5.2,
//! 05 §1.3). The earlier implementation stacked a horizontal toolbar over
//! an inline option row; at 4 wrapped rows the options painted on top of
//! the last row (issue #7). Absolute rects make overlap impossible.
//!
//! Every option page is chosen from the active tool or the single
//! selected object (spec 06 §1.4/§1.5's automatic `Pages` switching),
//! instead of showing one flat panel for every tool.

use super::*;
use crate::config::IconSize;
use crate::editor::board::Tool;
use crate::editor::model::{Align, Kind, SelShape, DASH_ORDER};
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};

/// Rail button edge for a tier. `Small`/`Medium`/`Large` stay in 2 columns
/// (26/27/28 px); `XL` widens to 3 columns so 34 px buttons still fit the
mod icons;
mod pages;
mod rail;
#[cfg(test)]
mod tests;

use rail::shortcut_tool;

/// minimum 560 px viewport height without clamping (issue #14 / #22).
pub(super) fn rail_button(icon: IconSize) -> f32 {
    match icon {
        IconSize::Small => 26.0,
        IconSize::Medium => 27.0,
        IconSize::Large => 28.0,
        IconSize::XL => 34.0,
    }
}

/// Number of button columns in the left tool rail for a tier.
pub(super) fn rail_columns(icon: IconSize) -> usize {
    if matches!(icon, IconSize::XL) {
        3
    } else {
        2
    }
}

/// Rail width for a tier: `cols` button columns plus 3 px side margins and
/// 2 px inter-column gaps. `Small` reproduces the DFM 60 px rail.
pub(super) fn rail_width(icon: IconSize) -> f32 {
    let btn = rail_button(icon);
    let cols = rail_columns(icon);
    3.0 * 2.0 + cols as f32 * btn + (cols - 1) as f32 * 2.0
}
pub(super) const ACTION_W: f32 = 205.0;
pub(super) const PAGES_H: f32 = 80.0;
/// `ImageEnV` ends at y=479 and `PagesPanel` starts at y=482.
const PAGE_GAP: f32 = 3.0;
/// `PagesPanel` ends at y=562, leaving 10 px to the 572-px client edge.
const PAGES_BOTTOM_MARGIN: f32 = 10.0;

/// DFM action-column buttons (`TTextBoard`): `BntOK` 73×30 @ (997,38),
/// `BntCancel` 73×25 @ (997,73). The action column left edge is x=977, so
/// the inner left inset is 20 px; OK top is 38 and the OK→Cancel gap is 5.
/// `BntSaveAs`/`BntToClipboard`/`BntEditor` are tracked under issue #9
/// NIT-6 (missing original-program evidence).
pub(super) const ACTION_BTN_W: f32 = 73.0;
pub(super) const OK_H: f32 = 30.0;
pub(super) const CANCEL_H: f32 = 25.0;
const ACTION_INSET_X: f32 = 20.0;
const ACTION_INSET_Y: f32 = 6.0;
const OK_TOP: f32 = 38.0;
const OK_CANCEL_GAP: f32 = 5.0;

/// One candidate face in the CJK fallback chain: its egui font name and the
/// runtime-only path under `C:\Windows\Fonts`. Font binaries are never
/// copied into the repo (issue #13).
struct CjkFace {
    name: &'static str,
    path: &'static str,
}

/// Ordered CJK faces tried at startup. A missing or unparseable file is
/// skipped; egui's built-in faces remain as the final fallback.
const CJK_FACES: &[CjkFace] = &[
    CjkFace {
        name: "msyh",
        path: r"C:\Windows\Fonts\msyh.ttc",
    },
    CjkFace {
        name: "simhei",
        path: r"C:\Windows\Fonts\simhei.ttf",
    },
    CjkFace {
        name: "simsun",
        path: r"C:\Windows\Fonts\simsun.ttc",
    },
];

/// Read a system font and gate it on parseability.
///
/// epaint panics when a face fails to parse (`Family::new`), so an
/// unreadable file must be dropped here instead of reaching `FontDefinitions`.
/// A `.ttc` is a collection; face 0 is the regular weight.
fn load_system_font(path: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    let _ = ab_glyph::FontRef::try_from_slice(&bytes).ok()?;
    Some(bytes)
}

/// Append the successfully parsed CJK faces to both families' fallback
/// chains. Kept pure so the "all faces missing" path can be unit-tested
/// without an egui `Context`.
fn attach_cjk_fallback(fonts: &mut egui::FontDefinitions, cjk_names: &[String]) {
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        if let Some(list) = fonts.families.get_mut(&family) {
            list.extend(cjk_names.iter().cloned());
        }
    }
}

/// Build the Draw-page font definitions: Tahoma as the Latin primary, then
/// the loaded CJK system faces as fallback. Extracted from `install_theme`
/// so the assembled fallback chain can be unit-tested without an egui
/// `Context` (issue #13).
fn build_font_definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(bytes) = load_system_font(r"C:\Windows\Fonts\tahoma.ttf") {
        fonts.font_data.insert(
            "tahoma".to_owned(),
            egui::FontData::from_owned(bytes).into(),
        );
        if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            list.insert(0, "tahoma".to_owned());
        }
    }

    let mut cjk_names: Vec<String> = Vec::new();
    for face in CJK_FACES {
        if let Some(bytes) = load_system_font(face.path) {
            fonts.font_data.insert(
                face.name.to_owned(),
                egui::FontData::from_owned(bytes).into(),
            );
            cjk_names.push(face.name.to_owned());
        }
    }
    attach_cjk_fallback(&mut fonts, &cjk_names);
    fonts
}

/// Absolute `TTextBoard` split. At 1182×572 and 1.0x text scale this is
/// exactly `ImageEnV` 61,0 916×479 and `PagesPanel` 61,482 1119×80; the 3-px
/// gap and the 10-px bottom margin are DFM geometry, not slack. Below the
/// declared minimum viewport the ratios clamp, but the bottom strip keeps its
/// order.
#[cfg(test)]
fn panel_layout(vp: Rect, tier: IconSize) -> (Rect, Rect, Rect, Rect) {
    panel_layout_scaled(vp, tier, 1.0)
}

/// Text-scale-aware `TTextBoard` split. Scales the action column width and
/// option strip height with `text_scale` (clamped to `1.0..=2.0`) while
/// reserving usable canvas area down to `[640.0, 400.0]`.
pub(super) fn panel_layout_scaled(
    vp: Rect,
    tier: IconSize,
    text_scale: f32,
) -> (Rect, Rect, Rect, Rect) {
    let s = text_scale.clamp(1.0, 2.0);
    let rail_w = rail_width(tier).min((vp.width() * 0.16).max(44.0));
    let action_cap = if s > 1.0 {
        (vp.width() * 0.34).max(150.0)
    } else {
        (vp.width() * 0.28).max(150.0)
    };
    let action_w = (ACTION_W * s).min(action_cap);
    let pages_cap = if s > 1.0 {
        (vp.height() * 0.32).max(60.0)
    } else {
        (vp.height() * 0.24).max(60.0)
    };
    let pages_h = (PAGES_H * s).min(pages_cap);
    let canvas_bottom = (vp.max.y - pages_h - PAGES_BOTTOM_MARGIN - PAGE_GAP).max(vp.min.y + 120.0);
    let page_top = canvas_bottom + PAGE_GAP;
    let page_bottom = (page_top + pages_h).min(vp.max.y);
    let rail = Rect::from_min_max(vp.min, egui::pos2(vp.min.x + rail_w, vp.max.y));
    let action = Rect::from_min_max(
        egui::pos2(vp.max.x - action_w, vp.min.y),
        egui::pos2(vp.max.x, canvas_bottom),
    );
    let page = Rect::from_min_max(
        egui::pos2(vp.min.x + rail_w + 1.0, page_top),
        egui::pos2(vp.max.x - 2.0, page_bottom),
    );
    let canvas = Rect::from_min_max(
        egui::pos2(vp.min.x + rail_w + 1.0, vp.min.y),
        egui::pos2(
            (vp.max.x - action_w).max(vp.min.x + rail_w + 1.0),
            canvas_bottom,
        ),
    );
    (rail, action, page, canvas)
}

/// Apply the Draw UI text scale (`1.0..=2.0`) to egui `Style` text styles and
/// widget spacing. At `1.0` this reproduces the exact baseline Tahoma metrics.
pub(super) fn apply_ui_text_scale(style: &mut egui::Style, scale: f32) {
    let s = scale.clamp(1.0, 2.0);
    style.spacing.item_spacing = egui::vec2(5.0 * s, 4.0 * s);
    style.spacing.button_padding = egui::vec2(6.0 * s, 2.0 * s);
    style.spacing.interact_size.y = crate::dpi::MIN_TARGET_F32 * s;
    style.spacing.slider_width = 70.0 * s;
    style.text_styles = [
        (egui::TextStyle::Small, FontId::proportional(9.5 * s)),
        (egui::TextStyle::Body, FontId::proportional(11.0 * s)),
        (egui::TextStyle::Button, FontId::proportional(11.0 * s)),
        (egui::TextStyle::Heading, FontId::proportional(12.5 * s)),
        (egui::TextStyle::Monospace, FontId::monospace(10.0 * s)),
    ]
    .into();
}

/// Canvas viewport size for a tier. The rail side must follow the single
/// `rail_width` derivation (issue #22), not a fixed 60 px constant.
pub(super) fn canvas_view_size(vp: Rect, tier: IconSize) -> Vec2 {
    let rail_w = rail_width(tier);
    Vec2::new(
        (vp.width() - rail_w - ACTION_W).max(60.0),
        (vp.height() - PAGES_H).max(60.0),
    )
}
const INK: Color32 = crate::theme::ThemePalette::LIGHT_DEFAULT.ink.to_color32();

/// Draw-page colours from the preview settings (spec 04 §5.2).
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    /// `EditorBackgroundColor`, default 0xC8C8C8.
    pub mat: Color32,
    /// `EditorChessBoard`, default false.
    pub chess: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            mat: Color32::from_rgb(0xC8, 0xC8, 0xC8),
            chess: false,
        }
    }
}

impl Theme {
    pub fn from_settings(s: &crate::config::ProgramSettings) -> Theme {
        let mut t = Theme::default();
        if let Some(v) = s.editor_background_color {
            // COLORREF: 0x00BBGGRR.
            let v = v as u32;
            t.mat = Color32::from_rgb(
                (v & 0xFF) as u8,
                ((v >> 8) & 0xFF) as u8,
                ((v >> 16) & 0xFF) as u8,
            );
        }
        if let Some(v) = s.editor_chess_board {
            t.chess = v;
        }
        t
    }
}

/// One visible `Pages` tab (spec 06 §1.4 page table). The enum is the
/// mapping target; `PAGES` in the original has 27 tabs, this model has a
/// tab for every implemented tool plus the selected-object pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageId {
    Ready,
    TextBox,
    TextOval,
    TextPlain,
    Step,
    StepABC,
    Line,
    Pencil,
    LLine,
    PLine,
    FancyLine,
    Rect,
    RectFill,
    Oval,
    OvalFill,
    Polygon,
    Image,
    SelectCanvas,
    Fill,
    Eraser,
    Blur,
    Highlighter,
    LineHighlighter,
    Bracket,
    Magnifier,
    Emoji,
    Cursor,
}

impl PageId {
    /// The 27 `TTntPageControl.Pages` tabs of TTEXTBOARD, in DFM order.
    #[cfg(test)]
    const ALL: [PageId; 27] = [
        PageId::Ready,
        PageId::TextBox,
        PageId::Step,
        PageId::StepABC,
        PageId::TextOval,
        PageId::TextPlain,
        PageId::Line,
        PageId::Pencil,
        PageId::LLine,
        PageId::PLine,
        PageId::FancyLine,
        PageId::Rect,
        PageId::RectFill,
        PageId::Oval,
        PageId::OvalFill,
        PageId::Polygon,
        PageId::Image,
        PageId::SelectCanvas,
        PageId::Fill,
        PageId::Eraser,
        PageId::Blur,
        PageId::Highlighter,
        PageId::LineHighlighter,
        PageId::Bracket,
        PageId::Magnifier,
        PageId::Emoji,
        PageId::Cursor,
    ];

    /// Resource key for the option-page header; resolved through i18n.
    fn title_key(self) -> &'static str {
        match self {
            PageId::Ready => "page.ready",
            PageId::TextBox => "page.text_box",
            PageId::TextOval => "page.text_oval",
            PageId::TextPlain => "page.text_plain",
            PageId::Step => "page.step",
            PageId::StepABC => "page.step_abc",
            PageId::Line => "page.line",
            PageId::Pencil => "page.pencil",
            PageId::LLine => "page.lline",
            PageId::PLine => "page.pline",
            PageId::FancyLine => "page.fancy_line",
            PageId::Rect => "page.rect",
            PageId::RectFill => "page.rect_fill",
            PageId::Oval => "page.oval",
            PageId::OvalFill => "page.oval_fill",
            PageId::Polygon => "page.polygon",
            PageId::Image => "page.image",
            PageId::SelectCanvas => "page.select_canvas",
            PageId::Fill => "page.fill",
            PageId::Eraser => "page.eraser",
            PageId::Blur => "page.blur",
            PageId::Highlighter => "page.highlighter",
            PageId::LineHighlighter => "page.line_highlighter",
            PageId::Bracket => "page.bracket",
            PageId::Magnifier => "page.magnifier",
            PageId::Emoji => "page.emoji",
            PageId::Cursor => "page.cursor",
        }
    }

    fn title(self) -> &'static str {
        crate::i18n::t(self.title_key())
    }

    /// The page a tool arms (spec 06 §1.4's `SetPage` table, restricted
    /// to the tools this model implements).
    fn from_tool(t: Tool) -> PageId {
        match t {
            Tool::Select => PageId::Ready,
            Tool::SelectImage => PageId::SelectCanvas,
            Tool::Text => PageId::TextPlain,
            Tool::TextRectBox => PageId::TextBox,
            Tool::TextOvalBox => PageId::TextOval,
            Tool::Number => PageId::Step,
            Tool::Line => PageId::Line,
            Tool::Line2 => PageId::FancyLine,
            Tool::Polyline => PageId::Pencil,
            Tool::LLine => PageId::LLine,
            Tool::PLine => PageId::PLine,
            Tool::Rectangle1 => PageId::Rect,
            Tool::Rectangle2 => PageId::RectFill,
            Tool::Ellipse1 => PageId::Oval,
            Tool::Ellipse2 => PageId::OvalFill,
            Tool::Polygon => PageId::Polygon,
            Tool::FloodFill => PageId::Fill,
            Tool::Eraser => PageId::Eraser,
            Tool::Blur => PageId::Blur,
            Tool::Marker => PageId::Highlighter,
            Tool::LMarker => PageId::LineHighlighter,
            Tool::Bracket => PageId::Bracket,
            Tool::Magnifier => PageId::Magnifier,
        }
    }

    /// The page of a selected object (spec 06 §1.5: switching the
    /// selection switches the page, same as `SetPage`).
    fn from_object(o: &model::DrawObject) -> PageId {
        match o.kind {
            Kind::Text => PageId::TextPlain,
            Kind::TextBox => {
                let oval = matches!(&o.geom, Geom::Box { oval: true, .. });
                if oval {
                    PageId::TextOval
                } else {
                    PageId::TextBox
                }
            }
            Kind::Number => {
                if o.badge.is_letter {
                    PageId::StepABC
                } else {
                    PageId::Step
                }
            }
            Kind::Picture => PageId::Image,
            Kind::Blur => PageId::Blur,
            Kind::Eraser => PageId::Eraser,
            Kind::Rect => {
                if o.style.fill.is_some() {
                    PageId::RectFill
                } else {
                    PageId::Rect
                }
            }
            Kind::Ellipse => {
                if o.style.fill.is_some() {
                    PageId::OvalFill
                } else {
                    PageId::Oval
                }
            }
            Kind::Polygon => PageId::Polygon,
            Kind::Line | Kind::Arrow => PageId::Line,
            Kind::LineMarker => PageId::LineHighlighter,
            Kind::Highlighter => PageId::Highlighter,
            Kind::Bracket => PageId::Bracket,
            Kind::Magnifier => PageId::Magnifier,
            Kind::Emoji => PageId::Emoji,
            Kind::Cursor => PageId::Cursor,
        }
    }
}

/// The rail's items in `TTextBoard` order: tools first, then the page
/// actions (`BntDelete`, `BntUndo`, `BntRedo`), then zoom/print. The four
/// placeholders remain visible but disabled (issue #6 N4 / #7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RailItem {
    Tool(Tool),
    InsertImage,
    ExpandCanvas,
    Delete,
    Undo,
    Redo,
    ZoomIn,
    ZoomOut,
    ActualSize,
    Fit,
}

use RailItem::*;
use Tool as T;

/// 2-column rail, grouped by family with a 6-px gap and a separator line
/// (17 rows = 476 px, fits the 572-px DFM window and the 560-px min).
const RAIL: &[&[RailItem]] = &[
    &[Tool(T::Select), Tool(T::SelectImage)],
    &[
        Tool(T::TextRectBox),
        Tool(T::Text),
        Tool(T::TextOvalBox),
        Tool(T::Number),
    ],
    &[
        Tool(T::Line),
        Tool(T::Line2),
        Tool(T::Polyline),
        Tool(T::LLine),
        Tool(T::PLine),
        Tool(T::Bracket),
    ],
    &[
        Tool(T::Rectangle1),
        Tool(T::Rectangle2),
        Tool(T::Ellipse1),
        Tool(T::Ellipse2),
        Tool(T::Polygon),
    ],
    &[
        Tool(T::LMarker),
        Tool(T::Marker),
        Tool(T::FloodFill),
        Tool(T::Eraser),
        Tool(T::Blur),
        Tool(T::Magnifier),
    ],
    &[InsertImage, ExpandCanvas],
    &[Delete, Undo, Redo],
    &[ZoomIn, ZoomOut, ActualSize, Fit],
];

/// Max width of an icon tooltip; longer text wraps instead of being elided.
const TIP_MAX_WIDTH: f32 = 220.0;
/// Gap between the icon rect and its tooltip.
const TIP_GAP: f32 = 8.0;

/// `Frame::popup` inner margin in egui 0.38: `Frame::popup` builds its frame
/// with `style.spacing.menu_margin`, and `Spacing::default()` sets
/// `menu_margin: Margin::same(6)` — 6 px on every side (12 px horizontal,
/// 12 px vertical). Sources: egui-0.38.0 `src/containers/frame.rs:213-220`,
/// `src/style/spacing.rs:119`.
const TIP_POPUP_INNER_MARGIN: f32 = 6.0;
/// Real text wrap width inside the popup: the popup frame eats 2·6 px of
/// horizontal content width, so the estimate wraps no wider than the content
/// area actually offers. Kept conservative (narrower) so the estimated
/// wrapped height never under-estimates the real galley.
const TIP_CONTENT_WIDTH: f32 = TIP_MAX_WIDTH - 2.0 * TIP_POPUP_INNER_MARGIN;

/// Decide where a hover tooltip for an icon should be placed.
///
/// The tooltip defaults to above the icon, centered on it; it flips below
/// when there is no room at the top, and its anchor is clamped horizontally
/// so it never leaves `screen`.
///
/// `tip_w`/`tip_h` are the tooltip's estimated wrapped size. Returns the
/// anchor position and the [`RectAlign`] that aligns the tooltip rect to it.
fn tooltip_placement(icon: Rect, screen: Rect, tip_w: f32, tip_h: f32) -> (Pos2, egui::RectAlign) {
    // Clamp the anchor center horizontally; when the tooltip is (unusually)
    // wider than the screen, center it instead of clamping an impossible range.
    let half = tip_w / 2.0;
    let (min_x, max_x) = if screen.width() <= tip_w {
        (screen.center().x, screen.center().x)
    } else {
        (screen.left() + half, screen.right() - half)
    };
    let anchor_x = icon.center().x.clamp(min_x, max_x);

    let above_fits = icon.top() - TIP_GAP - tip_h >= screen.top();
    let below_fits = icon.bottom() + TIP_GAP + tip_h <= screen.bottom();

    // When neither side fits, keep the side with the most vertical room.
    let place_above = match (above_fits, below_fits) {
        (true, _) => true,
        (false, true) => false,
        (false, false) => icon.top() - screen.top() >= screen.bottom() - icon.bottom(),
    };

    if place_above {
        (
            Pos2::new(anchor_x, icon.top() - TIP_GAP),
            egui::RectAlign::TOP,
        )
    } else {
        (
            Pos2::new(anchor_x, icon.bottom() + TIP_GAP),
            egui::RectAlign::BOTTOM,
        )
    }
}

/// Reconstruct the tooltip rect from a [`tooltip_placement`] result.
/// Test-only geometry helper; the production popup lays the area out itself.
#[cfg(test)]
fn tooltip_rect(anchor: Pos2, align: egui::RectAlign, size: Vec2) -> Rect {
    align.align_rect(&Rect::from_pos(anchor), size, 0.0)
}

/// Show a hover tooltip for a widget, placed above it (flipping below near the
/// top edge) and clamped inside the window. `widget_rect` is the widget's
/// screen rect used for placement. Shared with the host's colour swatch so
/// every hover tooltip uses the same placement strategy (issue #49).
pub(super) fn widget_tooltip(ui: &Ui, resp: &egui::Response, text: &str, widget_rect: Rect) {
    if !resp.hovered() {
        return;
    }
    let ctx = ui.ctx();
    let screen = ctx.viewport_rect();

    // Estimate the wrapped tooltip size so the placement can reserve room.
    // Wrap at the real popup content width (TIP_CONTENT_WIDTH) so the
    // estimated line count and height never under-estimate the real galley.
    let font_id = ui
        .style()
        .text_styles
        .get(&egui::TextStyle::Body)
        .cloned()
        .unwrap_or_else(|| FontId::proportional(11.0));
    let mut job = egui::epaint::text::LayoutJob::simple_singleline(text.to_owned(), font_id, INK);
    job.wrap = egui::epaint::text::TextWrapping::wrap_at_width(TIP_CONTENT_WIDTH);
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let tip_w = galley.size().x.min(TIP_CONTENT_WIDTH);
    let tip_h = galley.size().y;

    let (anchor, align) = tooltip_placement(widget_rect, screen, tip_w, tip_h);
    #[cfg(test)]
    TOOLTIP_CALLS.with(|c| c.borrow_mut().push((text.to_owned(), anchor, align)));

    let mut tooltip = egui::Tooltip::for_enabled(resp);
    tooltip.popup = tooltip
        .popup
        .anchor(anchor)
        .gap(0.0)
        .width(TIP_MAX_WIDTH)
        .align(align);
    tooltip.show(|ui| {
        ui.label(text);
    });
}

/// High-contrast outer focus ring colour (WCAG 2.2 SC 2.4.7 / Technique G195).
/// Deep blue maintains > 6.5:1 contrast against light surfaces (`RAIL_BG`,
/// `PANEL_BG`, white/yellow swatches), paired with an inner white halo so the
/// indicator stays clearly visible on dark fills and active `ACCENT` buttons.
const FOCUS_RING_OUTER: Color32 = Color32::from_rgb(0x00, 0x45, 0x78);

/// Paint a dual-tone keyboard focus ring around `rect`.
pub(super) fn draw_focus_ring(painter: &egui::Painter, rect: Rect, corner_radius: f32) {
    painter.rect_stroke(
        rect,
        corner_radius,
        Stroke::new(1.0, Color32::WHITE),
        StrokeKind::Inside,
    );
    painter.rect_stroke(
        rect,
        corner_radius,
        Stroke::new(2.0, FOCUS_RING_OUTER),
        StrokeKind::Outside,
    );
}

impl Page {
    // ------------------------------------------------------------------
    // entry point
    // ------------------------------------------------------------------

    pub(super) fn page_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.drain(&ctx);
        self.install_theme(&ctx);
        if (self.ui_text_scale - self.applied_text_scale).abs() > f32::EPSILON {
            let scale = self.ui_text_scale.clamp(1.0, 2.0);
            self.ui_text_scale = scale;
            self.applied_text_scale = scale;
            ctx.all_styles_mut(|style| apply_ui_text_scale(style, scale));
        }

        // eframe force-shows the window on its first frame; undo that
        // until a capture asks for the page (spec 04 §6.5).
        if !self.visible && !self.countered_show {
            self.countered_show = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        if !self.visible {
            return;
        }

        let mut cancel = false;
        let mut accepted = false;
        let popup_open_before = egui::Popup::is_any_open(&ctx);
        let wants_kb_before = ctx.egui_wants_keyboard_input();

        // Harness contract (tests poll the last line): the object count is
        // traced every frame so a click-to-object-count wait is reliable.
        if self.trace_io {
            eprintln!("[draw] objects {}", self.board.objects.len());
        }

        let vp = ctx.viewport_rect();
        let (rail_rect, action_rect, page_rect, canvas_rect) =
            panel_layout_scaled(vp, self.icon_size, self.ui_text_scale);
        self.canvas_size = canvas_rect.size();

        // Instantiate panels in visual reading order (left tool rail -> center
        // canvas -> bottom option panel -> right action column) so Tab focus
        // order matches visual layout (WCAG 2.2 SC 2.4.3 / Technique G59).
        self.tool_rail(ui, rail_rect);
        self.canvas_panel(ui, &ctx, canvas_rect);
        self.option_panel(ui, page_rect, canvas_rect.size());
        if let Some(accept) = self.action_column(ui, action_rect) {
            if accept {
                accepted = true;
            } else {
                cancel = true;
            }
        }

        if self.show_expand {
            self.expand_window(ui, canvas_rect);
        }
        if self.emoji_picker {
            self.emoji_window(&ctx);
        }
        if self.cursor_picker {
            self.cursor_window(&ctx);
        }
        if self.show_shadow {
            self.shadow_window(&ctx);
        }
        let mut confirmed_discard = false;
        if self.confirm_discard {
            confirmed_discard = self.confirm_discard_modal(&ctx);
        }

        self.handle_keys(
            ui,
            &ctx,
            &mut accepted,
            &mut cancel,
            popup_open_before,
            wants_kb_before,
        );
        self.widget_had_focus = ctx.egui_wants_keyboard_input();

        // Option-panel edits, modeless sub-windows, or key shortcuts may dirty
        // the canvas after `canvas_panel` has already run; request an immediate
        // repaint so the updated texture appears without waiting for the tick.
        if self.is_dirty() {
            ctx.request_repaint();
        }

        // --- D-to-first-paint measurement -----------------------------
        if let Some(t) = self.opened_at {
            if !self.reported_first_paint && self.base_tex.is_some() {
                self.reported_first_paint = true;
                eprintln!(
                    "[draw] Open -> first canvas paint: {:.1} ms",
                    t.elapsed().as_secs_f64() * 1000.0
                );
            }
        }

        // --- report back ----------------------------------------------
        if accepted {
            if let Some((pixels, w, h)) = self.flatten_current() {
                let _ = self.tx.send(Result::Accepted {
                    pixels: pixels.clone(),
                    width: w,
                    height: h,
                });
                // Bake the result in as the new base and drop the vector
                // layer (spec 04 §6.4's in-place contract).
                if let Some(img) = crate::image::RgbaImage::from_raw(w as usize, h as usize, pixels)
                {
                    self.base_tex = Some(upload(&ctx, "base", &img));
                    self.base = Some(img);
                    self.board = Board::new();
                    self.uploaded_pixel_version = self.board.pixel_version;
                }
                self.mark_session_clean();
                self.base_dirty = false;
                self.annot_dirty = false;
            }
            self.visible = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        if confirmed_discard || (cancel && self.request_cancel()) {
            self.confirm_discard = false;
            let _ = self.tx.send(Result::Cancelled);
            self.visible = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        let awaiting_first_paint = self.opened_at.is_some() && !self.reported_first_paint;
        match decide_repaint_schedule(
            self.visible,
            self.is_dirty(),
            self.board.is_pointer_held(),
            awaiting_first_paint,
            self.board.text_edit.is_some(),
        ) {
            RepaintSchedule::Immediate => ctx.request_repaint(),
            RepaintSchedule::After(d) => ctx.request_repaint_after(d),
            RepaintSchedule::OnDemand => {}
        }
    }

    /// Apply the active [`crate::theme::ThemePalette`] to `egui::Visuals`.
    ///
    /// Leaves `override_text_color` as `None` so selected labels and anchor
    /// buttons render `selection.stroke` (`#FFFFFF` on `#005A9E` = 7.10:1 in
    /// light mode, or `COLOR_HIGHLIGHTTEXT` on `COLOR_HIGHLIGHT` in High
    /// Contrast mode) instead of dark body text over the accent fill.
    pub(super) fn apply_visuals(&self, ctx: &egui::Context) {
        let p = &self.ui_palette;
        let mut v = if p.high_contrast && p.is_dark_surface() {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        v.panel_fill = p.panel_bg.to_color32();
        v.window_fill = p.panel_bg.to_color32();
        v.window_stroke = Stroke::new(1.0, p.border.to_color32());
        v.faint_bg_color = p.faint_bg.to_color32();
        v.extreme_bg_color = p.surface_bg.to_color32();
        v.override_text_color = None;
        v.selection.bg_fill = p.accent.to_color32();
        v.selection.stroke = Stroke::new(1.0, p.accent_fg.to_color32());
        v.widgets.noninteractive.bg_fill = p.panel_bg.to_color32();
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border.to_color32());
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.ink.to_color32());
        v.widgets.inactive.bg_fill = p.inactive_btn_bg.to_color32();
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.inactive_border.to_color32());
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.btn_text.to_color32());
        v.widgets.hovered.bg_fill = p.hover_bg.to_color32();
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent.to_color32());
        v.widgets.hovered.fg_stroke = Stroke::new(1.0, p.btn_text.to_color32());
        v.widgets.active.bg_fill = p.pressed_bg.to_color32();
        v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent.to_color32());
        v.widgets.active.fg_stroke = Stroke::new(1.0, p.pressed_fg.to_color32());
        v.widgets.open.bg_fill = p.hover_bg.to_color32();
        v.widgets.open.bg_stroke = Stroke::new(1.0, p.accent.to_color32());
        v.widgets.open.fg_stroke = Stroke::new(1.0, p.btn_text.to_color32());
        ctx.set_visuals(v);
    }

    /// Install fonts/spacing once per page thread and keep `egui::Visuals`
    /// synchronized with the shared theme palette on every theme change.
    fn install_theme(&mut self, ctx: &egui::Context) {
        let current_gen = crate::theme::generation();
        if !self.themed || self.last_theme_gen != current_gen {
            self.ui_palette = crate::theme::current();
            self.last_theme_gen = current_gen;
            self.apply_visuals(ctx);
        }
        if self.themed {
            return;
        }
        self.themed = true;

        let scale = self.ui_text_scale.clamp(1.0, 2.0);
        self.applied_text_scale = scale;
        ctx.all_styles_mut(|style| {
            apply_ui_text_scale(style, scale);
        });

        // Tahoma stays the Latin primary; CJK falls back through the Windows
        // system fonts in `CJK_FACES`. Missing/unparseable faces are skipped,
        // and if every CJK face is absent egui's built-in faces remain
        // (issue #13).
        let fonts = build_font_definitions();
        ctx.set_fonts(fonts);
    }

    /// In-page confirmation modal shown when `Esc` or `Cancel` is triggered
    /// with unsaved Draw edits. Returns `true` if the user chose `Discard`.
    fn confirm_discard_modal(&mut self, ctx: &egui::Context) -> bool {
        let mut discard = false;
        let mut keep = false;
        egui::Window::new(crate::i18n::t("draw.confirm_discard_title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(280.0);
                ui.label(crate::i18n::t("draw.confirm_discard_msg"));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::t("draw.discard")).clicked() {
                        discard = true;
                    }
                    if ui.button(crate::i18n::t("draw.keep_editing")).clicked() {
                        keep = true;
                    }
                });
            });
        if keep {
            self.confirm_discard = false;
        }
        discard
    }

    // ------------------------------------------------------------------
    // keyboard (spec 05 §3.1 DFM Hint table / §4.1 text edit)
    // ------------------------------------------------------------------

    fn handle_keys(
        &mut self,
        ui: &Ui,
        ctx: &egui::Context,
        accepted: &mut bool,
        cancel: &mut bool,
        popup_open_before: bool,
        wants_kb_before: bool,
    ) {
        let events: Vec<egui::Event> = ctx.input(|i| i.events.clone());

        // While the discard-confirmation modal is open, suppress canvas
        // shortcuts and let `Esc` dismiss the modal ("Keep Editing").
        if self.confirm_discard {
            for ev in &events {
                if matches!(
                    ev,
                    egui::Event::Key {
                        key: egui::Key::Escape,
                        pressed: true,
                        ..
                    }
                ) {
                    self.confirm_discard = false;
                }
            }
            let _ = ui;
            return;
        }

        let editing = self.board.text_edit.is_some();

        // Character / IME / multi-line input into the in-progress text edit
        // (spec 05 §4.1): consume `Event::Text` (handles IME, CJK, Shift,
        // symbols) and `Event::Paste`, with `Enter` = newline, `Ctrl+Enter` =
        // commit, `Esc` = cancel.
        if editing {
            let mut typed = false;
            for ev in &events {
                match ev {
                    egui::Event::Text(s) => {
                        let filtered: String = s.chars().filter(|&c| !c.is_control()).collect();
                        if !filtered.is_empty() {
                            if let Some(edit) = self.board.text_edit.as_mut() {
                                if edit.insert_str(&filtered) {
                                    typed = true;
                                }
                            }
                        }
                    }
                    egui::Event::Paste(s) => {
                        let normalized = s.replace("\r\n", "\n").replace('\r', "\n");
                        if !normalized.is_empty() {
                            if let Some(edit) = self.board.text_edit.as_mut() {
                                if edit.insert_str(&normalized) {
                                    typed = true;
                                }
                            }
                        }
                    }
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => {
                        let ctrl = modifiers.command || modifiers.ctrl;
                        match key {
                            egui::Key::Backspace => {
                                if let Some(edit) = self.board.text_edit.as_mut() {
                                    if edit.backspace() {
                                        typed = true;
                                    }
                                }
                            }
                            egui::Key::Delete => {
                                if let Some(edit) = self.board.text_edit.as_mut() {
                                    if edit.delete_forward() {
                                        typed = true;
                                    }
                                }
                            }
                            egui::Key::ArrowLeft => {
                                if let Some(edit) = self.board.text_edit.as_mut() {
                                    edit.move_left();
                                }
                            }
                            egui::Key::ArrowRight => {
                                if let Some(edit) = self.board.text_edit.as_mut() {
                                    edit.move_right();
                                }
                            }
                            egui::Key::Home => {
                                if let Some(edit) = self.board.text_edit.as_mut() {
                                    edit.move_home();
                                }
                            }
                            egui::Key::End => {
                                if let Some(edit) = self.board.text_edit.as_mut() {
                                    edit.move_end();
                                }
                            }
                            egui::Key::Enter => {
                                if ctrl {
                                    self.board.commit_text_edit();
                                    typed = true;
                                } else if let Some(edit) = self.board.text_edit.as_mut() {
                                    edit.insert_char('\n');
                                    typed = true;
                                }
                            }
                            egui::Key::Escape => {
                                self.board.cancel_text_edit();
                                typed = true;
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            if typed {
                self.mark_annot_dirty();
            }
            let _ = ui;
            return;
        }

        // Do not fire global shortcuts while any egui widget (DragValue,
        // Hex TextEdit, focused button/swatch) owns keyboard focus or just
        // released focus on this frame's Enter/Escape.
        if wants_kb_before
            || ctx.egui_wants_keyboard_input()
            || ctx.text_edit_focused()
            || self.widget_had_focus
        {
            let _ = ui;
            return;
        }

        let canvas_view = {
            let vp = ctx.viewport_rect();
            canvas_view_size(vp, self.icon_size)
        };

        for ev in &events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = ev
            {
                let ctrl = modifiers.command || modifiers.ctrl;
                let shift = modifiers.shift;
                let alt = modifiers.alt;
                match key {
                    egui::Key::Tab if ctrl && shift && !alt => {
                        if self.board.select_prev_object().is_some() {
                            self.mark_annot_dirty();
                        }
                    }
                    egui::Key::Tab if ctrl && !alt => {
                        if self.board.select_next_object().is_some() {
                            self.mark_annot_dirty();
                        }
                    }
                    egui::Key::D if ctrl && shift && !alt => {
                        self.duplicate_selected_objects();
                    }
                    egui::Key::PageUp if ctrl && !alt => {
                        self.bring_selected_to_front();
                    }
                    egui::Key::PageDown if ctrl && !alt => {
                        self.send_selected_to_back();
                    }
                    egui::Key::F10 if shift && !ctrl && !alt => {
                        self.open_canvas_context_menu = true;
                        ctx.request_repaint();
                    }
                    egui::Key::Z if ctrl && shift => {
                        self.board.redo_step();
                        self.sync_base_dimensions();
                        self.mark_annot_dirty();
                    }
                    egui::Key::Z if ctrl => {
                        self.board.undo_step();
                        self.sync_base_dimensions();
                        self.mark_annot_dirty();
                    }
                    egui::Key::C if ctrl => {
                        if !self.board.selected.is_empty() {
                            self.copy_selected_objects();
                        } else if self.board.canvas_selection.is_some()
                            && self.board.copy_selection()
                        {
                            self.status = crate::i18n::t("status.copied").into();
                        } else {
                            self.copy_to_clipboard();
                        }
                    }
                    egui::Key::X if ctrl => {
                        if !self.board.selected.is_empty() {
                            self.cut_selected_objects();
                        } else if self.board.canvas_selection.is_some() {
                            if let Some(b) = self.base.as_ref() {
                                self.board.init_pixel_layer(&b.data, b.width, b.height);
                            }
                            if self.board.cut_selection() {
                                self.mark_base_dirty();
                                self.status = crate::i18n::t("status.cut").into();
                            }
                        }
                    }
                    egui::Key::V if ctrl => {
                        if !self.object_clipboard.is_empty() {
                            self.paste_objects();
                        } else if crate::editor::clipboard::has_image() {
                            if let Some(img) = crate::editor::clipboard::get_image() {
                                if let Some(b) = self.base.as_ref() {
                                    self.board.init_pixel_layer(&b.data, b.width, b.height);
                                }
                                let x = (self.board.pixel_w as i64 - img.width as i64) / 2;
                                let y = (self.board.pixel_h as i64 - img.height as i64) / 2;
                                if self.board.paste_at(&img, x.max(0), y.max(0)) {
                                    self.mark_base_dirty();
                                    self.status = crate::i18n::t("status.pasted").into();
                                }
                            }
                        }
                    }
                    egui::Key::S if ctrl => {
                        // Ctrl+S = 「应用并关闭」, same as Enter: hand the
                        // flattened image back to the preview instead of
                        // opening a save-as dialog. Writing a file stays on
                        // the 另存为… button.
                        *accepted = true;
                    }
                    egui::Key::Escape => {
                        if popup_open_before {
                            // `egui::Popup` already dismissed itself on Esc.
                            ctx.request_repaint();
                        } else if self.show_expand {
                            self.show_expand = false;
                            ctx.request_repaint();
                        } else if self.show_shadow {
                            self.show_shadow = false;
                            ctx.request_repaint();
                        } else if self.emoji_picker {
                            self.emoji_picker = false;
                            ctx.request_repaint();
                        } else if self.cursor_picker {
                            self.cursor_picker = false;
                            ctx.request_repaint();
                        } else if !self.board.on_escape() {
                            *cancel = true;
                        }
                    }
                    egui::Key::Enter => {
                        *accepted = true;
                    }
                    egui::Key::Delete | egui::Key::Backspace => {
                        if !self.board.selected.is_empty() {
                            self.board.delete_selected();
                            self.mark_annot_dirty();
                        }
                    }
                    egui::Key::Num0 if ctrl => {
                        self.fit_to_canvas();
                    }
                    egui::Key::Num1 if ctrl => {
                        self.zoom_actual_size();
                    }
                    egui::Key::Plus | egui::Key::Equals if ctrl => {
                        self.zoom_step_center(1);
                    }
                    egui::Key::Minus if ctrl => {
                        self.zoom_step_center(-1);
                    }
                    k @ (egui::Key::ArrowLeft
                    | egui::Key::ArrowRight
                    | egui::Key::ArrowUp
                    | egui::Key::ArrowDown
                    | egui::Key::PageUp
                    | egui::Key::PageDown
                    | egui::Key::Home
                    | egui::Key::End) => {
                        // With a selection these nudge / resize it; with none
                        // they scroll the view (Board `on_nav_key` branches).
                        self.board.on_nav_key(*k, shift, ctrl, canvas_view);
                    }
                    k => {
                        if let Some(t) = shortcut_tool(*k, ctrl, alt, self.single_key_shortcut_mode)
                        {
                            if t.implemented() {
                                if self.trace_io {
                                    eprintln!("[draw] tool -> {}", t.label());
                                }
                                self.board.set_tool(t);
                            }
                        }
                    }
                }
            }
        }
        let _ = ui;
    }

    // ------------------------------------------------------------------
    // left rail
    // ------------------------------------------------------------------

    // ------------------------------------------------------------------
    // zoom / view helpers (rail, keys, action column)
    // ------------------------------------------------------------------

    /// Step zoom in (`dir > 0`) or out (`dir < 0`) by one standard stop,
    /// keeping the canvas centre fixed.
    pub(super) fn zoom_step_center(&mut self, dir: i32) {
        if let Some((aw, ah)) = self.active_size() {
            let view = self.canvas_size;
            self.board
                .zoom_step(dir, aw as u32, ah as u32, view, view * 0.5);
        }
    }

    /// Jump to 100 % keeping the canvas centre fixed.
    pub(super) fn zoom_actual_size(&mut self) {
        if let Some((aw, ah)) = self.active_size() {
            let view = self.canvas_size;
            self.board
                .zoom_at(100.0, aw as u32, ah as u32, view, view * 0.5);
        }
    }

    /// Fit the whole image into the canvas (sticky Fit mode).
    pub(super) fn fit_to_canvas(&mut self) {
        if let Some((aw, ah)) = self.active_size() {
            self.board.fit(aw as u32, ah as u32, self.canvas_size);
        }
    }

    fn canvas_panel(&mut self, ui: &mut Ui, ctx: &egui::Context, rect: Rect) {
        self.canvas_size = rect.size();
        if self.base.is_none() {
            let p = ui.painter();
            let mat = if self.ui_palette.high_contrast {
                self.ui_palette.mat_bg.to_color32()
            } else {
                self.theme.mat
            };
            p.rect_filled(rect, 0.0, mat);
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                crate::i18n::t("prev.no_image"),
                FontId::proportional(12.0),
                self.ui_palette.empty_state_text.to_color32(),
            );
            return;
        }

        if self.trace_io {
            eprintln!(
                "[draw] canvas {:.2} {:.2} {:.2} {:.2} @ {:.2} zoom={:.2}",
                rect.min.x,
                rect.min.y,
                rect.max.x,
                rect.max.y,
                ctx.pixels_per_point(),
                self.board.zoom
            );
        }

        let shift = ctx.input(|i| i.modifiers.shift);
        let ctrl = ctx.input(|i| i.modifiers.ctrl);
        let view = rect.size();

        // Single source for both painting and hit-testing: the shared layout
        // places the image once, and the Board records the same origin so the
        // paint rect and the hit rect never drift apart (issue #10).
        let image_size = self
            .active_size()
            .map(|(w, h)| egui::vec2(w as f32, h as f32))
            .unwrap_or_default();

        // Resolve view state before the layout so painting and hit-testing
        // this frame already use the new zoom / scroll.
        if let Some((aw, ah)) = self.active_size() {
            if self.board.fit {
                // Fit is sticky: follow the live canvas rect (window resize,
                // crop / expand canvas) until a manual zoom takes over.
                self.board.fit(aw as u32, ah as u32, view);
            } else {
                self.board.clamp_scroll(aw as u32, ah as u32, view);
            }
        }

        // Ctrl+wheel / pinch: continuous zoom anchored at the pointer so the
        // image point under the cursor stays put.
        let hover = ctx.input(|i| i.pointer.hover_pos());
        let over_canvas = ui.rect_contains_pointer(rect);
        let zoom_delta = ctx.input(|i| i.zoom_delta());
        if over_canvas && (zoom_delta - 1.0).abs() > 1e-4 {
            if let Some((aw, ah)) = self.active_size() {
                let anchor = hover.map(|p| p - rect.min).unwrap_or(view * 0.5);
                self.board
                    .zoom_by(zoom_delta, aw as u32, ah as u32, view, anchor);
            }
        }

        // Plain wheel scrolls vertically; Shift+wheel (or a horizontal
        // trackpad swipe) scrolls horizontally.
        let scroll_delta = ctx.input(|i| i.smooth_scroll_delta);
        if over_canvas && scroll_delta != Vec2::ZERO && (zoom_delta - 1.0).abs() <= 1e-4 {
            let (dx, dy) = if shift && scroll_delta.x == 0.0 {
                (scroll_delta.y, 0.0)
            } else {
                (scroll_delta.x, scroll_delta.y)
            };
            self.board.wheel_scroll(-dx / 40.0, -dy / 40.0);
            if let Some((aw, ah)) = self.active_size() {
                self.board.clamp_scroll(aw as u32, ah as u32, view);
            }
        }

        // Space+left or middle-button drag pans a zoomed-in image. It must
        // not start a drawing / selection gesture on the board.
        let space_down = ctx.input(|i| i.key_down(egui::Key::Space));
        let primary_down = ctx.input(|i| i.pointer.button_down(egui::PointerButton::Primary));
        let middle_down = ctx.input(|i| i.pointer.button_down(egui::PointerButton::Middle));
        let can_pan = self.board.text_edit.is_none() && !self.board.is_pointer_held();
        let pan_gesture = can_pan && (middle_down || (space_down && primary_down));
        if pan_gesture {
            if over_canvas {
                self.panning = true;
            }
            let delta = ctx.input(|i| i.pointer.delta());
            if self.panning && delta != Vec2::ZERO {
                if let Some((aw, ah)) = self.active_size() {
                    let z = (self.board.zoom / 100.0).max(f32::EPSILON);
                    self.board.scroll -= delta / z;
                    self.board.clamp_scroll(aw as u32, ah as u32, view);
                }
            }
        } else {
            self.panning = false;
        }

        let (off, _) = Board::image_layout(image_size, self.board.zoom, view, self.board.scroll);
        self.board
            .set_canvas_layout(off.to_pos2(), ctx.pixels_per_point());

        let mut canvas_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        // This allocated rect is the one rect the interaction handler and
        // the renderer both use; do not recompute a second origin from the
        // layout `rect`.
        let (canvas_rect, c_resp) =
            canvas_ui.allocate_exact_size(rect.size(), Sense::click_and_drag());
        let canvas_name = crate::i18n::t("draw.canvas");
        let canvas_status = crate::i18n::t("draw.canvas_status")
            .replace("{mode}", self.board.tool.short_name())
            .replace("{n}", &(self.board.zoom.round() as u32).to_string())
            .replace(
                "{name}",
                &crate::i18n::t("draw.object_count")
                    .replace("{n}", &self.board.selected.len().to_string()),
            );
        c_resp.widget_info(|| {
            let mut info =
                egui::WidgetInfo::labeled(egui::Role::Canvas, canvas_ui.is_enabled(), canvas_name);
            info.current_text_value = Some(canvas_status.clone());
            info
        });

        // Hover cursor: resize handles, move over objects, text/crosshair for tools.
        if c_resp.hovered() {
            if let Some(p) = ctx.input(|i| i.pointer.hover_pos()) {
                let local = (p - canvas_rect.min).to_pos2();
                if self.board.is_handle_grab_active() && self.board.on_pointer_hover(local) {
                    self.mark_annot_dirty();
                }
                if let Some(icon) = canvas_hover_cursor(&self.board, local) {
                    ctx.set_cursor_icon(icon);
                }
            }
        }
        // Pan affordance wins over tool cursors: grab while Space is held,
        // grabbing while a pan drag is in progress.
        if self.panning {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if can_pan && space_down && over_canvas {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }

        // Right-clicking an unselected object selects it before opening the
        // object context menu.
        if ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary)) {
            if let Some(p) = ctx.input(|i| i.pointer.interact_pos()) {
                if canvas_rect.contains(p) {
                    let local = (p - canvas_rect.min).to_pos2();
                    if let Some(hit) = self.board.object_at(local) {
                        if !self.board.selected.contains(&hit) {
                            self.board.selected = vec![hit];
                            self.mark_annot_dirty();
                        }
                    }
                }
            }
        }

        // Right-click or Shift+F10 object context menu (Bring to Front /
        // Send to Back / Duplicate / Copy / Cut / Paste / Delete).
        let canvas_menu_id = c_resp.id.with("canvas_context_menu");
        if std::mem::take(&mut self.open_canvas_context_menu) {
            egui::Popup::open_id(ctx, canvas_menu_id);
        }
        egui::Popup::context_menu(&c_resp)
            .id(canvas_menu_id)
            .show(|ui| {
                let has_sel = !self.board.selected.is_empty();
                let has_clip = !self.object_clipboard.is_empty();
                if ui
                    .add_enabled(
                        has_sel,
                        egui::Button::new(ctx_label("Bring to Front", "置于顶层")),
                    )
                    .clicked()
                {
                    self.bring_selected_to_front();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        has_sel,
                        egui::Button::new(ctx_label("Send to Back", "置于底层")),
                    )
                    .clicked()
                {
                    self.send_selected_to_back();
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(
                        has_sel,
                        egui::Button::new(ctx_label("Duplicate", "复制对象")),
                    )
                    .clicked()
                {
                    self.duplicate_selected_objects();
                    ui.close();
                }
                if ui
                    .add_enabled(has_sel, egui::Button::new(crate::i18n::t("tb.copy")))
                    .clicked()
                {
                    self.copy_selected_objects();
                    ui.close();
                }
                if ui
                    .add_enabled(has_sel, egui::Button::new(crate::i18n::t("tb.cut")))
                    .clicked()
                {
                    self.cut_selected_objects();
                    ui.close();
                }
                if ui
                    .add_enabled(has_clip, egui::Button::new(crate::i18n::t("tb.paste")))
                    .clicked()
                {
                    self.paste_objects();
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(has_sel, egui::Button::new(crate::i18n::t("menu.delete")))
                    .clicked()
                {
                    self.board.delete_selected();
                    self.mark_annot_dirty();
                    ui.close();
                }
            });

        let mut cropped_by_dblclick = false;
        if self.board.tool == Tool::SelectImage
            && self.board.canvas_selection.is_some()
            && c_resp.double_clicked()
        {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            if self.board.crop_selection() {
                self.sync_base_dimensions();
                self.mark_base_dirty();
                cropped_by_dblclick = true;
            }
        }

        // Press → drag → release state machine (issue #12). egui only raises
        // `drag_stopped()` for a drag that crossed the click threshold; a
        // plain click (press and release without moving) used to skip
        // `on_pointer_up` entirely, leaving the Board in Dragging /
        // RubberBand so the next press was swallowed by the in-flight guard.
        // We track the gesture ourselves: record that the press landed inside
        // the canvas, and close it on the primary release whatever the
        // gesture did. The release must fire even when the press and release
        // land in the same frame (a very short click).
        let pressed = ctx.input(|i| {
            i.pointer.any_pressed() && i.pointer.button_down(egui::PointerButton::Primary)
        });
        let released = ctx.input(|i| {
            i.pointer.any_released() && i.pointer.button_released(egui::PointerButton::Primary)
        });

        if pressed && !pan_gesture {
            let Some(p) = ctx
                .input(|i| i.pointer.press_origin())
                .or_else(|| c_resp.interact_pointer_pos())
            else {
                return;
            };
            if !canvas_rect.contains(p) {
                return;
            }
            let local = (p - canvas_rect.min).to_pos2();
            if self.trace_io {
                eprintln!(
                    "[draw] down at ({:.0},{:.0}) tool={:?} objects={}",
                    local.x,
                    local.y,
                    self.board.tool,
                    self.board.objects.len()
                );
            }
            // Pixel tools need the editable layer (spec 07 §6).
            if matches!(self.board.tool, Tool::Eraser | Tool::FloodFill | Tool::Blur) {
                if let Some(b) = self.base.as_ref() {
                    self.board.init_pixel_layer(&b.data, b.width, b.height);
                }
            }
            self.board.on_pointer_down(local, shift || ctrl);
            self.mark_annot_dirty();
        }

        if released && self.board.is_pointer_held() {
            // The gesture this Board services started in the canvas. Resolve
            // the release position from the latest pointer even if it has
            // left the allocated rect by now; fall back to the press origin.
            let local = ctx
                .input(|i| i.pointer.latest_pos())
                .or_else(|| c_resp.interact_pointer_pos())
                .map(|p| (p - canvas_rect.min).to_pos2())
                .unwrap_or_else(|| self.board.press_local());
            if self.trace_io {
                eprintln!(
                    "[draw] up at ({:.0},{:.0}) objects={}",
                    local.x,
                    local.y,
                    self.board.objects.len()
                );
            }
            self.board.on_pointer_up(local);
            self.mark_annot_dirty();
        } else if !pressed && self.board.is_pointer_held() && c_resp.dragged() {
            if let Some(p) = ctx
                .input(|i| i.pointer.latest_pos())
                .or_else(|| c_resp.interact_pointer_pos())
            {
                let local = (p - canvas_rect.min).to_pos2();
                if self
                    .board
                    .on_pointer_drag_with_modifiers(local, shift || ctrl)
                {
                    self.mark_annot_dirty();
                }
            }
        }

        // Double-click on an existing Text / TextBox object re-enters live
        // text editing. Checked after `released` so `on_pointer_up` does not
        // immediately commit the newly started edit.
        if !cropped_by_dblclick && c_resp.double_clicked() {
            if let Some(p) = c_resp
                .interact_pointer_pos()
                .or_else(|| ctx.input(|i| i.pointer.latest_pos()))
            {
                let local = (p - canvas_rect.min).to_pos2();
                if let Some(idx) = self.board.object_at(local) {
                    if matches!(self.board.objects[idx].kind, Kind::Text | Kind::TextBox) {
                        self.board.selected = vec![idx];
                        self.board.begin_text_edit(idx);
                        self.mark_annot_dirty();
                    }
                }
            }
        }

        if self.is_dirty() {
            self.retexture(ctx);
        }
        self.draw_canvas(&mut canvas_ui, ctx, canvas_rect);
    }

    // ------------------------------------------------------------------
    // option pages (spec 06 §1.4/§1.5)
    // ------------------------------------------------------------------
}

/// Caret blink interval (2 Hz) while an inline text object is being edited.
pub(super) const TEXT_CARET_BLINK_MS: u64 = 500;

/// Event-driven repaint decision for [`Page::page_ui`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RepaintSchedule {
    /// Active interaction, dirty texture, or pending first paint.
    Immediate,
    /// Timed repaint (e.g. 2 Hz text caret blink while editing text).
    After(std::time::Duration),
    /// Hidden or visible-and-idle: schedule no timer and wake purely on OS
    /// input events or explicit `EditorHandle` command wakeups.
    OnDemand,
}

/// Decide whether the Draw editor needs to schedule another repaint after the
/// current frame.
///
/// Both hidden and visible-idle states return [`RepaintSchedule::OnDemand`]
/// (0 Hz polling) because `EditorHandle` wakes the bound `egui::Context`
/// directly whenever a command is sent.
pub(super) fn decide_repaint_schedule(
    visible: bool,
    is_dirty: bool,
    pointer_held: bool,
    awaiting_first_paint: bool,
    text_edit_active: bool,
) -> RepaintSchedule {
    if !visible {
        return RepaintSchedule::OnDemand;
    }
    if is_dirty || pointer_held || awaiting_first_paint {
        RepaintSchedule::Immediate
    } else if text_edit_active {
        RepaintSchedule::After(std::time::Duration::from_millis(TEXT_CARET_BLINK_MS))
    } else {
        RepaintSchedule::OnDemand
    }
}

/// Localised context-menu label for entries not yet in `src/i18n/`.
fn ctx_label(en: &'static str, zh: &'static str) -> &'static str {
    if crate::i18n::current() == crate::i18n::Lang::ZhCn {
        zh
    } else {
        en
    }
}

/// Resize cursor icon for each of the 8 selection handles (`model::HANDLES`).
pub(super) fn handle_cursor(handle: usize) -> egui::CursorIcon {
    match handle {
        0 | 4 => egui::CursorIcon::ResizeNwSe,
        2 | 6 => egui::CursorIcon::ResizeNeSw,
        1 | 5 => egui::CursorIcon::ResizeVertical,
        3 | 7 => egui::CursorIcon::ResizeHorizontal,
        _ => egui::CursorIcon::Default,
    }
}

/// Decide the hover cursor icon for the canvas at canvas-local position `local`.
pub(super) fn canvas_hover_cursor(board: &Board, local: Pos2) -> Option<egui::CursorIcon> {
    if board.text_edit.is_some() {
        return Some(egui::CursorIcon::Text);
    }
    if board.state == State::Dragging {
        return Some(egui::CursorIcon::Grabbing);
    }
    if board.tool == Tool::Select {
        if let Some(r) = board.selection_rect() {
            let sr = board.to_screen_rect(r);
            let tol = board.handle_tol();
            if let Some(h) = model::handle_at(sr, local, tol) {
                return Some(handle_cursor(h));
            }
        }
        if board.object_at(local).is_some() {
            return Some(egui::CursorIcon::Move);
        }
        return None;
    }
    if matches!(
        board.tool,
        Tool::Text | Tool::TextRectBox | Tool::TextOvalBox
    ) {
        return Some(egui::CursorIcon::Text);
    }
    Some(egui::CursorIcon::Crosshair)
}

#[cfg(test)]
thread_local! {
    static TOOLTIP_CALLS: std::cell::RefCell<Vec<(String, egui::Pos2, egui::RectAlign)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(super) fn take_tooltip_calls() -> Vec<(String, egui::Pos2, egui::RectAlign)> {
    TOOLTIP_CALLS.with(|c| std::mem::take(&mut *c.borrow_mut()))
}
