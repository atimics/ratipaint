use image::{Rgba, RgbaImage, imageops};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    SoftLight,
    HardLight,
    Darken,
    Lighten,
    Difference,
    Exclusion,
    Add,
    Subtract,
}

impl Blend {
    pub const MODES: [(Self, &'static str); 12] = [
        (Self::Normal, "Normal"),
        (Self::Multiply, "Multiply"),
        (Self::Screen, "Screen"),
        (Self::Overlay, "Overlay"),
        (Self::SoftLight, "Soft light"),
        (Self::HardLight, "Hard light"),
        (Self::Darken, "Darken"),
        (Self::Lighten, "Lighten"),
        (Self::Difference, "Difference"),
        (Self::Exclusion, "Exclusion"),
        (Self::Add, "Add"),
        (Self::Subtract, "Subtract"),
    ];

    fn channel(self, b: f32, s: f32) -> f32 {
        let hard = |a: f32, c: f32| {
            if c <= 0.5 {
                2. * a * c
            } else {
                1. - 2. * (1. - a) * (1. - c)
            }
        };
        match self {
            Self::Normal => s,
            Self::Multiply => b * s,
            Self::Screen => b + s - b * s,
            Self::Overlay => hard(s, b),
            Self::HardLight => hard(b, s),
            Self::SoftLight if s <= 0.5 => b - (1. - 2. * s) * b * (1. - b),
            Self::SoftLight => {
                let d = if b <= 0.25 {
                    ((16. * b - 12.) * b + 4.) * b
                } else {
                    b.sqrt()
                };
                b + (2. * s - 1.) * (d - b)
            }
            Self::Darken => b.min(s),
            Self::Lighten => b.max(s),
            Self::Difference => (b - s).abs(),
            Self::Exclusion => b + s - 2. * b * s,
            Self::Add => (b + s).min(1.),
            Self::Subtract => (b - s).max(0.),
        }
    }

    fn composite(self, dst: &mut Rgba<u8>, src: [u8; 4], opacity: u32) {
        if src[3] == 0 {
            return;
        }
        let alpha = u32::from(src[3]) * opacity;
        if self == Self::Normal || dst[3] == 0 {
            over(dst, src, (alpha + 127) / 255);
            return;
        }
        let a = alpha as f32 / 65025.;
        let b = f32::from(dst[3]) / 255.;
        let overlap = a * b;
        let out = a + b - overlap;
        for c in 0..3 {
            let back = f32::from(dst[c]);
            let front = f32::from(src[c]);
            let mixed = self.channel(back / 255., front / 255.) * 255.;
            dst[c] = (((b - overlap) * back + (a - overlap) * front + overlap * mixed) / out)
                .round() as u8;
        }
        dst[3] = (out * 255.).round() as u8;
    }
}

#[derive(Clone)]
pub struct Layer {
    pub blend: Blend,
    pub name: String,
    pub visible: bool,
    pub opacity: u8,
    pub pixels: Arc<RgbaImage>,
}

#[derive(Clone)]
pub struct Doc {
    pub layers: Vec<Layer>,
    pub active: usize,
}

pub fn fits(w: u32, h: u32, count: usize) -> bool {
    (1..=8192).contains(&w)
        && (1..=8192).contains(&h)
        && (1..=32).contains(&count)
        && w as usize * h as usize * count <= 64 * 1024 * 1024
}

fn over(dst: &mut Rgba<u8>, src: [u8; 4], alpha: u32) {
    if alpha == 0 {
        return;
    }
    if alpha == 255 || dst[3] == 0 {
        *dst = Rgba([src[0], src[1], src[2], alpha as u8]);
        return;
    }
    let back = u32::from(dst[3]) * (255 - alpha);
    let front = alpha * 255;
    let total = front + back;
    for i in 0..3 {
        let mixed = back * u32::from(dst[i]) + front * u32::from(src[i]);
        dst[i] = ((mixed + total / 2) / total) as u8;
    }
    dst[3] = ((total + 127) / 255) as u8;
}

fn flatten(layers: &[Layer], [x, y, w, h]: [u32; 4]) -> RgbaImage {
    let (width, height) = layers[0].pixels.dimensions();
    let w = w.min(width.saturating_sub(x));
    let h = h.min(height.saturating_sub(y));
    if w == 0 || h == 0 {
        return RgbaImage::new(0, 0);
    }
    let mut bytes = Vec::with_capacity((w * h * 4) as usize);
    composite_rows(layers, [x, y, w, h], |row| {
        bytes.extend_from_slice(row.as_flattened())
    });
    RgbaImage::from_raw(w, h, bytes).unwrap()
}

pub(crate) fn composite_rows(
    layers: &[Layer],
    [x, y, w, h]: [u32; 4],
    mut emit: impl FnMut(&[[u8; 4]]),
) {
    let width = layers[0].pixels.width();
    let shown: Vec<_> = layers
        .iter()
        .filter(|l| l.visible && l.opacity > 0)
        .collect();
    let mut scratch = vec![[0u8; 4]; w as usize];
    for line in y..y + h {
        let start = ((line * width + x) * 4) as usize;
        let end = start + w as usize * 4;
        let mut remaining = &shown[..];
        if let Some((base, rest)) = shown.split_first()
            && base.opacity == 255
        {
            let row = base.pixels.as_raw()[start..end].as_chunks::<4>().0;
            if rest.is_empty() {
                emit(row);
                continue;
            }
            scratch.copy_from_slice(row);
            remaining = rest;
        } else {
            scratch.fill([0; 4]);
        }
        for layer in remaining {
            let opacity = u32::from(layer.opacity);
            let row = layer.pixels.as_raw()[start..end].as_chunks::<4>().0;
            for (dst, src) in scratch.iter_mut().zip(row) {
                if src[3] != 0 {
                    let mut pixel = Rgba(*dst);
                    layer.blend.composite(&mut pixel, *src, opacity);
                    *dst = pixel.0;
                }
            }
        }
        emit(&scratch);
    }
}

impl Doc {
    pub fn new(w: u32, h: u32) -> Self {
        assert!(fits(w, h, 2));
        let mut doc = Self {
            layers: vec![Layer {
                blend: Blend::Normal,
                name: "Background".into(),
                visible: true,
                opacity: 255,
                pixels: Arc::new(RgbaImage::from_pixel(w, h, Rgba([255; 4]))),
            }],
            active: 0,
        };
        doc.add();
        doc
    }

