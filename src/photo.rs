use crate::engine::{Doc, Layer, fits};
use image::{GrayImage, Luma, Rgba, RgbaImage, imageops::fast_blur};
use std::{collections::VecDeque, sync::Arc};

fn gray(p: Rgba<u8>) -> i32 {
    (54 * i32::from(p[0]) + 183 * i32::from(p[1]) + 19 * i32::from(p[2]) + 128) >> 8
}

fn corners(src: &RgbaImage, tolerance: u8) -> Option<[[i32; 3]; 4]> {
    let (w, h) = src.dimensions();
    let r = (w.min(h) / 20).clamp(1, 12);
    let mut samples = [[0; 3]; 4];
    let mut valid = [false; 4];
    for (i, (x, y)) in [(0, 0), (w - r, 0), (0, h - r), (w - r, h - r)]
        .into_iter()
        .enumerate()
    {
        let mut points = Vec::new();
        for j in y..y + r {
            for k in x..x + r {
                if src[(k, j)][3] > 127 {
                    points.push(src[(k, j)]);
                }
            }
        }
        if points.is_empty() {
            continue;
        }
        valid[i] = true;
        for c in 0..3 {
            points.sort_unstable_by_key(|p| p[c]);
            samples[i][c] = i32::from(points[points.len() / 2][c]);
        }
    }
    let close = |i: usize, j: usize| {
        valid[i]
            && valid[j]
            && (0..3).all(|c| {
                (samples[i][c] - samples[j][c]).abs() <= i32::from(tolerance).clamp(12, 50) * 2
            })
    };
    let group = (0..4)
        .map(|i| (0..4).filter(|&j| close(i, j)).collect::<Vec<_>>())
        .max_by_key(Vec::len)?;
    if group.len() < 2 {
        return None;
    }
    let mean = std::array::from_fn(|c| {
        group.iter().map(|&i| samples[i][c]).sum::<i32>() / group.len() as i32
    });
    for (i, sample) in samples.iter_mut().enumerate() {
        if !group.contains(&i) {
            *sample = mean;
        }
    }
    Some(samples)
}

impl Doc {
    fn subject(&self) -> Option<&RgbaImage> {
        let layer = &self.layers[self.active];
        (layer.visible && layer.opacity > 0).then_some(&layer.pixels)
    }

    pub fn cutout(&mut self, tolerance: u8) -> bool {
        let Some(src) = self.subject() else {
            return false;
        };
        let Some(bg) = corners(src, tolerance) else {
            return false;
        };
        let (w, h) = src.dimensions();
        let backdrop = |x: u32, y: u32| -> [i32; 3] {
            let lerp =
                |a: i32, b: i32, t: u32, len: u32| a + (b - a) * t as i32 / (len - 1).max(1) as i32;
            std::array::from_fn(|c| {
                lerp(
                    lerp(bg[0][c], bg[1][c], x, w),
                    lerp(bg[2][c], bg[3][c], x, w),
                    y,
                    h,
                )
            })
        };
        let limit = i32::from(tolerance).min(160);
        let feather = (limit / 2).max(4);
        let mut mask = vec![255u8; (w * h) as usize];
        let mut queue = VecDeque::new();
        for x in 0..w {
            queue.extend([x, x + (h - 1) * w]);
        }
        for y in 1..h - 1 {
            queue.extend([y * w, y * w + w - 1]);
        }
        while let Some(i) = queue.pop_front() {
            if mask[i as usize] != 255 {
                continue;
            }
            let (x, y) = (i % w, i / w);
            let p = src[(x, y)];
            let base = backdrop(x, y);
            let dist = if p[3] == 0 {
                0
            } else {
                (0..3)
                    .map(|c| (i32::from(p[c]) - base[c]).abs())
                    .max()
                    .unwrap()
            };
            let a = ((dist - limit) * 254 / feather).clamp(0, 254);
            mask[i as usize] = a as u8;
            if a != 0 {
                continue;
            }
            if x > 0 {
                queue.push_back(i - 1);
            }
            if x + 1 < w {
                queue.push_back(i + 1);
            }
            if y > 0 {
                queue.push_back(i - w);
            }
            if y + 1 < h {
                queue.push_back(i + w);
            }
        }
        let mut removed = false;
        let mut retained = false;
        for (p, &a) in src.pixels().zip(&mask) {
            if p[3] != 0 {
                removed |= a == 0;
                retained |= a >= 254;
            }
        }
        if !removed || !retained {
            return false;
        }
        let out = Arc::make_mut(&mut self.layers[self.active].pixels);
        for ((x, y, p), a) in out.enumerate_pixels_mut().zip(mask) {
            if a >= 254 || p[3] == 0 {
                continue;
            }
            p[3] = (u16::from(p[3]) * u16::from(a) / 254) as u8;
            if a > 0 {
                let base = backdrop(x, y);
                for c in 0..3 {
                    p[c] = (base[c] + (i32::from(p[c]) - base[c]) * 254 / i32::from(a).max(64))
                        .clamp(0, 255) as u8;
                }
            }
        }
        true
    }

