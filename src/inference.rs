use image::RgbaImage;

const SIDE: usize = 320;
const AREA: usize = SIDE * SIDE;

#[derive(Clone, Copy)]
struct Tap {
    a: usize,
    b: usize,
    t: f64,
}

impl Tap {
    fn at(index: usize, from: usize, to: usize) -> Self {
        let position =
            ((index as f64 + 0.5) * from as f64 / to as f64 - 0.5).clamp(0., (from - 1) as f64);
        let a = position as usize;
        Self {
            a,
            b: (a + 1).min(from - 1),
            t: position - a as f64,
        }
    }

    #[inline]
    fn mix(self, a: impl Into<f64>, b: impl Into<f64>) -> f64 {
        a.into() * (1. - self.t) + b.into() * self.t
    }
}

fn resample(
    src: &RgbaImage,
    [left, top, w, h]: [usize; 4],
    [cols, rows]: [usize; 2],
    mut emit: impl FnMut(usize, [f64; 4]),
) {
    let pixels = src.as_raw().as_chunks::<4>().0;
    let row = |j| {
        let start = (top + j) * src.width() as usize + left;
        &pixels[start..start + w]
    };
    let xs: Vec<_> = (0..cols).map(|x| Tap::at(x, w, cols)).collect();
    for j in 0..rows {
        let y = Tap::at(j, h, rows);
        let (a, b) = (row(y.a), row(y.b));
        for (i, x) in xs.iter().enumerate() {
            emit(
                j * cols + i,
                [0, 1, 2, 3]
                    .map(|c| y.mix(x.mix(a[x.a][c], a[x.b][c]), x.mix(b[x.a][c], b[x.b][c]))),
            );
        }
    }
}

pub(crate) fn cutout(src: &RgbaImage) -> Vec<f32> {
    let mut input = vec![0.; AREA * 3];
    let rect = [0, 0, src.width() as usize, src.height() as usize];
    resample(src, rect, [SIDE, SIDE], |i, p| {
        let alpha = p[3] / 255.;
        for c in 0..3 {
            let white = alpha * (p[c] / 255.) + 1. - alpha;
            input[c * AREA + i] =
                ((white - [0.485, 0.456, 0.406][c]) / [0.229, 0.224, 0.225][c]) as f32;
        }
    });
    input
}

pub(crate) fn apply_cutout(src: &RgbaImage, mask: &[f32]) -> Result<RgbaImage, &'static str> {
    if mask.len() != AREA || !mask.iter().all(|v| v.is_finite()) {
        return Err("Invalid cutout mask.");
    }
    let low = f64::from(mask.iter().copied().fold(1., f32::min));
    let range = f64::from(mask.iter().copied().fold(0., f32::max)) - low;
    if range <= 0.1 {
        return Err("No distinct subject found.");
    }
    let (w, h) = (src.width() as usize, src.height() as usize);
    let xs: Vec<_> = (0..w).map(|i| Tap::at(i, SIDE, w)).collect();
    let mut lines = [vec![0.; w], vec![0.; w]];
    let mut last = [None; 2];
    let mut output = src.clone();
    let mut retained = 0u8;
    for (j, row) in output.as_mut().chunks_exact_mut(w * 4).enumerate() {
        let y = Tap::at(j, SIDE, h);
        for k in [y.a, y.b] {
            if last[k % 2] != Some(k) {
                let line = &mask[k * SIDE..(k + 1) * SIDE];
                for (dst, x) in lines[k % 2].iter_mut().zip(&xs) {
                    *dst = x.mix(line[x.a], line[x.b]);
                }
                last[k % 2] = Some(k);
            }
        }
        let samples = lines[y.a % 2].iter().zip(&lines[y.b % 2]);
        for (pixel, (&a, &b)) in row.chunks_exact_mut(4).zip(samples) {
            let alpha = ((y.mix(a, b) - low) / range - 0.035) / 0.93;
            if alpha < 1. {
                let a = f64::from(pixel[3]) * alpha;
                pixel[3] = if a < 0.5 { 0 } else { (a + 0.5) as u8 };
            }
            retained |= pixel[3];
        }
    }
    if retained == 0 {
        return Err("No visible subject found.");
    }
    Ok(output)
}

