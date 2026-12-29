//! Shared accessible theme tokens and Windows High Contrast synchronization.
//!
//! Centralizes WCAG 2.2 AA verified light-mode tokens and live Windows High
//! Contrast system colors for both Win32 (`COLORREF`) and `egui` (`Color32`)
//! surfaces: Draw, Preview, Main Panel, Capture overlays, Settings, and Update
//! Dialog.

use std::ffi::c_void;
use std::mem;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

use egui::Color32;
use windows_sys::Win32::Foundation::COLORREF;
use windows_sys::Win32::Graphics::Gdi::{
    GetSysColor, COLOR_3DSHADOW, COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT,
    COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST};

/// Win32 `HCF_HIGHCONTRASTON` flag for `HIGHCONTRASTW::dwFlags`.
const HCF_HIGHCONTRASTON: u32 = 0x0000_0001;

/// Win32 `HIGHCONTRASTW` layout for `SystemParametersInfoW(SPI_GETHIGHCONTRAST)`.
#[repr(C)]
struct HighContrastW {
    cb_size: u32,
    dw_flags: u32,
    lpsz_default_scheme: *mut u16,
}

/// Platform-neutral sRGB color triple convertible to both Win32 `COLORREF`
/// (`0x00BBGGRR`) and `egui::Color32`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Convert to Win32 `COLORREF` (`0x00BBGGRR`).
    pub const fn to_colorref(self) -> COLORREF {
        (self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16)
    }

    /// Unpack a Win32 `COLORREF` (`0x00BBGGRR`).
    pub const fn from_colorref(c: COLORREF) -> Self {
        Self {
            r: (c & 0xFF) as u8,
            g: ((c >> 8) & 0xFF) as u8,
            b: ((c >> 16) & 0xFF) as u8,
        }
    }

    /// Convert to an opaque `egui::Color32`.
    pub const fn to_color32(self) -> Color32 {
        Color32::from_rgb(self.r, self.g, self.b)
    }

    /// Convert from `egui::Color32` (ignoring alpha).
    pub const fn from_color32(c: Color32) -> Self {
        Self {
            r: c.r(),
            g: c.g(),
            b: c.b(),
        }
    }
}

/// Snapshot of the eight Win32 `GetSysColor` tokens queried when Windows High
/// Contrast mode is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SysColors {
    pub window: Rgb,
    pub window_text: Rgb,
    pub btn_face: Rgb,
    pub btn_text: Rgb,
    pub highlight: Rgb,
    pub highlight_text: Rgb,
    pub gray_text: Rgb,
    pub shadow_3d: Rgb,
}