    pub fn heal(&mut self, [x, y, w, h]: [u32; 4]) -> bool {
        let Some(src) = self.subject() else {
            return false;
        };
        let (width, height) = src.dimensions();
        if w == 0
            || h == 0
            || x.saturating_add(w) > width
            || y.saturating_add(h) > height
            || (w, h) == (width, height)
        {
            return false;
        }
        let src = self.layers[self.active].pixels.clone();
        let out = Arc::make_mut(&mut self.layers[self.active].pixels);
        let mut changed = false;
        for j in y..y + h {
            for i in x..x + w {
                let mut sum = [0f32; 3];
                let mut weight = 0.;
                let mut pair = |a: (u32, u32), b: (u32, u32), da: u32, db: u32| {
                    let first = src.get_pixel_checked(a.0, a.1).filter(|p| p[3] > 0);
                    let last = src.get_pixel_checked(b.0, b.1).filter(|p| p[3] > 0);
                    let (Some(l), Some(r)) = (first.or(last), last.or(first)) else {
                        return;
                    };
                    let edge = (gray(*l) - gray(*r)).abs() as f32;
                    let confidence = if first.is_some() && last.is_some() {
                        1. / (1. + edge / 24.)
                    } else {
                        0.35
                    };
                    for (p, d) in [(l, da), (r, db)] {
                        let k = confidence / d as f32;
                        for c in 0..3 {
                            sum[c] += k * f32::from(p[c]);
                        }
                        weight += k;
                    }
                };
                pair((x.wrapping_sub(1), j), (x + w, j), i - x + 1, x + w - i);
                pair((i, y.wrapping_sub(1)), (i, y + h), j - y + 1, y + h - j);
                let pixel = &mut out[(i, j)];
                if weight == 0. || pixel[3] == 0 {
                    continue;
                }
                let grain = [
                    (x.wrapping_sub(i - x + 1), j, true),
                    (x + w + (x + w - i - 1), j, true),
                    (i, y.wrapping_sub(j - y + 1), false),
                    (i, y + h + (y + h - j - 1), false),
                ]
                .into_iter()
                .find_map(|(u, v, horizontal)| {
                    let (a, b) = if horizontal {
                        ((u, v.wrapping_sub(1)), (u, v + 1))
                    } else {
                        ((u.wrapping_sub(1), v), (u + 1, v))
                    };
                    let p = src.get_pixel_checked(u, v)?;
                    let q = src.get_pixel_checked(a.0, a.1)?;
                    let r = src.get_pixel_checked(b.0, b.1)?;
                    if p[3].min(q[3]).min(r[3]) == 0 {
                        return None;
                    }
                    let residual = gray(*p) - (gray(*q) + gray(*r)) / 2;
                    (residual.abs() <= 36).then_some(residual as f32 * 0.45)
                })
                .unwrap_or(0.);
                for c in 0..3 {
                    let v = (sum[c] / weight + grain).round() as u8;
                    changed |= v != pixel[c];
                    pixel[c] = v;
                }
            }
        }
        changed
    }