    pub fn size(&self) -> [u32; 2] {
        self.layers[0].pixels.dimensions().into()
    }

    pub fn composite(&self) -> RgbaImage {
        let [w, h] = self.size();
        self.composite_region([0, 0, w, h])
    }

    pub fn composite_region(&self, rect: [u32; 4]) -> RgbaImage {
        flatten(&self.layers, rect)
    }

    fn insert(&mut self, pixels: Arc<RgbaImage>, opacity: u8, visible: bool, blend: Blend) {
        let name = (1..)
            .map(|n| format!("Layer {n}"))
            .find(|s| self.layers.iter().all(|l| l.name != *s))
            .unwrap();
        self.active += 1;
        self.layers.insert(
            self.active,
            Layer {
                blend,
                name,
                visible,
                opacity,
                pixels,
            },
        );
    }

    pub fn add(&mut self) {
        let [w, h] = self.size();
        if fits(w, h, self.layers.len() + 1) {
            self.insert(Arc::new(RgbaImage::new(w, h)), 255, true, Blend::Normal);
        }
    }

    pub fn duplicate(&mut self) {
        let [w, h] = self.size();
        if fits(w, h, self.layers.len() + 1) {
            let l = &self.layers[self.active];
            self.insert(l.pixels.clone(), l.opacity, l.visible, l.blend);
        }
    }

    pub fn remove(&mut self) {
        if self.layers.len() > 1 {
            self.layers.remove(self.active);
            self.active = self.active.min(self.layers.len() - 1);
        }
    }

    pub fn move_layer(&mut self, up: bool) {
        let next = if up {
            self.active + 1
        } else {
            self.active.saturating_sub(1)
        };
        if next < self.layers.len() {
            self.layers.swap(self.active, next);
            self.active = next;
        }
    }

    pub fn can_merge_down(&self) -> bool {
        let i = self.active;
        i > 0
            && self.layers[i - 1..=i]
                .iter()
                .all(|l| l.visible && (i == 1 || l.blend == Blend::Normal))
    }

