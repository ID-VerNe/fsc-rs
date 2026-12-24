use crate::editor::model::Kind;

/// Printable character of a plain (non-modifier, non-control) key press,
/// or `None` for navigation/editing keys. US-layout letters and digits;
/// punctuation covers the common ones. Shift handling is left to the host
/// (it passes the raw key here), so shifted letters come back lowercase.
/// This covers the ASCII the inline editor accepts; IME / dead keys are
/// out of scope for now.
#[allow(dead_code)]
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
            Tool::Line | Tool::PLine => Some(Kind::Arrow),
            Tool::Line2 | Tool::LLine => Some(Kind::Line),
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
    pub(super) fn tooltip_key(self) -> &'static str {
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
    pub(super) fn short_name_key(self) -> &'static str {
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
