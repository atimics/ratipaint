use super::*;
use image::imageops;

#[derive(Default, PartialEq, Clone, Copy)]
pub(super) enum Tab {
    #[default]
    Paint,
    Photo,
    Design,
    Batch,
    #[cfg(target_arch = "wasm32")]
    Ai,
}

pub(super) struct Inspector {
    pub(super) tab: Tab,
    pub(crate) effects: bool,
    tone: [i32; 5],
    pub(super) tolerance: u8,
    preview: bool,
    palette: Vec<[u8; 3]>,
    last_look: Option<u64>,
    more: bool,
}

impl Default for Inspector {
    fn default() -> Self {
        Self {
            tab: Tab::Paint,
            effects: false,
            tone: [0; 5],
            tolerance: 30,
            preview: false,
            palette: Vec::new(),
            last_look: None,
            more: false,
        }
    }
}

fn tune(doc: &mut Doc, [light, contrast, saturation, warmth, detail]: [i32; 5]) {
    if [light, contrast, saturation, warmth] != [0; 4] {
        doc.adjust(light, contrast, saturation, warmth)
    }
    if detail != 0 {
        doc.detail(detail)
    }
}

pub(crate) fn selected(doc: &mut Doc, rect: Option<[u32; 4]>, change: impl FnOnce(&mut Doc)) {
    let Some(area) = rect else { return change(doc) };
    let mut layer = doc.layers[doc.active].clone();
    layer.pixels = doc.extract(area).into();
    let mut patch = Doc {
        layers: vec![layer],
        active: 0,
    };
    change(&mut patch);
    let dest = Arc::make_mut(&mut doc.layers[doc.active].pixels);
    imageops::replace(
        dest,
        &*patch.layers[0].pixels,
        area[0].into(),
        area[1].into(),
    );
}

impl Inspector {
    pub(super) fn clear(&mut self) {
        self.tone = [0; 5];
        self.preview = false;
        self.last_look = None;
    }

    pub(crate) fn preview_doc(&self, doc: &Doc, rect: Option<[u32; 4]>) -> Option<Doc> {
        self.preview.then(|| {
            let mut next = doc.clone();
            selected(&mut next, rect, |d| tune(d, self.tone));
            next
        })
    }
    #[cfg(test)]
    fn composite(&self, doc: &Doc, rect: Option<[u32; 4]>) -> image::RgbaImage {
        self.preview_doc(doc, rect)
            .as_ref()
            .unwrap_or(doc)
            .composite()
    }
}

