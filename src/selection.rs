use crate::engine::{Doc, Layer, fits};
use image::{RgbaImage, imageops};
use std::sync::Arc;

impl Doc {
    pub fn extract(&self, [x, y, w, h]: [u32; 4]) -> RgbaImage {
        imageops::crop_imm(&*self.layers[self.active].pixels, x, y, w, h).to_image()
    }

    pub fn clear(&mut self, [x, y, w, h]: [u32; 4]) {
        let [width, height] = self.size();
        let layer = &mut self.layers[self.active];
        if !layer.visible || x >= width || y >= height {
            return;
        }
        let pixels = Arc::make_mut(&mut layer.pixels);
        let len = (w.min(width - x) * 4) as usize;
        for row in y..y + h.min(height - y) {
            let start = ((row * width + x) * 4) as usize;
            pixels.as_flat_samples_mut().samples[start..start + len].fill(0);
        }
    }

    pub fn place(&mut self, pixels: RgbaImage, name: String) -> bool {
        let [w, h] = self.size();
        let (sw, sh) = pixels.dimensions();
        if !fits(w, h, self.layers.len() + 1) || !fits(sw, sh, 1) {
            return false;
        }
        let mut layer = Layer {
            blend: Default::default(),
            name,
            pixels: pixels.into(),
            visible: true,
            opacity: 255,
        };
        if sw > w || sh > h {
            let scale = (w as f64 / sw as f64).min(h as f64 / sh as f64);
            let scaled = |n: u32| ((n as f64 * scale).round() as u32).max(1);
            let mut source = Doc {
                layers: vec![layer],
                active: 0,
            };
            source.resize(scaled(sw), scaled(sh));
            layer = source.layers.remove(0);
        }
        let (pw, ph) = layer.pixels.dimensions();
        if (pw, ph) != (w, h) {
            let mut canvas = RgbaImage::new(w, h);
            imageops::replace(
                &mut canvas,
                &*layer.pixels,
                i64::from((w - pw) / 2),
                i64::from((h - ph) / 2),
            );
            layer.pixels = canvas.into();
        }
        self.active += 1;
        self.layers.insert(self.active, layer);
        true
    }

    pub fn shift(&mut self, source: &RgbaImage, [dx, dy]: [i32; 2]) {
        let [w, h] = self.size();
        let layer = &mut self.layers[self.active];
        if !layer.visible || source.dimensions() != (w, h) {
            return;
        }
        let mut canvas = RgbaImage::new(w, h);
        imageops::replace(&mut canvas, source, dx.into(), dy.into());
        layer.pixels = canvas.into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    const INK: Rgba<u8> = Rgba([255, 32, 0, 170]);

    #[test]
    fn cut_place_and_move() {
        let mut doc = Doc::new(5, 3);
        doc.fill([0, 0], INK.0);
        let rect = [0, 1, 1, 1];
        let cut = doc.extract(rect);
        doc.clear(rect);
        assert_eq!(doc.layers[1].pixels[(0, 1)][3], 0);
        assert_eq!(doc.layers[1].pixels[(0, 0)], INK);
        assert!(doc.place(cut, "Cut".into()));
        assert_eq!(doc.active, 2);
        let src = doc.layers[2].pixels.clone();
        assert_eq!(src[(2, 1)], INK);
        assert_eq!(src[(1, 1)][3], 0);
        doc.shift(&src, [-2, 1]);
        assert_eq!(doc.layers[2].pixels[(0, 2)], INK);
        doc.shift(&src, [i32::MIN, i32::MAX]);
        assert_eq!(*doc.layers[2].pixels, RgbaImage::new(5, 3));
    }

    #[test]
    fn place_scales_to_fit_and_respects_capacity() {
        let mut doc = Doc::new(4, 4);
        let wide = RgbaImage::from_pixel(10, 5, INK);
        doc.active = 0;
        assert!(doc.place(wide.clone(), "Wide".into()));
        assert_eq!(doc.active, 1);
        assert_eq!(doc.layers[1].pixels[(0, 1)], INK);
        assert_eq!(doc.layers[1].pixels[(3, 2)], INK);
        assert_eq!(doc.layers[1].pixels[(0, 0)][3], 0);
        doc.layers.resize(32, doc.layers[0].clone());
        assert!(!doc.place(wide, "Too many".into()));
        assert_eq!(doc.active, 1);
    }
}