/// Semantic theme palette shared across Draw, Preview, Main Panel, Capture,
/// and Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    /// True when Windows High Contrast mode is active.
    pub high_contrast: bool,

    // --- Surfaces & backgrounds ---
    /// Standard panel/dialog/toolbar background (`#F0F0F0` / `COLOR_BTNFACE`).
    pub panel_bg: Rgb,
    /// Draw left tool rail background (`#E8E8E8` / `COLOR_BTNFACE`).
    pub rail_bg: Rgb,
    /// Draw bottom option page background (`#FAFAFA` / `COLOR_WINDOW`).
    pub page_bg: Rgb,
    /// Primary elevated surface: active tabs, toolbar buttons, text fields (`#FFFFFF` / `COLOR_WINDOW`).
    pub surface_bg: Rgb,
    /// Subtle alternating/faint surface (`#F7F7F7` / `COLOR_BTNFACE`).
    pub faint_bg: Rgb,
    /// Inactive egui widget fill (`#E1E1E1` / `COLOR_BTNFACE`).
    pub inactive_btn_bg: Rgb,
    /// Inactive Preview tab fill (`#E4E4E4` / `COLOR_BTNFACE`).
    pub inactive_tab_bg: Rgb,
    /// Default canvas/preview mat background (`#C8C8C8` / `COLOR_WINDOW`).
    pub mat_bg: Rgb,
    /// Main Panel body background (`#E8E8E8` / `COLOR_BTNFACE`).
    pub main_panel_bg: Rgb,
    /// Main Panel title-row bands (`[#F4F4F4, #E9E9E9, #DCDCDC]` / `[COLOR_BTNFACE; 3]`).
    pub title_bands: [Rgb; 3],

    // --- Capture overlays (Color Picker / Freehand banner) ---
    /// Dark overlay panel fill (`#222222` / `COLOR_WINDOW`).
    pub overlay_bg: Rgb,
    /// Overlay outer border (`#949494` on `#222222` = 5.24:1 / `COLOR_WINDOWTEXT`).
    pub overlay_border: Rgb,
    /// Overlay primary readout text (`#F0F0F0` / `COLOR_WINDOWTEXT`).
    pub overlay_text: Rgb,
    /// Overlay secondary hint text (`#B0B0B0` / `COLOR_WINDOWTEXT`).
    pub overlay_muted_text: Rgb,
    /// Overlay color swatch frame (`#AAAAAA` / `COLOR_WINDOWTEXT`).
    pub overlay_swatch_frame: Rgb,

    // --- Text & icons ---
    /// Primary body/window text (`#202020` / `COLOR_WINDOWTEXT`).
    pub ink: Rgb,
    /// Button text (`#202020` / `COLOR_BTNTEXT`).
    pub btn_text: Rgb,
    /// Default toolbar/rail icon ink (`#303030` / `COLOR_BTNTEXT`).
    pub icon_fg: Rgb,
    /// Secondary/caption text on panel/page surfaces (`#595959` / `COLOR_WINDOWTEXT`).
    pub muted_text: Rgb,
    /// Draw empty-state label on `mat_bg` (`#333333` on `#C8C8C8` = 7.55:1 / `COLOR_WINDOWTEXT`).
    pub empty_state_text: Rgb,
    /// Disabled icon/control ink (`#767676` / `COLOR_GRAYTEXT`).
    pub disabled: Rgb,

    // --- Borders & separators ---
    /// Primary border on `#E4E4E4`, `#E8E8E8`, `#F0F0F0`, `#FAFAFA`, `#FFFFFF` (`#666666` / `COLOR_3DSHADOW`).
    pub border: Rgb,
    /// Inactive egui button border on `#E1E1E1` (`#595959` = 5.36:1 / `COLOR_3DSHADOW`).
    pub inactive_border: Rgb,
    /// Group separator line on `#E8E8E8` (`#666666` = 4.65:1 / `COLOR_3DSHADOW`).
    pub separator: Rgb,
    /// Draw color swatch border (`#666666` / `COLOR_WINDOWTEXT`).
    pub swatch_border: Rgb,

    // --- Accent & interactive states ---
    /// Primary accent/selection fill (`#005A9E` / `COLOR_HIGHLIGHT`).
    pub accent: Rgb,
    /// Foreground text/icon on `accent` (`#FFFFFF` = 7.10:1 / `COLOR_HIGHLIGHTTEXT`).
    pub accent_fg: Rgb,
    /// Hovered button/rail fill (`#E5F1FB` / `COLOR_BTNFACE`).
    pub hover_bg: Rgb,
    /// Pressed button/rail fill (`#CCE4F7` / `COLOR_HIGHLIGHT`).
    pub pressed_bg: Rgb,
    /// Foreground text on `pressed_bg` (`#202020` / `COLOR_HIGHLIGHTTEXT`).
    pub pressed_fg: Rgb,

    // --- Graphic indicators & dual-tone strokes ---
    /// Main Panel Output icon yellow dot (`#946800` on `#FFFFFF` = 4.95:1 / `COLOR_BTNTEXT`).
    pub output_dot_yellow: Rgb,
    /// Dual-tone outline dark base stroke (`#000000`).
    pub dual_stroke_base: Rgb,
    /// Dual-tone outline bright dashed/dotted overlay stroke (`#FFFF00`).
    pub dual_stroke_accent: Rgb,
}