impl Editor {
    pub(super) fn controls(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 5.;
            let tabs = [
                (Tab::Paint, "Paint"),
                (Tab::Photo, "Photo"),
                (Tab::Design, "Design"),
                (Tab::Batch, "Batch"),
                #[cfg(target_arch = "wasm32")]
                (Tab::Ai, "AI"),
            ];
            let w = (ui.available_width() - ui.spacing().item_spacing.x * (tabs.len() - 1) as f32)
                / tabs.len() as f32;
            for (tab, name) in tabs {
                let (rect, response) = ui.allocate_exact_size(vec2(w, 31.), Sense::click());
                if response.clicked() {
                    self.run(Cmd::Panel(tab))
                }
                let active = self.panel.tab == tab;
                let ink = if active {
                    ACCENT
                } else if response.hovered() {
                    TEXT
                } else {
                    MUTED
                };
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    name,
                    FontId::proportional(13.),
                    ink,
                );
                if active {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            rect.left_bottom() - vec2(0., 2.),
                            vec2(rect.width(), 2.),
                        ),
                        1.,
                        ACCENT,
                    );
                }
            }
        });
        ui.separator();
        ui.push_id(self.panel.tab as u8, |ui| {
            let mut preview = false;
            let fx = self.panel.effects && self.panel.tab == Tab::Photo && !self.search.open;
            if self.effects.holding && !fx {
                self.effects.holding = false;
                self.texture = None;
            }
            if self.search.open {
                self.search_controls(ui)
            } else if fx {
                self.effects_controls(ui)
            } else {
                match self.panel.tab {
                    Tab::Paint => {
                        ui.spacing_mut().item_spacing.y = 5.;
                        self.paint_controls(ui)
                    }
                    Tab::Photo => preview = self.photo_controls(ui),
                    Tab::Design => {
                        ui.strong("Text, frames & layout");
                        self.design_controls(ui)
                    }
                    Tab::Batch => {
                        ui.strong("Export sizes");
                        self.batch_controls(ui)
                    }
                    #[cfg(target_arch = "wasm32")]
                    Tab::Ai => self.ai_controls(ui),
                }
            }
            if preview != self.panel.preview {
                self.panel.preview = preview;
                self.texture = None;
            }
        });
    }

    pub(super) fn try_edit(&mut self, change: impl FnOnce(&mut Doc) -> bool, reason: &str) {
        let mut next = self.doc.clone();
        if change(&mut next) {
            self.edit(|doc| *doc = next);
        } else {
            self.status = reason.into();
        }
    }

    fn photo_controls(&mut self, ui: &mut Ui) -> bool {
        ui.spacing_mut().item_spacing.y = if ui.available_height() > 535. { 8. } else { 3. };
        ui.spacing_mut().button_padding.x = 6.;
        ui.spacing_mut().slider_width = ui.available_width() - 118.;
        let layer = &self.doc.layers[self.doc.active];
        let name = match self.crop {
            Some([_, _, w, h]) => format!("Selection {w} × {h} · {}", layer.name),
            None => layer.name.clone(),
        };
        ui.horizontal(|ui| {
            if layer.visible && layer.opacity > 0 {
                let action = if self.panel.more { "Back" } else { "More" };
                if ui.button(action).clicked() {
                    self.panel.more = !self.panel.more
                }
            }
            if ui.button("Effects").clicked() {
                self.panel.effects = true;
            }
            ui.add(Label::new(RichText::new(name).strong().color(ACCENT)).truncate());
        });
        if !layer.visible || layer.opacity == 0 {
            ui.label(if layer.visible {
                "Layer opacity is zero"
            } else {
                "Layer hidden"
            });
            if ui.button("Show layer").clicked() {
                self.edit(|doc| {
                    let l = &mut doc.layers[doc.active];
                    l.visible = true;
                    if l.opacity == 0 {
                        l.opacity = 255;
                    }
                });
            }
            return false;
        }

        if self.panel.more {
            self.finish_controls(ui);
            return false;
        }
        if self.crop.is_some() {
            ui.horizontal(|ui| {
                if ui.button("Enhance selection").clicked() {
                    self.run(Cmd::Enhance)
                }
                if ui.button("Deselect").clicked() {
                    self.crop = None
                }
            });
            ui.separator();
        } else {
            self.layer_effects(ui)
        }
        let preview = self.adjustments(ui);
        ui.separator();
        self.palette_controls(ui);
        preview
    }

    pub(super) fn apply_photo(&mut self, change: impl FnOnce(&mut Doc)) {
        let rect = self.crop;
        self.edit(|d| selected(d, rect, change));
        self.crop = rect;
    }

    fn layer_effects(&mut self, ui: &mut Ui) {
        let [w, h] = self.doc.size();
        let count = self.doc.layers.len();
        ui.horizontal(|ui| {
            if ui
                .button("Remove background")
                .on_hover_text("Clear similar colors from the edges")
                .clicked()
            {
                self.run(Cmd::Cutout)
            }
            ui.label("Tolerance");
            ui.add(DragValue::new(&mut self.panel.tolerance).range(0..=160));
        });

        if engine::fits(w, h, count + 1) {
            ui.horizontal(|ui| {
                let [r, g, b] = self.color;
                let (chip, _) = ui.allocate_exact_size(Vec2::splat(18.), Sense::hover());
                ui.painter()
                    .rect_filled(chip, 4., Color32::from_rgb(r, g, b));
                if ui
                    .button("Outline")
                    .on_hover_text("Outline in paint color")
                    .clicked()
                {
                    self.run(Cmd::Outline)
                }
                if ui
                    .button("Backdrop")
                    .on_hover_text("Solid paint color")
                    .clicked()
                {
                    self.run(Cmd::Backdrop)
                }
                if ui.button("Shadow").clicked() {
                    self.run(Cmd::Shadow)
                }
            });
        } else {
            ui.label("Layer limit reached");
        }

        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .button("Enhance")
                .on_hover_text("Auto contrast and color")
                .clicked()
            {
                self.run(Cmd::Enhance)
            }
            if engine::fits(w * 2, h * 2, count) {
                ui.label("Upscale");
                for scale in [2, 4] {
                    let (nw, nh) = (w * scale, h * scale);
                    if engine::fits(nw, nh, count)
                        && ui
                            .button(format!("{scale}×"))
                            .on_hover_text(format!("{nw} × {nh} px · Lanczos"))
                            .clicked()
                    {
                        self.edit(|d| enlarge(d, nw, nh));
                        self.zoom = 0.;
                        break;
                    }
                }
            } else {
                ui.label("At upscale limit");
            }
        });
        ui.separator();
    }

    fn adjustments(&mut self, ui: &mut Ui) -> bool {
        let [w, h] = self.doc.size();
        let budget = if cfg!(target_arch = "wasm32") {
            700_000
        } else {
            3_000_000
        };
        let cheap = w as usize * h as usize * self.doc.layers.len() <= budget;
        ui.horizontal(|ui| {
            for (label, settings) in [
                ("Film", [3, -13, -18, 17, 0]),
                ("Cool", [0, 6, 2, -32, 0]),
                ("Mono", [0, 15, -100, 0, 0]),
                ("Vivid", [2, 14, 32, 0, 0]),
            ] {
                let tint = match label {
                    "Film" => Color32::from_rgb(233, 190, 147),
                    "Cool" => Color32::from_rgb(146, 199, 250),
                    "Vivid" => Color32::from_rgb(235, 160, 206),
                    _ => TEXT,
                };
                let width = (ui.max_rect().width() - 18.) / 4.;
                if ui
                    .add_sized([width, 26.], Button::new(RichText::new(label).color(tint)))
                    .clicked()
                {
                    self.apply_photo(|d| tune(d, settings));
                    self.panel.last_look = Some(self.rev);
                }
            }
        });
        let mut preview = false;
        for (name, v) in ["Light", "Contrast", "Saturation", "Warmth", "Detail"]
            .into_iter()
            .zip(&mut self.panel.tone)
        {
            let slider = ui.add(Slider::new(v, -100..=100).text(name));
            if cheap && slider.changed() {
                self.texture = None
            }
            preview |= cheap && slider.dragged();
        }
        let tone = self.panel.tone;
        ui.horizontal(|ui| {
            if tone == [0; 5] {
                if self.panel.last_look == Some(self.rev) {
                    if ui.button("Reset look").clicked() {
                        self.history(true)
                    }
                } else {
                    ui.label("Detail   – Blur    + Sharpen");
                }
            } else {
                if ui.button("Apply").clicked() {
                    self.apply_photo(|d| tune(d, tone));
                }
                if ui.button("Reset").clicked() {
                    self.panel.tone = [0; 5];
                }
                if ui.ctx().screen_rect().width() >= 860. {
                    preview |= ui.button("Hold preview").is_pointer_button_down_on()
                }
            }
        });
        preview && self.panel.tone != [0; 5]
    }

    fn palette_controls(&mut self, ui: &mut Ui) {
        if ui.button("Extract palette").clicked() {
            self.panel.palette = self.doc.palette();
            if self.panel.palette.is_empty() {
                self.status = "No visible colors".into();
            }
        }
        if self.panel.palette.is_empty() {
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            for &[r, g, b] in self.panel.palette.iter().take(8) {
                let (rect, res) = ui.allocate_exact_size(Vec2::splat(23.), Sense::click());
                ui.painter()
                    .rect_filled(rect, 4., Color32::from_rgb(r, g, b));
                if res.hovered() || self.color == [r, g, b] {
                    ui.painter().rect_stroke(
                        rect.expand(1.),
                        4.,
                        (1., Color32::WHITE),
                        StrokeKind::Outside,
                    );
                }
                if res
                    .on_hover_text(format!("#{r:02X}{g:02X}{b:02X}"))
                    .clicked()
                {
                    self.color = [r, g, b];
                    self.tool = Brush;
                    self.crop = None;
                }
            }
        });
    }
}

