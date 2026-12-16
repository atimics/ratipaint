use super::*;
use image::RgbaImage;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Finish {
    hue: i32,
    vibrance: i32,
    dehaze: i32,
    denoise: i32,
    vignette: i32,
}

fn rotate([r, g, b]: [f32; 3], degrees: i32) -> [f32; 3] {
    let high = r.max(g).max(b);
    let low = r.min(g).min(b);
    let chroma = high - low;
    if chroma == 0. || degrees == 0 {
        return [r, g, b];
    }
    let sector = if high == r {
        (g - b) / chroma
    } else if high == g {
        2. + (b - r) / chroma
    } else {
        4. + (r - g) / chroma
    };
    let h = (sector + degrees as f32 / 60.).rem_euclid(6.);
    let mid = low + chroma * (1. - (h % 2. - 1.).abs());
    match h as u8 {
        0 => [high, mid, low],
        1 => [mid, high, low],
        2 => [low, high, mid],
        3 => [low, mid, high],
        4 => [mid, low, high],
        _ => [high, low, mid],
    }
}

impl Finish {
    fn local(self, src: &RgbaImage, x: u32, y: u32, rect: [u32; 4]) -> [f32; 3] {
        let [r, g, b, _] = src[(x, y)].0.map(f32::from);
        let mut rgb = [r, g, b];
        if self.dehaze == 0 && self.denoise == 0 {
            return rgb;
        }
        let [left, top, w, h] = rect;
        let mut dark = r.min(g).min(b);
        let mut weight = 0.;
        let mut sum = [0.; 3];
        for j in y.saturating_sub(1).max(top)..=(y + 1).min(top + h - 1) {
            for i in x.saturating_sub(1).max(left)..=(x + 1).min(left + w - 1) {
                let [red, green, blue, a] = src[(i, j)].0.map(f32::from);
                if a == 0. {
                    continue;
                }
                dark = dark.min(red.min(green).min(blue));
                if self.denoise > 0 {
                    let distance = (red - r).abs().max((green - g).abs()).max((blue - b).abs());
                    let k = a * (1. - distance / 48.).max(0.).powi(2);
                    weight += k;
                    sum[0] += k * red;
                    sum[1] += k * green;
                    sum[2] += k * blue;
                }
            }
        }
        let veil = dark * 0.006 * self.dehaze as f32;
        for (c, s) in rgb.iter_mut().zip(sum) {
            if weight > 0. {
                *c += (s / weight - *c) * self.denoise as f32 / 100.;
            }
            *c = (*c - veil).max(0.) * 255. / (255. - veil);
        }
        rgb
    }

    fn apply(self, doc: &mut Doc, selection: Option<[u32; 4]>) -> bool {
        let [width, height] = doc.size();
        let layer = &mut doc.layers[doc.active];
        let rect = selection.unwrap_or([0, 0, width, height]);
        let [x, y, w, h] = rect;
        if self == Self::default()
            || !layer.visible
            || layer.opacity == 0
            || w == 0
            || h == 0
            || x.saturating_add(w) > width
            || y.saturating_add(h) > height
        {
            return false;
        }
        let src = layer.pixels.clone();
        let out = Arc::make_mut(&mut layer.pixels);
        let axis = |i: u32, len: u32| ((2 * i + 1) as f32 / len as f32 - 1.).powi(2);
        let mut changed = false;
        for j in y..y + h {
            let dy = axis(j - y, h);
            for i in x..x + w {
                let pixel = &mut out[(i, j)];
                if pixel[3] == 0 {
                    continue;
                }
                let rgb = rotate(self.local(&src, i, j, rect), self.hue);
                let [r, g, b] = rgb;
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let high = r.max(g).max(b);
                let vibrance = (r.min(g).min(b) / high.max(1.)) * self.vibrance as f32 / 100.;
                let radius = (dy + axis(i - x, w)) * 0.5;
                let shade = self.vignette as f32 * radius * radius * 0.009;
                for (c, v) in pixel.0[..3].iter_mut().zip(rgb) {
                    let value = v + (v - luma) * vibrance;
                    let result = (value * (1. - shade.abs()) - 255. * shade.min(0.)).round() as u8;
                    changed |= *c != result;
                    *c = result;
                }
            }
        }
        changed
    }
}

