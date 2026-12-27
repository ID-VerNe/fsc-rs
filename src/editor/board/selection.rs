use super::*;

impl Board {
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

    /// Handle hit tolerance in logical points: half the drawn box plus the
    /// grab margin, clamped to at least [`crate::dpi::MIN_HANDLE_TOL_F32`]
    /// (12.0 logical px -> 24×24 logical px hit box). The handle box stays a
    /// constant logical screen size, so this does not scale with zoom.
    pub fn handle_tol(&self) -> f32 {
        (HANDLE_BOX / 2.0 + HANDLE_GRAB).max(crate::dpi::MIN_HANDLE_TOL_F32)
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

    // --- interaction ------------------------------------------------------

    /// Finish an in-flight multi-point `PLine` or `Polygon` creation.
    /// Returns true if a multi-point object was active and finalized.
    pub fn finish_multipoint(&mut self) -> bool {
        if !self.multipoint_active {
            return false;
        }
        self.multipoint_active = false;
        if let Some(i) = self.creating_index.take() {
            let valid = self
                .objects
                .get(i)
                .map(|o| match &o.geom {
                    Geom::Points { pts, closed } => {
                        let min_pts = if *closed { 3 } else { 2 };
                        pts.len() >= min_pts
                    }
                    _ => false,
                })
                .unwrap_or(false);
            if valid {
                self.selected = vec![i];
            } else if i < self.objects.len() {
                self.objects.remove(i);
                self.undo.pop();
            }
        }
        self.state = State::Idle;
        self.pointer_held = false;
        self.size_readout = None;
        true
    }

    /// Explicitly enable or disable Eraser axis-lock (spec 07 §6.3, `Ctrl`).
    #[cfg(test)]
    pub fn set_eraser_axis_lock(&mut self, locked: bool) {
        if locked {
            if self.eraser_axis_lock.is_none() {
                self.eraser_axis_lock = Some(EraserAxisLock::Pending);
            }
        } else {
            self.eraser_axis_lock = None;
        }
    }

    /// True for tools that support two-click creation (first click sets start
    /// corner/endpoint, second click sets opposite corner/endpoint without dragging).
    fn supports_two_click_create(&self) -> bool {
        self.tool.creates().is_some()
            && !matches!(
                self.tool,
                Tool::PLine | Tool::Polygon | Tool::Polyline | Tool::Eraser | Tool::Number
            )
    }

    /// True when a click-to-grab handle resize is waiting for the destination click.
    pub fn is_handle_grab_active(&self) -> bool {
        self.handle_grab_active
    }

    /// Update live preview when hovering during a click-to-grab handle resize.
    pub fn on_pointer_hover(&mut self, p: Pos2) -> bool {
        if !self.handle_grab_active || self.state != State::Resizing {
            return false;
        }
        let delta = p - self.drag_last_screen;
        if delta.length() < 0.5 {
            return false;
        }
        self.drag_last_screen = p;
        if !self.handle_grab_undo_pushed {
            self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
            self.handle_grab_undo_pushed = true;
        }
        self.resize_selection(self.resize_handle, delta);
        if let Some(r) = self.selection_rect() {
            self.size_readout = Some((r.width().round() as i32, r.height().round() as i32));
        }
        true
    }

    /// Mouse-down on the canvas, `p` in widget coordinates.
    ///
    /// The press only decides the gesture (handle / object / rubber band);
    /// geometry is not written until the drag passes [`DRAG_THRESHOLD`], and
    /// the undo checkpoint for a move / resize is taken at that first
    /// threshold-crossing frame, not on press (issue #12).
    pub fn on_pointer_down(&mut self, p: Pos2, extend: bool) {
        // Click-to-grab handle resize: second click commits at `p`.
        if self.handle_grab_active && self.state == State::Resizing {
            let delta = p - self.drag_last_screen;
            if delta.length() >= 0.5 {
                if !self.handle_grab_undo_pushed {
                    self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
                    self.handle_grab_undo_pushed = true;
                }
                self.resize_selection(self.resize_handle, delta);
            }
            self.handle_grab_active = false;
            self.handle_grab_undo_pushed = false;
            self.resize_start_bbox = None;
            self.size_readout = None;
            self.state = State::Idle;
            self.pointer_held = false;
            return;
        }

        // Two-click non-drag creation: second click commits a shape spanning
        // `two_click_origin` to `p` without requiring continuous dragging.
        if let Some(origin_img) = self.two_click_origin.take() {
            if self.supports_two_click_create() {
                let ip = self.to_image(p);
                if (ip - origin_img).length() >= 1.0 {
                    if let Some(kind) = self.tool.creates() {
                        let blur = kind == Kind::Blur;
                        if blur {
                            self.stroke_dirty_bbox = None;
                            self.push_undo(UndoSnapshot::Composite {
                                objects: self.objects.clone(),
                                pixels: self.pixels.clone().unwrap_or_default(),
                            });
                        } else {
                            self.push_undo(UndoSnapshot::Objects(self.objects.clone()));
                        }
                        let mut o = DrawObject::new(
                            0,
                            kind,
                            Geom::Points {
                                pts: vec![origin_img, ip],
                                closed: false,
                            },
                        );
                        o.style = self.template(self.tool);
                        if matches!(kind, Kind::Text | Kind::TextBox) {
                            o.text = self.text_template(self.tool);
                        }
                        apply_create(&mut o, origin_img, ip, self.tool, false);
                        let idx = self.add_object(o);
                        self.selected = vec![idx];
                        if self.tool.edits_text() {
                            self.begin_text_edit(idx);
                        }
                        if blur {
                            let o = &self.objects[idx];
                            let style = o.style.clone();
                            let geom = o.geom.clone();
                            if let Geom::Box { l, t, r, b, .. } = geom {
                                let bl = (l.floor() as i64).max(0);
                                let bt = (t.floor() as i64).max(0);
                                let br = (r.ceil() as i64).min(self.pixel_w as i64 - 1);
                                let bb = (b.ceil() as i64).min(self.pixel_h as i64 - 1);
                                self.blur_rect(bl, bt, br, bb, &style);
                                self.record_stroke_dirty(bl, bt, br, bb);
                            }
                            self.compact_last_stroke_undo();
                        }
                        if self.state != State::TextEditing {
                            self.state = State::Idle;
                        }
                        self.pointer_held = false;
                        self.size_readout = None;
                        return;
                    }
                } else {
                    // Clicking on the same point cancels two-click creation.
                    self.pointer_held = false;
                    return;
                }
            }
        }

        // Multi-point PLine / Polygon: subsequent clicks append vertices or
        // close/finish the shape when clicking near the last vertex (or first
        // vertex for Polygon with >= 3 vertices).
        if self.multipoint_active && self.state == State::Creating {
            let ip = self.to_image(p);
            let close_tol = (DRAG_THRESHOLD * 2.0) / (self.zoom / 100.0).max(0.01);
            let should_finish = self
                .creating_index
                .and_then(|i| self.objects.get(i))
                .map(|o| match &o.geom {
                    Geom::Points { pts, closed } => {
                        let near_last = pts
                            .last()
                            .map(|last| (*last - ip).length() <= close_tol)
                            .unwrap_or(false);
                        let near_first = *closed
                            && pts.len() >= 3
                            && pts
                                .first()
                                .map(|first| (*first - ip).length() <= close_tol)
                                .unwrap_or(false);
                        near_last || near_first
                    }
                    _ => false,
                })
                .unwrap_or(false);
            if should_finish {
                self.finish_multipoint();
                return;
            }
            if let Some(i) = self.creating_index {
                if let Some(o) = self.objects.get_mut(i) {
                    if let Geom::Points { pts, .. } = &mut o.geom {
                        pts.push(ip);
                    }
                }
            }
            self.drag_origin_screen = p;
            self.drag_last_screen = p;
            self.drag_origin_image = ip;
            self.threshold_passed = false;
            self.pointer_held = true;
            self.press_local = p;
            return;
        }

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

        // 1. A handle on the current selection beats everything else in Select mode.
        if self.tool == Tool::Select {
            if let Some(r) = self.selection_rect() {
                let sr = self.to_screen_rect(r);
                if let Some(h) = handle_at(sr, p, self.handle_tol()) {
                    self.resize_handle = h;
                    self.resize_start_bbox = Some(r);
                    self.state = State::Resizing;
                    return;
                }
            }
        }

        // 2. The eraser paints on the pixel layer (spec 07 §6): the stroke
        // is recorded as an object for undo / re-styling, the effect is
        // applied to the pixels as the drag proceeds.
        if self.tool == Tool::Eraser {
            self.eraser_axis_lock = if extend {
                Some(EraserAxisLock::Pending)
            } else {
                None
            };
            let mut o = DrawObject::new(
                0,
                Kind::Eraser,
                Geom::Points {
                    pts: vec![self.drag_origin_image],
                    closed: false,
                },
            );
            o.style = self.template(self.tool);
            self.stroke_dirty_bbox = None;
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
                self.stroke_dirty_bbox = None;
                self.push_undo(UndoSnapshot::Composite {
                    objects: self.objects.clone(),
                    pixels: self.pixels.clone().unwrap_or_default(),
                });
            }
            let initial_geom = if self.tool == Tool::Polyline {
                Geom::Points {
                    pts: vec![self.drag_origin_image],
                    closed: false,
                }
            } else if matches!(self.tool, Tool::PLine | Tool::Polygon) {
                Geom::Points {
                    pts: vec![self.drag_origin_image],
                    closed: self.tool == Tool::Polygon,
                }
            } else {
                Geom::Points {
                    pts: vec![self.drag_origin_image, self.drag_origin_image],
                    closed: false,
                }
            };
            let mut o = DrawObject::new(0, kind, initial_geom);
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
    #[cfg(test)]
    pub fn on_pointer_drag(&mut self, p: Pos2) -> bool {
        self.on_pointer_drag_with_modifiers(p, false)
    }

    /// Mouse-move with optional geometry constraint modifier (Shift or Ctrl).
    /// Returns true when something changed.
    pub fn on_pointer_drag_with_modifiers(&mut self, p: Pos2, constrain: bool) -> bool {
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
                let mut ip = self.to_image(p);
                if let Some(i) = self.creating_index {
                    if self.objects.get(i).map(|o| o.kind == Kind::Eraser) == Some(true) {
                        // Ctrl axis-lock (spec 07 §6.3): constrain stroke to
                        // horizontal or vertical along the initial direction.
                        if let Some(lock) = self.eraser_axis_lock {
                            let origin = self.drag_origin_image;
                            let resolved = match lock {
                                EraserAxisLock::Pending => {
                                    let chosen =
                                        if (ip.x - origin.x).abs() >= (ip.y - origin.y).abs() {
                                            EraserAxisLock::Horizontal
                                        } else {
                                            EraserAxisLock::Vertical
                                        };
                                    self.eraser_axis_lock = Some(chosen);
                                    chosen
                                }
                                other => other,
                            };
                            match resolved {
                                EraserAxisLock::Horizontal => ip.y = origin.y,
                                EraserAxisLock::Vertical => ip.x = origin.x,
                                EraserAxisLock::Pending => {}
                            }
                        }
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
                            let min_px = (a.x.min(ip.x) as i64) - radius;
                            let min_py = (a.y.min(ip.y) as i64) - radius;
                            let max_px = (a.x.max(ip.x) as i64) + radius;
                            let max_py = (a.y.max(ip.y) as i64) + radius;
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
                            self.record_stroke_dirty(min_px, min_py, max_px, max_py);
                            self.bump_pixel_version();
                        }
                    } else if self.tool == Tool::Polyline {
                        // Freehand polyline: accumulate drag points smoothly.
                        if let Some(o) = self.objects.get_mut(i) {
                            if let Geom::Points { pts, .. } = &mut o.geom {
                                if pts.last().map(|q| (*q - ip).length() >= 1.0) != Some(false) {
                                    pts.push(ip);
                                }
                            }
                        }
                        if let Some(o) = self.objects.get(i) {
                            let r = o.geom.bounding();
                            self.size_readout =
                                Some((r.width().round() as i32, r.height().round() as i32));
                        }
                    } else if self.multipoint_active {
                        // Dragging after placing a multi-point vertex updates
                        // that vertex live.
                        if let Some(o) = self.objects.get_mut(i) {
                            if let Geom::Points { pts, .. } = &mut o.geom {
                                if let Some(last) = pts.last_mut() {
                                    *last = ip;
                                }
                            }
                        }
                        if let Some(o) = self.objects.get(i) {
                            let r = o.geom.bounding();
                            self.size_readout =
                                Some((r.width().round() as i32, r.height().round() as i32));
                        }
                    } else {
                        let blur = self.objects.get(i).map(|o| o.kind == Kind::Blur) == Some(true);
                        if let Some(o) = self.objects.get_mut(i) {
                            apply_create(o, self.drag_origin_image, ip, self.tool, constrain);
                        }
                        // The blur region keeps its live box updated and
                        // blurs the pixels beneath it on the fly, so the
                        // user sees the effect while dragging.
                        if blur {
                            if let Some(o) = self.objects.get(i) {
                                let style = o.style.clone();
                                let geom = o.geom.clone();
                                if let Geom::Box { l, t, r, b, .. } = geom {
                                    let bl = (l.floor() as i64).max(0);
                                    let bt = (t.floor() as i64).max(0);
                                    let br = (r.ceil() as i64).min(self.pixel_w as i64 - 1);
                                    let bb = (b.ceil() as i64).min(self.pixel_h as i64 - 1);
                                    self.blur_rect(bl, bt, br, bb, &style);
                                    self.record_stroke_dirty(bl, bt, br, bb);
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
        // Two-click creation / handle-grab commit on the second press and
        // already clear `pointer_held`; the matching release must not run the
        // normal release path (for Text it would immediately commit and leave
        // TextEditing right after creation).
        if !self.pointer_held {
            return;
        }
        let was_click = !self.threshold_passed;
        match self.state {
            State::Creating => {
                self.eraser_axis_lock = None;
                // Multi-point PLine / Polygon: a plain click enters (or stays
                // in) click-by-click vertex mode instead of discarding the
                // object as too small.
                if matches!(self.tool, Tool::PLine | Tool::Polygon)
                    && (was_click || self.multipoint_active)
                {
                    self.multipoint_active = true;
                    self.pointer_held = false;
                    self.size_readout = None;
                    return;
                }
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
                        self.stroke_dirty_bbox = None;
                        // E-P0-7 (spec 05 §3.2): clicking an existing object
                        // (< 3 px) while another draw tool is armed switches
                        // to Select and selects that object.
                        if was_click && self.tool != Tool::Eraser {
                            if let Some(hit) = self.object_at(p) {
                                self.tool = Tool::Select;
                                self.selected = vec![hit];
                                self.two_click_origin = None;
                            } else if self.supports_two_click_create() {
                                // Empty-canvas click arms non-drag two-click
                                // creation without leaving a phantom object or
                                // stale undo entry.
                                self.two_click_origin = Some(self.drag_origin_image);
                            }
                        }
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
                                let bl = (l.floor() as i64).max(0);
                                let bt = (t.floor() as i64).max(0);
                                let br = (r.ceil() as i64).min(self.pixel_w as i64 - 1);
                                let bb = (b.ceil() as i64).min(self.pixel_h as i64 - 1);
                                self.blur_rect(bl, bt, br, bb, &style);
                                self.record_stroke_dirty(bl, bt, br, bb);
                            }
                            self.compact_last_stroke_undo();
                        } else if self.objects[i].kind == Kind::Eraser {
                            self.compact_last_stroke_undo();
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
            State::Dragging => {
                self.resize_start_bbox = None;
                self.state = State::Idle;
            }
            State::Resizing => {
                if was_click && !self.handle_grab_active {
                    // Single click on a resize handle enters click-to-grab mode
                    // so users can resize with a second click and no dragging
                    // (WCAG 2.2 SC 2.5.7).
                    self.handle_grab_active = true;
                    self.handle_grab_undo_pushed = false;
                    self.pointer_held = false;
                    self.size_readout = None;
                    return;
                }
                self.handle_grab_active = false;
                self.handle_grab_undo_pushed = false;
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
            cursor: o.text.text.len(),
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

    /// Select the next object on the board (wrapping around). When nothing is
    /// selected, selects object `0`. Returns the newly selected index or `None`
    /// if the board has no objects.
    pub fn select_next_object(&mut self) -> Option<usize> {
        let len = self.objects.len();
        if len == 0 {
            self.selected.clear();
            return None;
        }
        let next = match self.selected.last().copied() {
            Some(cur) if cur < len => (cur + 1) % len,
            _ => 0,
        };
        self.selected = vec![next];
        Some(next)
    }

    /// Select the previous object on the board (wrapping around). When nothing
    /// is selected, selects the last object (`len - 1`). Returns the newly
    /// selected index or `None` if the board has no objects.
    pub fn select_prev_object(&mut self) -> Option<usize> {
        let len = self.objects.len();
        if len == 0 {
            self.selected.clear();
            return None;
        }
        let prev = match self.selected.last().copied() {
            Some(cur) if cur < len => (cur + len - 1) % len,
            _ => len - 1,
        };
        self.selected = vec![prev];
        Some(prev)
    }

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
            let step = if ctrl { 10.0 } else { 1.0 };
            let idx = self.selected.clone();
            for i in idx {
                if let Some(o) = self.objects.get_mut(i) {
                    o.geom.resize(4, d * step);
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
        if self.two_click_origin.take().is_some() {
            return true;
        }
        if self.handle_grab_active {
            if self.handle_grab_undo_pushed {
                self.undo_step();
            }
            self.handle_grab_active = false;
            self.handle_grab_undo_pushed = false;
            self.resize_start_bbox = None;
            self.size_readout = None;
            self.state = State::Idle;
            self.pointer_held = false;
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
            self.multipoint_active = false;
            self.eraser_axis_lock = None;
            self.rubber_from = None;
            self.state = State::Idle;
            self.pointer_held = false;
            return true;
        }
        false
    }
}