impl ThemePalette {
    /// Verified WCAG 2.2 AA default light theme.
    pub const LIGHT_DEFAULT: Self = Self {
        high_contrast: false,

        panel_bg: Rgb::new(0xF0, 0xF0, 0xF0),
        rail_bg: Rgb::new(0xE8, 0xE8, 0xE8),
        page_bg: Rgb::new(0xFA, 0xFA, 0xFA),
        surface_bg: Rgb::new(0xFF, 0xFF, 0xFF),
        faint_bg: Rgb::new(0xF7, 0xF7, 0xF7),
        inactive_btn_bg: Rgb::new(0xE1, 0xE1, 0xE1),
        inactive_tab_bg: Rgb::new(0xE4, 0xE4, 0xE4),
        mat_bg: Rgb::new(0xC8, 0xC8, 0xC8),
        main_panel_bg: Rgb::new(0xE8, 0xE8, 0xE8),
        title_bands: [
            Rgb::new(0xF4, 0xF4, 0xF4),
            Rgb::new(0xE9, 0xE9, 0xE9),
            Rgb::new(0xDC, 0xDC, 0xDC),
        ],

        overlay_bg: Rgb::new(0x22, 0x22, 0x22),
        overlay_border: Rgb::new(0x94, 0x94, 0x94),
        overlay_text: Rgb::new(0xF0, 0xF0, 0xF0),
        overlay_muted_text: Rgb::new(0xB0, 0xB0, 0xB0),
        overlay_swatch_frame: Rgb::new(0xAA, 0xAA, 0xAA),

        ink: Rgb::new(0x20, 0x20, 0x20),
        btn_text: Rgb::new(0x20, 0x20, 0x20),
        icon_fg: Rgb::new(0x30, 0x30, 0x30),
        muted_text: Rgb::new(0x59, 0x59, 0x59),
        empty_state_text: Rgb::new(0x33, 0x33, 0x33),
        disabled: Rgb::new(0x76, 0x76, 0x76),

        border: Rgb::new(0x66, 0x66, 0x66),
        inactive_border: Rgb::new(0x59, 0x59, 0x59),
        separator: Rgb::new(0x66, 0x66, 0x66),
        swatch_border: Rgb::new(0x66, 0x66, 0x66),

        accent: Rgb::new(0x00, 0x5A, 0x9E),
        accent_fg: Rgb::new(0xFF, 0xFF, 0xFF),
        hover_bg: Rgb::new(0xE5, 0xF1, 0xFB),
        pressed_bg: Rgb::new(0xCC, 0xE4, 0xF7),
        pressed_fg: Rgb::new(0x20, 0x20, 0x20),

        output_dot_yellow: Rgb::new(0x94, 0x68, 0x00),
        dual_stroke_base: Rgb::new(0x00, 0x00, 0x00),
        dual_stroke_accent: Rgb::new(0xFF, 0xFF, 0x00),
    };

    pub const fn light_default() -> Self {
        Self::LIGHT_DEFAULT
    }

    /// Build a High Contrast palette directly from Win32 system colors.
    pub const fn from_sys_colors(sys: SysColors) -> Self {
        Self {
            high_contrast: true,

            panel_bg: sys.btn_face,
            rail_bg: sys.btn_face,
            page_bg: sys.window,
            surface_bg: sys.window,
            faint_bg: sys.btn_face,
            inactive_btn_bg: sys.btn_face,
            inactive_tab_bg: sys.btn_face,
            mat_bg: sys.window,
            main_panel_bg: sys.btn_face,
            title_bands: [sys.btn_face, sys.btn_face, sys.btn_face],

            overlay_bg: sys.window,
            overlay_border: sys.window_text,
            overlay_text: sys.window_text,
            overlay_muted_text: sys.window_text,
            overlay_swatch_frame: sys.window_text,

            ink: sys.window_text,
            btn_text: sys.btn_text,
            icon_fg: sys.btn_text,
            muted_text: sys.window_text,
            empty_state_text: sys.window_text,
            disabled: sys.gray_text,

            border: sys.shadow_3d,
            inactive_border: sys.shadow_3d,
            separator: sys.shadow_3d,
            swatch_border: sys.window_text,

            accent: sys.highlight,
            accent_fg: sys.highlight_text,
            hover_bg: sys.btn_face,
            pressed_bg: sys.highlight,
            pressed_fg: sys.highlight_text,

            output_dot_yellow: sys.btn_text,
            dual_stroke_base: Rgb::new(0x00, 0x00, 0x00),
            dual_stroke_accent: Rgb::new(0xFF, 0xFF, 0x00),
        }
    }

