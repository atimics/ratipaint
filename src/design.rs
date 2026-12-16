use crate::{
    Editor, Tool,
    engine::{Doc, Layer, fits},
};
use ab_glyph::{Font, FontRef, ScaleFont};
use eframe::egui::*;
use epaint_default_fonts::{HACK_REGULAR, UBUNTU_LIGHT};
use image::{Rgba, RgbaImage, imageops};
use std::sync::{Arc, Weak};

pub(super) struct Design {
    text: String,
    mono: bool,
    size: u32,
    opacity: u8,
    anchor: u8,
    border: u32,
    end: [u8; 3],
    vertical: bool,
    layout: u8,
    gap: u32,
    gradient: Weak<RgbaImage>,
}

impl Default for Design {
    fn default() -> Self {
        Self {
            text: String::new(),
            mono: false,
            size: 64,
            opacity: 100,
            anchor: 0,
            border: 12,
            end: [107, 228, 200],
            vertical: true,
            layout: 0,
            gap: 12,
            gradient: Weak::new(),
        }
    }
}

fn rgb(ui: &mut Ui, label: &str, color: &mut [u8; 3]) {
    ui.horizontal(|ui| {
        ui.label(label);
        let [r, g, b] = *color;
        let (rect, _) = ui.allocate_exact_size(vec2(25., 19.), Sense::hover());
        ui.painter()
            .rect_filled(rect, 3., Color32::from_rgb(r, g, b));
        for (v, c) in color.iter_mut().zip(["Red", "Green", "Blue"]) {
            ui.add(DragValue::new(v).range(0..=255)).on_hover_text(c);
        }
    });
}

#[derive(PartialEq, Clone, Copy)]
enum Action {
    Text,
    Watermark,
    Frame,
    Gradient,
    Collage,
}

impl Editor {
    pub(super) fn design_controls(&mut self, ui: &mut Ui) {
        let state = &mut self.design;
        let [w, h] = self.doc.size();
        let more = fits(w, h, self.doc.layers.len() + 1);
        let gradient = state.can_update(&self.doc);
        let mut action = None;
        ui.spacing_mut().item_spacing = vec2(4., 4.);
        ui.spacing_mut().button_padding = vec2(6., 3.);
        ui.spacing_mut().interact_size = vec2(30., 24.);
        rgb(ui, "Paint", &mut self.color);
        if more {
            ui.add(
                TextEdit::singleline(&mut state.text)
                    .desired_width(ui.available_width())
                    .hint_text("Text or watermark")
                    .char_limit(128),
            );
            ui.horizontal(|ui| {
                ui.selectable_value(&mut state.mono, false, "Sans");
                ui.selectable_value(&mut state.mono, true, "Mono");
                ui.add(DragValue::new(&mut state.size).range(6..=768).suffix(" px"))
                    .on_hover_text("Text size");
                ui.add(
                    DragValue::new(&mut state.opacity)
                        .range(1..=100)
                        .suffix("%"),
                )
                .on_hover_text("Text opacity");
            });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut state.anchor, 0, "Center");
                for (i, label) in ["Top left", "Top right", "Bottom left", "Bottom right"]
                    .into_iter()
                    .enumerate()
                {
                    let id = i as u8 + 1;
                    let res = ui
                        .add(
                            Button::new("")
                                .min_size(vec2(32., 24.))
                                .selected(state.anchor == id),
                        )
                        .on_hover_text(label);
                    if res.clicked() {
                        state.anchor = id;
                    }
                    let rect = Rect::from_center_size(res.rect.center(), vec2(17., 13.));
                    ui.painter().rect_stroke(
                        rect,
                        1.,
                        (1., Color32::LIGHT_GRAY),
                        StrokeKind::Middle,
                    );
                    let corner = [
                        rect.left_top(),
                        rect.right_top(),
                        rect.left_bottom(),
                        rect.right_bottom(),
                    ][i];
                    ui.painter().circle_filled(corner, 2.6, Color32::WHITE);
                }
            });
            if !state.text.trim().is_empty() {
                ui.horizontal(|ui| {
                    if ui.button("Add text").clicked() {
                        action = Some(Action::Text);
                    }
                    if ui
                        .button("Watermark")
                        .on_hover_text("Lower right, up to 40% opacity")
                        .clicked()
                    {
                        action = Some(Action::Watermark);
                    }
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Border");
                ui.add(
                    DragValue::new(&mut state.border)
                        .range(1..=(w.min(h) / 2).max(1))
                        .suffix(" px"),
                );
                if ui.button("Add frame").clicked() {
                    action = Some(Action::Frame);
                }
            });
        } else {
            ui.label("Layer limit reached");
        }
        if more || gradient {
            ui.separator();
            rgb(ui, "Fade to", &mut state.end);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut state.vertical, true, "Down");
                ui.selectable_value(&mut state.vertical, false, "Right");
                if ui
                    .button(if gradient {
                        "Update gradient"
                    } else {
                        "Add gradient"
                    })
                    .clicked()
                {
                    action = Some(Action::Gradient);
                }
            });
        }
        ui.separator();
        ui.horizontal(|ui| {
            for (i, label) in ["Grid", "Row", "Column"].into_iter().enumerate() {
                ui.selectable_value(&mut state.layout, i as u8, label);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Gap");
            ui.add(DragValue::new(&mut state.gap).range(0..=512).suffix(" px"));
            if ui
                .button("Collage")
                .on_hover_text("Arrange visible layers")
                .clicked()
            {
                action = Some(Action::Collage);
            }
        });
        if let Some(act) = action {
            match state.apply(&self.doc, self.color, act) {
                Ok(result) => {
                    self.edit(|doc| *doc = result);
                    if matches!(act, Action::Text | Action::Watermark | Action::Collage) {
                        self.tool = Tool::Move;
                    }
                }
                Err(e) => self.status = e.into(),
            }
        }
    }
}