fn enlarge(doc: &mut Doc, w: u32, h: u32) {
    if !engine::fits(w, h, doc.layers.len()) {
        return;
    }
    for layer in &mut doc.layers {
        let mut source = (*layer.pixels).clone();
        for p in source.pixels_mut() {
            let a = u16::from(p[3]);
            for v in &mut p.0[..3] {
                *v = ((u16::from(*v) * a + 127) / 255) as u8
            }
        }
        let mut out = imageops::resize(&source, w, h, imageops::FilterType::Lanczos3);
        for p in out.pixels_mut() {
            let a = u16::from(p[3]);
            for v in &mut p.0[..3] {
                *v = (u16::from(*v) * 255 + a / 2)
                    .checked_div(a)
                    .unwrap_or_default()
                    .min(255) as u8;
            }
        }
        layer.pixels = out.into();
    }
}

#[test]
fn photo_edits_and_preview_preserve_source() {
    let ctx = Context::default();
    let mut app = Editor::new(&ctx, None);
    let mut doc = Doc::new(4, 4);
    doc.layers[0].visible = false;
    doc.stroke([0, 0], [1, 1], 2, [140, 0, 0, 255], false);
    let original = doc.composite();
    app.reset(doc, None);
    app.panel.tone = [40, 10, 15, 0, 0];
    app.panel.preview = true;
    let preview = app.panel.composite(&app.doc, None);
    assert_ne!(preview, original);
    assert_eq!(app.doc.composite(), original);
    let tone = app.panel.tone;
    app.edit(|d| tune(d, tone));
    assert_eq!(app.doc.composite(), preview);
    app.edit(|d| enlarge(d, 16, 16));
    assert_eq!(app.doc.size(), [16, 16]);
    assert!(
        app.doc
            .composite()
            .pixels()
            .any(|p| (1..255).contains(&p[3]))
    );
    app.history(true);
    assert_eq!(app.doc.composite(), preview);
    app.history(true);
    assert_eq!(app.doc.composite(), original);
    app.try_edit(|_| false, "unchanged");
    assert_eq!(app.rev, app.saved);
}