    /// Returns true if the primary panel surface is dark (relative luminance < 0.5).
    pub fn is_dark_surface(&self) -> bool {
        relative_luminance(self.panel_bg) < 0.5
    }
}

/// Query Windows via `SystemParametersInfoW(SPI_GETHIGHCONTRAST)` to check
/// whether High Contrast mode is enabled.
pub fn is_high_contrast_active() -> bool {
    let mut hc = HighContrastW {
        cb_size: mem::size_of::<HighContrastW>() as u32,
        dw_flags: 0,
        lpsz_default_scheme: ptr::null_mut(),
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cb_size,
            &mut hc as *mut HighContrastW as *mut c_void,
            0,
        )
    };
    ok != 0 && (hc.dw_flags & HCF_HIGHCONTRASTON) != 0
}

/// Query the eight Windows system colors via `GetSysColor`.
pub fn query_sys_colors() -> SysColors {
    unsafe {
        SysColors {
            window: Rgb::from_colorref(GetSysColor(COLOR_WINDOW)),
            window_text: Rgb::from_colorref(GetSysColor(COLOR_WINDOWTEXT)),
            btn_face: Rgb::from_colorref(GetSysColor(COLOR_BTNFACE)),
            btn_text: Rgb::from_colorref(GetSysColor(COLOR_BTNTEXT)),
            highlight: Rgb::from_colorref(GetSysColor(COLOR_HIGHLIGHT)),
            highlight_text: Rgb::from_colorref(GetSysColor(COLOR_HIGHLIGHTTEXT)),
            gray_text: Rgb::from_colorref(GetSysColor(COLOR_GRAYTEXT)),
            shadow_3d: Rgb::from_colorref(GetSysColor(COLOR_3DSHADOW)),
        }
    }
}

/// Query the OS and resolve the active [`ThemePalette`].
pub fn query_os_palette() -> ThemePalette {
    if is_high_contrast_active() {
        ThemePalette::from_sys_colors(query_sys_colors())
    } else {
        ThemePalette::light_default()
    }
}

static THEME_CACHE: RwLock<Option<ThemePalette>> = RwLock::new(None);
static THEME_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Return the current cached theme palette, initializing from the OS on first use.
pub fn current() -> ThemePalette {
    if let Ok(guard) = THEME_CACHE.read() {
        if let Some(palette) = *guard {
            return palette;
        }
    }
    refresh()
}

/// Re-query Windows High Contrast state and system colors, updating the shared
/// cache and advancing [`generation`] when the palette changes.
pub fn refresh() -> ThemePalette {
    let next = query_os_palette();
    if let Ok(mut guard) = THEME_CACHE.write() {
        let changed = guard.as_ref() != Some(&next);
        *guard = Some(next);
        if changed {
            THEME_GENERATION.fetch_add(1, Ordering::AcqRel);
        }
    }
    next
}

/// Monotonic counter incremented each time [`refresh`] observes a theme change.
pub fn generation() -> u64 {
    THEME_GENERATION.load(Ordering::Acquire)
}

