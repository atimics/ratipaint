use super::*;

pub(crate) struct Canvas {
    texture: TextureHandle,
    window: Window,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Window {
    start: [u32; 2],
    end: [u32; 2],
    stride: u32,
}

impl Window {
    fn visible(
        size: [u32; 2],
        area: Rect,
        canvas: Rect,
        dpi: f32,
        limit: u32,
        old: Option<Self>,
    ) -> Self {
        let zoom = canvas.width() / size[0] as f32;
        let clip = canvas.intersect(area);
        let low = ((clip.min - canvas.min) / zoom).floor();
        let high = ((clip.max - canvas.min) / zoom).ceil();
        let low = [low.x as u32, low.y as u32];
        let high = [high.x as u32, high.y as u32];
        let mut stride = 1;
        while stride < 8192 && zoom * dpi * (stride as f32) <= 0.5 {
            stride *= 2;
        }
        if let Some(last) = old
            && last.stride * 2 == stride
            && zoom * dpi * last.stride as f32 > 0.44
        {
            stride = last.stride;
        }
        let (start, end, total) = loop {
            let total = size.map(|n| n.div_ceil(stride));
            let start = [0, 1].map(|i| (low[i] / stride).min(total[i] - 1));
            let end = [0, 1].map(|i| high[i].div_ceil(stride).clamp(start[i] + 1, total[i]));
            if (0..2).all(|i| end[i] - start[i] <= limit) {
                break (start, end, total);
            }
            stride *= 2;
        };
        let span = |i: usize| end[i] - start[i];
        if let Some(last) = old
            && last.stride == stride
            && (0..2).all(|i| {
                last.start[i] <= start[i]
                    && last.end[i] >= end[i]
                    && last.end[i] - last.start[i] <= limit
                    && last.end[i] - last.start[i] <= span(i) * 3 + 256
            })
        {
            return last;
        }
        let pad = |i: usize| (span(i) / 5).max(1).min((limit - span(i)) / 2);
        Self {
            start: [0, 1].map(|i| start[i].saturating_sub(pad(i))),
            end: [0, 1].map(|i| (end[i] + pad(i)).min(total[i])),
            stride,
        }
    }

    fn bitmap(self, doc: &Doc) -> ColorImage {
        let start = self.start.map(|x| x * self.stride);
        let size = doc.size();
        let [x, y] = start;
        let [w, h] = [0, 1].map(|i| (self.end[i] * self.stride).min(size[i]) - start[i]);
        let shape = [0, 1].map(|i| (self.end[i] - self.start[i]) as usize);
        let mut pixels = Vec::with_capacity(shape[0] * shape[1]);
        if self.stride == 1 {
            engine::composite_rows(&doc.layers, [x, y, w, h], |row| {
                pixels.extend(
                    row.iter()
                        .map(|&[r, g, b, a]| Color32::from_rgba_unmultiplied(r, g, b, a)),
                );
            });
        } else {
            let mut sums = vec![[0u64; 4]; shape[0]];
            let mut line = 0u32;
            let step = self.stride as usize;
            engine::composite_rows(&doc.layers, [x, y, w, h], |row| {
                for (dst, block) in sums.iter_mut().zip(row.chunks(step)) {
                    for p in block {
                        let [r, g, b, a] = p.map(u64::from);
                        dst[0] += r * a;
                        dst[1] += g * a;
                        dst[2] += b * a;
                        dst[3] += a;
                    }
                }
                line += 1;
                if line.is_multiple_of(self.stride) || line == h {
                    let height = (line - 1) % self.stride + 1;
                    for (i, sum) in sums.iter_mut().enumerate() {
                        let [r, g, b, a] = std::mem::take(sum);
                        let count = u64::from(height * self.stride.min(w - i as u32 * self.stride));
                        if a == 0 {
                            pixels.push(Color32::TRANSPARENT);
                            continue;
                        }
                        let [r, g, b] = [r, g, b].map(|v| ((v + a / 2) / a) as u8);
                        pixels.push(Color32::from_rgba_unmultiplied(
                            r,
                            g,
                            b,
                            ((a + count / 2) / count) as u8,
                        ));
                    }
                }
            });
        }
        ColorImage {
            size: shape,
            pixels,
        }
    }

    fn dirty(self, from: [i32; 2], to: [i32; 2], diameter: u32) -> Option<Self> {
        let margin = diameter as i32 / 2 + 1;
        let mut patch = self;
        for i in 0..2 {
            let lo = from[i].min(to[i]).saturating_sub(margin).max(0) as u32;
            let hi = from[i].max(to[i]).saturating_add(margin + 1).max(0) as u32;
            patch.start[i] = self.start[i].max(lo / self.stride);
            patch.end[i] = self.end[i].min(hi.div_ceil(self.stride));
            if patch.start[i] >= patch.end[i] {
                return None;
            }
        }
        Some(patch)
    }
}

impl Canvas {
    pub(crate) fn id(&self) -> TextureId {
        self.texture.id()
    }