    pub fn merge_down(&mut self) {
        let i = self.active;
        if !self.can_merge_down() {
            return;
        }
        let [w, h] = self.size();
        let pixels = flatten(&self.layers[i - 1..=i], [0, 0, w, h]);
        self.layers.remove(i);
        self.active -= 1;
        let base = &mut self.layers[self.active];
        base.pixels = Arc::new(pixels);
        base.opacity = 255;
        base.blend = Blend::Normal;
    }

    pub fn stroke(
        &mut self,
        from: [i32; 2],
        to: [i32; 2],
        diameter: u32,
        color: [u8; 4],
        erase: bool,
    ) {
        let [w, h] = self.size();
        let layer = &mut self.layers[self.active];
        if !layer.visible || diameter == 0 || color[3] == 0 {
            return;
        }
        let [x0, y0] = from.map(f64::from);
        let [x1, y1] = to.map(f64::from);
        let radius = (f64::from(diameter) + 1.) / 2.;
        let top = (y0.min(y1) - radius).ceil() as u32;
        let bottom = ((y0.max(y1) + radius).floor() as u32).min(h - 1);
        let (dx, dy) = (x1 - x0, y1 - y0);
        let length_sq = (dx * dx + dy * dy).max(1.);
        let slope = if dy == 0. { 0. } else { dx / dy };
        let reach = radius * (1. + slope * slope).sqrt();
        let pixels = Arc::make_mut(&mut layer.pixels);
        for y in top..=bottom {
            let py = f64::from(y) - y0;
            let center = x0 + slope * py;
            let (mut l, mut r) = (x0.min(x1) - radius, x0.max(x1) + radius);
            if dy != 0. {
                l = l.max(center - reach);
                r = r.min(center + reach);
            }
            for x in l.ceil() as u32..=(r.floor() as u32).min(w - 1) {
                let px = f64::from(x) - x0;
                let t = ((px * dx + py * dy) / length_sq).clamp(0., 1.);
                let distance = ((px - t * dx).powi(2) + (py - t * dy).powi(2)).sqrt();
                let alpha =
                    ((radius - distance).clamp(0., 1.) * f64::from(color[3])).round() as u32;
                let dst = &mut pixels[(x, y)];
                if erase {
                    dst[3] = ((u32::from(dst[3]) * (255 - alpha) + 127) / 255) as u8;
                } else {
                    over(dst, color, alpha);
                }
            }
        }
    }

    pub fn fill(&mut self, [x, y]: [i32; 2], color: [u8; 4]) {
        let [w, h] = self.size();
        let layer = &mut self.layers[self.active];
        let (x, y) = (x as u32, y as u32);
        if !layer.visible || x >= w || y >= h {
            return;
        }
        let old = layer.pixels[(x, y)];
        let new = Rgba(color);
        let matches = |p: Rgba<u8>| p == old || (old[3] == 0 && p[3] == 0);
        if matches(new) {
            return;
        }
        let pixels = Arc::make_mut(&mut layer.pixels);
        let mut todo = vec![(x, y)];
        while let Some((mut x, y)) = todo.pop() {
            if !matches(pixels[(x, y)]) {
                continue;
            }
            while x > 0 && matches(pixels[(x - 1, y)]) {
                x -= 1;
            }
            let mut above = false;
            let mut below = false;
            while x < w && matches(pixels[(x, y)]) {
                pixels[(x, y)] = new;
                for (ny, seen) in [(y.wrapping_sub(1), &mut above), (y + 1, &mut below)] {
                    let hit = ny < h && matches(pixels[(x, ny)]);
                    if hit && !*seen {
                        todo.push((x, ny));
                    }
                    *seen = hit;
                }
                x += 1;
            }
        }
    }

    fn transform(&mut self, operation: impl Fn(&RgbaImage) -> RgbaImage) {
        for layer in &mut self.layers {
            layer.pixels = Arc::new(operation(&layer.pixels));
        }
    }

    pub fn crop(&mut self, [x, y, w, h]: [u32; 4]) {
        let [width, height] = self.size();
        if fits(w, h, self.layers.len())
            && x.saturating_add(w) <= width
            && y.saturating_add(h) <= height
        {
            self.transform(|p| imageops::crop_imm(p, x, y, w, h).to_image());
        }
    }

