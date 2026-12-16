use super::*;
use image::{RgbaImage, imageops};

#[derive(Default, PartialEq, Clone, Copy)]
enum Tab {
    #[default]
    Paint,
    Photo,
    Batch,
}

pub(super) struct Inspector {
    tab: Tab,
    tone: [i32; 5],
    tolerance: u8,
    preview: bool,
    palette: Vec<[u8; 3]>,
}

impl Default for Inspector {
    fn default() -> Self {
        Self {
            tab: Tab::Paint,
            tone: [0; 5],
            tolerance: 30,
            preview: false,
            palette: Vec::new(),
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

impl Inspector {
    pub(super) fn clear(&mut self) {
        self.tone = [0; 5];
        self.preview = false;
    }

    pub(super) fn composite(&self, doc: &Doc) -> RgbaImage {
        if self.preview {
            let mut next = doc.clone();
            tune(&mut next, self.tone);
            next.composite()
        } else {
            doc.composite()
        }
    }
}

impl Editor {
    pub(super) fn controls(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 5.;
            let tabs = [
                (Tab::Paint, "Paint"),
                (Tab::Photo, "Photo"),
                (Tab::Batch, "Batch"),
            ];
            let w = (ui.available_width() - ui.spacing().item_spacing.x * (tabs.len() - 1) as f32)
                / tabs.len() as f32;
            for (tab, name) in tabs {
                if ui
                    .add_sized([w, 27.], Button::new(name).selected(self.panel.tab == tab))
                    .clicked()
                {
                    self.panel.tab = tab;
                }
            }
        });
        ui.separator();
        ui.push_id(self.panel.tab as u8, |ui| {
            let mut preview = false;
            match self.panel.tab {
                Tab::Paint => {
                    ui.spacing_mut().item_spacing.y = 5.;
                    self.paint_controls(ui)
                }
                Tab::Photo => preview = self.photo_controls(ui),
                Tab::Batch => self.batch_controls(ui),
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
        ui.spacing_mut().item_spacing.y = 4.;
        ui.spacing_mut().button_padding.x = 6.;
        ui.spacing_mut().slider_width = 105.;
        let layer = &self.doc.layers[self.doc.active];
        ui.add(Label::new(RichText::new(&layer.name).strong().color(ACCENT)).truncate());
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

        let [w, h] = self.doc.size();
        let count = self.doc.layers.len();
        ui.horizontal(|ui| {
            if ui
                .button("Remove background")
                .on_hover_text("Clear similar colors from the edges")
                .clicked()
            {
                let t = self.panel.tolerance;
                self.try_edit(|d| d.cutout(t), "No edge background found");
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
                let color = self.color;
                if ui
                    .button("Outline")
                    .on_hover_text("Outline in paint color")
                    .clicked()
                {
                    self.edit(|d| d.outline(8, color))
                }
                if ui
                    .button("Backdrop")
                    .on_hover_text("Solid paint color")
                    .clicked()
                {
                    self.edit(|d| d.backdrop(color))
                }
                if ui.button("Shadow").clicked() {
                    self.edit(|d| d.shadow(8, 8, 128))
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
                self.edit(Doc::enhance)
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
        let preview = self.adjustments(ui);
        ui.separator();
        self.palette_controls(ui);
        preview
    }

    fn adjustments(&mut self, ui: &mut Ui) -> bool {
        let [w, h] = self.doc.size();
        let budget = if cfg!(target_arch = "wasm32") {
            700_000
        } else {
            3_000_000
        };
        let cheap = w as usize * h as usize * self.doc.layers.len() <= budget;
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
                ui.weak("Detail   – Blur    + Sharpen");
            } else {
                if ui.button("Apply").clicked() {
                    self.edit(|d| tune(d, tone));
                }
                if ui.button("Reset").clicked() {
                    self.panel.tone = [0; 5];
                }
                if ui.ctx().screen_rect().width() >= 660. {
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
    let preview = app.panel.composite(&app.doc);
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
    for tab in [Tab::Paint, Tab::Photo, Tab::Batch] {
        app.panel.tab = tab;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(232., 468.))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                app.controls(ui);
                let rect = ui.min_rect();
                assert!(
                    rect.width() <= 232.5 && rect.height() <= 468.5,
                    "tab {} uses {rect:?}",
                    tab as u8
                );
            });
        });
    }
}