impl Design {
    fn can_update(&self, doc: &Doc) -> bool {
        self.gradient
            .ptr_eq(&Arc::downgrade(&doc.layers[doc.active].pixels))
    }
    fn apply(&mut self, doc: &Doc, color: [u8; 3], action: Action) -> Result<Doc, &'static str> {
        let [w, h] = doc.size();
        let [r, g, b] = color;
        let mut out = doc.clone();
        if action == Action::Collage {
            self.collage(&mut out)?;
            return Ok(out);
        }
        let replace = action == Action::Gradient && self.can_update(doc);
        if !replace && !fits(w, h, doc.layers.len() + 1) {
            return Err("Layer limit reached");
        }
        let mut opacity = 255;
        let (name, pixels) = match action {
            Action::Text | Action::Watermark => {
                let watermark = action == Action::Watermark;
                let percent = if watermark {
                    self.opacity.min(40)
                } else {
                    self.opacity
                };
                opacity = ((u16::from(percent) * 255 + 50) / 100) as u8;
                (
                    self.text.trim().to_owned(),
                    self.raster([w, h], color, if watermark { 4 } else { self.anchor })?,
                )
            }
            Action::Frame => {
                let border = self.border.min((w.min(h) / 2).max(1));
                (
                    "Frame".into(),
                    RgbaImage::from_fn(w, h, |x, y| {
                        if x.min(w - 1 - x).min(y).min(h - 1 - y) < border {
                            Rgba([r, g, b, 255])
                        } else {
                            Rgba([0; 4])
                        }
                    }),
                )
            }
            Action::Gradient => (
                "Gradient".into(),
                RgbaImage::from_fn(w, h, |x, y| {
                    let (t, n) = if self.vertical { (y, h) } else { (x, w) };
                    let d = (n - 1).max(1);
                    let [r, g, b]: [u8; 3] = std::array::from_fn(|i| {
                        ((u32::from(color[i]) * (d - t) + u32::from(self.end[i]) * t + d / 2) / d)
                            as u8
                    });
                    Rgba([r, g, b, 255])
                }),
            ),
            Action::Collage => unreachable!(),
        };
        if replace {
            out.layers[out.active].pixels = pixels.into();
        } else {
            out.active = match action {
                Action::Gradient => usize::from(doc.layers[0].name == "Background"),
                _ => doc.layers.len(),
            };
            out.layers.insert(
                out.active,
                Layer {
                    blend: Default::default(),
                    name,
                    pixels: pixels.into(),
                    visible: true,
                    opacity,
                },
            );
        }
        if action == Action::Gradient {
            self.gradient = Arc::downgrade(&out.layers[out.active].pixels);
        }
        Ok(out)
    }

    fn raster(
        &self,
        [w, h]: [u32; 2],
        [r, g, b]: [u8; 3],
        anchor: u8,
    ) -> Result<RgbaImage, &'static str> {
        let font = FontRef::try_from_slice(if self.mono {
            HACK_REGULAR
        } else {
            UBUNTU_LIGHT
        })
        .unwrap();
        let pad = w.min(h) / 32;
        let mut size = self.size as f32;
        for _ in 0..4 {
            let scaled = font.as_scaled(size);
            let mut pen = 0.;
            let mut prev = None;
            let mut outlines = vec![];
            let mut bounds = Rect::NOTHING;
            for ch in self.text.trim().chars() {
                let mut glyph = scaled.scaled_glyph(ch);
                if glyph.id.0 == 0 {
                    return Err("This font does not contain that character");
                }
                if let Some(id) = prev {
                    pen += scaled.kern(id, glyph.id);
                }
                glyph.position.x = pen;
                pen += scaled.h_advance(glyph.id);
                prev = Some(glyph.id);
                if let Some(shape) = font.outline_glyph(glyph) {
                    let rect = shape.px_bounds();
                    bounds.extend_with(pos2(rect.min.x, rect.min.y));
                    bounds.extend_with(pos2(rect.max.x, rect.max.y));
                    outlines.push(shape);
                }
            }
            if outlines.is_empty() {
                return Err("Enter text");
            }
            let scale =
                ((w - 2 * pad) as f32 / bounds.width()).min((h - 2 * pad) as f32 / bounds.height());
            if scale < 1. {
                size *= scale * 0.97;
                continue;
            }
            let dx = w - bounds.width() as u32;
            let dy = h - bounds.height() as u32;
            let (left, top) = match anchor {
                1 => (pad, pad),
                2 => (dx - pad, pad),
                3 => (pad, dy - pad),
                4 => (dx - pad, dy - pad),
                _ => (dx / 2, dy / 2),
            };
            let mut pixels = RgbaImage::new(w, h);
            for shape in outlines {
                let min = shape.px_bounds().min;
                let x0 = left + (min.x - bounds.min.x) as u32;
                let y0 = top + (min.y - bounds.min.y) as u32;
                shape.draw(|x, y, coverage| {
                    let p = &mut pixels[(x0 + x, y0 + y)];
                    *p = Rgba([r, g, b, p[3].max((coverage * 255.).round() as u8)]);
                });
            }
            return Ok(pixels);
        }
        Err("Text is too large for this canvas")
    }

    fn collage(&self, doc: &mut Doc) -> Result<(), &'static str> {
        let [w, h] = doc.size();
        let mut items = vec![];
        for (i, l) in doc.layers.iter().enumerate() {
            if !l.visible || l.opacity == 0 {
                continue;
            }
            if i == 0 && l.name == "Background" && l.pixels.pixels().all(|p| p.0 == [255; 4]) {
                continue;
            }
            let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
            for (x, y, p) in l.pixels.enumerate_pixels() {
                if p[3] == 0 {
                    continue;
                }
                x0 = x.min(x0);
                y0 = y.min(y0);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
            if x0 < x1 {
                items.push((i, [x0, y0, x1 - x0, y1 - y0]));
            }
        }
        let n = items.len() as u32;
        if n < 2 {
            return Err("Collage needs two visible images");
        }
        let cols = match self.layout {
            1 => n,
            2 => 1,
            _ => (n as f32).sqrt().ceil() as u32,
        };
        let rows = n.div_ceil(cols);
        let gap = self.gap;
        if (cols + 1) * gap + cols > w || (rows + 1) * gap + rows > h {
            return Err("Reduce the collage gap");
        }
        let cw = (w - (cols + 1) * gap) / cols;
        let ch = (h - (rows + 1) * gap) / rows;
        doc.active = items[0].0;
        for (index, (i, [x, y, pw, ph])) in (0u32..).zip(items) {
            let mut tile = Doc {
                active: 0,
                layers: vec![doc.layers[i].clone()],
            };
            if (pw, ph) != (w, h) {
                tile.crop([x, y, pw, ph]);
            }
            let scale = (cw as f64 / pw as f64).min(ch as f64 / ph as f64);
            let tw = ((pw as f64 * scale).round() as u32).clamp(1, cw);
            let th = ((ph as f64 * scale).round() as u32).clamp(1, ch);
            tile.resize(tw, th);
            let left = gap + (index % cols) * (cw + gap) + (cw - tw) / 2;
            let top = gap + (index / cols) * (ch + gap) + (ch - th) / 2;
            let mut pixels = RgbaImage::new(w, h);
            imageops::replace(
                &mut pixels,
                &*tile.layers[0].pixels,
                left.into(),
                top.into(),
            );
            doc.layers[i].pixels = pixels.into();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_frame_and_gradient() {
        let doc = Doc::new(160, 80);
        let mut design = Design {
            text: "RatiPaint".into(),
            ..Default::default()
        };
        for action in [Action::Text, Action::Watermark] {
            let result = design.apply(&doc, [20, 40, 60], action).unwrap();
            let ink = &result.layers[2];
            assert!(ink.pixels.pixels().any(|p| p[3] > 0));
            assert_eq!(ink.opacity, if action == Action::Text { 255 } else { 102 });
            design.mono = true;
        }
        let frame = design.apply(&doc, [0; 3], Action::Frame).unwrap();
        assert_eq!(frame.composite()[(0, 1)].0, [0, 0, 0, 255]);
        assert_eq!(frame.composite()[(80, 40)].0, [255; 4]);
        let mut doc = doc;
        doc.layers[1].name = "Gradient".into();
        let a = design.apply(&doc, [0; 3], Action::Gradient).unwrap();
        let b = design.apply(&a, [255; 3], Action::Gradient).unwrap();
        assert_eq!(b.layers.len(), 3);
        assert_eq!(a.composite()[(0, 0)].0, [0, 0, 0, 255]);
        assert_eq!(b.composite()[(0, 0)].0, [255; 4]);
    }

    #[test]
    fn collage_ignores_empty_and_hidden_and_fits_ink() {
        let mut doc = Doc::new(100, 50);
        for rgb in [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]] {
            doc.stroke([50, 25], [50, 25], 1, rgb, false);
            doc.add();
        }
        doc.layers[3].visible = false;
        let mut design = Design {
            gap: 2,
            ..Default::default()
        };
        let result = design.apply(&doc, [0; 3], Action::Collage).unwrap();
        assert_eq!(result.layers.len(), doc.layers.len());
        let all = result.composite();
        assert_eq!(all[(25, 25)].0, [255, 0, 0, 255]);
        assert_eq!(all[(75, 25)].0, [0, 255, 0, 255]);
        assert_eq!(all[(50, 25)].0, [255; 4]);
        assert_eq!(doc.composite()[(50, 25)].0, [0, 255, 0, 255]);
    }
}
