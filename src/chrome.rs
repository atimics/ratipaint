use super::*;

fn logo(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(29., 30.), Sense::hover());
    for (y, ink) in [(7., Color32::from_rgb(67, 135, 153)), (0., ACCENT)] {
        let c = rect.center() + vec2(0., y - 3.);
        ui.painter().add(Shape::convex_polygon(
            vec![
                c - vec2(13., 0.),
                c - vec2(0., 7.),
                c + vec2(13., 0.),
                c + vec2(0., 7.),
            ],
            ink,
            Stroke::new(1.5, PANEL),
        ));
    }
    ui.label(RichText::new("RatiPaint").size(18.).strong().color(TEXT));
    ui.add_space(10.);
}

fn history_icon(ui: &mut Ui, undo: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(30., ui.spacing().interact_size.y), Sense::click());
    let ink = if r.hovered() { ACCENT } else { TEXT };
    let sign = if undo { 1. } else { -1. };
    let p = |x: f32, y| rect.center() + vec2(x * sign, y);
    for points in [
        vec![p(-3., -8.), p(-8., -3.), p(-3., 2.)],
        vec![
            p(-7., -3.),
            p(2., -3.),
            p(6., -2.),
            p(8., 1.),
            p(8., 4.),
            p(6., 7.),
            p(3., 8.),
            p(-2., 8.),
        ],
    ] {
        ui.painter().add(Shape::line(points, Stroke::new(1.7, ink)));
    }
    r.on_hover_text(if undo {
        "Undo  ·  Cmd/Ctrl + Z"
    } else {
        "Redo  ·  Cmd/Ctrl + Shift + Z"
    })
    .clicked()
}

impl Editor {
    fn history_bar(&mut self, ui: &mut Ui) {
        if self.undo.is_empty() {
            if !self.redo.is_empty() {
                ui.add_space(36.)
            }
        } else if history_icon(ui, true) {
            self.history(true)
        }
        if !self.redo.is_empty() && history_icon(ui, false) {
            self.history(false)
        }
    }

    fn filename(&self) -> &str {
        self.path
            .as_ref()
            .and_then(|p| p.file_name()?.to_str())
            .unwrap_or("Untitled")
    }

    pub(super) fn header(&mut self, ui: &mut Ui, mobile: bool) {
        ui.spacing_mut().button_padding = vec2(if mobile { 7. } else { 10. }, 6.);
        ui.spacing_mut().interact_size.y = 30.;
        if mobile {
            if ui
                .button(if self.inspector { "Canvas" } else { "Controls" })
                .clicked()
            {
                self.inspector = !self.inspector
            }
        } else {
            logo(ui)
        }
        if self.pending.is_some() {
            self.action_bar(ui);
            return;
        }
        if ui.button("New").clicked() {
            self.request(Action::New)
        }
        if ui.button("Open").clicked() {
            self.browse()
        }
        let [w, h] = self.doc.size();
        if engine::fits(w, h, self.doc.layers.len() + 1) {
            if ui
                .button("Place")
                .on_hover_text("Add image as a layer")
                .clicked()
            {
                self.place_file()
            }
            if (!cfg!(target_arch = "wasm32") || self.has_copy()) && ui.button("Paste").clicked() {
                self.paste()
            }
        }
        if !mobile {
            if !self.undo.is_empty() || !self.redo.is_empty() {
                ui.add_space(4.);
                ui.separator();
                self.history_bar(ui);
            }
            let available = ui.available_rect_before_wrap();
            let room = available.width() - 260.;
            if room > 150. {
                let clip = Rect::from_min_size(available.min, vec2(room, 30.));
                let title = ui.painter().layout_no_wrap(
                    self.filename().into(),
                    FontId::proportional(14.),
                    TEXT,
                );
                let half = title.size().x / 2.;
                let center = ui.ctx().screen_rect().center().x;
                let x = if title.size().x + 26. < room {
                    center.clamp(clip.left() + half + 16., clip.right() - half - 8.)
                } else {
                    clip.left() + half + 16.
                };
                if self.saved != self.rev {
                    ui.painter()
                        .circle_filled(pos2(x - half - 9., clip.center().y), 3., ACCENT);
                }
                ui.painter().with_clip_rect(clip).galley(
                    pos2(x - half, clip.center().y - title.size().y / 2.),
                    title,
                    TEXT,
                );
            }
        }
        let mut outputs = |ui: &mut Ui| {
            let save = Button::new(
                RichText::new(if mobile { "Save" } else { "Save project" })
                    .strong()
                    .color(BG),
            )
            .fill(ACCENT);
            if ui
                .add(save)
                .on_hover_text(if cfg!(target_arch = "wasm32") {
                    "Download .rpaint"
                } else {
                    "Shift + click for Save As"
                })
                .clicked()
            {
                self.write(false, ui.input(|i| i.modifiers.shift));
            }
            if cfg!(target_arch = "wasm32") {
                if ui.button("JPG").on_hover_text("Export JPEG").clicked() {
                    self.write(true, true);
                }
                if ui.button("PNG").on_hover_text("Export PNG").clicked() {
                    self.write(true, false);
                }
                if !mobile {
                    ui.colored_label(MUTED, "Export");
                }
            } else if ui.button("Export").on_hover_text("PNG or JPEG").clicked() {
                self.write(true, true);
            }
        };
        if mobile {
            outputs(ui)
        } else {
            ui.with_layout(Layout::right_to_left(Align::Center), outputs);
        }
    }

