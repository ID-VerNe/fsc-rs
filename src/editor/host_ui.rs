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

const BORDER: Color32 = Color32::from_rgb(0xC0, 0xC0, 0xC0);
const PANEL_BG: Color32 = Color32::from_rgb(0xF0, 0xF0, 0xF0);
const RAIL_BG: Color32 = Color32::from_rgb(0xE8, 0xE8, 0xE8);
const PAGE_BG: Color32 = Color32::from_rgb(0xFA, 0xFA, 0xFA);
const ACCENT: Color32 = Color32::from_rgb(0x00, 0x78, 0xD7);
const HOVER: Color32 = Color32::from_rgb(0xE5, 0xF1, 0xFB);
const PRESSED: Color32 = Color32::from_rgb(0xCC, 0xE4, 0xF7);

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

/// Absolute `TTextBoard` split. At 1182×572 this is exactly
/// `ImageEnV` 61,0 916×479 and `PagesPanel` 61,482 1119×80; the 3-px gap and
/// the 10-px bottom margin are DFM geometry, not slack. Below the declared
/// minimum viewport the ratios clamp, but the bottom strip keeps its order.
fn panel_layout(vp: Rect, tier: IconSize) -> (Rect, Rect, Rect, Rect) {
    let rail_w = rail_width(tier).min((vp.width() * 0.16).max(44.0));
    let action_w = ACTION_W.min((vp.width() * 0.28).max(150.0));
    let pages_h = PAGES_H.min((vp.height() * 0.24).max(60.0));
    let canvas_bottom = (vp.max.y - pages_h - PAGES_BOTTOM_MARGIN - PAGE_GAP).max(120.0);
    let page_top = canvas_bottom + PAGE_GAP;
    let rail = Rect::from_min_max(vp.min, egui::pos2(vp.min.x + rail_w, vp.max.y));
    let action = Rect::from_min_max(
        egui::pos2(vp.max.x - action_w, vp.min.y),
        egui::pos2(vp.max.x, canvas_bottom),
    );
    let page = Rect::from_min_max(
        egui::pos2(vp.min.x + rail_w + 1.0, page_top),
        egui::pos2(vp.max.x - 2.0, page_top + pages_h),
    );
    let canvas = Rect::from_min_max(
        egui::pos2(vp.min.x + rail_w + 1.0, vp.min.y),
        egui::pos2(vp.max.x - action_w, canvas_bottom),
    );
    (rail, action, page, canvas)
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
const INK: Color32 = Color32::from_rgb(0x20, 0x20, 0x20);
const MUTED: Color32 = Color32::from_rgb(0x66, 0x66, 0x66);
const DISABLED: Color32 = Color32::from_rgb(0xB0, 0xB0, 0xB0);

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
    &[ZoomIn, ActualSize, Fit],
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

impl Page {
    // ------------------------------------------------------------------
    // entry point
    // ------------------------------------------------------------------

    pub(super) fn page_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.drain(&ctx);
        self.install_theme(&ctx);

        // eframe force-shows the window on its first frame; undo that
        // until a capture asks for the page (spec 04 §6.5).
        if !self.visible && !self.countered_show {
            self.countered_show = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        let mut cancel = false;
        let mut accepted = false;
        self.handle_keys(ui, &ctx, &mut accepted, &mut cancel);

        // Harness contract (tests poll the last line): the object count is
        // traced every frame so a click-to-object-count wait is reliable.
        if self.trace_io {
            eprintln!("[draw] objects {}", self.board.objects.len());
        }

        let vp = ctx.viewport_rect();
        let (rail_rect, action_rect, page_rect, canvas_rect) = panel_layout(vp, self.icon_size);

        // Panels first: an option change must be visible in this frame's
        // canvas texture, not one frame later.
        self.option_panel(ui, page_rect, canvas_rect.size());
        self.canvas_panel(ui, &ctx, canvas_rect);
        self.tool_rail(ui, rail_rect);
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
        // Ctrl+S "save then close" (issue #51): the close follows the
        // successful `Saved` reply; a failed save already disarmed the flag
        // in the save service, so this cannot close a page that did not save.
        if self.save_then_close.take_pending_close() {
            accepted = true;
        }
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

        let tick = if self.visible { 16 } else { 80 };
        ctx.request_repaint_after(std::time::Duration::from_millis(tick));
    }

    /// Light Windows look + Tahoma, matching `Color = clBtnFace` and the
    /// DFM's `Font.Name = 'Tahoma'`. Installed once per page thread.
    fn install_theme(&mut self, ctx: &egui::Context) {
        if self.themed {
            return;
        }
        self.themed = true;

        let mut v = egui::Visuals::light();
        v.panel_fill = PANEL_BG;
        v.window_fill = PANEL_BG;
        v.faint_bg_color = Color32::from_rgb(0xF7, 0xF7, 0xF7);
        v.extreme_bg_color = Color32::WHITE;
        v.override_text_color = Some(INK);
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.widgets.noninteractive.bg_fill = PANEL_BG;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.inactive.bg_fill = Color32::from_rgb(0xE1, 0xE1, 0xE1);
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.hovered.bg_fill = HOVER;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        v.widgets.active.bg_fill = PRESSED;
        v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
        ctx.set_visuals(v);

        ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(5.0, 4.0);
            style.spacing.button_padding = egui::vec2(6.0, 2.0);
            style.spacing.interact_size.y = 20.0;
            style.spacing.slider_width = 70.0;
            style.text_styles = [
                (egui::TextStyle::Small, FontId::proportional(9.5)),
                (egui::TextStyle::Body, FontId::proportional(11.0)),
                (egui::TextStyle::Button, FontId::proportional(11.0)),
                (egui::TextStyle::Heading, FontId::proportional(12.5)),
                (egui::TextStyle::Monospace, FontId::monospace(10.0)),
            ]
            .into();
        });

        // Tahoma stays the Latin primary; CJK falls back through the Windows
        // system fonts in `CJK_FACES`. Missing/unparseable faces are skipped,
        // and if every CJK face is absent egui's built-in faces remain
        // (issue #13).
        let fonts = build_font_definitions();
        ctx.set_fonts(fonts);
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
    ) {
        let events: Vec<egui::Event> = ctx.input(|i| i.events.clone());
        let editing = self.board.text_edit.is_some();

        // Character input into the in-progress text edit (spec 05 §4.1):
        // egui has no built-in editor, so the board owns the draft and the
        // host appends printable keys to it.
        if editing {
            let mut typed = false;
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
                        egui::Key::Backspace => {
                            if let Some(edit) = self.board.text_edit.as_mut() {
                                edit.draft.pop();
                                typed = true;
                            }
                        }
                        egui::Key::Enter | egui::Key::Escape | egui::Key::Tab => {}
                        _ if ctrl => {}
                        egui::Key::ArrowLeft
                        | egui::Key::ArrowRight
                        | egui::Key::ArrowUp
                        | egui::Key::ArrowDown => {}
                        k => {
                            let Some(c) = board::egui_key_to_char(*k) else {
                                continue;
                            };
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
                match key {
                    egui::Key::Z if ctrl => {
                        self.board.undo_step();
                        self.dirty = true;
                    }
                    egui::Key::Y if ctrl => {
                        self.board.redo_step();
                        self.dirty = true;
                    }
                    egui::Key::S if ctrl => {
                        if !editing {
                            // Arm "save then close" (issue #51): the page
                            // closes only after the save replies `Saved`;
                            // a failed save keeps the window open.
                            self.save_then_close.arm();
                            self.request_save();
                        }
                    }
                    egui::Key::Escape => {
                        if editing {
                            self.board.cancel_text_edit();
                            self.dirty = true;
                        } else if !self.board.on_escape() {
                            *cancel = true;
                        }
                    }
                    egui::Key::Enter => {
                        if editing {
                            self.board.commit_text_edit();
                            self.dirty = true;
                        } else {
                            *accepted = true;
                        }
                    }
                    egui::Key::Delete | egui::Key::Backspace => {
                        if !editing && !self.board.selected.is_empty() {
                            self.board.delete_selected();
                            self.dirty = true;
                        }
                    }
                    egui::Key::Num1 if !ctrl => {
                        self.board.zoom_to(100.0);
                    }
                    egui::Key::Plus | egui::Key::Equals if !ctrl => {
                        self.board.zoom_to((self.board.zoom + 25.0).min(1600.0));
                    }
                    egui::Key::Minus if !ctrl => {
                        self.board.zoom_to((self.board.zoom - 25.0).max(10.0));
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
                        if !editing {
                            self.board.on_nav_key(*k, shift, ctrl, canvas_view);
                        }
                    }
                    k => {
                        if !editing {
                            if let Some(t) = shortcut_tool(*k, ctrl) {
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
        }
        let _ = ui;
    }

    // ------------------------------------------------------------------
    // left rail
    // ------------------------------------------------------------------

    fn tool_rail(&mut self, ui: &mut Ui, rect: Rect) {
        let p = ui.painter();
        p.rect_filled(rect, 0.0, RAIL_BG);
        p.line_segment(
            [
                egui::pos2(rect.max.x - 1.0, rect.min.y),
                egui::pos2(rect.max.x - 1.0, rect.max.y),
            ],
            Stroke::new(1.0, BORDER),
        );

        let btn = rail_button(self.icon_size);
        let cols = rail_columns(self.icon_size);
        let gap = 2.0;
        let mut y = rect.min.y + 5.0;
        let mut idx = 0usize;
        for group in RAIL {
            let rows = group.len().div_ceil(cols);
            for (i, item) in group.iter().enumerate() {
                let col = i % cols;
                let row = i / cols;
                let r = Rect::from_min_size(
                    egui::pos2(
                        rect.min.x + 3.0 + col as f32 * (btn + gap),
                        y + row as f32 * (btn + gap),
                    ),
                    egui::vec2(btn, btn),
                );
                if r.max.y > rect.max.y - 4.0 {
                    break;
                }
                self.rail_button(ui, r, *item, idx);
                idx += 1;
            }
            y += rows as f32 * (btn + gap);
            let sep_y = y + 1.0;
            if sep_y < rect.max.y - 4.0 {
                ui.painter().line_segment(
                    [
                        egui::pos2(rect.min.x + 4.0, sep_y),
                        egui::pos2(rect.max.x - 5.0, sep_y),
                    ],
                    Stroke::new(1.0, Color32::from_rgb(0xD0, 0xD0, 0xD0)),
                );
            }
            y += 5.0;
        }
    }

    fn rail_button(&mut self, ui: &mut Ui, rect: Rect, item: RailItem, idx: usize) {
        let tool = match item {
            Tool(t) => Some(t),
            _ => None,
        };
        let enabled = match item {
            Tool(t) => t.implemented(),
            Delete => !self.board.selected.is_empty(),
            Undo => self.board.can_undo(),
            Redo => self.board.can_redo(),
            _ => true,
        };
        let active = tool.map(|t| self.board.tool == t).unwrap_or(false);

        let resp = ui.interact(rect, ui.scope_id().with(("rail", idx)), Sense::click());
        let hovered = resp.hovered() && enabled;
        let pressed = resp.is_pointer_button_down_on() && enabled;

        let p = ui.painter();
        if active {
            p.rect_filled(rect, 2.0, ui.visuals().selection.bg_fill);
        } else if pressed {
            p.rect_filled(rect, 2.0, PRESSED);
        } else if hovered {
            p.rect_filled(rect, 2.0, HOVER);
        }

        let color = if !enabled {
            DISABLED
        } else if active {
            Color32::WHITE
        } else {
            Color32::from_rgb(0x30, 0x30, 0x30)
        };
        paint_icon(ui.painter(), rect, item, color);

        // Hover tooltip: DFM Hint vocabulary + shortcut + the honest
        // gesture description.
        let tip = match item {
            Tool(t) => {
                let sc = t.shortcut();
                let sc = if sc.is_empty() {
                    String::new()
                } else {
                    format!("  [{sc}]")
                };
                if t.implemented() {
                    format!("{} — {}{}", t.short_name(), t.tooltip(), sc)
                } else {
                    format!(
                        "{} — {}",
                        t.short_name(),
                        crate::i18n::t("tool.tip.unimplemented")
                    )
                }
            }
            InsertImage => crate::i18n::t("rail.insert_image").into(),
            ExpandCanvas => crate::i18n::t("rail.expand_canvas").into(),
            Delete => crate::i18n::t("rail.delete").into(),
            Undo => crate::i18n::t("rail.undo").into(),
            Redo => crate::i18n::t("rail.redo").into(),
            ZoomIn => crate::i18n::t("rail.zoom_in").into(),
            ActualSize => crate::i18n::t("rail.actual_size").into(),
            Fit => crate::i18n::t("rail.fit").into(),
        };
        widget_tooltip(ui, &resp, &tip, rect);
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Trace contract: tools keep their old `label()` ids so the e2e
        // harness can keep addressing them by name.
        if self.trace_io {
            if let Some(t) = tool {
                eprintln!(
                    "[draw] btn {} {:.2} {:.2} {:.2} {:.2}",
                    t.label(),
                    rect.min.x,
                    rect.min.y,
                    rect.max.x,
                    rect.max.y
                );
            } else {
                let name = match item {
                    InsertImage => "Insert Image",
                    ExpandCanvas => "Expand Canvas",
                    Delete => "Delete",
                    Undo => "Undo",
                    Redo => "Redo",
                    ZoomIn => "Zoom In",
                    ActualSize => "Actual Size",
                    Fit => "Fit",
                    Tool(_) => unreachable!(),
                };
                eprintln!(
                    "[draw] btn {name} {:.2} {:.2} {:.2} {:.2}",
                    rect.min.x, rect.min.y, rect.max.x, rect.max.y
                );
            }
        }

        if resp.clicked() && enabled {
            match item {
                Tool(t) => {
                    if self.trace_io {
                        eprintln!("[draw] tool -> {}", t.label());
                    }
                    self.board.set_tool(t);
                }
                InsertImage => self.insert_image(),
                ExpandCanvas => self.show_expand = !self.show_expand,
                Delete => {
                    self.board.delete_selected();
                    self.dirty = true;
                }
                Undo => {
                    self.board.undo_step();
                    self.dirty = true;
                }
                Redo => {
                    self.board.redo_step();
                    self.dirty = true;
                }
                ZoomIn => {
                    self.board.zoom_to((self.board.zoom * 1.25).min(1600.0));
                }
                ActualSize => self.board.zoom_to(100.0),
                Fit => {
                    if let Some(b) = self.base.as_ref() {
                        self.board
                            .fit(b.width as u32, b.height as u32, self.canvas_size);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // right action column
    // ------------------------------------------------------------------

    fn action_column(&mut self, ui: &mut Ui, rect: Rect) -> Option<bool> {
        let p = ui.painter();
        p.rect_filled(rect, 0.0, PANEL_BG);
        p.line_segment(
            [
                egui::pos2(rect.min.x, rect.min.y),
                egui::pos2(rect.min.x, rect.max.y),
            ],
            Stroke::new(1.0, BORDER),
        );

        let mut request = None;
        let inner = Rect::from_min_max(
            egui::pos2(rect.min.x + ACTION_INSET_X, rect.min.y + ACTION_INSET_Y),
            egui::pos2(rect.max.x - 8.0, rect.max.y - ACTION_INSET_Y),
        );
        let mut col = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        col.add_space(OK_TOP - ACTION_INSET_Y);
        let ok = egui::Button::new(
            RichText::new(crate::i18n::t("draw.ok"))
                .strong()
                .color(Color32::WHITE),
        )
        .fill(ACCENT)
        .corner_radius(2.0);
        let ok_resp = col.add_sized([ACTION_BTN_W, OK_H], ok);
        widget_tooltip(&col, &ok_resp, crate::i18n::t("draw.ok_tip"), ok_resp.rect);
        if ok_resp.clicked() {
            request = Some(true);
        }
        col.add_space(OK_CANCEL_GAP);
        let cancel_resp = col.add_sized(
            [ACTION_BTN_W, CANCEL_H],
            egui::Button::new(crate::i18n::t("draw.cancel")),
        );
        widget_tooltip(
            &col,
            &cancel_resp,
            crate::i18n::t("draw.cancel_tip"),
            cancel_resp.rect,
        );
        if cancel_resp.clicked() {
            request = Some(false);
        }

        col.add_space(14.0);
        col.separator();
        col.add_space(6.0);
        col.label(
            RichText::new(crate::i18n::t("draw.col_image"))
                .size(10.0)
                .color(MUTED),
        );
        let (iw, ih) = self
            .base
            .as_ref()
            .map(|b| (b.width, b.height))
            .unwrap_or((0, 0));
        col.label(
            RichText::new(
                crate::i18n::t("draw.dimensions")
                    .replace("{w}", &iw.to_string())
                    .replace("{h}", &ih.to_string()),
            )
            .size(11.0),
        );
        col.add_space(6.0);
        col.label(
            RichText::new(crate::i18n::t("draw.col_objects"))
                .size(10.0)
                .color(MUTED),
        );
        col.label(RichText::new(format!("{}", self.board.objects.len())).size(11.0));
        col.label(
            RichText::new(crate::i18n::t("draw.col_selection"))
                .size(10.0)
                .color(MUTED),
        );
        col.label(
            RichText::new(if self.board.selected.is_empty() {
                "—".to_string()
            } else {
                crate::i18n::t("draw.object_count")
                    .replace("{n}", &self.board.selected.len().to_string())
            })
            .size(11.0),
        );
        col.add_space(8.0);
        col.separator();
        col.add_space(4.0);
        col.label(
            RichText::new(crate::i18n::t("draw.col_insert"))
                .size(10.0)
                .color(MUTED),
        );
        let emoji_resp = col.add_sized(
            [120.0, 22.0],
            egui::Button::new(crate::i18n::t("draw.emoji_btn")),
        );
        widget_tooltip(
            &col,
            &emoji_resp,
            crate::i18n::t("draw.emoji_tip"),
            emoji_resp.rect,
        );
        if emoji_resp.clicked() {
            self.emoji_picker = !self.emoji_picker;
        }
        let cursor_resp = col.add_sized(
            [120.0, 22.0],
            egui::Button::new(crate::i18n::t("draw.cursor_btn")),
        );
        widget_tooltip(
            &col,
            &cursor_resp,
            crate::i18n::t("draw.cursor_tip"),
            cursor_resp.rect,
        );
        if cursor_resp.clicked() {
            self.cursor_picker = !self.cursor_picker;
        }

        // One-shot status strip (issue #48): the save result — the written
        // path, or a cancelled save — is echoed here instead of staying a
        // write-only string. Existing copy/cut/paste/flatten messages share
        // the same strip.
        if !self.status.is_empty() {
            col.add_space(8.0);
            col.separator();
            col.label(RichText::new(&self.status).size(10.0).color(MUTED));
        }

        // DFM keeps zoom controls in the left rail (`BntZoomIn` at 3,457,
        // `BntFit` at 3,487); the action column only carries OK/Cancel and
        // the read-only summary, so it ends above the full-width PagesPanel.

        request
    }

    // ------------------------------------------------------------------
    // canvas
    // ------------------------------------------------------------------

    fn canvas_panel(&mut self, ui: &mut Ui, ctx: &egui::Context, rect: Rect) {
        self.canvas_size = rect.size();
        if self.base.is_none() {
            let p = ui.painter();
            p.rect_filled(rect, 0.0, self.theme.mat);
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                crate::i18n::t("prev.no_image"),
                FontId::proportional(12.0),
                Color32::from_gray(90),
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

        // Single source for both painting and hit-testing: the shared layout
        // places the image once, and the Board records the same origin so the
        // paint rect and the hit rect never drift apart (issue #10).
        let image_size = self
            .base
            .as_ref()
            .map(|b| egui::vec2(b.width as f32, b.height as f32))
            .unwrap_or_default();
        let (off, _) =
            Board::image_layout(image_size, self.board.zoom, rect.size(), self.board.scroll);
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

        if pressed {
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
            self.dirty = true;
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
            self.dirty = true;
        } else if !pressed && self.board.is_pointer_held() && c_resp.dragged() {
            if let Some(p) = ctx
                .input(|i| i.pointer.latest_pos())
                .or_else(|| c_resp.interact_pointer_pos())
            {
                let local = (p - canvas_rect.min).to_pos2();
                if self.board.on_pointer_drag(local) {
                    self.dirty = true;
                }
            }
        }

        // Wheel: plain = scroll, Ctrl = Fit <-> 100 % toggle (spec 05 §6).
        let wheel = ctx.input(|i| i.smooth_scroll_delta.y);
        if wheel != 0.0 {
            if ctrl {
                if let Some(b) = self.base.as_ref() {
                    self.board
                        .toggle_fit_100(b.width as u32, b.height as u32, rect.size());
                }
            } else {
                self.board.wheel_scroll(-wheel / 40.0);
            }
        }

        if self.dirty {
            self.retexture(ctx);
        }
        self.draw_canvas(&mut canvas_ui, ctx, canvas_rect);
    }

    // ------------------------------------------------------------------
    // option pages (spec 06 §1.4/§1.5)
    // ------------------------------------------------------------------

    fn current_page(&self) -> PageId {
        if self.board.selected.len() == 1 {
            if let Some(o) = self.board.objects.get(self.board.selected[0]) {
                return PageId::from_object(o);
            }
        }
        let page = PageId::from_tool(self.board.tool);
        if page == PageId::Step && self.board.option_badge().is_letter {
            return PageId::StepABC;
        }
        page
    }

    fn option_panel(&mut self, ui: &mut Ui, rect: Rect, canvas_size: Vec2) {
        let page = self.current_page();
        let p = ui.painter();
        p.rect_filled(rect, 0.0, PAGE_BG);
        p.line_segment(
            [
                egui::pos2(rect.min.x, rect.min.y),
                egui::pos2(rect.max.x, rect.min.y),
            ],
            Stroke::new(1.0, BORDER),
        );

        // One visible tab, like `TTntPageControl` with TabVisible=false:
        // the active page's caption, then a 24-px content strip.
        let tab_w = (page.title().len() as f32 * 6.2 + 26.0).max(90.0);
        let tab = Rect::from_min_max(rect.min, egui::pos2(rect.min.x + tab_w, rect.min.y + 22.0));
        p.rect_filled(tab, 0.0, Color32::WHITE);
        p.line_segment(
            [
                egui::pos2(tab.min.x, tab.max.y - 1.0),
                egui::pos2(tab.max.x, tab.max.y - 1.0),
            ],
            Stroke::new(1.0, ACCENT),
        );
        p.text(
            egui::pos2(tab.min.x + 10.0, tab.center().y),
            Align2::LEFT_CENTER,
            page.title(),
            FontId::proportional(10.5),
            INK,
        );
        p.line_segment(
            [
                egui::pos2(rect.min.x, rect.min.y + 22.0),
                egui::pos2(rect.max.x, rect.min.y + 22.0),
            ],
            Stroke::new(1.0, BORDER),
        );

        let body = Rect::from_min_max(
            egui::pos2(rect.min.x + 8.0, rect.min.y + 25.0),
            egui::pos2(rect.max.x - 8.0, rect.max.y - 3.0),
        );
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::left_to_right(egui::Align::TOP).with_main_wrap(true)),
        );
        body_ui.spacing_mut().item_spacing = egui::vec2(4.0, 3.0);
        self.page_body(&mut body_ui, page, canvas_size);
    }

    fn page_body(&mut self, ui: &mut Ui, page: PageId, canvas_size: Vec2) {
        match page {
            PageId::Ready => {
                let txt = crate::i18n::t("draw.ready_hint");
                ui.label(RichText::new(txt).size(10.5).color(MUTED));
            }
            PageId::TextBox | PageId::TextOval | PageId::TextPlain => self.text_page(ui, page),
            PageId::Step | PageId::StepABC => self.step_page(ui),
            PageId::Line | PageId::Pencil | PageId::LLine | PageId::PLine | PageId::FancyLine => {
                self.line_page(ui)
            }
            PageId::Rect | PageId::RectFill => self.shape_page(ui, true),
            PageId::Oval | PageId::OvalFill => self.shape_page(ui, false),
            PageId::Polygon => self.shape_page(ui, true),
            PageId::Image => self.image_page(ui),
            PageId::SelectCanvas => self.select_canvas_page(ui),
            PageId::Fill => self.fill_page(ui),
            PageId::Eraser => self.eraser_page(ui),
            PageId::Blur => self.blur_page(ui),
            PageId::Highlighter => self.highlighter_page(ui),
            PageId::LineHighlighter => self.line_highlighter_page(ui),
            PageId::Bracket => self.bracket_page(ui),
            PageId::Magnifier => self.magnifier_page(ui),
            PageId::Emoji => self.emoji_page(ui),
            PageId::Cursor => self.cursor_page(ui),
        }
        let _ = canvas_size;
    }

    /// DFM page 8: Color / Opacity / Shadow / Blur / Shape / Border /
    /// Indent / Pixelated.
    fn highlighter_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(
            ui,
            st.fill.get_or_insert(Color32::YELLOW),
            "opt highlighter color",
        );
        field(ui, crate::i18n::t("fld.opacity"));
        let mut op = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut op, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(op);
        }
        field(ui, crate::i18n::t("fld.shape"));
        let shape = st.style_index & 0x03;
        for (label, v) in [("shape.rect", 0u32), ("shape.round", 1), ("shape.oval", 2)] {
            let label = crate::i18n::t(label);
            if ui.selectable_label(shape == v, label).clicked() {
                st.style_index = (st.style_index & !0x03) | v;
            }
        }
        field(ui, crate::i18n::t("fld.border"));
        let mut border = st.style_index & 0x10 != 0;
        if ui.checkbox(&mut border, crate::i18n::t("opt.on")).changed() {
            st.style_index ^= 0x10;
        }
        let mut indent = st.style_index & 0x20 != 0;
        if ui
            .checkbox(&mut indent, crate::i18n::t("opt.indent"))
            .changed()
        {
            st.style_index ^= 0x20;
        }
        let mut pixel = st.style_index & 0x40 != 0;
        if ui
            .checkbox(&mut pixel, crate::i18n::t("opt.pixel"))
            .changed()
        {
            st.style_index ^= 0x40;
        }
        ui.checkbox(&mut st.shadow.on, crate::i18n::t("fld.shadow"));
        if st != before {
            self.board.apply_option(&st);
            self.dirty = true;
        }
    }

    /// DFM page 10: Color / Width / Opacity / Flat-Round / Pixelated.
    fn line_highlighter_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut st.pen_color, "opt line highlighter color");
        field(ui, crate::i18n::t("fld.width"));
        ui.add(
            egui::DragValue::new(&mut st.pen_width)
                .range(1.0..=60.0)
                .speed(0.5),
        );
        field(ui, crate::i18n::t("fld.opacity"));
        let mut op = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut op, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(op);
        }
        field(ui, crate::i18n::t("fld.shape"));
        for (label, bit) in [("shape.flat", 0u32), ("shape.round", 1)] {
            let label = crate::i18n::t(label);
            if ui
                .selectable_label(st.style_index & 1 == bit, label)
                .clicked()
            {
                st.style_index = (st.style_index & !1) | bit;
            }
        }
        let mut pixel = st.style_index & 0x40 != 0;
        if ui
            .checkbox(&mut pixel, crate::i18n::t("opt.pixel"))
            .changed()
        {
            st.style_index ^= 0x40;
        }
        ui.checkbox(&mut st.shadow.on, crate::i18n::t("fld.shadow"));
        if st != before {
            self.board.apply_option(&st);
            self.dirty = true;
        }
    }

    /// `BntBracket`: eight arm layouts, width and colour.
    fn bracket_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut st.pen_color, "opt bracket color");
        field(ui, crate::i18n::t("fld.width"));
        ui.add(
            egui::DragValue::new(&mut st.pen_width)
                .range(0.0..=20.0)
                .speed(0.5),
        );
        field(ui, crate::i18n::t("fld.shape"));
        let label_keys = [
            "bracket.both",
            "bracket.left",
            "bracket.right",
            "bracket.top",
            "bracket.bottom",
            "bracket.corners",
            "bracket.topbot",
            "bracket.frame",
        ];
        egui::ComboBox::from_id_salt("bracket shape")
            .width(96.0)
            .selected_text(crate::i18n::t(label_keys[(st.style_index & 7) as usize]))
            .show_ui(ui, |ui| {
                for (i, key) in label_keys.iter().enumerate() {
                    let label = crate::i18n::t(key);
                    if ui
                        .selectable_label(st.style_index & 7 == i as u32, label)
                        .clicked()
                    {
                        st.style_index = (st.style_index & !7) | i as u32;
                    }
                }
            });
        if st != before {
            self.board.apply_option(&st);
            self.dirty = true;
        }
    }

    /// `BntMagnifier`: zoom step and lens shape.
    fn magnifier_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.zoom"));
        let zoom = 2.0 + (st.style_index & 0x0F) as f32 * 0.5;
        egui::ComboBox::from_id_salt("magnifier zoom")
            .width(70.0)
            .selected_text(format!("{zoom:.1}x"))
            .show_ui(ui, |ui| {
                for (i, z) in [2.0_f32, 2.5, 3.0, 3.5, 4.0].iter().enumerate() {
                    if ui
                        .selectable_label(st.style_index & 0x0F == i as u32, format!("{z:.1}x"))
                        .clicked()
                    {
                        st.style_index = (st.style_index & !0x0F) | i as u32;
                    }
                }
            });
        field(ui, crate::i18n::t("fld.lens"));
        for (label, oval) in [("shape.rect", false), ("shape.oval", true)] {
            let label = crate::i18n::t(label);
            let on = (st.style_index & 0x10 != 0) == oval;
            if ui.selectable_label(on, label).clicked() {
                st.style_index = if oval {
                    st.style_index | 0x10
                } else {
                    st.style_index & !0x10
                };
            }
        }
        field(ui, crate::i18n::t("fld.border"));
        color_swatch(ui, &mut st.pen_color, "opt magnifier border");
        if st != before {
            self.board.apply_option(&st);
            self.dirty = true;
        }
    }

    fn emoji_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut st.pen_color, "opt emoji color");
        field(ui, crate::i18n::t("fld.size"));
        ui.add(
            egui::DragValue::new(&mut st.pen_width)
                .range(8.0..=256.0)
                .speed(1.0),
        );
        field(ui, crate::i18n::t("fld.opacity"));
        let mut op = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut op, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(op);
        }
        ui.checkbox(&mut st.shadow.on, crate::i18n::t("fld.shadow"));
        if ui.button(crate::i18n::t("draw.pick_emoji")).clicked() {
            self.emoji_picker = !self.emoji_picker;
        }
        if st != before {
            self.board.apply_option(&st);
            self.dirty = true;
        }
    }

    fn cursor_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut st.pen_color, "opt cursor color");
        field(ui, crate::i18n::t("fld.size"));
        ui.add(
            egui::DragValue::new(&mut st.pen_width)
                .range(8.0..=256.0)
                .speed(1.0),
        );
        field(ui, crate::i18n::t("fld.opacity"));
        let mut op = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut op, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(op);
        }
        if ui.button(crate::i18n::t("draw.pick_cursor")).clicked() {
            self.cursor_picker = !self.cursor_picker;
        }
        if st != before {
            self.board.apply_option(&st);
            self.dirty = true;
        }
    }

    /// Shared Style block: Width / Color / Opacity / Dash / End / Fill /
    /// Outline / Shadow. `shape` and `line` decide which family rows are
    /// relevant; every row stays reachable for a selected object.
    fn style_block(
        &mut self,
        ui: &mut Ui,
        st: &mut model::Style,
        shape: bool,
        line: bool,
        with_fill: bool,
    ) {
        let mut changed = false;

        field(ui, crate::i18n::t("fld.width"));
        let width_resp = ui.add(
            egui::DragValue::new(&mut st.pen_width)
                .range(0.0..=60.0)
                .speed(0.5),
        );
        if self.trace_io {
            eprintln!(
                "[draw] opt opt width {:.2} {:.2} {:.2} {:.2}",
                width_resp.rect.min.x,
                width_resp.rect.min.y,
                width_resp.rect.max.x,
                width_resp.rect.max.y
            );
        }
        if width_resp.changed() {
            changed = true;
        }

        field(ui, crate::i18n::t("fld.color"));
        let pc_prev = st.pen_color;
        let mut pc = pc_prev;
        let sw = color_swatch(ui, &mut pc, "opt pen color");
        if self.trace_io {
            eprintln!(
                "[draw] opt opt color {:.2} {:.2} {:.2} {:.2}",
                sw.rect.min.x, sw.rect.min.y, sw.rect.max.x, sw.rect.max.y
            );
        }
        if pc != pc_prev {
            st.pen_color = pc;
            changed = true;
        }

        field(ui, crate::i18n::t("fld.opacity"));
        let mut tr = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut tr, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(tr);
            changed = true;
        }

        if line {
            field(ui, crate::i18n::t("fld.dash"));
            egui::ComboBox::from_id_salt("dash")
                .width(78.0)
                .selected_text(dash_label(st.dash))
                .show_ui(ui, |ui| {
                    for d in DASH_ORDER {
                        if ui.selectable_label(st.dash == d, dash_label(d)).clicked() {
                            st.dash = d;
                            changed = true;
                        }
                    }
                });
            field(ui, crate::i18n::t("fld.end"));
            egui::ComboBox::from_id_salt("end_style")
                .width(104.0)
                .selected_text(end_label(st.end_style))
                .show_ui(ui, |ui| {
                    for i in 0..10 {
                        if ui
                            .selectable_label(st.end_style == i, end_label(i))
                            .clicked()
                        {
                            st.end_style = i;
                            changed = true;
                        }
                    }
                });
        }

        if with_fill {
            field(ui, crate::i18n::t("fld.fill"));
            let mut solid = st.fill.is_some();
            if ui
                .checkbox(&mut solid, crate::i18n::t("opt.solid"))
                .changed()
            {
                st.fill = if solid {
                    Some(st.fill.unwrap_or(Color32::WHITE))
                } else {
                    None
                };
                changed = true;
            }
            if let Some(fill) = st.fill {
                let mut f = fill;
                color_swatch(ui, &mut f, "opt fill color");
                if f != fill {
                    st.fill = Some(f);
                    changed = true;
                }
            }
        }

        if shape {
            field(ui, crate::i18n::t("fld.outline"));
            if ui
                .add(egui::DragValue::new(&mut st.outline_width).range(0..=10))
                .changed()
            {
                changed = true;
            }
            if st.outline_width > 0 {
                let mut oc = st.outline_color;
                color_swatch(ui, &mut oc, "opt outline color");
                if oc != st.outline_color {
                    st.outline_color = oc;
                    changed = true;
                }
            }
            if ui
                .checkbox(&mut st.shadow.on, crate::i18n::t("fld.shadow"))
                .changed()
            {
                changed = true;
            }
            let shadow_btn = ui.small_button("…");
            widget_tooltip(
                ui,
                &shadow_btn,
                crate::i18n::t("dlg.shadow_options"),
                shadow_btn.rect,
            );
            if shadow_btn.clicked() {
                self.show_shadow = true;
            }
        }

        if changed {
            self.board.apply_option(st);
            self.dirty = true;
        }
    }

    fn line_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        self.style_block(ui, &mut st, false, true, false);
    }

    fn shape_page(&mut self, ui: &mut Ui, _rect_shape: bool) {
        let mut st = self.board.option_style();
        self.style_block(ui, &mut st, true, false, true);
    }

    fn text_page(&mut self, ui: &mut Ui, page: PageId) {
        let oval = page == PageId::TextOval;
        let boxed = page != PageId::TextPlain;
        let mut ts = self.board.option_text();
        let before = ts.clone();
        let mut st = self.board.option_style();
        let style_before = st.clone();

        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut ts.color, "opt text color");

        field(ui, crate::i18n::t("fld.opacity"));
        let mut op = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut op, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(op);
        }

        if boxed && !oval {
            field(ui, crate::i18n::t("fld.bg"));
            ui.checkbox(&mut ts.bg, crate::i18n::t("fld.bg"));
            if ts.bg {
                color_swatch(ui, &mut ts.bg_color, "opt text bg color");
            }
        } else {
            // The oval box and plain text have no background option
            // (spec 07 §2.5 / §2.6).
            ts.bg = false;
        }

        field(ui, crate::i18n::t("fld.outline"));
        ui.add(
            egui::DragValue::new(&mut ts.outline_width)
                .range(0.0..=10.0)
                .speed(0.5),
        );
        if ts.outline_width > 0.0 {
            color_swatch(ui, &mut ts.outline_color, "opt text outline color");
        }

        field(ui, crate::i18n::t("fld.font"));
        let families: Vec<String> = ui.ctx().memory_mut(|m| {
            let slot = m
                .data
                .get_temp_mut_or_default::<Vec<String>>(egui::Id::unique("fsc-rs-font-families"));
            if slot.is_empty() {
                *slot = raster::font_families();
            }
            slot.clone()
        });
        let preview = if ts.font.is_empty() {
            crate::i18n::t("opt.default_font").to_string()
        } else {
            ts.font.clone()
        };
        egui::ComboBox::from_id_salt("text font family")
            .selected_text(preview)
            .width(110.0)
            .show_ui(ui, |ui| {
                for f in &families {
                    if ui.selectable_label(ts.font == *f, f).clicked() {
                        ts.font = f.clone();
                    }
                }
            });

        field(ui, crate::i18n::t("fld.size"));
        ui.add(
            egui::DragValue::new(&mut ts.size)
                .range(6.0..=96.0)
                .speed(1.0),
        );
        ui.checkbox(&mut ts.bold, RichText::new("B").strong());
        ui.checkbox(&mut ts.italic, RichText::new("I").italics());
        ui.checkbox(&mut ts.underline, RichText::new("U").underline());

        field(ui, crate::i18n::t("fld.align"));
        for (label, a) in [
            ("L", Align::Left),
            ("C", Align::Center),
            ("R", Align::Right),
        ] {
            if ui.selectable_label(ts.align == a, label).clicked() {
                ts.align = a;
            }
        }

        if boxed && !oval {
            field(ui, crate::i18n::t("fld.round"));
            ui.add(
                egui::DragValue::new(&mut ts.round)
                    .range(0.0..=40.0)
                    .speed(0.5),
            );
        }

        field(ui, crate::i18n::t("fld.spacing"));
        ui.add(
            egui::DragValue::new(&mut ts.line_spacing)
                .range(0.0..=60.0)
                .speed(0.5),
        );
        field(ui, crate::i18n::t("fld.letter"));
        ui.add(
            egui::DragValue::new(&mut ts.letter_spacing)
                .range(-5.0..=20.0)
                .speed(0.5),
        );

        if ts != before {
            self.board.apply_text_option(&ts);
            self.dirty = true;
        }
        if st != style_before {
            self.board.apply_option(&st);
            self.dirty = true;
        }
    }

    fn step_page(&mut self, ui: &mut Ui) {
        let mut bs = self.board.option_badge();
        let before = bs.clone();

        if ui.selectable_label(!bs.is_letter, "123").clicked() {
            bs.is_letter = false;
        }
        if ui.selectable_label(bs.is_letter, "ABC").clicked() {
            bs.is_letter = true;
        }
        if bs.is_letter {
            field(ui, crate::i18n::t("fld.letter"));
            let mut v = bs.letter as u32;
            if ui.add(egui::DragValue::new(&mut v).range(0..=25)).changed() {
                bs.letter = (b'A' + v as u8) as char;
            }
        } else {
            field(ui, crate::i18n::t("fld.value"));
            ui.add(egui::DragValue::new(&mut bs.value).range(0..=99));
        }

        field(ui, crate::i18n::t("fld.size"));
        for (label, lvl) in [("S", 0u8), ("M", 1), ("L", 2)] {
            if ui.selectable_label(bs.size_level == lvl, label).clicked() {
                bs.size_level = lvl;
            }
        }
        if ui
            .selectable_label(bs.round, crate::i18n::t("shape.round"))
            .clicked()
        {
            bs.round = true;
        }
        if ui
            .selectable_label(!bs.round, crate::i18n::t("shape.square"))
            .clicked()
        {
            bs.round = false;
        }
        field(ui, crate::i18n::t("fld.border"));
        color_swatch(ui, &mut bs.border, "opt badge border");
        field(ui, crate::i18n::t("fld.bg"));
        color_swatch(ui, &mut bs.bg, "opt badge bg");
        field(ui, crate::i18n::t("fld.glyph"));
        color_swatch(ui, &mut bs.font, "opt badge glyph");
        ui.checkbox(&mut bs.shadow.on, crate::i18n::t("fld.shadow"));

        if bs != before {
            self.board.apply_badge_option(&bs);
            self.dirty = true;
        }
    }

    fn image_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.bg"));
        let mut bg = st.fill.unwrap_or(Color32::WHITE);
        color_swatch(ui, &mut bg, "opt picture bg");
        st.fill = Some(bg);
        field(ui, crate::i18n::t("fld.trans"));
        ui.add(egui::DragValue::new(&mut st.transparency).range(0..=100));
        ui.checkbox(&mut st.shadow.on, crate::i18n::t("fld.shadow"));
        if st != before {
            self.board.apply_option(&st);
            self.dirty = true;
        }
    }

    fn fill_page(&mut self, ui: &mut Ui) {
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut self.board.fill_color, "opt shadow color");
        field(ui, crate::i18n::t("fld.tolerance"));
        let mut tol = self.board.fill_tolerance;
        if ui
            .add(egui::DragValue::new(&mut tol).range(0..=255))
            .changed()
        {
            self.board.fill_tolerance = tol;
        }
        if ui
            .add_enabled(
                self.board.fill_tolerance != 32,
                egui::Button::new(crate::i18n::t("dlg.reset")),
            )
            .clicked()
        {
            self.board.fill_tolerance = 32;
        }
    }

    fn eraser_page(&mut self, ui: &mut Ui) {
        let mut es = self.board.template(Tool::Eraser);
        let before = es.clone();
        field(ui, crate::i18n::t("fld.size"));
        ui.add(
            egui::DragValue::new(&mut es.eraser_size)
                .range(1.0..=60.0)
                .speed(1.0),
        );
        field(ui, crate::i18n::t("fld.style"));
        if ui
            .selectable_label(es.eraser_blur, crate::i18n::t("page.blur"))
            .clicked()
        {
            es.eraser_blur = true;
        }
        if ui
            .selectable_label(!es.eraser_blur, crate::i18n::t("opt.pixel"))
            .clicked()
        {
            es.eraser_blur = false;
        }
        if es != before {
            self.board.apply_option(&es);
            self.dirty = true;
        }
    }

    fn blur_page(&mut self, ui: &mut Ui) {
        let mut bs = self.board.option_blur();
        let before = bs.clone();
        if ui
            .selectable_label(bs.blur_style, crate::i18n::t("opt.smooth"))
            .clicked()
        {
            bs.blur_style = true;
        }
        if ui
            .selectable_label(!bs.blur_style, crate::i18n::t("opt.pixelated"))
            .clicked()
        {
            bs.blur_style = false;
        }
        field(ui, crate::i18n::t("fld.strength"));
        let names = ["25%", "50%", "75%", "100%"];
        egui::ComboBox::from_id_salt("blur_strength")
            .width(64.0)
            .selected_text(names[bs.blur_strength.min(3) as usize])
            .show_ui(ui, |ui| {
                for (i, n) in names.iter().enumerate() {
                    if ui
                        .selectable_label(bs.blur_strength as usize == i, *n)
                        .clicked()
                    {
                        bs.blur_strength = i as u8;
                    }
                }
            });
        field(ui, crate::i18n::t("fld.shape"));
        for (i, label) in [(0u8, "shape.rect"), (1, "shape.round"), (2, "shape.oval")] {
            let label = crate::i18n::t(label);
            if ui.selectable_label(bs.blur_shape == i, label).clicked() {
                bs.blur_shape = i;
            }
        }

        if bs != before {
            if bs.blur_style != before.blur_style {
                self.board.apply_blur_style(bs.blur_style);
                let mut t = self.board.template(Tool::Blur);
                t.blur_style = bs.blur_style;
                self.board.set_template(Tool::Blur, &t);
            } else {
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

    fn select_canvas_page(&mut self, ui: &mut Ui) {
        // Row 1: shape + spotlight parameters (spec 07 §9-§10).
        field(ui, crate::i18n::t("fld.shape"));
        for (shape, key) in [
            (SelShape::Rectangle, "shape.rect"),
            (SelShape::Oval, "shape.oval"),
            (SelShape::Freehand, "shape.free"),
            (SelShape::Polygon, "shape.poly"),
            (SelShape::RoundRect, "shape.round"),
        ] {
            let label = crate::i18n::t(key);
            if ui
                .selectable_label(self.board.sel_shape == shape, label)
                .clicked()
            {
                self.board.sel_shape = shape;
            }
        }
        ui.separator();
        field(ui, crate::i18n::t("fld.spot"));
        ui.add(
            egui::DragValue::new(&mut self.board.spotlight_dark)
                .range(0..=100)
                .prefix("d "),
        );
        ui.add(
            egui::DragValue::new(&mut self.board.spotlight_blur)
                .range(0..=100)
                .prefix("b "),
        );
        ui.add(
            egui::DragValue::new(&mut self.board.spotlight_edge)
                .range(0..=100)
                .prefix("e "),
        );
        ui.checkbox(&mut self.board.spotlight_gray, crate::i18n::t("opt.gray"));

        // Row 2: selection commands.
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
            .map(|r| r.iter().any(|x| x.shape == SelShape::Polygon))
            .unwrap_or(false);

        let crop = ui.add_enabled(has_sel, egui::Button::new(crate::i18n::t("tb.crop")));
        if self.trace_io {
            eprintln!(
                "[draw] btn Crop {:.2} {:.2} {:.2} {:.2}",
                crop.rect.min.x, crop.rect.min.y, crop.rect.max.x, crop.rect.max.y
            );
        }
        if crop.clicked() {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            // `crop_selection` clears the selection, so capture the origin
            // first; the trace is what the harness compares against.
            let origin = self.board.canvas_selection.as_ref().map(|rs| {
                let ox = rs
                    .iter()
                    .map(|r| (r.rect.min.x.floor() as i64).max(0))
                    .min()
                    .unwrap_or(0);
                let oy = rs
                    .iter()
                    .map(|r| (r.rect.min.y.floor() as i64).max(0))
                    .min()
                    .unwrap_or(0);
                (ox, oy)
            });
            if self.board.crop_selection() {
                self.dirty = true;
                if self.trace_io {
                    let (ox, oy) = origin.unwrap_or((0, 0));
                    eprintln!(
                        "[draw] crop -> {}x{} @ {},{}",
                        self.board.pixel_w, self.board.pixel_h, ox, oy
                    );
                }
            }
        }
        if ui
            .add_enabled(has_sel, egui::Button::new(crate::i18n::t("tb.copy")))
            .clicked()
            && self.board.copy_selection()
        {
            self.status = crate::i18n::t("status.copied").into();
        }
        if ui
            .add_enabled(has_sel, egui::Button::new(crate::i18n::t("tb.cut")))
            .clicked()
        {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            if self.board.cut_selection() {
                self.dirty = true;
                self.status = crate::i18n::t("status.cut").into();
            }
        }
        if ui
            .add_enabled(has_sel, egui::Button::new(crate::i18n::t("menu.delete")))
            .clicked()
        {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            if self.board.clear_selection() {
                self.dirty = true;
            }
        }
        let fill_color = self.board.fill_color;
        if ui
            .add_enabled(has_sel, egui::Button::new(crate::i18n::t("fld.fill")))
            .clicked()
        {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            if self.board.fill_selection(fill_color) {
                self.dirty = true;
            }
        }
        if ui
            .add_enabled(
                has_sel && !polygon_sel,
                egui::Button::new(crate::i18n::t("btn.spot_light")),
            )
            .clicked()
        {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            if self.board.spotlight() {
                self.dirty = true;
            }
        }
        if ui
            .add_enabled(has_sel, egui::Button::new(crate::i18n::t("btn.clear")))
            .clicked()
        {
            self.board.canvas_selection = None;
        }
        let has_clip = crate::editor::clipboard::get_image().is_some();
        if ui
            .add_enabled(has_clip, egui::Button::new(crate::i18n::t("tb.paste")))
            .clicked()
        {
            if let Some(img) = crate::editor::clipboard::get_image() {
                if let Some(b) = self.base.as_ref() {
                    self.board.init_pixel_layer(&b.data, b.width, b.height);
                }
                let x = (self.board.pixel_w as i64 - img.width as i64) / 2;
                let y = (self.board.pixel_h as i64 - img.height as i64) / 2;
                if self.board.paste_at(&img, x.max(0), y.max(0)) {
                    self.dirty = true;
                    self.status = crate::i18n::t("status.pasted").into();
                }
            }
        }
        if ui
            .add_enabled(
                !self.board.objects.is_empty(),
                egui::Button::new(crate::i18n::t("btn.flatten")),
            )
            .clicked()
        {
            if let (Some(b), Some(font)) = (self.base.as_ref(), self.font.as_ref()) {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
                if self.board.flatten_objects(font, None) {
                    self.dirty = true;
                    self.status = crate::i18n::t("status.flattened").into();
                }
            }
        }
        field(ui, crate::i18n::t("fld.fill"));
        color_swatch(ui, &mut self.board.fill_color, "opt sel fill color");
    }

    /// The Expand Canvas panel (spec 07 §12 `TExpandCanvas`, modeless).
    fn expand_window(&mut self, ui: &mut Ui, canvas: Rect) {
        let mut open = true;
        let pos = canvas.center() - egui::vec2(130.0, 120.0);
        egui::Window::new(crate::i18n::t("dlg.expand_canvas"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .default_pos(pos)
            .show(ui.ctx(), |ui| {
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::t("fld.width"));
                    if ui
                        .add(egui::DragValue::new(&mut self.expand.width).range(-4000..=4000))
                        .changed()
                    {
                        self.apply_expand();
                    }
                    ui.label(crate::i18n::t("dlg.height"));
                    if ui
                        .add(egui::DragValue::new(&mut self.expand.height).range(-4000..=4000))
                        .changed()
                    {
                        self.apply_expand();
                    }
                });
                let nw = (self.board.pixel_w as i64 + self.expand.width).max(0);
                let nh = (self.board.pixel_h as i64 + self.expand.height).max(0);
                ui.label(
                    crate::i18n::t("dlg.new_size")
                        .replace("{w}", &nw.to_string())
                        .replace("{h}", &nh.to_string()),
                );
                ui.label(crate::i18n::t("dlg.anchor"));
                egui::Grid::new("expand_anchor")
                    .spacing([2.0, 2.0])
                    .show(ui, |ui| {
                        for row in 0..3 {
                            for col in 0..3 {
                                let idx = row * 3 + col;
                                let sel = self.expand.anchor == idx;
                                let anchor_btn = ui.add_sized(
                                    [22.0, 18.0],
                                    egui::Button::new(if sel { "*" } else { "." }).selected(sel),
                                );
                                widget_tooltip(
                                    ui,
                                    &anchor_btn,
                                    &crate::i18n::t("dlg.anchor_tip")
                                        .replace("{idx}", &idx.to_string()),
                                    anchor_btn.rect,
                                );
                                if anchor_btn.clicked() {
                                    self.expand.anchor = idx;
                                    self.apply_expand();
                                }
                            }
                            ui.end_row();
                        }
                    });
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::t("fld.bg"));
                    let before = self.expand.color;
                    color_swatch(ui, &mut self.expand.color, "opt expand bg");
                    if self.expand.color != before {
                        self.apply_expand();
                    }
                });
            });
        self.show_expand = open;
    }

    /// `TShadowSettings` (DFM `BntShadowSettingsClick`): offset, blur,
    /// opacity and colour for the selected object / active template.
    fn shadow_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut st = self.board.option_style();
        let before = st.clone();
        egui::Window::new(crate::i18n::t("dlg.shadow_options"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.checkbox(&mut st.shadow.on, crate::i18n::t("dlg.enable_shadow"));
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::t("dlg.offset_x"));
                    ui.add(egui::DragValue::new(&mut st.shadow.dx).range(-100.0..=100.0));
                    ui.label(crate::i18n::t("dlg.offset_y"));
                    ui.add(egui::DragValue::new(&mut st.shadow.dy).range(-100.0..=100.0));
                });
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::t("page.blur"));
                    ui.add(egui::DragValue::new(&mut st.shadow.blur).range(0.0..=40.0));
                });
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::t("fld.opacity"));
                    ui.add(egui::Slider::new(&mut st.shadow.opacity, 0..=100).suffix("%"));
                });
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::t("fld.color"));
                    let mut c = st.shadow.color;
                    color_swatch(ui, &mut c, "opt shadow settings color");
                    if c != st.shadow.color {
                        st.shadow.color = c;
                    }
                });
                if ui.button(crate::i18n::t("dlg.reset")).clicked() {
                    st.shadow = model::Shadow::default();
                    st.shadow.on = true;
                }
            });
        if st != before {
            self.board.apply_option(&st);
            self.dirty = true;
        }
        self.show_shadow = open;
    }

    /// Where an inserted object lands: the centre of the loaded image in
    /// image px. Falls back to the current view when nothing is loaded.
    fn insert_center(&self) -> (f32, f32) {
        if let Some(b) = self.base.as_ref() {
            (b.width as f32 / 2.0, b.height as f32 / 2.0)
        } else {
            (
                self.board.scroll.x + self.canvas_size.x / 2.0,
                self.board.scroll.y + self.canvas_size.y / 2.0,
            )
        }
    }

    /// `BntEmoji` picker. Unicode glyphs stand in for the 61 DFM bitmaps:
    /// the resource pack is not in this repository, and a system emoji is
    /// the same user-visible object.
    fn emoji_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut picked: Option<char> = None;
        egui::Window::new(crate::i18n::t("dlg.emoji_picker"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(crate::i18n::t("dlg.emoji_hint"))
                        .size(10.0)
                        .color(MUTED),
                );
                egui::Grid::new("emoji_grid")
                    .spacing([4.0, 4.0])
                    .show(ui, |ui| {
                        for (i, ch) in EMOJI.iter().enumerate() {
                            if ui
                                .add_sized(
                                    [30.0, 28.0],
                                    egui::Button::new(RichText::new(ch.to_string()).size(18.0)),
                                )
                                .clicked()
                            {
                                picked = Some(*ch);
                            }
                            if i % 8 == 7 {
                                ui.end_row();
                            }
                        }
                    });
            });
        if let Some(ch) = picked {
            let (x, y) = self.insert_center();
            self.board.insert_emoji(ch, x, y);
            self.dirty = true;
            self.emoji_picker = false;
        } else {
            self.emoji_picker = open;
        }
    }

    /// `CursorPopupMenu` picker: the DFM's 19 cursor tags.
    fn cursor_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut picked: Option<u8> = None;
        egui::Window::new(crate::i18n::t("dlg.cursor_picker"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(crate::i18n::t("dlg.cursor_hint"))
                        .size(10.0)
                        .color(MUTED),
                );
                egui::Grid::new("cursor_grid")
                    .spacing([4.0, 4.0])
                    .show(ui, |ui| {
                        for (i, key) in CURSOR_KEYS.iter().enumerate() {
                            let name = crate::i18n::t(key);
                            if ui
                                .add_sized(
                                    [92.0, 22.0],
                                    egui::Button::new(format!("{}  {name}", i + 1)),
                                )
                                .clicked()
                            {
                                picked = Some(i as u8 + 1);
                            }
                            if i % 3 == 2 {
                                ui.end_row();
                            }
                        }
                    });
            });
        if let Some(id) = picked {
            let (x, y) = self.insert_center();
            self.board.insert_cursor(id, x, y);
            self.dirty = true;
            self.cursor_picker = false;
        } else {
            self.cursor_picker = open;
        }
    }
}