#[test]
fn inspector_fits_minimum_window() {
    let ctx = Context::default();
    let mut app = Editor::new(&ctx, None);
    app.reset(Doc::new(5, 7), None);
    for _ in 0..9 {
        app.doc.add()
    }
    app.doc.active = 4;
    app.panel.tone = [-100; 5];
    app.panel.palette = vec![[0; 3]; 8];
    let selection = Some([2, 1, 2, 2]);
    for (tab, more, rect) in [
        (Tab::Paint, false, None),
        (Tab::Photo, false, None),
        (Tab::Photo, false, selection),
        (Tab::Photo, true, selection),
        (Tab::Design, false, None),
        (Tab::Batch, false, None),
    ] {
        app.panel.more = more;
        app.crop = rect;
        app.panel.tab = tab;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(260., 474.))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                app.controls(ui);
                let rect = ui.min_rect();
                assert!(
                    rect.width() <= 260.5 && rect.height() <= 474.5,
                    "tab {} uses {rect:?}",
                    tab as u8
                );
            });
        });
    }
}

#[test]
fn preview_and_apply_limit_tone_to_selection() {
    let mut app = Editor::new(&Context::default(), None);
    let mut doc = Doc::new(5, 4);
    doc.fill([0, 0], [220, 80, 40, 255]);
    app.reset(doc, None);
    let before = app.doc.composite();
    app.crop = Some([1, 1, 2, 1]);
    let mono = [0, 0, -100, 0, 0];
    app.panel.tone = mono;
    app.panel.preview = true;
    let preview = app.panel.composite(&app.doc, app.crop);
    app.apply_photo(|d| tune(d, mono));
    assert_eq!(app.doc.composite(), preview);
    for (x, y, p) in preview.enumerate_pixels() {
        assert_eq!(*p != before[(x, y)], y == 1 && (1..3).contains(&x));
    }
    assert_eq!(app.undo.len(), 1);
    app.history(true);
    assert_eq!(app.doc.composite(), before);
}