    pub fn adjust(&mut self, light: i32, contrast: i32, saturation: i32, warmth: i32) {
        if self.subject().is_none() {
            return;
        }
        let [l, c, s, t] = [light, contrast, saturation, warmth].map(|v| v.clamp(-100, 100));
        for p in Arc::make_mut(&mut self.layers[self.active].pixels).pixels_mut() {
            if p[3] == 0 {
                continue;
            }
            let y = gray(*p);
            for (i, temp) in [t / 2, 0, -t / 2].into_iter().enumerate() {
                let v = i32::from(p[i]);
                let value = (v + (v - y) * s / 100 - 128) * (100 + c) / 100 + 128 + temp + 2 * l;
                p[i] = value.clamp(0, 255) as u8;
            }
        }
    }

    pub fn enhance(&mut self) {
        let Some(src) = self.subject() else {
            return;
        };
        let mut hist = [0usize; 256];
        for p in src.pixels().filter(|p| p[3] > 0) {
            hist[gray(*p) as usize] += 1;
        }
        let n = hist.iter().sum::<usize>();
        if n == 0 {
            return;
        }
        let percentile = |rank| {
            let mut sum = 0;
            hist.iter()
                .position(|&k| {
                    sum += k;
                    sum > rank
                })
                .unwrap() as i32
        };
        let lo = percentile(n / 100);
        let hi = percentile(n - 1 - n / 100);
        let mid = percentile(n / 2);
        let contrast = ((232 - (hi - lo)) / 2)
            .clamp(0, 38)
            .min((128 - (mid - 128).abs()) / 2);
        let light = ((128 - mid) * (100 + contrast) / 500).clamp(-16, 24);
        self.adjust(light, contrast, 12, 0);
    }

    pub fn detail(&mut self, amount: i32) {
        let Some(src) = self.subject() else {
            return;
        };
        if amount == 0 {
            return;
        }
        let amount = amount.clamp(-100, 100);
        let (w, h) = src.dimensions();
        let sigma = if amount > 0 {
            1.5
        } else {
            1. + (-amount) as f32 * 0.14
        };
        let channel = |i: usize| GrayImage::from_fn(w, h, |x, y| Luma([src[(x, y)][i]]));
        let alpha = fast_blur(&channel(3), sigma);
        let mut result = src.clone();
        for c in 0..3 {
            let weighted = GrayImage::from_fn(w, h, |x, y| {
                let p = src[(x, y)];
                Luma([((u16::from(p[c]) * u16::from(p[3]) + 127) / 255) as u8])
            });
            let smooth = fast_blur(&weighted, sigma);
            for ((p, &a), &s) in result.pixels_mut().zip(alpha.as_raw()).zip(smooth.as_raw()) {
                if p[3] == 0 || a == 0 {
                    continue;
                }
                let blurred = (i32::from(s) * 255 / i32::from(a)).min(255);
                let v = i32::from(p[c]);
                p[c] = (v + (v - blurred) * amount / 100).clamp(0, 255) as u8;
            }
        }
        self.layers[self.active].pixels = Arc::new(result);
    }
}

impl Doc {
    fn under(&mut self, name: &str, opacity: u8, render: impl FnOnce(&RgbaImage) -> RgbaImage) {
        let [w, h] = self.size();
        if !fits(w, h, self.layers.len() + 1) || opacity == 0 {
            return;
        }
        let Some(src) = self.subject() else {
            return;
        };
        let pixels = Arc::new(render(src));
        let mut index = self.active;
        while name == "Backdrop"
            && index > 0
            && matches!(self.layers[index - 1].name.as_str(), "Shadow" | "Outline")
        {
            index -= 1;
        }
        self.layers.insert(
            index,
            Layer {
                blend: Default::default(),
                name: name.into(),
                visible: true,
                opacity,
                pixels,
            },
        );
        self.active += 1;
    }

    pub fn backdrop(&mut self, [r, g, b]: [u8; 3]) {
        self.under("Backdrop", 255, |p| {
            RgbaImage::from_pixel(p.width(), p.height(), Rgba([r, g, b, 255]))
        });
    }