    pub(super) fn options(&mut self, ui: &mut Ui, mobile: bool) {
        ui.spacing_mut().slider_width = if mobile { 69. } else { 104. };
        ui.spacing_mut().button_padding.x = 7.;
        if let Some(rect) = self.crop {
            self.selection_bar(ui, rect);
            return;
        }
        if mobile && self.inspector {
            return;
        }
        if !mobile {
            let tool = TOOLS.iter().find(|(t, _, _)| *t == self.tool).unwrap();
            ui.colored_label(ACCENT, RichText::new(tool.1).strong());
            ui.separator();
        }
        if matches!(self.tool, Brush | Fill | Pick) {
            let [r, g, b] = self.color;
            let (rect, response) = ui.allocate_exact_size(vec2(30., 20.), Sense::click());
            ui.painter()
                .rect_filled(rect, 5., Color32::from_rgb(r, g, b));
            ui.painter()
                .rect_stroke(rect, 5., (1., MUTED), StrokeKind::Inside);
            if response.on_hover_text("Edit color").clicked() {
                self.panel.paint_tab();
                self.inspector = mobile;
            }
        }
        if matches!(self.tool, Brush | Eraser) {
            if !mobile {
                ui.label("Size");
            }
            ui.add(
                Slider::new(&mut self.size, 1..=512)
                    .logarithmic(true)
                    .suffix(" px"),
            );
        }
        if matches!(self.tool, Brush | Eraser | Fill) {
            ui.label("Alpha");
            ui.add(Slider::new(&mut self.strength, 1..=255));
        }
        let mut transform = |ui: &mut Ui| {
            if ui.button("Resize").clicked() {
                self.request(Action::Resize)
            }
            if ui
                .button("Flip")
                .on_hover_text("Flip horizontally")
                .clicked()
            {
                self.edit(Doc::flip)
            }
            if ui
                .button("Rotate")
                .on_hover_text("Rotate 90° clockwise")
                .clicked()
            {
                self.edit(Doc::rotate);
                self.zoom = 0.
            }
            if !mobile {
                ui.separator();
            }
            if self.doc.layers[self.doc.active].visible {
                if ui.button("Invert").clicked() {
                    self.edit(Doc::invert)
                }
                if ui.button("Grayscale").clicked() {
                    self.edit(Doc::grayscale)
                }
            }
        };
        if mobile {
            transform(ui)
        } else {
            ui.with_layout(Layout::right_to_left(Align::Center), transform);
        }
    }

    pub(super) fn footer(&mut self, ui: &mut Ui, mobile: bool) {
        ui.spacing_mut().button_padding = vec2(6., 3.);
        ui.spacing_mut().interact_size.y = 23.;
        if ui.button("Fit").clicked() {
            self.zoom = 0.
        }
        if ui.button("100%").clicked() {
            self.fit = false;
            self.zoom = 1.;
            self.pan = Vec2::ZERO
        }
        if !mobile {
            for label in ["−", "+"] {
                if ui.button(label).clicked() {
                    let old = self.zoom.max(0.01);
                    self.zoom = (old * if label == "+" { 1.25 } else { 0.8 }).clamp(0.01, 64.);
                    self.fit = false;
                    self.pan *= self.zoom / old;
                }
                if label != "+" {
                    ui.monospace(format!("{:.0}%", self.zoom * 100.));
                }
            }
            ui.separator();
        }
        if mobile && self.pending.is_none() {
            self.history_bar(ui)
        }
        let [w, h] = self.doc.size();
        ui.colored_label(MUTED, format!("{w} × {h} px"));
        ui.separator();
        if self.saved != self.rev {
            ui.colored_label(ACCENT, "Edited");
        }
        let name = if mobile || ui.ctx().screen_rect().width() < 900. {
            self.filename()
        } else {
            &self.doc.layers[self.doc.active].name
        };
        let message = if self.status.is_empty() {
            name
        } else {
            &self.status
        };
        ui.add(Label::new(message).truncate())
            .on_hover_text(message);
    }
}