/// Emoji palette. The DFM Emoji page is generated at runtime and stores no
/// bitmap assets; the original renders Unicode emoji with the system colour
/// face, so this list is the same mechanism with the DFM's 61 entries.
const EMOJI: &[char] = &[
    '😀', '😄', '😅', '😂', '🙂', '😉', '😊', '😍', '😘', '😎', '😢', '😭', '😡', '😱', '😴', '😇',
    '🤔', '😐', '😬', '🙄', '😋', '😜', '🤗', '🤩', '🥳', '😏', '😒', '😞', '😤', '😩', '😰', '😳',
    '🥺', '😷', '🤒', '👍', '👎', '👏', '🙏', '💪', '👌', '✌', '❤', '💔', '💯', '⭐', '🔥', '💡',
    '✅', '❌', '⚠', '❓', '❗', '➡', '⬅', '⬆', '⬇', '🎯', '📌', '🔍', '🎉',
];

/// DFM `CursorPopupMenu` order (tags 1..19); labels resolve through the
/// `cursor.*` i18n keys so both languages render the localised pointer names.
const CURSOR_KEYS: [&str; 19] = [
    "cursor.0",
    "cursor.1",
    "cursor.2",
    "cursor.3",
    "cursor.4",
    "cursor.5",
    "cursor.6",
    "cursor.7",
    "cursor.8",
    "cursor.9",
    "cursor.10",
    "cursor.11",
    "cursor.12",
    "cursor.13",
    "cursor.14",
    "cursor.15",
    "cursor.16",
    "cursor.17",
    "cursor.18",
];