    pub fn shadow(&mut self, blur: u32, offset: i32, opacity: u8) {
        self.under("Shadow", opacity, |p| {
            let (w, h) = p.dimensions();
            let d = offset.clamp(-8192, 8192);
            let mask = GrayImage::from_fn(w, h, |x, y| Luma([p[(x, y)][3]]));
            let alpha = if blur == 0 {
                mask
            } else {
                fast_blur(&mask, blur.min(100) as f32)
            };
            RgbaImage::from_fn(w, h, |x, y| {
                let a = alpha
                    .get_pixel_checked((x as i32 - d) as u32, (y as i32 - d) as u32)
                    .map_or(0, |v| v[0]);
                Rgba([0, 0, 0, a])
            })
        });
    }

    pub fn outline(&mut self, width: u32, [r, g, b]: [u8; 3]) {
        if width == 0 {
            return;
        }
        self.under("Outline", 255, |p| {
            let (w, h) = p.dimensions();
            let mut distance = p
                .pixels()
                .map(|q| if q[3] > 32 { 0u8 } else { 255 })
                .collect::<Vec<_>>();
            let len = distance.len();
            let stride = w as usize;
            for _ in 0..2 {
                for i in 0..len {
                    let mut d = distance[i];
                    if i % stride != 0 {
                        d = d.min(distance[i - 1].saturating_add(3));
                    }
                    if i >= stride {
                        let j = i - stride;
                        d = d.min(distance[j].saturating_add(3));
                        if i % stride != 0 {
                            d = d.min(distance[j - 1].saturating_add(4));
                        }
                        if i % stride + 1 < stride {
                            d = d.min(distance[j + 1].saturating_add(4));
                        }
                    }
                    distance[i] = d;
                }
                distance.reverse();
            }
            RgbaImage::from_fn(w, h, |x, y| {
                let d = distance[(x + w * y) as usize];
                let a = (width.min(80) * 3 + 2).saturating_sub(u32::from(d)).min(3) * 85;
                Rgba([r, g, b, a as u8])
            })
        });
    }