struct Patch {
    context: [usize; 4],
    size: [usize; 2],
    selection: [usize; 4],
}

impl Patch {
    fn new(src: &RgbaImage, rect: [u32; 4]) -> Result<Self, &'static str> {
        let [x, y, w, h] = rect.map(|v| v as usize);
        let (width, height) = (src.width() as usize, src.height() as usize);
        if w == 0 || h == 0 || w > width.saturating_sub(x) || h > height.saturating_sub(y) {
            return Err("Select an object with some space around it.");
        }
        let side = 384.max(w.max(h) * 2);
        let (cw, ch) = (width.min(side), height.min(side));
        let left = x.saturating_sub((cw - w) / 2).min(width - cw);
        let top = y.saturating_sub((ch - h) / 2).min(height - ch);
        let scale = 1_f64.min(1024. / cw.max(ch) as f64);
        let size = [cw, ch].map(|v| ((v as f64 * scale).round() as usize).max(1));
        Ok(Self {
            context: [left, top, cw, ch],
            size,
            selection: [x - left, y - top, w, h],
        })
    }
}

pub(crate) fn heal(src: &RgbaImage, rect: [u32; 4]) -> Result<(Vec<u8>, [u32; 2]), &'static str> {
    let patch = Patch::new(src, rect)?;
    let [left, top, cw, ch] = patch.context;
    let [cols, rows] = patch.size;
    let [x, y, w, h] = patch.selection;
    let (x0, x1) = (x * cols / cw, ((x + w) * cols).div_ceil(cw));
    let (y0, y1) = (y * rows / ch, ((y + h) * rows).div_ceil(ch));
    let area = rows * cols;
    if (x1 - x0) * (y1 - y0) == area {
        return Err("Leave more context outside the selection.");
    }
    let mut input = vec![255; area * 4];
    for j in y0..y1 {
        let start = 3 * area + j * cols;
        input[start + x0..start + x1].fill(0);
    }
    if patch.size == [cw, ch] {
        for j in 0..ch {
            let start = (top + j) * src.width() as usize + left;
            let line = &src.as_raw().as_chunks::<4>().0[start..start + cw];
            for (i, p) in line.iter().enumerate() {
                for c in 0..3 {
                    input[c * area + j * cols + i] = p[c];
                }
            }
        }
    } else {
        resample(src, patch.context, patch.size, |i, p| {
            for c in 0..3 {
                input[c * area + i] = p[c].round() as u8;
            }
        });
    }
    Ok((input, patch.size.map(|v| v as u32)))
}