/// Small grey field caption, the DFM's 8-pt labels.
fn field(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(10.0).color(MUTED));
}

/// F-key + Ctrl bindings (DFM Hint suffixes). A physical slot maps to at
/// most one tool; the uniqueness/coverage tests below guard this table.
const SHORTCUT_BINDINGS: [(egui::Key, bool, Tool); 23] = [
    (egui::Key::F1, false, Tool::Select),
    (egui::Key::F2, false, Tool::SelectImage),
    (egui::Key::F3, false, Tool::TextRectBox),
    (egui::Key::F3, true, Tool::TextOvalBox),
    (egui::Key::F4, false, Tool::Text),
    (egui::Key::F5, false, Tool::Number),
    (egui::Key::F6, false, Tool::Line),
    (egui::Key::F6, true, Tool::Line2),
    (egui::Key::F7, false, Tool::Polyline),
    (egui::Key::F7, true, Tool::Eraser),
    (egui::Key::F8, false, Tool::PLine),
    (egui::Key::F8, true, Tool::Polygon),
    (egui::Key::F9, false, Tool::Rectangle1),
    (egui::Key::F9, true, Tool::Rectangle2),
    (egui::Key::F10, false, Tool::Ellipse1),
    (egui::Key::F10, true, Tool::Ellipse2),
    (egui::Key::F11, false, Tool::LMarker),
    (egui::Key::F12, false, Tool::Marker),
    // Issue #54: the five previously unbound tools. Slots below are the Ctrl
    // halves of F-keys whose plain half and paired Ctrl half were both free;
    // Ctrl+F5 is intentionally left spare.
    (egui::Key::F1, true, Tool::LLine),
    (egui::Key::F2, true, Tool::FloodFill),
    (egui::Key::F4, true, Tool::Blur),
    (egui::Key::F11, true, Tool::Bracket),
    (egui::Key::F12, true, Tool::Magnifier),
];