    pub(crate) fn stroke(&mut self, doc: &Doc, from: [i32; 2], to: [i32; 2], diameter: u32) {
        if let Some(patch) = self.window.dirty(from, to, diameter) {
            let offset = [0, 1].map(|i| (patch.start[i] - self.window.start[i]) as usize);
            self.texture
                .set_partial(offset, patch.bitmap(doc), SAMPLING);
        }
    }
}

pub(crate) fn draw(
    ui: &Ui,
    cache: &mut Option<Canvas>,
    area: Rect,
    rect: Rect,
    doc: &Doc,
    preview: impl FnOnce() -> Option<Doc>,
) {
    if !area.intersect(rect).is_positive() {
        return;
    }
    let size = doc.size();
    let window = Window::visible(
        size,
        area,
        rect,
        ui.ctx().pixels_per_point(),
        ui.input(|i| i.max_texture_side as u32).max(1),
        cache.as_ref().map(|c| c.window),
    );
    if cache.as_ref().is_none_or(|c| c.window != window) {
        let bitmap = window.bitmap(preview().as_ref().unwrap_or(doc));
        *cache = Some(Canvas {
            window,
            texture: ui.ctx().load_texture("canvas", bitmap, SAMPLING),
        });
    }
    let point = |at: [u32; 2]| {
        rect.min
            + rect.size()
                * vec2(at[0] as f32 / size[0] as f32, at[1] as f32 / size[1] as f32)
                * window.stride as f32
    };
    let dest = Rect::from_min_max(point(window.start), point(window.end));
    ui.painter_at(area.intersect(rect)).image(
        cache.as_ref().unwrap().id(),
        dest,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn native_pixels_match_all_blend_modes() {
        let mut doc = Doc::new(23, 11);
        doc.layers[0].opacity = 184;
        doc.stroke([0, 0], [23, 11], 5, [180, 42, 135, 196], false);
        for (mode, _) in engine::Blend::MODES {
            doc.layers[1].blend = mode;
            let window = Window {
                start: [3, 2],
                end: [15, 9],
                stride: 1,
            };
            let actual = window.bitmap(&doc);
            let expected = doc.composite_region([3, 2, 12, 7]);
            assert_eq!(
                actual,
                ColorImage::from_rgba_unmultiplied([12, 7], &expected)
            );
        }
    }

    #[test]
    fn thumbnail_ignores_clear_rgb_and_counts_partial_blocks() {
        let mut doc = Doc::new(3, 3);
        doc.layers[0].visible = false;
        let image = Arc::make_mut(&mut doc.layers[1].pixels);
        image[(0, 0)] = Rgba([255, 0, 0, 255]);
        image[(0, 1)] = Rgba([0, 255, 255, 0]);
        image[(2, 2)] = Rgba([14, 32, 90, 150]);
        let win = Window {
            start: [0, 0],
            end: [2, 2],
            stride: 2,
        };
        let bitmap = win.bitmap(&doc);
        assert_eq!(
            bitmap.pixels[0],
            Color32::from_rgba_unmultiplied(255, 0, 0, 64)
        );
        assert_eq!(bitmap.pixels[1], Color32::TRANSPARENT);
        assert_eq!(
            bitmap.pixels[3],
            Color32::from_rgba_unmultiplied(14, 32, 90, 150)
        );
    }

    #[test]
    fn pan_reuses_padding_and_zoom_restores_detail() {
        let size = [6000, 4000];
        let view = Rect::from_min_size(Pos2::ZERO, vec2(750., 500.));
        let fit = Window::visible(size, view, view, 1., 8192, None);
        assert_eq!(fit.stride, 8);
        assert_eq!(fit.end, [750, 500]);
        let retina = Window::visible(size, view, view, 2., 8192, Some(fit));
        assert_eq!(retina.stride, 4);
        let canvas = Rect::from_center_size(view.center(), vec2(6000., 4000.));
        let zoomed = Window::visible(size, view, canvas, 1., 8192, Some(retina));
        assert_eq!(zoomed.stride, 1);
        assert!(zoomed.end[0] - zoomed.start[0] <= 1050);
        let pan = canvas.translate(vec2(30., 30.));
        assert_eq!(
            zoomed,
            Window::visible(size, view, pan, 1., 8192, Some(zoomed))
        );
        let limited = Window::visible(size, view, view, 3., 512, None);
        assert!(limited.end.into_iter().all(|n| n <= 512));
    }

    #[test]
    fn reduced_stroke_updates_only_changed_texels() {
        let doc = Doc::new(127, 119);
        for stride in [1, 2, 4, 8] {
            let window = Window {
                start: [2, 1],
                end: [127u32.div_ceil(stride), 119u32.div_ceil(stride)],
                stride,
            };
            let mut before = window.bitmap(&doc);
            let mut painted = doc.clone();
            let (from, to) = ([25, 31], [135, 127]);
            painted.stroke(from, to, 7, [255, 0, 0, 170], false);
            let patch = window.dirty(from, to, 7).unwrap();
            let data = patch.bitmap(&painted);
            let [x, y] = [0, 1].map(|i| (patch.start[i] - window.start[i]) as usize);
            for (i, row) in data.pixels.chunks(data.size[0]).enumerate() {
                let start = (y + i) * before.size[0] + x;
                before.pixels[start..start + row.len()].copy_from_slice(row);
            }
            assert_eq!(before, window.bitmap(&painted));
            assert!(window.dirty([-30, -10], [-3, -4], 1).is_none());
        }
    }
}