    pub fn rotate(&mut self) {
        self.transform(imageops::rotate90);
    }
    pub fn flip(&mut self) {
        self.transform(imageops::flip_horizontal);
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        if !fits(w, h, self.layers.len()) {
            return;
        }
        let [width, height] = self.size();
        let vertical_first = w > width;
        for vertical in [vertical_first, !vertical_first] {
            let (old, new) = if vertical { (height, h) } else { (width, w) };
            if old != new {
                self.transform(|p| resample(p, old, new, vertical));
            }
        }
    }

    pub fn grayscale(&mut self) {
        let layer = &mut self.layers[self.active];
        if layer.visible {
            for p in Arc::make_mut(&mut layer.pixels).pixels_mut() {
                let [r, g, b, _] = p.0.map(u32::from);
                p.0[..3].fill(((54 * r + 183 * g + 19 * b + 128) >> 8) as u8);
            }
        }
    }

    pub fn invert(&mut self) {
        let layer = &mut self.layers[self.active];
        if layer.visible {
            imageops::invert(Arc::make_mut(&mut layer.pixels));
        }
    }
}

fn resample(src: &RgbaImage, old: u32, new: u32, vertical: bool) -> RgbaImage {
    let (w, h) = if vertical {
        (src.width(), new)
    } else {
        (new, src.height())
    };
    let step = 2 * new;
    let radius = old.max(new);
    RgbaImage::from_fn(w, h, |x, y| {
        let center = (2 * if vertical { y } else { x } + 1) * old;
        let left = center.saturating_sub(radius);
        let right = (center + radius).min(step * old);
        let mut channels = [0u32; 3];
        let mut alpha = 0;
        for i in left / step..right.div_ceil(step) {
            let weight = right.min((i + 1) * step) - left.max(i * step);
            let p = src[if vertical { (x, i) } else { (i, y) }];
            let a = u32::from(p[3]) * weight;
            alpha += a;
            for c in 0..3 {
                channels[c] += a * u32::from(p[c]);
            }
        }
        if alpha == 0 {
            return Rgba([0; 4]);
        }
        let [r, g, b] = channels.map(|c| ((c + alpha / 2) / alpha) as u8);
        let total = right - left;
        Rgba([r, g, b, ((alpha + total / 2) / total) as u8])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    #[test]
    fn transparent_blends_use_only_the_overlap() {
        let mut doc = Doc::new(2, 2);
        doc.active = 0;
        doc.fill([0, 0], [255, 0, 0, 128]);
        doc.active = 1;
        doc.fill([0, 0], [0, 0, 255, 255]);
        doc.layers[1].opacity = 128;
        doc.layers[1].blend = Blend::Multiply;
        let result = doc.composite();
        assert_eq!(result[(0, 0)].0, [85, 0, 85, 192]);
        assert_eq!(doc.composite_region([1, 1, 1, 1])[(0, 0)], result[(0, 0)]);
        doc.layers[0].visible = false;
        assert_eq!(doc.composite()[(0, 0)].0, [0, 0, 255, 128]);
        doc.layers[0].visible = true;
        doc.duplicate();
        assert_eq!(doc.layers[2].blend, Blend::Multiply);
        assert!(!doc.can_merge_down());
        doc.merge_down();
        assert_eq!(doc.layers.len(), 3);
        doc.remove();
        assert!(doc.can_merge_down());
        doc.merge_down();
        assert_eq!(doc.composite(), result);
        assert_eq!(doc.layers[0].blend, Blend::Normal);
    }

    #[test]
    fn blend_channels_and_ids() {
        let expected = [204, 51, 217, 102, 102, 179, 64, 204, 140, 166, 255, 0];
        for (id, ((mode, _), v)) in Blend::MODES.into_iter().zip(expected).enumerate() {
            assert_eq!(mode as usize, id);
            let mut dest = Rgba([64, 64, 64, 255]);
            mode.composite(&mut dest, [204, 204, 204, 255], 255);
            assert_eq!(dest.0, [v, v, v, 255], "{mode:?}");
        }
    }

    #[test]
    fn region_matches_composite_crop() {
        let mut doc = Doc::new(17, 12);
        doc.stroke([0, 0], [16, 11], 3, BLUE, false);
        doc.layers[1].opacity = 145;
        for opacity in [255, 128, 0] {
            doc.layers[0].opacity = opacity;
            let all = doc.composite();
            let expected = imageops::crop_imm(&all, 3, 2, 8, 5).to_image();
            assert_eq!(doc.composite_region([3, 2, 8, 5]), expected);
        }
        assert_eq!(doc.composite_region([16, 11, 5, 6]).dimensions(), (1, 1));
    }

    #[test]
    fn combine_opacities_before_merging() {
        let mut doc = Doc::new(1, 1);
        doc.layers[0].opacity = 128;
        doc.layers[1].opacity = 128;
        doc.fill([0, 0], [255, 0, 0, 128]);
        let before = doc.composite();
        assert_eq!(before[(0, 0)].0, [255, 153, 153, 160]);
        doc.merge_down();
        assert_eq!(doc.layers.len(), 1);
        assert_eq!(doc.active, 0);
        assert_eq!(doc.composite(), before);
        doc.remove();
        assert_eq!(doc.layers.len(), 1);
    }

    #[test]
    fn layer_order_visibility_and_snapshot_isolation() {
        let mut doc = Doc::new(2, 3);
        doc.fill([0, 0], RED);
        doc.duplicate();
        let snapshot = doc.clone();
        assert!(Arc::ptr_eq(&doc.layers[1].pixels, &doc.layers[2].pixels));
        doc.fill([0, 0], BLUE);
        assert_eq!(doc.composite()[(0, 0)].0, BLUE);
        assert_eq!(snapshot.composite()[(0, 0)].0, RED);
        doc.move_layer(false);
        assert_eq!(doc.composite()[(0, 0)].0, RED);
        doc.layers[2].visible = false;
        assert_eq!(doc.composite()[(0, 0)].0, BLUE);
        doc.move_layer(true);
        doc.merge_down();
        assert_eq!(doc.layers.len(), 3);
    }

    #[test]
    fn stroke_clips_fill_stops_and_eraser_reconnects() {
        let mut doc = Doc::new(7, 5);
        doc.layers[0].visible = false;
        doc.stroke([2, -10], [2, 9], 1, RED, false);
        doc.fill([0, 3], BLUE);
        let result = doc.composite();
        for y in 0..5 {
            assert_eq!(result[(1, y)].0, BLUE);
            assert_eq!(result[(2, y)].0, RED);
            assert_eq!(result[(3, y)][3], 0);
        }
        doc.stroke([2, 2], [2, 2], 1, RED, true);
        doc.fill([6, 4], BLUE);
        assert_eq!(doc.composite()[(2, 2)].0, BLUE);
    }

    #[test]
    fn preserve_alpha_and_avoid_color_fringe_on_resize() {
        let mut doc = Doc::new(2, 1);
        doc.stroke([1, 0], [1, 0], 1, RED, false);
        doc.rotate();
        doc.resize(3, 1);
        assert_eq!(doc.size(), [3, 1]);
        for p in doc.layers[1].pixels.pixels() {
            assert_eq!(p.0, [255, 0, 0, 128]);
        }
        doc.grayscale();
        doc.invert();
        assert_eq!(doc.layers[1].pixels[(0, 0)].0, [201, 201, 201, 128]);
        assert_eq!(doc.layers[0].pixels[(0, 0)].0, [255; 4]);
    }

    #[test]
    fn bounds_and_shared_transforms() {
        assert!(!fits(0, 1, 1));
        assert!(!fits(8192, 8192, 2));
        assert!(!fits(1, 1, 33));
        assert!(fits(8192, 8192, 1));
        let mut doc = Doc::new(5, 3);
        doc.crop([u32::MAX, 0, 2, 1]);
        doc.fill([-1, 0], RED);
        doc.resize(0, 5);
        assert_eq!(doc.size(), [5, 3]);
        doc.stroke([1, 1], [1, 1], 1, RED, false);
        doc.flip();
        doc.crop([3, 1, 1, 2]);
        assert_eq!(doc.size(), [1, 2]);
        assert_eq!(doc.composite()[(0, 0)].0, RED);
        assert_eq!(doc.composite()[(0, 1)].0, [255; 4]);
    }
}