/// Map an F-key + Ctrl to a tool (DFM Hint suffixes).
fn shortcut_tool(key: egui::Key, ctrl: bool) -> Option<Tool> {
    SHORTCUT_BINDINGS
        .iter()
        .find(|(k, c, _)| *k == key && *c == ctrl)
        .map(|(_, _, t)| *t)
}

// ----------------------------------------------------------------------
// icons: vector approximations of the DFM PNG bitmaps (no image assets
// ship with the reverse-engineering tree, so every glyph is marked [U])
// ----------------------------------------------------------------------

fn line(p: &egui::Painter, a: Pos2, b: Pos2, c: Color32, w: f32) {
    p.line_segment([a, b], Stroke::new(w, c));
}

fn poly(p: &egui::Painter, pts: &[Pos2], c: Color32, w: f32, closed: bool) {
    if pts.len() < 2 {
        return;
    }
    if closed {
        p.add(egui::Shape::closed_line(pts.to_vec(), Stroke::new(w, c)));
    } else {
        p.add(egui::Shape::line(pts.to_vec(), Stroke::new(w, c)));
    }
}

fn paint_icon(p: &egui::Painter, rect: Rect, item: RailItem, c: Color32) {
    let b = rect.shrink(6.0);
    let (l, t, r, bo) = (b.min.x, b.min.y, b.max.x, b.max.y);
    let w = 1.4;
    match item {
        Tool(T::Select) => {
            poly(
                p,
                &[
                    Pos2::new(l + 2.0, t + 1.0),
                    Pos2::new(l + 2.0, bo - 3.0),
                    Pos2::new(l + 10.0, t + 8.5),
                    Pos2::new(l + 7.0, t + 8.5),
                    Pos2::new(l + 11.0, bo - 1.0),
                    Pos2::new(l + 13.5, bo - 2.5),
                    Pos2::new(l + 9.5, t + 10.0),
                    Pos2::new(l + 14.0, t + 10.5),
                ],
                c,
                w,
                true,
            );
        }
        Tool(T::SelectImage) => {
            let dash = 2.5;
            let mut x = l + 1.0;
            while x < r - 1.0 {
                line(
                    p,
                    Pos2::new(x, t + 1.0),
                    Pos2::new((x + dash).min(r - 1.0), t + 1.0),
                    c,
                    w,
                );
                line(
                    p,
                    Pos2::new(x, bo - 1.0),
                    Pos2::new((x + dash).min(r - 1.0), bo - 1.0),
                    c,
                    w,
                );
                x += dash * 2.0;
            }
            let mut y = t + 1.0;
            while y < bo - 1.0 {
                line(
                    p,
                    Pos2::new(l + 1.0, y),
                    Pos2::new(l + 1.0, (y + dash).min(bo - 1.0)),
                    c,
                    w,
                );
                line(
                    p,
                    Pos2::new(r - 1.0, y),
                    Pos2::new(r - 1.0, (y + dash).min(bo - 1.0)),
                    c,
                    w,
                );
                y += dash * 2.0;
            }
            p.circle_stroke(b.center(), 2.0, Stroke::new(w, c));
        }
        Tool(T::Text) | Tool(T::TextRectBox) | Tool(T::TextOvalBox) => {
            if matches!(item, Tool(T::TextRectBox)) {
                p.rect_stroke(b, 0.0, Stroke::new(w, c), StrokeKind::Inside);
            } else if matches!(item, Tool(T::TextOvalBox)) {
                p.circle_stroke(
                    b.center(),
                    b.width().min(b.height()) / 2.0,
                    Stroke::new(w, c),
                );
            }
            p.text(
                b.center(),
                Align2::CENTER_CENTER,
                "T",
                FontId::proportional(11.0),
                c,
            );
        }
        Tool(T::Number) => {
            p.circle_stroke(
                b.center(),
                b.width().min(b.height()) / 2.0,
                Stroke::new(w, c),
            );
            p.text(
                b.center(),
                Align2::CENTER_CENTER,
                "1",
                FontId::proportional(9.5),
                c,
            );
        }
        Tool(T::Line) => {
            line(
                p,
                Pos2::new(l + 1.0, bo - 1.0),
                Pos2::new(r - 1.0, t + 1.0),
                c,
                w,
            );
            line(
                p,
                Pos2::new(r - 1.0, t + 1.0),
                Pos2::new(r - 5.5, t + 1.5),
                c,
                w,
            );
            line(
                p,
                Pos2::new(r - 1.0, t + 1.0),
                Pos2::new(r - 1.5, t + 5.5),
                c,
                w,
            );
        }
        Tool(T::LLine) => {
            line(
                p,
                Pos2::new(l + 1.0, bo - 1.0),
                Pos2::new(r - 1.0, t + 1.0),
                c,
                w,
            );
        }
        Tool(T::Line2) => {
            poly(
                p,
                &[
                    Pos2::new(l + 1.0, bo - 4.0),
                    Pos2::new(l + 5.0, t + 3.0),
                    Pos2::new(l + 9.0, bo - 3.0),
                    Pos2::new(r - 1.0, t + 2.0),
                ],
                c,
                w,
                false,
            );
        }
        Tool(T::Polyline) | Tool(T::PLine) => {
            let pts = [
                Pos2::new(l + 1.0, bo - 2.0),
                Pos2::new(l + 6.0, t + 3.0),
                Pos2::new(r - 5.0, t + 6.0),
                Pos2::new(r - 1.0, bo - 3.0),
            ];
            poly(p, &pts, c, w, false);
            for q in pts {
                p.circle_filled(q, 1.6, c);
            }
        }
        Tool(T::Rectangle1) => {
            p.rect_stroke(b, 0.0, Stroke::new(w, c), StrokeKind::Inside);
        }
        Tool(T::Rectangle2) => {
            p.rect_filled(b, 0.0, c.gamma_multiply(0.55));
            p.rect_stroke(b, 0.0, Stroke::new(w, c), StrokeKind::Inside);
        }
        Tool(T::Ellipse1) => {
            p.circle_stroke(
                b.center(),
                b.width().min(b.height()) / 2.0,
                Stroke::new(w, c),
            );
        }
        Tool(T::Ellipse2) => {
            p.circle_filled(
                b.center(),
                b.width().min(b.height()) / 2.0,
                c.gamma_multiply(0.55),
            );
            p.circle_stroke(
                b.center(),
                b.width().min(b.height()) / 2.0,
                Stroke::new(w, c),
            );
        }
        Tool(T::Polygon) => {
            let ctr = b.center();
            let rad = b.width().min(b.height()) / 2.0;
            let mut pts = Vec::new();
            for i in 0..5 {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::TAU / 5.0;
                pts.push(ctr + Vec2::angled(a) * rad);
            }
            p.add(egui::Shape::convex_polygon(
                pts.clone(),
                c.gamma_multiply(0.55),
                Stroke::new(w, c),
            ));
        }
        Tool(T::LMarker) => {
            line(
                p,
                Pos2::new(l + 2.0, bo - 3.0),
                Pos2::new(r - 3.0, t + 3.0),
                c.gamma_multiply(0.7),
                6.0,
            );
        }
        Tool(T::Marker) => {
            let r2 = Rect::from_min_max(
                Pos2::new(l + 1.0, b.center().y - 3.0),
                Pos2::new(r - 1.0, b.center().y + 3.0),
            );
            p.rect_filled(r2, 2.0, c.gamma_multiply(0.7));
        }
        Tool(T::FloodFill) => {
            poly(
                p,
                &[
                    Pos2::new(l + 2.0, bo - 5.0),
                    Pos2::new(l + 9.0, t + 1.0),
                    Pos2::new(r - 1.0, bo - 7.0),
                    Pos2::new(l + 6.0, bo - 1.0),
                ],
                c,
                w,
                true,
            );
            p.circle_filled(Pos2::new(r - 1.5, bo - 2.0), 1.8, c);
        }
        Tool(T::Eraser) => {
            poly(
                p,
                &[
                    Pos2::new(l + 2.0, bo - 2.0),
                    Pos2::new(l + 8.0, t + 1.0),
                    Pos2::new(r - 1.0, bo - 7.0),
                    Pos2::new(l + 5.0, bo - 1.0),
                ],
                c,
                w,
                true,
            );
            line(p, Pos2::new(l + 1.0, bo), Pos2::new(r, bo), c, w);
        }
        Tool(T::Blur) => {
            for (i, y) in [t + 3.0, b.center().y, bo - 3.0].iter().enumerate() {
                let mut x = l + 1.0 + (i as f32) * 1.5;
                while x < r - 1.0 {
                    line(
                        p,
                        Pos2::new(x, *y),
                        Pos2::new((x + 2.0).min(r - 1.0), *y),
                        c,
                        w,
                    );
                    x += 4.0;
                }
            }
        }
        Tool(T::Bracket) => {
            poly(
                p,
                &[
                    Pos2::new(l + 1.0, t + 1.0),
                    Pos2::new(l + 1.0, bo - 1.0),
                    Pos2::new(l + 5.0, bo - 1.0),
                ],
                c,
                w,
                false,
            );
            poly(
                p,
                &[
                    Pos2::new(r - 1.0, t + 1.0),
                    Pos2::new(r - 1.0, bo - 1.0),
                    Pos2::new(r - 5.0, bo - 1.0),
                ],
                c,
                w,
                false,
            );
        }
        Tool(T::Magnifier) => {
            p.circle_stroke(Pos2::new(l + 7.0, t + 6.0), 5.0, Stroke::new(w, c));
            line(
                p,
                Pos2::new(l + 10.5, t + 9.5),
                Pos2::new(r - 1.0, bo - 1.0),
                c,
                w + 0.6,
            );
        }
        InsertImage => {
            p.rect_stroke(b, 1.0, Stroke::new(w, c), StrokeKind::Inside);
            poly(
                p,
                &[
                    Pos2::new(l + 1.0, bo - 2.0),
                    Pos2::new(l + 6.0, t + 6.0),
                    Pos2::new(l + 10.0, bo - 4.0),
                    Pos2::new(r - 4.0, t + 3.0),
                    Pos2::new(r - 1.0, bo - 2.0),
                ],
                c,
                w,
                false,
            );
            p.circle_filled(Pos2::new(r - 4.0, t + 3.0), 1.6, c);
        }
        ExpandCanvas => {
            line(
                p,
                Pos2::new(l + 6.0, b.center().y),
                Pos2::new(r - 2.0, b.center().y),
                c,
                w,
            );
            line(
                p,
                Pos2::new(b.center().x, t + 6.0),
                Pos2::new(b.center().x, bo - 2.0),
                c,
                w,
            );
            line(
                p,
                Pos2::new(r - 2.0, b.center().y),
                Pos2::new(r - 5.0, b.center().y - 2.0),
                c,
                w,
            );
            line(
                p,
                Pos2::new(r - 2.0, b.center().y),
                Pos2::new(r - 5.0, b.center().y + 2.0),
                c,
                w,
            );
            line(
                p,
                Pos2::new(b.center().x, bo - 2.0),
                Pos2::new(b.center().x - 2.0, bo - 5.0),
                c,
                w,
            );
            line(
                p,
                Pos2::new(b.center().x, bo - 2.0),
                Pos2::new(b.center().x + 2.0, bo - 5.0),
                c,
                w,
            );
        }
        Delete => {
            p.rect_stroke(
                Rect::from_min_max(Pos2::new(l + 3.0, t + 5.0), Pos2::new(r - 3.0, bo - 1.0)),
                1.0,
                Stroke::new(w, c),
                StrokeKind::Inside,
            );
            line(
                p,
                Pos2::new(l + 2.0, t + 3.0),
                Pos2::new(r - 2.0, t + 3.0),
                c,
                w,
            );
            line(
                p,
                Pos2::new(b.center().x - 2.0, t + 1.0),
                Pos2::new(b.center().x + 2.0, t + 1.0),
                c,
                w,
            );
        }
        Undo | Redo => {
            let flip = if matches!(item, Redo) { -1.0 } else { 1.0 };
            let ctr = b.center();
            let pts = [
                ctr + Vec2::new(-6.0 * flip, 4.0),
                ctr + Vec2::new(-2.0 * flip, -4.0),
                ctr + Vec2::new(5.0 * flip, -2.0),
                ctr + Vec2::new(5.0 * flip, 4.0),
            ];
            poly(p, &pts, c, w, false);
            let tip = ctr + Vec2::new(-6.0 * flip, 4.0);
            line(p, tip, tip + Vec2::new(4.0 * flip, -1.0), c, w);
            line(p, tip, tip + Vec2::new(-flip, -4.0), c, w);
        }
        ZoomIn => {
            p.circle_stroke(Pos2::new(l + 7.0, t + 6.0), 5.0, Stroke::new(w, c));
            line(
                p,
                Pos2::new(l + 10.5, t + 9.5),
                Pos2::new(r - 1.0, bo - 1.0),
                c,
                w + 0.6,
            );
            line(
                p,
                Pos2::new(l + 4.5, t + 6.0),
                Pos2::new(l + 9.5, t + 6.0),
                c,
                w,
            );
            line(
                p,
                Pos2::new(l + 7.0, t + 3.5),
                Pos2::new(l + 7.0, t + 8.5),
                c,
                w,
            );
        }
        ActualSize => {
            p.text(
                b.center(),
                Align2::CENTER_CENTER,
                "1:1",
                FontId::proportional(9.0),
                c,
            );
        }
        Fit => {
            p.rect_stroke(b, 1.0, Stroke::new(w, c), StrokeKind::Inside);
            line(
                p,
                Pos2::new(l + 1.0, t + 5.0),
                Pos2::new(l + 5.0, t + 1.0),
                c,
                w,
            );
            line(
                p,
                Pos2::new(r - 1.0, bo - 5.0),
                Pos2::new(r - 5.0, bo - 1.0),
                c,
                w,
            );
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::model::{DrawObject, Style};

    fn obj(kind: Kind) -> DrawObject {
        DrawObject::new(
            0,
            kind,
            Geom::Box {
                l: 0.0,
                t: 0.0,
                r: 10.0,
                b: 10.0,
                round: 0.0,
                oval: false,
            },
        )
    }

    #[test]
    fn panel_layout_matches_the_dfm_rectangles() {
        let vp = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1182.0, 572.0));
        let (rail, action, page, canvas) = panel_layout(vp, IconSize::Small);
        assert_eq!(rail.width(), 60.0);
        assert_eq!(canvas.left(), 61.0);
        assert_eq!(canvas.right(), 977.0, "ImageEnV right edge");
        assert_eq!(canvas.top(), 0.0);
        assert_eq!(canvas.bottom(), 479.0, "ImageEnV bottom edge");
        assert_eq!(page.left(), 61.0);
        assert_eq!(page.right(), 1180.0, "PagesPanel right edge");
        assert_eq!(page.top(), 482.0, "3 px gap below the canvas");
        assert_eq!(page.bottom(), 562.0, "10 px bottom margin");
        assert_eq!(
            action.bottom(),
            canvas.bottom(),
            "action column ends at 479"
        );
    }

    #[test]
    fn action_column_buttons_match_the_dfm_rectangles() {
        // Issue #9 NIT-1: DFM `BntOK` 73×30 @ (997,38), `BntCancel`
        // 73×25 @ (997,73). The action column left edge is x=977, so the
        // inner left inset is 20 px; OK top 38, OK→Cancel gap 5.
        let vp = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1182.0, 572.0));
        let (_rail, action, _page, _canvas) = panel_layout(vp, IconSize::Small);
        assert_eq!(ACTION_BTN_W, 73.0);
        assert_eq!(OK_H, 30.0);
        assert_eq!(CANCEL_H, 25.0);
        assert_eq!(
            action.left() + ACTION_INSET_X,
            997.0,
            "button left edge aligns to DFM x=997"
        );
        // DFM absolute stacks: OK 38..68, Cancel 73..98.
        assert_eq!(OK_TOP + OK_H, 68.0);
        assert_eq!(OK_TOP + OK_H + OK_CANCEL_GAP, 73.0);
        assert_eq!(OK_TOP + OK_H + OK_CANCEL_GAP + CANCEL_H, 98.0);
    }

    #[test]
    fn rail_width_small_matches_dfm() {
        // Small reproduces the DFM 60 px rail; the derived width is the
        // single source for the rail background and canvas split.
        assert_eq!(rail_width(IconSize::Small), 60.0);
        assert_eq!(rail_button(IconSize::Small), 26.0);
    }

    #[test]
    fn panel_layout_and_canvas_view_share_the_rail_width_source() {
        // Issue #22: rail background, canvas split and canvas viewport width
        // must all derive from the one `rail_width(tier)` value, not a fixed
        // 60 px constant.
        let vp = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1182.0, 572.0));
        for tier in IconSize::ALL {
            let (rail, _action, _page, _canvas) = panel_layout(vp, tier);
            assert_eq!(
                rail.width(),
                rail_width(tier),
                "rail background must follow rail_width({tier:?})"
            );
            let view = canvas_view_size(vp, tier);
            assert_eq!(
                view.x,
                vp.width() - rail_width(tier) - ACTION_W,
                "canvas view width must subtract rail_width({tier:?})"
            );
        }
    }

    #[test]
    fn xl_rail_button_right_edge_stays_inside_the_rail() {
        // Issue #22 geometry defect: XL right column right edge was
        // min.x + 61 against a 60 px rail background. The derived rail
        // width must cover the right-column button with its 3 px margin.
        for tier in IconSize::ALL {
            let btn = rail_button(tier);
            let right_edge = rail_width(tier) - 3.0;
            assert!(
                right_edge >= btn,
                "tier {tier:?} button right edge {right_edge} overflows rail {:.1}",
                rail_width(tier)
            );
        }
    }

    #[test]
    fn rail_button_strictly_increases_across_tiers() {
        let btns: Vec<f32> = IconSize::ALL.iter().map(|t| rail_button(*t)).collect();
        for w in btns.windows(2) {
            assert!(w[1] > w[0], "rail_button must grow per tier: {btns:?}");
        }
    }

    #[test]
    fn rail_keeps_seventeen_rows_for_small_and_xl() {
        // Every tool/action row must paint fully inside the rail across all
        // tiers; the minimum Draw viewport is 560 px high.
        for tier in IconSize::ALL {
            let btn = rail_button(tier);
            let cols = rail_columns(tier);
            let gap = 2.0;
            let mut y = 5.0;
            for group in RAIL {
                let rows = group.len().div_ceil(cols);
                y += rows as f32 * (btn + gap);
                y += 5.0;
            }
            let used = y - 5.0;
            assert!(used <= 560.0 - 4.0, "tier {tier:?} rail overflows: {used}");
            let right_col = 3.0 + (cols as f32) * btn + (cols as f32 - 1.0) * gap;
            assert!(
                right_col <= rail_width(tier) - 3.0,
                "tier {tier:?} rail clips a column"
            );
        }
        assert_eq!(RAIL.iter().map(|g| g.len().div_ceil(2)).sum::<usize>(), 17);
    }

    #[test]
    fn emoji_palette_matches_the_dfm_count() {
        assert_eq!(EMOJI.len(), 61);
        assert_eq!(CURSOR_KEYS.len(), 19);
    }

    #[test]
    fn every_tool_selects_a_titled_page() {
        assert_eq!(PageId::ALL.len(), 27, "TTEXTBOARD has 27 Pages tabs");
        for p in PageId::ALL {
            assert!(!p.title().is_empty(), "{p:?} has no page title");
        }
        for t in Tool::ALL {
            let p = PageId::from_tool(t);
            assert!(!p.title().is_empty(), "{t:?} has no page title");
        }
        // Issue #6 (R1): the PLine tool's page title must name the Arrow it
        // creates, in both languages, and must not carry the legacy "Polyline"
        // / "折线" wording.
        for lang in crate::i18n::Lang::ALL {
            let pl = PageId::from_tool(Tool::PLine);
            let title = crate::i18n::tr(lang, pl.title_key());
            assert!(
                title.to_lowercase().contains("arrow") || title.contains("箭头"),
                "PLine page title {title:?} ({lang:?}) must name Arrow"
            );
            assert!(
                !title.to_lowercase().contains("polyline") && !title.contains("折线"),
                "PLine page title {title:?} must not name Polyline"
            );
        }
        assert_eq!(PageId::from_tool(Tool::Rectangle1), PageId::Rect);
        assert_eq!(PageId::from_tool(Tool::Rectangle2), PageId::RectFill);
        assert_eq!(PageId::from_tool(Tool::Ellipse1), PageId::Oval);
        assert_eq!(PageId::from_tool(Tool::Ellipse2), PageId::OvalFill);
        assert_eq!(PageId::from_tool(Tool::Number), PageId::Step);
        assert_eq!(PageId::from_tool(Tool::TextRectBox), PageId::TextBox);
        assert_eq!(PageId::from_tool(Tool::TextOvalBox), PageId::TextOval);
    }

    #[test]
    fn selected_object_switches_to_its_own_page() {
        // spec 06 §1.5: the object's own face wins over the armed tool.
        let mut hollow = obj(Kind::Rect);
        assert_eq!(PageId::from_object(&hollow), PageId::Rect);
        hollow.style.fill = Some(Color32::RED);
        assert_eq!(PageId::from_object(&hollow), PageId::RectFill);

        let mut oval = obj(Kind::Ellipse);
        assert_eq!(PageId::from_object(&oval), PageId::Oval);
        oval.geom = Geom::Box {
            l: 0.0,
            t: 0.0,
            r: 10.0,
            b: 10.0,
            round: 0.0,
            oval: true,
        };
        assert_eq!(PageId::from_object(&oval), PageId::Oval);

        assert_eq!(PageId::from_object(&obj(Kind::Text)), PageId::TextPlain);
        assert_eq!(PageId::from_object(&obj(Kind::Number)), PageId::Step);
        let mut letter = obj(Kind::Number);
        letter.badge.is_letter = true;
        assert_eq!(PageId::from_object(&letter), PageId::StepABC);
        assert_eq!(PageId::from_object(&obj(Kind::Picture)), PageId::Image);
        let mut boxed = obj(Kind::TextBox);
        boxed.geom = Geom::Box {
            l: 0.0,
            t: 0.0,
            r: 10.0,
            b: 10.0,
            round: 0.0,
            oval: true,
        };
        assert_eq!(PageId::from_object(&boxed), PageId::TextOval);
        let mut rect_box = obj(Kind::TextBox);
        rect_box.style = Style::default();
        assert_eq!(PageId::from_object(&rect_box), PageId::TextBox);
    }

    #[test]
    fn tooltip_sits_above_the_icon_when_there_is_room() {
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
        let icon = Rect::from_min_size(egui::pos2(10.0, 100.0), egui::vec2(26.0, 26.0));
        let (anchor, align) = tooltip_placement(icon, screen, 220.0, 40.0);

        assert_eq!(align, egui::RectAlign::TOP);
        let tip = tooltip_rect(anchor, align, egui::vec2(220.0, 40.0));
        // Tooltip bottom edge sits TIP_GAP above the icon top.
        assert!((tip.bottom() - (icon.top() - TIP_GAP)).abs() < 1e-3);
        assert!(tip.top() >= screen.top() - 1e-3);
    }

    #[test]
    fn tooltip_placement_uses_real_headless_galley_metrics() {
        // Headless egui pass: no GUI window is opened, but fonts are loaded and
        // the text goes through the same `LayoutJob` -> `layout_job` -> galley
        // path the production tooltip uses. The real galley size (not a
        // synthetic stub) drives the placement assertion.
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
        let long_text = "This is a deliberately long tooltip sentence so the wrapped galley spans more than one line inside the popup content width.";

        let mut galley_size = egui::vec2(0.0, 0.0);
        let output = ctx.run_pass(egui::RawInput::default(), |ctx| {
            let ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("tooltip-galley-test"),
                egui::UiBuilder::new(),
            );
            let font_id = ui
                .style()
                .text_styles
                .get(&egui::TextStyle::Body)
                .cloned()
                .unwrap_or_else(|| FontId::proportional(11.0));
            let mut job = egui::epaint::text::LayoutJob::simple_singleline(
                long_text.to_owned(),
                font_id,
                INK,
            );
            job.wrap = egui::epaint::text::TextWrapping::wrap_at_width(TIP_CONTENT_WIDTH);
            galley_size = ui.fonts_mut(|fonts| fonts.layout_job(job)).size();
        });
        // Headless test: no backend to apply texture deltas to.
        output.drop_without_applying_deltas();

        // The long text really wraps to multiple lines; otherwise this test
        // would not exercise the multi-line reserved-room path.
        assert!(
            galley_size.y > 20.0,
            "expected a multi-line galley, got {galley_size:?}"
        );

        let icon = Rect::from_min_size(egui::pos2(10.0, 100.0), egui::vec2(26.0, 26.0));
        let (anchor, align) = tooltip_placement(icon, screen, galley_size.x, galley_size.y);

        assert_eq!(align, egui::RectAlign::TOP);
        let tip = tooltip_rect(anchor, align, galley_size);
        assert!(tip.top() >= screen.top() - 1e-3);
        assert!(tip.bottom() <= icon.top() - TIP_GAP + 1e-3);

        // The tooltip must not cover the pointer hotspot on the icon.
        let hotspot = Rect::from_center_size(icon.center(), egui::vec2(4.0, 4.0));
        assert!(!tip.intersects(hotspot));
    }

    #[test]
    fn tooltip_flips_below_when_the_top_edge_has_no_room() {
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
        // Icon flush with the top edge; a 40px tooltip cannot fit above it.
        let icon = Rect::from_min_size(egui::pos2(10.0, 0.0), egui::vec2(26.0, 26.0));
        let (anchor, align) = tooltip_placement(icon, screen, 220.0, 40.0);

        assert_eq!(align, egui::RectAlign::BOTTOM);
        let tip = tooltip_rect(anchor, align, egui::vec2(220.0, 40.0));
        assert!(tip.top() >= icon.bottom() + TIP_GAP - 1e-3);
        assert!(tip.bottom() <= screen.bottom() + 1e-3);
    }

    #[test]
    fn tooltip_clamps_near_the_left_and_right_screen_edges() {
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));

        // Icon near the left edge: a 220px tooltip would overflow left.
        let left = Rect::from_min_size(egui::pos2(0.0, 100.0), egui::vec2(26.0, 26.0));
        let (anchor, align) = tooltip_placement(left, screen, 220.0, 40.0);
        let tip = tooltip_rect(anchor, align, egui::vec2(220.0, 40.0));
        assert!(tip.left() >= screen.left() - 1e-3);

        // Icon near the right edge: tooltip clamped to the right edge.
        let right = Rect::from_min_size(egui::pos2(1156.0, 100.0), egui::vec2(26.0, 26.0));
        let (anchor, align) = tooltip_placement(right, screen, 220.0, 40.0);
        let tip = tooltip_rect(anchor, align, egui::vec2(220.0, 40.0));
        assert!(tip.right() <= screen.right() + 1e-3);
    }

    #[test]
    fn tooltip_height_fits_a_wrapped_two_line_text() {
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
        let icon = Rect::from_min_size(egui::pos2(10.0, 100.0), egui::vec2(26.0, 26.0));
        // Two wrapped lines: the placement must reserve this much vertical
        // room instead of assuming a single-line tooltip.
        let (anchor, align) = tooltip_placement(icon, screen, 200.0, 32.0);

        assert_eq!(align, egui::RectAlign::TOP);
        let tip = tooltip_rect(anchor, align, egui::vec2(200.0, 32.0));
        assert!((tip.height() - 32.0).abs() < 1e-3);
        assert!(tip.bottom() <= icon.top() - TIP_GAP + 1e-3);
    }

    #[test]
    fn tooltip_never_covers_the_pointer_hotspot() {
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
        let icons = [
            Rect::from_min_size(egui::pos2(10.0, 100.0), egui::vec2(26.0, 26.0)),
            Rect::from_min_size(egui::pos2(10.0, 0.0), egui::vec2(26.0, 26.0)),
            Rect::from_min_size(egui::pos2(10.0, 546.0), egui::vec2(26.0, 26.0)),
            Rect::from_min_size(egui::pos2(950.0, 200.0), egui::vec2(26.0, 26.0)),
        ];
        for icon in icons {
            let (anchor, align) = tooltip_placement(icon, screen, 220.0, 40.0);
            let tip = tooltip_rect(anchor, align, egui::vec2(220.0, 40.0));
            // Pointer hotspot centered on the icon (issue acceptance: the
            // tooltip must not cover the pointer hotspot).
            let hotspot = Rect::from_center_size(icon.center(), egui::vec2(4.0, 4.0));
            assert!(
                !tip.intersects(hotspot),
                "tooltip {tip:?} covers hotspot {hotspot:?} for icon {icon:?}"
            );
            assert!(tip.left() >= screen.left() - 1e-3);
            assert!(tip.right() <= screen.right() + 1e-3);
            assert!(tip.top() >= screen.top() - 1e-3);
            assert!(tip.bottom() <= screen.bottom() + 1e-3);
        }
    }

    #[test]
    fn swatch_tooltip_uses_the_same_placement_strategy_as_other_widgets() {
        // The colour swatch (32×24, `host.rs::color_swatch`) routes its RGB
        // hover tip through `widget_tooltip` -> `tooltip_placement`. Pin the
        // swatch-sized rect to the same above / edge-flip / horizontal-clamp
        // contract as the rail icons, so a bespoke swatch placement cannot
        // slip back in (issue #49, follow-up to #26).
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));

        // Room above: tooltip sits above the swatch, clear of the hotspot.
        let swatch = Rect::from_min_size(egui::pos2(200.0, 200.0), egui::vec2(32.0, 24.0));
        let (anchor, align) = tooltip_placement(swatch, screen, 120.0, 24.0);
        assert_eq!(align, egui::RectAlign::TOP);
        let tip = tooltip_rect(anchor, align, egui::vec2(120.0, 24.0));
        assert!(tip.bottom() <= swatch.top() - TIP_GAP + 1e-3);
        let hotspot = Rect::from_center_size(swatch.center(), egui::vec2(4.0, 4.0));
        assert!(!tip.intersects(hotspot));

        // Flush to the top edge: flips below and stays on screen.
        let top = Rect::from_min_size(egui::pos2(200.0, 0.0), egui::vec2(32.0, 24.0));
        let (anchor, align) = tooltip_placement(top, screen, 120.0, 24.0);
        assert_eq!(align, egui::RectAlign::BOTTOM);
        let tip = tooltip_rect(anchor, align, egui::vec2(120.0, 24.0));
        assert!(tip.top() >= top.bottom() + TIP_GAP - 1e-3);
        assert!(tip.bottom() <= screen.bottom() + 1e-3);

        // Near the left edge: horizontal clamp keeps the tip on screen.
        let left = Rect::from_min_size(egui::pos2(0.0, 200.0), egui::vec2(32.0, 24.0));
        let (anchor, align) = tooltip_placement(left, screen, 120.0, 24.0);
        let tip = tooltip_rect(anchor, align, egui::vec2(120.0, 24.0));
        assert!(tip.left() >= screen.left() - 1e-3);
        assert!(tip.right() <= screen.right() + 1e-3);
    }

    /// Every F-key × Ctrl slot that `shortcut_tool` binds.
    fn shortcut_bindings() -> &'static [(egui::Key, bool, Tool)] {
        &SHORTCUT_BINDINGS
    }

    #[test]
    fn shortcut_combinations_are_unique() {
        // Issue #54: no physical key may carry two tool bindings, so a
        // repeated (key, ctrl) pair would silently shadow the first arm.
        let bindings = shortcut_bindings();
        let mut pairs: Vec<(egui::Key, bool)> = bindings
            .iter()
            .map(|(key, ctrl, _)| (*key, *ctrl))
            .collect();
        let before = pairs.len();
        pairs.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
        pairs.dedup();
        assert_eq!(
            pairs.len(),
            before,
            "duplicate (key, ctrl) shortcut combination detected"
        );
    }

    #[test]
    fn every_tool_is_reachable_from_a_shortcut() {
        // Issue #54: all 22 persisted tools plus Select (id 0) must map to a
        // bound slot; adding a tool without a shortcut arm fails here.
        let bindings = shortcut_bindings();
        for tool in Tool::ALL {
            assert!(
                bindings.iter().any(|(_, _, bound)| *bound == tool),
                "{tool:?} has no shortcut binding"
            );
        }
        assert_eq!(
            shortcut_tool(egui::Key::F1, false),
            Some(Tool::Select),
            "Select (id 0) must stay on plain F1"
        );
    }

    #[test]
    fn cjk_probe_chars_have_nonempty_outlines_in_system_fonts() {
        use ab_glyph::{point, Font, FontRef, PxScale};

        // Draw-page labels exercised by the zh-CN UI: 中 (U+4E2D),
        // 绘 (U+7ED8), 对 (U+5BF9).
        const CJK_PROBE: [char; 3] = ['中', '绘', '对'];
        let scale = PxScale::from(16.0);
        let mut loaded = 0;
        for face in CJK_FACES {
            let Some(bytes) = load_system_font(face.path) else {
                continue;
            };
            let font = FontRef::try_from_slice(&bytes).expect("parse gate already passed");
            for ch in CJK_PROBE {
                let id = font.glyph_id(ch);
                assert_ne!(id.0, 0, "{} missing (notdef) in {}", ch, face.name);
                let glyph = id.with_scale_and_position(scale, point(0.0, 0.0));
                let Some(outline) = font.outline_glyph(glyph) else {
                    panic!("{} has an empty outline in {}", ch, face.name);
                };
                let bounds = outline.px_bounds();
                assert!(
                    bounds.width() > 0.0 && bounds.height() > 0.0,
                    "{} outline bounds are empty in {}",
                    ch,
                    face.name
                );
            }
            loaded += 1;
        }
        // This dev machine ships the standard Windows CJK fonts; guard against
        // a silent skip on the Windows CI runner.
        assert!(loaded > 0, "no system CJK font was readable");
    }

    #[test]
    fn missing_cjk_faces_leave_builtin_chain_intact() {
        // Simulate every CJK file absent: the loader yields no names, so no
        // CJK face is appended and no missing `font_data` entry is referenced.
        let mut fonts = egui::FontDefinitions::default();
        attach_cjk_fallback(&mut fonts, &[]);
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            let chain = fonts.families.get(&family).expect("family bound");
            assert!(!chain.is_empty(), "builtin chain must survive");
            assert!(
                chain
                    .iter()
                    .all(|n| n != "msyh" && n != "simhei" && n != "simsun"),
                "missing faces must not be referenced: {chain:?}"
            );
        }
    }

    #[test]
    fn loaded_cjk_faces_appended_in_order_to_both_families() {
        let mut fonts = egui::FontDefinitions::default();
        let names: Vec<String> = CJK_FACES.iter().map(|f| f.name.to_owned()).collect();
        for n in &names {
            fonts
                .font_data
                .insert(n.clone(), egui::FontData::from_owned(Vec::new()).into());
        }
        attach_cjk_fallback(&mut fonts, &names);
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            let chain = fonts.families.get(&family).expect("family bound");
            let tail: Vec<&String> = chain.iter().rev().take(names.len()).rev().collect();
            assert_eq!(
                tail,
                names.iter().collect::<Vec<_>>(),
                "CJK faces must keep their priority order"
            );
        }
    }

    #[test]
    fn cjk_faces_are_in_the_built_fallback_chain() {
        let fonts = build_font_definitions();
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            let chain = fonts.families.get(&family).expect("family bound");
            // On this machine at least one CJK face loaded and sits after the
            // Latin primary in fallback order.
            let cjk_in_chain: Vec<&String> = chain
                .iter()
                .filter(|n| CJK_FACES.iter().any(|f| f.name == n.as_str()))
                .collect();
            assert!(
                !cjk_in_chain.is_empty(),
                "no CJK face in {family:?} chain: {chain:?}"
            );
            // Proportional keeps Tahoma as its Latin primary.
            if family == egui::FontFamily::Proportional {
                assert_eq!(chain.first(), Some(&"tahoma".to_owned()));
            }
            // Every chain entry resolves to a loaded `font_data` face.
            for name in chain {
                assert!(
                    fonts.font_data.contains_key(name),
                    "chain references missing face {name}"
                );
            }
        }
    }
}