impl Editor {
    pub(super) fn finish_controls(&mut self, ui: &mut Ui) {
        ui.strong("Color & detail");
        let layer = &self.doc.layers[self.doc.active];
        if !layer.visible || layer.opacity == 0 {
            ui.label("Layer hidden");
            return;
        }
        ui.spacing_mut().slider_width = 98.;
        ui.spacing_mut().item_spacing.y = 6.;
        let f = &mut self.finish;
        ui.add(Slider::new(&mut f.hue, -180..=180).text("Hue").suffix("°"));
        ui.add(Slider::new(&mut f.vibrance, -100..=100).text("Vibrance"));
        ui.add(Slider::new(&mut f.dehaze, 0..=100).text("Dehaze"));
        ui.add(Slider::new(&mut f.denoise, 0..=100).text("Denoise"));
        ui.add(Slider::new(&mut f.vignette, -100..=100).text("Vignette"));
        if *f == Finish::default() {
            return;
        }
        ui.separator();
        ui.horizontal(|ui| {
            let selection = self.crop;
            let label = if selection.is_some() {
                "Apply to selection"
            } else {
                "Apply to layer"
            };
            if ui.button(label).clicked() {
                let mut next = self.doc.clone();
                if self.finish.apply(&mut next, selection) {
                    self.edit(|doc| *doc = next);
                    self.crop = selection;
                    self.finish = Finish::default();
                } else {
                    self.status = "No pixels changed".into();
                }
            }
            if ui.button("Reset").clicked() {
                self.finish = Finish::default();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn hue_selection_and_visibility() {
        let mut doc = Doc::new(3, 2);
        doc.fill([0, 0], [255, 0, 0, 127]);
        let before = doc.clone();
        let filter = Finish {
            hue: 120,
            ..Default::default()
        };
        assert!(filter.apply(&mut doc, Some([1, 0, 1, 2])));
        assert_eq!(doc.layers[1].pixels[(1, 1)].0, [0, 255, 0, 127]);
        assert_eq!(doc.layers[1].pixels[(0, 1)].0, [255, 0, 0, 127]);
        assert_eq!(before.layers[1].pixels[(1, 1)].0, [255, 0, 0, 127]);
        doc.layers[1].visible = false;
        assert!(!filter.apply(&mut doc, None));
    }
    #[test]
    fn noise_reduction_respects_edges_and_transparency() {
        let mut doc = Doc::new(4, 3);
        doc.fill([0, 0], [100, 100, 100, 255]);
        let src = Arc::make_mut(&mut doc.layers[1].pixels);
        src[(1, 1)] = Rgba([115, 115, 115, 120]);
        src[(2, 1)] = Rgba([255; 4]);
        src[(0, 1)] = Rgba([130, 130, 130, 0]);
        let filter = Finish {
            denoise: 100,
            ..Default::default()
        };
        assert!(filter.apply(&mut doc, None));
        let out = &doc.layers[1].pixels;
        assert!((100..105).contains(&out[(1, 1)][0]));
        assert_eq!(out[(1, 1)][3], 120);
        assert_eq!(out[(2, 1)].0, [255; 4]);
        assert_eq!(out[(0, 1)].0, [130, 130, 130, 0]);
    }
    #[test]
    fn vibrance_haze_and_vignette() {
        let mut doc = Doc::new(9, 9);
        doc.fill([0, 0], [160, 140, 120, 255]);
        let filter = Finish {
            vibrance: 100,
            ..Default::default()
        };
        assert!(filter.apply(&mut doc, None));
        let center = doc.layers[1].pixels[(4, 4)];
        assert!(center[0] > 160 && center[2] < 120);
        let filter = Finish {
            dehaze: 65,
            vignette: 90,
            ..Default::default()
        };
        assert!(filter.apply(&mut doc, None));
        let out = &doc.layers[1].pixels;
        assert!(out[(4, 4)][0] < center[0]);
        assert!(out[(0, 0)][0] < out[(4, 4)][0]);
    }
}
