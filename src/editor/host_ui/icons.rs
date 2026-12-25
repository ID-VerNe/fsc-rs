use super::*;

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

pub(super) fn paint_icon(p: &egui::Painter, rect: Rect, item: RailItem, c: Color32) {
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
            let marker = Color32::from_rgba_unmultiplied(
                c.r(),
                c.g(),
                c.b(),
                crate::theme::MARKER_ICON_ALPHA,
            );
            line(
                p,
                Pos2::new(l + 2.0, bo - 3.0),
                Pos2::new(r - 3.0, t + 3.0),
                marker,
                6.0,
            );
        }
        Tool(T::Marker) => {
            let marker = Color32::from_rgba_unmultiplied(
                c.r(),
                c.g(),
                c.b(),
                crate::theme::MARKER_ICON_ALPHA,
            );
            let r2 = Rect::from_min_max(
                Pos2::new(l + 1.0, b.center().y - 3.0),
                Pos2::new(r - 1.0, b.center().y + 3.0),
            );
            p.rect_filled(r2, 2.0, marker);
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
        ZoomIn | ZoomOut => {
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
            if matches!(item, ZoomIn) {
                line(
                    p,
                    Pos2::new(l + 7.0, t + 3.5),
                    Pos2::new(l + 7.0, t + 8.5),
                    c,
                    w,
                );
            }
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