pub(crate) fn apply_heal(
    src: &RgbaImage,
    rect: [u32; 4],
    rgb: &[u8],
) -> Result<RgbaImage, &'static str> {
    let patch = Patch::new(src, rect)?;
    let [left, top, cw, ch] = patch.context;
    let [cols, rows] = patch.size;
    let [x, y, w, h] = patch.selection;
    let area = cols * rows;
    if rgb.len() != 3 * area {
        return Err("Invalid repair result.");
    }
    let mut output = src.clone();
    let pixels = output.as_mut().as_chunks_mut::<4>().0;
    let xs: Vec<_> = (x..x + w).map(|i| Tap::at(i, cols, cw)).collect();
    for j in y..y + h {
        let start = (top + j) * src.width() as usize + left + x;
        let line = &mut pixels[start..start + w];
        if [cw, ch] == patch.size {
            for (i, p) in line.iter_mut().enumerate() {
                for c in 0..3 {
                    p[c] = rgb[c * area + j * cols + x + i];
                }
            }
        } else {
            let v = Tap::at(j, rows, ch);
            for (c, plane) in rgb.chunks_exact(area).enumerate() {
                let a = &plane[v.a * cols..(v.a + 1) * cols];
                let b = &plane[v.b * cols..(v.b + 1) * cols];
                for (p, u) in line.iter_mut().zip(&xs) {
                    p[c] = v.mix(u.mix(a[u.a], a[u.b]), u.mix(b[u.a], b[u.b])).round() as u8;
                }
            }
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn cutout_input_composites_transparency_over_white() {
        let mut src = RgbaImage::from_pixel(2, 1, Rgba([23, 54, 87, 0]));
        src[(1, 0)] = Rgba([0, 128, 255, 255]);
        let values = cutout(&src);
        assert_eq!(values.len(), AREA * 3);
        assert_eq!(values[0], ((1.0_f64 - 0.485) / 0.229) as f32);
        assert_eq!(values[SIDE - 1], (-0.485_f64 / 0.229) as f32);
        assert_eq!(
            values[2 * AREA - 1],
            ((128.0_f64 / 255. - 0.456) / 0.224) as f32
        );
        assert_eq!(values[3 * AREA - 1], ((1.0_f64 - 0.406) / 0.225) as f32);
    }

    #[test]
    fn cutout_interpolates_alpha_and_rejects_bad_masks() {
        let src = RgbaImage::from_pixel(3, 641, Rgba([5, 6, 7, 200]));
        let mut mask = vec![0.; AREA];
        assert!(apply_cutout(&src, &mask).is_err());
        mask[AREA / 2..].fill(1.);
        let out = apply_cutout(&src, &mask).unwrap();
        assert_eq!(out[(0, 0)].0, [5, 6, 7, 0]);
        assert_eq!(out[(1, 320)].0, [5, 6, 7, 100]);
        assert_eq!(out[(2, 640)].0, [5, 6, 7, 200]);
        assert_eq!(src[(0, 0)].0, [5, 6, 7, 200]);
        assert!(apply_cutout(&RgbaImage::new(1, 2), &mask).is_err());
        assert!(apply_cutout(&src, &mask[1..]).is_err());
        mask[2] = f32::NAN;
        assert!(apply_cutout(&src, &mask).is_err());
    }

    #[test]
    fn heal_packs_planes_and_preserves_unselected_pixels() {
        let src = RgbaImage::from_fn(3, 2, |x, y| Rgba([x as u8, y as u8, 4, 7]));
        let rect = [2, 0, 1, 2];
        let (input, size) = heal(&src, rect).unwrap();
        assert_eq!(size, [3, 2]);
        assert_eq!(
            input,
            [
                0, 1, 2, 0, 1, 2, 0, 0, 0, 1, 1, 1, 4, 4, 4, 4, 4, 4, 255, 255, 0, 255, 255, 0
            ]
        );
        let out = apply_heal(&src, rect, &[55; 18]).unwrap();
        assert_eq!(out[(2, 1)].0, [55, 55, 55, 7]);
        assert_eq!(out[(1, 0)], src[(1, 0)]);
        assert!(apply_heal(&src, rect, &[0; 19]).is_err());
        for invalid in [
            [0, 0, 3, 2],
            [0, 0, 0, 1],
            [1, 0, u32::MAX, 1],
            [3, 1, 1, 1],
        ] {
            assert!(heal(&src, invalid).is_err());
        }
    }

    #[test]
    fn heal_bounds_context_and_projects_mask_at_the_edge() {
        let src = RgbaImage::from_pixel(4096, 17, Rgba([3, 7, 8, 9]));
        let rect = [3072, 1, 1024, 15];
        let (input, [cols, rows]) = heal(&src, rect).unwrap();
        assert_eq!([cols, rows], [1024, 9]);
        let area = (cols * rows) as usize;
        assert_eq!(input[3 * area + 511], 255);
        assert_eq!(input[3 * area + 512], 0);
        assert_eq!(input[4 * area - 1], 0);
        let out = apply_heal(&src, rect, &vec![67; 3 * area]).unwrap();
        assert_eq!(out[(4095, 15)].0, [67, 67, 67, 9]);
        assert_eq!(out[(3071, 15)], src[(3071, 15)]);
        assert_eq!(out[(4095, 16)], src[(4095, 16)]);
    }
}