/// WCAG 2.2 sRGB channel linearization.
fn linearize_channel(channel: u8) -> f64 {
    let s = channel as f64 / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG 2.2 relative luminance in `[0.0, 1.0]`.
pub fn relative_luminance(c: Rgb) -> f64 {
    0.2126 * linearize_channel(c.r)
        + 0.7152 * linearize_channel(c.g)
        + 0.0722 * linearize_channel(c.b)
}

/// WCAG 2.2 contrast ratio `(L1 + 0.05) / (L2 + 0.05)` in `[1.0, 21.0]`.
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Composite a foreground color at `alpha` (`0.0..=1.0`) over an opaque
/// background in sRGB space.
pub fn blend_over(fg: Rgb, alpha: f64, bg: Rgb) -> Rgb {
    let a = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    let mix = |f: u8, b: u8| ((f as f64 * a + b as f64 * inv).round().clamp(0.0, 255.0)) as u8;
    Rgb::new(mix(fg.r, bg.r), mix(fg.g, bg.g), mix(fg.b, bg.b))
}

/// Choose `#000000` or `#FFFFFF`, whichever yields higher WCAG contrast
/// against `bg` (used for non-color checkmark/ring cues on palette swatches).
pub fn contrast_ink(bg: Rgb) -> Rgb {
    let black = Rgb::new(0x00, 0x00, 0x00);
    let white = Rgb::new(0xFF, 0xFF, 0xFF);
    if contrast_ratio(black, bg) >= contrast_ratio(white, bg) {
        black
    } else {
        white
    }
}

/// Opacity used for Draw `LMarker` / `Marker` vector icons (0.86 alpha keeps
/// `#FFFFFF` on `#005A9E` at >= 5.64:1 while preserving the marker cue).
pub const MARKER_ICON_ALPHA: u8 = 220;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_colorref_and_color32_round_trip() {
        let accent = Rgb::new(0x00, 0x5A, 0x9E);
        assert_eq!(accent.to_colorref(), 0x009E_5A00);
        assert_eq!(Rgb::from_colorref(0x009E_5A00), accent);
        assert_eq!(accent.to_color32(), Color32::from_rgb(0x00, 0x5A, 0x9E));
        assert_eq!(Rgb::from_color32(accent.to_color32()), accent);
    }

    #[test]
    fn wcag_reference_contrast_ratios() {
        let black = Rgb::new(0, 0, 0);
        let white = Rgb::new(255, 255, 255);
        assert!((contrast_ratio(black, white) - 21.0).abs() < 0.01);

        let p = ThemePalette::light_default();
        // #FFFFFF on #005A9E -> ~7.10:1
        let accent_ratio = contrast_ratio(p.accent_fg, p.accent);
        assert!(
            accent_ratio >= 7.0,
            "accent_fg on accent must be >= 7.0:1, got {accent_ratio:.2}"
        );
        // #333333 on #C8C8C8 -> ~7.55:1
        let empty_ratio = contrast_ratio(p.empty_state_text, p.mat_bg);
        assert!(
            empty_ratio >= 7.5,
            "empty_state_text on mat_bg must be >= 7.5:1, got {empty_ratio:.2}"
        );
    }

    #[test]
    fn default_light_text_pairs_meet_wcag_aa_4_5() {
        let p = ThemePalette::light_default();
        let text_pairs: &[(&str, Rgb, Rgb)] = &[
            ("ink on panel_bg", p.ink, p.panel_bg),
            ("ink on page_bg", p.ink, p.page_bg),
            ("ink on surface_bg", p.ink, p.surface_bg),
            ("ink on main_panel_bg", p.ink, p.main_panel_bg),
            ("ink on title_bands[0]", p.ink, p.title_bands[0]),
            ("ink on title_bands[1]", p.ink, p.title_bands[1]),
            ("ink on title_bands[2]", p.ink, p.title_bands[2]),
            ("ink on inactive_tab_bg", p.ink, p.inactive_tab_bg),
            ("btn_text on inactive_btn_bg", p.btn_text, p.inactive_btn_bg),
            ("btn_text on hover_bg", p.btn_text, p.hover_bg),
            ("pressed_fg on pressed_bg", p.pressed_fg, p.pressed_bg),
            ("accent_fg on accent", p.accent_fg, p.accent),
            ("muted_text on panel_bg", p.muted_text, p.panel_bg),
            ("muted_text on page_bg", p.muted_text, p.page_bg),
            ("empty_state_text on mat_bg", p.empty_state_text, p.mat_bg),
            ("overlay_text on overlay_bg", p.overlay_text, p.overlay_bg),
            (
                "overlay_muted_text on overlay_bg",
                p.overlay_muted_text,
                p.overlay_bg,
            ),
        ];
        for &(name, fg, bg) in text_pairs {
            let ratio = contrast_ratio(fg, bg);
            assert!(
                ratio >= 4.5,
                "WCAG 1.4.3 text pair '{name}' failed: {ratio:.2}:1 (< 4.5:1)"
            );
        }
    }

    #[test]
    fn default_light_non_text_pairs_meet_wcag_aa_3_0() {
        let p = ThemePalette::light_default();
        let active_marker_blended =
            blend_over(p.accent_fg, MARKER_ICON_ALPHA as f64 / 255.0, p.accent);
        let inactive_marker_blended =
            blend_over(p.icon_fg, MARKER_ICON_ALPHA as f64 / 255.0, p.rail_bg);

        let non_text_pairs: &[(&str, Rgb, Rgb)] = &[
            (
                "border on inactive_tab_bg (#E4E4E4)",
                p.border,
                p.inactive_tab_bg,
            ),
            ("border on rail_bg (#E8E8E8)", p.border, p.rail_bg),
            ("border on panel_bg (#F0F0F0)", p.border, p.panel_bg),
            ("border on page_bg (#FAFAFA)", p.border, p.page_bg),
            ("border on surface_bg (#FFFFFF)", p.border, p.surface_bg),
            (
                "inactive_border on inactive_btn_bg (#E1E1E1)",
                p.inactive_border,
                p.inactive_btn_bg,
            ),
            ("separator on rail_bg (#E8E8E8)", p.separator, p.rail_bg),
            (
                "separator on main_panel_bg (#E8E8E8)",
                p.separator,
                p.main_panel_bg,
            ),
            ("accent hover border on rail_bg", p.accent, p.rail_bg),
            ("accent hover border on hover_bg", p.accent, p.hover_bg),
            (
                "accent pressed border on pressed_bg",
                p.accent,
                p.pressed_bg,
            ),
            ("swatch_border on page_bg", p.swatch_border, p.page_bg),
            ("swatch_border on panel_bg", p.swatch_border, p.panel_bg),
            ("icon_fg on rail_bg", p.icon_fg, p.rail_bg),
            ("icon_fg on surface_bg", p.icon_fg, p.surface_bg),
            (
                "active marker icon on accent",
                active_marker_blended,
                p.accent,
            ),
            (
                "inactive marker icon on rail_bg",
                inactive_marker_blended,
                p.rail_bg,
            ),
            (
                "output_dot_yellow on surface_bg",
                p.output_dot_yellow,
                p.surface_bg,
            ),
            (
                "overlay_border on overlay_bg",
                p.overlay_border,
                p.overlay_bg,
            ),
            (
                "overlay_swatch_frame on overlay_bg",
                p.overlay_swatch_frame,
                p.overlay_bg,
            ),
        ];
        for &(name, fg, bg) in non_text_pairs {
            let ratio = contrast_ratio(fg, bg);
            assert!(
                ratio >= 3.0,
                "WCAG 1.4.11 non-text pair '{name}' failed: {ratio:.2}:1 (< 3.0:1)"
            );
        }
        assert!(
            contrast_ratio(active_marker_blended, p.accent) >= 5.64,
            "active marker icon must be >= 5.64:1, got {:.2}",
            contrast_ratio(active_marker_blended, p.accent)
        );
    }

    #[test]
    fn dual_tone_stroke_stays_visible_on_white_and_black() {
        let p = ThemePalette::light_default();
        let white = Rgb::new(0xFF, 0xFF, 0xFF);
        let black = Rgb::new(0x00, 0x00, 0x00);
        let on_white = contrast_ratio(p.dual_stroke_base, white)
            .max(contrast_ratio(p.dual_stroke_accent, white));
        let on_black = contrast_ratio(p.dual_stroke_base, black)
            .max(contrast_ratio(p.dual_stroke_accent, black));
        assert!(on_white >= 3.0, "dual-tone on white: {on_white:.2}:1");
        assert!(on_black >= 3.0, "dual-tone on black: {on_black:.2}:1");
    }

    #[test]
    fn high_contrast_black_maps_every_surface_to_sys_colors() {
        let hc_black = SysColors {
            window: Rgb::new(0x00, 0x00, 0x00),
            window_text: Rgb::new(0xFF, 0xFF, 0xFF),
            btn_face: Rgb::new(0x00, 0x00, 0x00),
            btn_text: Rgb::new(0xFF, 0xFF, 0xFF),
            highlight: Rgb::new(0x1A, 0xEB, 0xFF),
            highlight_text: Rgb::new(0x00, 0x00, 0x00),
            gray_text: Rgb::new(0x3F, 0xF2, 0x3F),
            shadow_3d: Rgb::new(0xFF, 0xFF, 0xFF),
        };
        let p = ThemePalette::from_sys_colors(hc_black);
        assert!(p.high_contrast);
        assert!(p.is_dark_surface());
        assert_eq!(p.panel_bg, hc_black.btn_face);
        assert_eq!(p.surface_bg, hc_black.window);
        assert_eq!(p.mat_bg, hc_black.window);
        assert_eq!(p.ink, hc_black.window_text);
        assert_eq!(p.accent, hc_black.highlight);
        assert_eq!(p.accent_fg, hc_black.highlight_text);
        assert_eq!(p.disabled, hc_black.gray_text);
        assert_eq!(p.border, hc_black.shadow_3d);
        assert!(contrast_ratio(p.ink, p.panel_bg) >= 4.5);
        assert!(contrast_ratio(p.accent_fg, p.accent) >= 4.5);
        assert!(contrast_ratio(p.border, p.panel_bg) >= 3.0);
    }

    #[test]
    fn high_contrast_white_maps_every_surface_to_sys_colors() {
        let hc_white = SysColors {
            window: Rgb::new(0xFF, 0xFF, 0xFF),
            window_text: Rgb::new(0x00, 0x00, 0x00),
            btn_face: Rgb::new(0xFF, 0xFF, 0xFF),
            btn_text: Rgb::new(0x00, 0x00, 0x00),
            highlight: Rgb::new(0x37, 0x00, 0x6E),
            highlight_text: Rgb::new(0xFF, 0xFF, 0xFF),
            gray_text: Rgb::new(0x60, 0x00, 0x00),
            shadow_3d: Rgb::new(0x00, 0x00, 0x00),
        };
        let p = ThemePalette::from_sys_colors(hc_white);
        assert!(p.high_contrast);
        assert!(!p.is_dark_surface());
        assert_eq!(p.panel_bg, hc_white.btn_face);
        assert_eq!(p.ink, hc_white.window_text);
        assert!(contrast_ratio(p.ink, p.panel_bg) >= 4.5);
        assert!(contrast_ratio(p.accent_fg, p.accent) >= 4.5);
    }

    #[test]
    fn contrast_ink_always_yields_high_contrast() {
        for r in [0u8, 64, 128, 192, 255] {
            for g in [0u8, 64, 128, 192, 255] {
                for b in [0u8, 64, 128, 192, 255] {
                    let bg = Rgb::new(r, g, b);
                    let ink = contrast_ink(bg);
                    assert!(
                        contrast_ratio(ink, bg) >= 4.5,
                        "contrast_ink failed on {bg:?}: {:.2}",
                        contrast_ratio(ink, bg)
                    );
                }
            }
        }
    }
}