    pub fn palette(&self) -> Vec<[u8; 3]> {
        let mut bins = vec![[0u64; 4]; 4096];
        let [w, h] = self.size();
        let stride = ((w * h) / 200_000).max(1) | 1;
        for y in (0..h).step_by(128) {
            let row = self.composite_region([0, y, w, 128]);
            for p in row.pixels().step_by(stride as usize) {
                let bin = usize::from(p[0] >> 4) * 256
                    + usize::from(p[1] >> 4) * 16
                    + usize::from(p[2] >> 4);
                let a = u64::from(p[3]);
                for i in 0..3 {
                    bins[bin][i] += u64::from(p[i]) * a;
                }
                bins[bin][3] += a;
            }
        }
        let mut candidates: Vec<([u8; 3], u64)> = bins
            .into_iter()
            .filter(|v| v[3] > 0)
            .map(|v| (std::array::from_fn(|i| (v[i] / v[3]) as u8), v[3]))
            .collect();
        let mut colors: Vec<[u8; 3]> = Vec::new();
        while colors.len() < 8 && !candidates.is_empty() {
            let score = |(p, n): &([u8; 3], u64)| {
                let gap = colors
                    .iter()
                    .map(|q| {
                        (0..3)
                            .map(|i| u64::from(q[i].abs_diff(p[i])).pow(2))
                            .sum::<u64>()
                    })
                    .min()
                    .unwrap_or(1);
                gap * n.isqrt()
            };
            let i = (0..candidates.len())
                .max_by_key(|&i| score(&candidates[i]))
                .unwrap();
            colors.push(candidates.swap_remove(i).0);
        }
        colors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(w: u32, h: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Doc {
        let mut doc = Doc::new(w, h);
        doc.layers[1].pixels = Arc::new(RgbaImage::from_fn(w, h, |x, y| Rgba(pixel(x, y))));
        doc
    }

    #[test]
    fn cutout_follows_gradient_and_preserves_enclosed_background() {
        let mut doc = photo(41, 41, |x, y| {
            if (10..=30).contains(&x) && (10..=30).contains(&y) && (x, y) != (20, 20) {
                [220, 25, 10, 255]
            } else {
                [180 + x as u8, 180 + y as u8, 205, 255]
            }
        });
        let before = doc.clone();
        assert!(doc.cutout(30));
        let src = doc.subject().unwrap();
        assert_eq!(src[(0, 20)][3], 0);
        assert_eq!(src[(30, 20)][3], 255);
        assert_eq!(src[(20, 20)][3], 255);
        assert_eq!(before.subject().unwrap()[(0, 20)][3], 255);
        assert!(!doc.cutout(30));
        assert!(!photo(4, 4, |_, _| [255; 4]).cutout(120));
    }

    #[test]
    fn heal_uses_surrounding_gradient_and_keeps_alpha() {
        let mut doc = photo(30, 20, |x, y| {
            let value = if (10..20).contains(&x) && (5..15).contains(&y) {
                0
            } else {
                (60 + x * 4 + y) as u8
            };
            [value, value, value, 171]
        });
        let saved = doc.clone();
        assert!(!doc.heal([0, 0, 30, 20]));
        assert!(!doc.heal([u32::MAX, 1, 4, 4]));
        assert!(doc.heal([10, 5, 10, 10]));
        let src = doc.subject().unwrap();
        assert_eq!(src[(15, 10)].0, [130, 130, 130, 171]);
        assert!(src[(18, 10)][0] > src[(11, 10)][0]);
        assert_eq!(saved.subject().unwrap()[(15, 10)][0], 0);
        assert_eq!(src[(5, 7)], saved.subject().unwrap()[(5, 7)]);
    }

    #[test]
    fn effects_stay_editable_below_subject() {
        let mut doc = photo(21, 21, |x, y| {
            if x.abs_diff(10) < 3 && y.abs_diff(10) < 3 {
                [255; 4]
            } else {
                [0; 4]
            }
        });
        let saved = doc.subject().unwrap().clone();
        doc.shadow(2, 3, 100);
        doc.outline(2, [18, 50, 100]);
        doc.backdrop([22, 34, 18]);
        assert_eq!(doc.active, 4);
        assert_eq!(doc.subject().unwrap(), &saved);
        assert_eq!(doc.layers[1].pixels[(0, 0)].0, [22, 34, 18, 255]);
        assert_eq!(doc.layers[2].opacity, 100);
        assert!(doc.layers[2].pixels[(13, 13)][3] > doc.layers[2].pixels[(9, 9)][3]);
        assert!(doc.layers[3].pixels[(6, 10)][3] > 0);
        assert_eq!(doc.layers[3].pixels[(0, 0)][3], 0);
    }

    #[test]
    fn blur_tiny_and_narrow_images() {
        for (w, h) in [(1, 1), (1, 31), (13, 1), (2, 2), (3, 7)] {
            let mut doc = photo(w, h, |_, _| [40, 30, 50, 190]);
            doc.detail(-100);
            doc.detail(100);
            doc.shadow(100, 0, 200);
            assert_eq!(doc.layers[1].pixels.dimensions(), (w, h));
        }
    }

    #[test]
    fn palette_and_adjustments_skip_hidden_pixels() {
        let mut doc = photo(16, 16, |x, _| [x as u8 * 16, 20, 80, 128]);
        assert_eq!(doc.palette().len(), 8);
        let snapshot = doc.clone();
        doc.adjust(0, 0, 0, 0);
        assert_eq!(snapshot.subject(), doc.subject());
        doc.enhance();
        assert_ne!(snapshot.subject(), doc.subject());
        doc.adjust(10, 20, 30, 40);
        doc.detail(50);
        doc.detail(-100);
        assert!(doc.subject().unwrap().pixels().all(|p| p[3] == 128));
        doc.layers[1].visible = false;
        doc.shadow(0, 0, 255);
        assert_eq!(doc.layers.len(), 2);
        assert_eq!(doc.palette(), vec![[255; 3]]);
    }
}
