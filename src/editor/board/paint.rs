use super::*;

impl Board {
    // --- rasterisation ----------------------------------------------------

    /// Draw every object onto `canvas`, which already holds the base image.
    /// Coordinates are image px, so the canvas must be image-sized.
    ///
    /// `font` is the fallback face. Each object is painted with its own
    /// `TextSpec::font` when that family is installed (spec 07 §13.5
    /// `FontNameList` writes the name back through the dispatcher); the
    /// per-frame cache keeps the file lookup off the hot path.
    pub fn paint(&self, canvas: &mut Canvas, font: &FontArc) {
        self.paint_with_base(canvas, font, None);
    }

    /// Draw every object onto `canvas`, optionally sampling `base` (the
    /// underlying screenshot/pixel layer) for objects that read pixels below
    /// them (Magnifier, pixelated Highlighter / LineMarker) even when `canvas`
    /// is a separate transparent annotation buffer (E-P0-3).
    pub fn paint_with_base(&self, canvas: &mut Canvas, font: &FontArc, base: Option<&[u8]>) {
        for o in &self.objects {
            let face = resolve_object_font(font, &o.text.font);
            paint_object(canvas, &face, o, self.text_edit.as_ref(), base);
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

pub(super) fn rects_intersect(a: Rect, b: Rect) -> bool {
    !(a.max.x < b.min.x || a.min.x > b.max.x || a.max.y < b.min.y || a.min.y > b.max.y)
}

/// Lock a box drag endpoint to a 1:1 square anchored at `from`, preserving
/// negative drag directions.
fn constrain_square(from: Pos2, to: Pos2) -> Pos2 {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let side = dx.abs().max(dy.abs());
    let sx = if dx < 0.0 { -1.0 } else { 1.0 };
    let sy = if dy < 0.0 { -1.0 } else { 1.0 };
    Pos2::new(from.x + sx * side, from.y + sy * side)
}

/// Snap a line drag endpoint to the nearest 45-degree angle while preserving
/// the drag length. Zero-length drags return `from` without producing `NaN`.
fn snap_line_45(from: Pos2, to: Pos2) -> Pos2 {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let len = dx.hypot(dy);
    if len <= f32::EPSILON {
        return from;
    }
    let octant = (dy.atan2(dx) / std::f32::consts::FRAC_PI_4)
        .round()
        .rem_euclid(8.0) as u8;
    let d = std::f32::consts::FRAC_1_SQRT_2;
    let (ux, uy) = match octant {
        0 => (1.0, 0.0),
        1 => (d, d),
        2 => (0.0, 1.0),
        3 => (-d, d),
        4 => (-1.0, 0.0),
        5 => (-d, -d),
        6 => (0.0, -1.0),
        _ => (d, -d),
    };
    Pos2::new(from.x + ux * len, from.y + uy * len)
}

/// Shape the object takes while it is being dragged out.
///
/// Switches on the *kind* the tool creates, not on the tool id: several
/// tool ids share a kind (Rectangle1/Rectangle2, Ellipse1/Ellipse2,
/// Line/LLine/PLine), and switching on the tool made the second variant of
/// each pair fall through to the point-list branch.
pub(super) fn apply_create(o: &mut DrawObject, from: Pos2, to: Pos2, tool: Tool, constrain: bool) {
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
            let to = if constrain && matches!(o.kind, Kind::Rect | Kind::Ellipse) {
                constrain_square(from, to)
            } else {
                to
            };
            o.geom = Geom::Box {
                l: from.x.min(to.x),
                t: from.y.min(to.y),
                r: from.x.max(to.x),
                b: from.y.max(to.y),
                round: if o.kind == Kind::Highlighter && o.style.style_index & 0x03 == 1 {
                    8.0
                } else if o.kind == Kind::TextBox && matches!(tool, Tool::TextRectBox) {
                    o.text.round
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
            let to = if constrain {
                snap_line_45(from, to)
            } else {
                to
            };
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
pub(super) fn resolve_object_font(fallback: &FontArc, name: &str) -> FontArc {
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
pub(super) fn paint_object(
    canvas: &mut Canvas,
    font: &FontArc,
    o: &DrawObject,
    edit: Option<&TextEdit>,
    base: Option<&[u8]>,
) {
    // Transparency is 0-100 % "transparent", so coverage is its complement.
    let alpha = (100u8.saturating_sub(o.style.transparency) as f32 / 100.0).clamp(0.0, 1.0);
    let to_ab = |c: Color32| [c.r(), c.g(), c.b(), c.a()];

    if o.kind == Kind::Magnifier {
        paint_magnifier(canvas, o, alpha, base);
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
                // indent and pixelation (bit 0x40).
                if o.style.shadow.on {
                    fill_soft_shadow(canvas, li, ti, ri, bi, o, alpha);
                }
                if o.style.style_index & 0x40 != 0 {
                    // Pixelate the underlying image inside the highlighter box.
                    let shape = (o.style.style_index & 0x03) as u8;
                    if let Some(b) = base.filter(|b| b.len() == canvas.data.len()) {
                        if let Some((cl, ct, w, h, comp)) =
                            composite_region_over_base(canvas, b, li, ti, ri, bi)
                        {
                            let mut tmp = Canvas::from_rgba(w, h, comp);
                            tmp.blur_region(
                                0,
                                0,
                                w as i64 - 1,
                                h as i64 - 1,
                                8,
                                false,
                                shape,
                                None,
                            );
                            // Sample pixel centres (+0.5) so 1:1 unscaled blits
                            // never truncate `(dx / w) * w` down to `dx - 1` on
                            // non-power-of-two widths.
                            canvas.blit_region_shaped(
                                cl,
                                ct,
                                cl + w as i64 - 1,
                                ct + h as i64 - 1,
                                &tmp.data,
                                tmp.width,
                                tmp.height,
                                0.5,
                                0.5,
                                w as f32 + 0.5,
                                h as f32 + 0.5,
                                1.0,
                                *round,
                                *oval,
                            );
                        }
                    } else {
                        canvas.blur_region(
                            li.max(0),
                            ti.max(0),
                            ri.min(canvas.width as i64 - 1),
                            bi.min(canvas.height as i64 - 1),
                            8,
                            false,
                            shape,
                            None,
                        );
                    }
                }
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
                if o.style.shadow.on {
                    let sh = &o.style.shadow;
                    let sa = alpha * (sh.opacity as f32 / 100.0);
                    let dx = sh.dx.round() as i64;
                    let dy = sh.dy.round() as i64;
                    paint_bracket_color(
                        canvas,
                        o,
                        li + dx,
                        ti + dy,
                        ri + dx,
                        bi + dy,
                        to_ab(sh.color),
                        sa,
                    );
                }
                paint_bracket(canvas, o, li, ti, ri, bi, alpha);
                return;
            }
            if o.kind == Kind::Emoji {
                let glyph = o.text.text.chars().next().unwrap_or('\u{1F642}');
                let size = (bi - ti).min(ri - li).max(8) as f32;
                let face = crate::editor::raster::emoji_font().unwrap_or_else(|| font.clone());
                if o.style.shadow.on {
                    let sh = &o.style.shadow;
                    let sa = alpha * (sh.opacity as f32 / 100.0);
                    canvas.draw_text_block(
                        &face,
                        li as f32 + sh.dx,
                        ti as f32 + sh.dy,
                        &glyph.to_string(),
                        size,
                        to_ab(sh.color),
                        sa,
                        0.0,
                        0.0,
                        0.0,
                        to_ab(o.style.outline_color),
                        crate::editor::model::Align::Center,
                        (ri - li) as f32,
                    );
                }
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
                if o.style.shadow.on {
                    fill_soft_shadow(canvas, li, ti, ri, bi, o, alpha);
                }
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
            let eff_round = if o.kind == Kind::TextBox && !*oval {
                round.max(o.text.round)
            } else {
                *round
            };
            if o.style.shadow.on {
                fill_soft_shadow(canvas, li, ti, ri, bi, o, alpha);
            }
            if let Some(fill) = o.style.fill {
                canvas.fill_rect(li, ti, ri, bi, to_ab(fill), alpha, eff_round, *oval);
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
                        eff_round,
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
                    eff_round,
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
                    canvas.fill_rect(
                        li,
                        ti,
                        ri,
                        bi,
                        to_ab(o.text.bg_color),
                        alpha,
                        eff_round,
                        *oval,
                    );
                }
                let pad = 2.0;
                canvas.draw_text_block_styled(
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
                    o.text.bold,
                    o.text.italic,
                    o.text.underline,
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
                // round caps, optional pixelate (bit 0x40), optional shadow.
                let w = o.style.pen_width.max(1.0);
                if o.style.shadow.on {
                    let sh = &o.style.shadow;
                    let sa = alpha * (sh.opacity as f32 / 100.0);
                    let shifted: Vec<(f32, f32)> =
                        flat.iter().map(|&(x, y)| (x + sh.dx, y + sh.dy)).collect();
                    canvas.stroke_polyline(&shifted, false, to_ab(sh.color), sa, w, &[]);
                }
                if o.style.style_index & 0x40 != 0 {
                    let r = o.geom.bounding().expand(w / 2.0);
                    let cl = (r.min.x.floor() as i64).max(0);
                    let ct = (r.min.y.floor() as i64).max(0);
                    let cr = (r.max.x.ceil() as i64).min(canvas.width as i64 - 1);
                    let cb = (r.max.y.ceil() as i64).min(canvas.height as i64 - 1);
                    if cr >= cl && cb >= ct {
                        if let Some(b) = base.filter(|b| b.len() == canvas.data.len()) {
                            if let Some((rl, rt, w, h, comp)) =
                                composite_region_over_base(canvas, b, cl, ct, cr, cb)
                            {
                                let mut tmp = Canvas::from_rgba(w, h, comp);
                                tmp.blur_region(
                                    0,
                                    0,
                                    w as i64 - 1,
                                    h as i64 - 1,
                                    8,
                                    false,
                                    0,
                                    None,
                                );
                                // Sample pixel centres (+0.5) so 1:1 unscaled blits
                                // never truncate `(dx / w) * w` down to `dx - 1` on
                                // non-power-of-two widths.
                                canvas.blit_region(
                                    rl,
                                    rt,
                                    rl + w as i64 - 1,
                                    rt + h as i64 - 1,
                                    &tmp.data,
                                    tmp.width,
                                    tmp.height,
                                    0.5,
                                    0.5,
                                    w as f32 + 0.5,
                                    h as f32 + 0.5,
                                    1.0,
                                );
                            }
                        } else {
                            canvas.blur_region(cl, ct, cr, cb, 8, false, 0, None);
                        }
                    }
                }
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
            let width = o.style.effective_width();
            if o.style.shadow.on {
                let sh = &o.style.shadow;
                let sa = alpha * (sh.opacity as f32 / 100.0);
                let sc = to_ab(sh.color);
                let shifted: Vec<(f32, f32)> =
                    flat.iter().map(|&(x, y)| (x + sh.dx, y + sh.dy)).collect();
                if o.kind == Kind::Polygon && *closed && o.style.fill.is_some() {
                    canvas.fill_polygon(&shifted, sc, sa);
                }
                canvas.stroke_polyline(&shifted, *closed, sc, sa, width, o.style.dash.pattern());
                if o.kind == Kind::Arrow {
                    if let (Some(&last), Some(&prev)) =
                        (shifted.last(), shifted.get(shifted.len().saturating_sub(2)))
                    {
                        canvas.stroke_arrow(prev, last, sc, sa, width);
                    }
                }
            }
            if o.kind == Kind::Polygon && *closed {
                // Filled polygons keep their fill if the style has one (E-P0-6).
                if let Some(fill) = o.style.fill {
                    canvas.fill_polygon(&flat, to_ab(fill), alpha);
                }
            }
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
    paint_bracket_color(canvas, o, l, t, r, b, c, alpha);
}

#[allow(clippy::too_many_arguments)]
fn paint_bracket_color(
    canvas: &mut Canvas,
    o: &DrawObject,
    l: i64,
    t: i64,
    r: i64,
    b: i64,
    c: [u8; 4],
    alpha: f32,
) {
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

/// Composite only the clamped inclusive sub-rectangle `[l..=r, t..=b]` of the
/// annotation `canvas` over `base` RGBA pixels into a tightly-sized `(w * h * 4)`
/// buffer, avoiding full-canvas clones when sampling brushes (Magnifier,
/// pixelated Highlighter / LineMarker) read underlying pixels (Issue #120).
///
/// Returns `(clamped_l, clamped_t, width, height, rgba)` or `None` if empty.
fn composite_region_over_base(
    canvas: &Canvas,
    base: &[u8],
    l: i64,
    t: i64,
    r: i64,
    b: i64,
) -> Option<(i64, i64, usize, usize, Vec<u8>)> {
    if canvas.width == 0 || canvas.height == 0 || base.len() != canvas.data.len() {
        return None;
    }
    let cl = l.max(0);
    let ct = t.max(0);
    let cr = r.min(canvas.width as i64 - 1);
    let cb = b.min(canvas.height as i64 - 1);
    if cr < cl || cb < ct {
        return None;
    }
    let w = (cr - cl + 1) as usize;
    let h = (cb - ct + 1) as usize;
    let mut comp = vec![0u8; w * h * 4];
    let full_stride = canvas.width * 4;
    let row_bytes = w * 4;
    for row in 0..h {
        let src_off = (ct as usize + row) * full_stride + cl as usize * 4;
        let dst_off = row * row_bytes;
        let dst_row = &mut comp[dst_off..dst_off + row_bytes];
        dst_row.copy_from_slice(&base[src_off..src_off + row_bytes]);
        let src_row = &canvas.data[src_off..src_off + row_bytes];
        for (dst, src_px) in dst_row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src_row.as_chunks::<4>().0.iter())
        {
            let sa = src_px[3] as f32 / 255.0;
            if sa >= 0.999 {
                dst.copy_from_slice(src_px);
            } else if sa > 0.0 {
                let inv = 1.0 - sa;
                for k in 0..3 {
                    dst[k] = (src_px[k] as f32 * sa + dst[k] as f32 * inv)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
                dst[3] = (src_px[3] as f32 + dst[3] as f32 * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some((cl, ct, w, h, comp))
}

/// Copy only the clamped inclusive sub-rectangle `[l..=r, t..=b]` of `canvas`
/// into a tightly-sized `(w * h * 4)` RGBA buffer (used by `paint_magnifier`
/// when `base` is `None`, avoiding a full-canvas clone).
fn copy_region(
    canvas: &Canvas,
    l: i64,
    t: i64,
    r: i64,
    b: i64,
) -> Option<(i64, i64, usize, usize, Vec<u8>)> {
    if canvas.width == 0 || canvas.height == 0 {
        return None;
    }
    let cl = l.max(0);
    let ct = t.max(0);
    let cr = r.min(canvas.width as i64 - 1);
    let cb = b.min(canvas.height as i64 - 1);
    if cr < cl || cb < ct {
        return None;
    }
    let w = (cr - cl + 1) as usize;
    let h = (cb - ct + 1) as usize;
    let mut out = vec![0u8; w * h * 4];
    let full_stride = canvas.width * 4;
    let row_bytes = w * 4;
    for row in 0..h {
        let src_off = (ct as usize + row) * full_stride + cl as usize * 4;
        let dst_off = row * row_bytes;
        out[dst_off..dst_off + row_bytes]
            .copy_from_slice(&canvas.data[src_off..src_off + row_bytes]);
    }
    Some((cl, ct, w, h, out))
}

/// Render a magnifier lens. `style_index` low nibble selects the zoom
/// step (2.0 + 0.5 * n, capped at 4x); bit 0x10 selects an oval lens.
fn paint_magnifier(canvas: &mut Canvas, o: &DrawObject, alpha: f32, base: Option<&[u8]>) {
    let Geom::Box {
        l, t, r, b, oval, ..
    } = &o.geom
    else {
        return;
    };
    let (li, ti, ri, bi) = (*l as i64, *t as i64, *r as i64, *b as i64);
    if ri <= li || bi <= ti || canvas.width == 0 || canvas.height == 0 {
        return;
    }
    if o.style.shadow.on {
        fill_soft_shadow(canvas, li, ti, ri, bi, o, alpha);
    }
    let zoom = (2.0 + (o.style.style_index & 0x0F) as f32 * 0.5).min(4.0);
    let cx = (li + ri) as f32 / 2.0;
    let cy = (ti + bi) as f32 / 2.0;
    let sw = (ri - li) as f32 / zoom;
    let sh = (bi - ti) as f32 / zoom;
    let sx0 = cx - sw / 2.0;
    let sy0 = cy - sh / 2.0;
    let sx1 = cx + sw / 2.0;
    let sy1 = cy + sh / 2.0;
    let max_x = canvas.width as i64 - 1;
    let max_y = canvas.height as i64 - 1;
    let sl = (sx0.floor() as i64).clamp(0, max_x);
    let st = (sy0.floor() as i64).clamp(0, max_y);
    let sr = ((sx0 + (sx1 - sx0).max(1.0)).ceil() as i64).clamp(sl, max_x);
    let sb = ((sy0 + (sy1 - sy0).max(1.0)).ceil() as i64).clamp(st, max_y);
    let region = if let Some(b) = base.filter(|b| b.len() == canvas.data.len()) {
        composite_region_over_base(canvas, b, sl, st, sr, sb)
    } else {
        copy_region(canvas, sl, st, sr, sb)
    };
    if let Some((rl, rt, rw, rh, src)) = region {
        canvas.blit_region_shaped(
            li,
            ti,
            ri,
            bi,
            &src,
            rw,
            rh,
            sx0 - rl as f32,
            sy0 - rt as f32,
            sx1 - rl as f32,
            sy1 - rt as f32,
            alpha,
            8.0,
            *oval,
        );
    }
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
mod local_composite_tests {
    use super::*;

    fn full_composite_reference(canvas: &Canvas, base: &[u8]) -> Vec<u8> {
        let mut comp = base.to_vec();
        for (dst, src_px) in comp
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(canvas.data.as_chunks::<4>().0.iter())
        {
            let sa = src_px[3] as f32 / 255.0;
            if sa >= 0.999 {
                dst.copy_from_slice(src_px);
            } else if sa > 0.0 {
                let inv = 1.0 - sa;
                for k in 0..3 {
                    dst[k] = (src_px[k] as f32 * sa + dst[k] as f32 * inv)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
                dst[3] = (src_px[3] as f32 + dst[3] as f32 * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
        comp
    }

    fn make_base_and_annot(w: usize, h: usize) -> (Vec<u8>, Canvas) {
        let mut base = vec![0u8; w * h * 4];
        let mut annot = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                base[i] = ((x * 5 + y * 3) % 256) as u8;
                base[i + 1] = ((x * 7 + y * 11) % 256) as u8;
                base[i + 2] = ((x * 13 + y * 17) % 256) as u8;
                base[i + 3] = 255;
                if (x + y) % 3 == 0 {
                    annot[i] = 220;
                    annot[i + 1] = 40;
                    annot[i + 2] = 60;
                    annot[i + 3] = 128;
                }
            }
        }
        (base, Canvas::from_rgba(w, h, annot))
    }

    #[test]
    fn composite_region_over_base_matches_full_composite_and_allocates_local_bbox_only() {
        let (w, h) = (160, 120);
        let (base, canvas) = make_base_and_annot(w, h);
        let full = full_composite_reference(&canvas, &base);

        let (rl, rt, rw, rh, local) =
            composite_region_over_base(&canvas, &base, 30, 20, 65, 55).expect("non-empty bbox");
        assert_eq!((rl, rt, rw, rh), (30, 20, 36, 36));
        assert_eq!(local.len(), 36 * 36 * 4);
        assert!(local.len() * 10 < full.len());

        for y in 0..rh {
            for x in 0..rw {
                let li = (y * rw + x) * 4;
                let fi = ((rt as usize + y) * w + (rl as usize + x)) * 4;
                assert_eq!(&local[li..li + 4], &full[fi..fi + 4]);
            }
        }
    }

    #[test]
    fn paint_magnifier_and_pixelated_highlighter_match_full_canvas_reference() {
        let (w, h) = (128, 96);
        let (base, mut canvas) = make_base_and_annot(w, h);
        let mut expected_canvas = Canvas::from_rgba(w, h, canvas.data.clone());
        let font = crate::editor::raster::default_font().expect("default font");

        // 1. Magnifier (including an edge-straddling lens).
        let mut mag = DrawObject::new(
            1,
            Kind::Magnifier,
            Geom::Box {
                l: 20.0,
                t: 16.0,
                r: 68.0,
                b: 60.0,
                round: 0.0,
                oval: true,
            },
        );
        mag.style.style_index = 0x11; // 2.5x oval
        paint_object(&mut canvas, &font, &mag, None, Some(&base));

        // Compute reference with full-canvas composite.
        let full_comp = full_composite_reference(&expected_canvas, &base);
        expected_canvas.blit_region_shaped(
            20,
            16,
            68,
            60,
            &full_comp,
            w,
            h,
            44.0 - (48.0 / 2.5) / 2.0,
            38.0 - (44.0 / 2.5) / 2.0,
            44.0 + (48.0 / 2.5) / 2.0,
            38.0 + (44.0 / 2.5) / 2.0,
            1.0,
            8.0,
            true,
        );
        let ring = [
            mag.style.pen_color.r(),
            mag.style.pen_color.g(),
            mag.style.pen_color.b(),
            mag.style.pen_color.a(),
        ];
        expected_canvas.stroke_rect(
            20,
            16,
            68,
            60,
            ring,
            1.0,
            mag.style.effective_width().max(2.0),
            &[],
            8.0,
            true,
        );
        assert_eq!(canvas.data, expected_canvas.data);

        // 2. Pixelated Highlighter.
        let (base2, mut c2) = make_base_and_annot(w, h);
        let mut ref2 = Canvas::from_rgba(w, h, c2.data.clone());
        let mut hl = DrawObject::new(
            2,
            Kind::Highlighter,
            Geom::Box {
                l: 12.0,
                t: 14.0,
                r: 58.0,
                b: 48.0,
                round: 0.0,
                oval: false,
            },
        );
        hl.style.style_index = 0x40;
        hl.style.transparency = 50;
        paint_object(&mut c2, &font, &hl, None, Some(&base2));

        let full2 = full_composite_reference(&ref2, &base2);
        let mut tmp = Canvas::from_rgba(w, h, full2);
        tmp.blur_region(12, 14, 58, 48, 8, false, 0, None);
        ref2.blit_region_shaped(
            12, 14, 58, 48, &tmp.data, w, h, 12.0, 14.0, 59.0, 49.0, 1.0, 0.0, false,
        );
        let fill = hl.style.fill.unwrap_or(hl.style.pen_color);
        ref2.fill_rect(
            12,
            14,
            58,
            48,
            [fill.r(), fill.g(), fill.b(), fill.a()],
            0.5,
            0.0,
            false,
        );
        assert_eq!(c2.data, ref2.data);

        // 3. Pixelated LineMarker (non-power-of-two bbox width).
        let (base3, mut c3) = make_base_and_annot(w, h);
        let mut ref3 = Canvas::from_rgba(w, h, c3.data.clone());
        let mut lm = DrawObject::new(
            3,
            Kind::LineMarker,
            Geom::Points {
                pts: vec![Pos2::new(16.0, 18.0), Pos2::new(54.0, 44.0)],
                closed: false,
            },
        );
        lm.style.style_index = 0x40;
        lm.style.pen_width = 8.0;
        lm.style.transparency = 50;
        paint_object(&mut c3, &font, &lm, None, Some(&base3));

        let full3 = full_composite_reference(&ref3, &base3);
        let mut tmp3 = Canvas::from_rgba(w, h, full3);
        tmp3.blur_region(12, 14, 58, 48, 8, false, 0, None);
        ref3.blit_region(
            12, 14, 58, 48, &tmp3.data, w, h, 12.0, 14.0, 59.0, 49.0, 1.0,
        );
        let pen = lm.style.pen_color;
        ref3.stroke_polyline(
            &[(16.0, 18.0), (54.0, 44.0)],
            false,
            [pen.r(), pen.g(), pen.b(), pen.a()],
            0.5,
            8.0,
            &[],
        );
        assert_eq!(c3.data, ref3.data);
    }
}
