use super::*;
use image::{RgbaImage, imageops};
use std::{
    io::{Cursor, Write},
    path::Path,
};
use zip::{ZipWriter, write::SimpleFileOptions};

#[cfg(target_arch = "wasm32")]
type Source = web_sys::File;
#[cfg(not(target_arch = "wasm32"))]
type Source = PathBuf;

pub(super) const PRESETS: [(&str, [u32; 2]); 6] = [
    ("Original", [0, 0]),
    ("Square", [1080, 1080]),
    ("Portrait", [1080, 1350]),
    ("Story", [1080, 1920]),
    ("Wide", [1920, 1080]),
    ("Custom", [0, 0]),
];
const LIMIT: u32 = 16 * 1024 * 1024;

struct Options {
    sizes: [bool; 6],
    custom: [u32; 2],
    crop: bool,
    ext: &'static str,
    quality: u8,
    enhance: bool,
    cutout: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            sizes: [true, false, false, false, false, false],
            custom: [1200, 900],
            crop: false,
            ext: "png",
            quality: 90,
            enhance: false,
            cutout: false,
        }
    }
}

#[derive(Default)]
pub(super) struct Batch {
    options: Options,
    job: Option<Job>,
    ready: Option<Vec<u8>>,
}

const ZIP_LIMIT: usize = 96 << 20;
struct Entry<'a, W> {
    writer: &'a mut W,
    used: &'a mut usize,
}

impl<W: Write> Write for Entry<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > ZIP_LIMIT.saturating_sub(*self.used) {
            return Err(std::io::Error::other(
                "ZIP exceeds 96 MB. Choose fewer images or sizes.",
            ));
        }
        let n = self.writer.write(bytes)?;
        *self.used += n;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}

struct Job {
    ctx: Context,
    inputs: std::vec::IntoIter<Source>,
    current: Option<(String, Doc)>,
    preset: usize,
    count: usize,
    unchanged: usize,
    bytes: usize,
    zip: ZipWriter<Cursor<Vec<u8>>>,
    #[cfg(target_arch = "wasm32")]
    reading: Option<web::Inbox>,
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .take(48)
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn frame(mut doc: Doc, [w, h]: [u32; 2], crop: bool) -> Doc {
    let [sw, sh] = doc.size();
    if (w, h) == (sw, sh) {
        return doc;
    }
    if crop {
        let scale = (sw as f64 / w as f64).min(sh as f64 / h as f64);
        let [cw, ch] = [w, h].map(|n| ((n as f64 * scale).round() as u32).max(1));
        doc.crop([(sw - cw) / 2, (sh - ch) / 2, cw, ch]);
        doc.resize(w, h);
    } else {
        let scale = (w as f64 / sw as f64).min(h as f64 / sh as f64);
        let [pw, ph] = [sw, sh].map(|n| ((n as f64 * scale).round() as u32).max(1));
        doc.resize(pw, ph);
        if (pw, ph) != (w, h) {
            let mut canvas = RgbaImage::new(w, h);
            imageops::replace(
                &mut canvas,
                &*doc.layers[0].pixels,
                ((w - pw) / 2).into(),
                ((h - ph) / 2).into(),
            );
            doc.layers[0].pixels = canvas.into();
        }
    }
    doc
}

impl Job {
    fn new(ctx: &Context, inputs: Vec<Source>) -> Self {
        ctx.request_repaint();
        Self {
            ctx: ctx.clone(),
            inputs: inputs.into_iter(),
            current: None,
            preset: 0,
            count: 0,
            unchanged: 0,
            bytes: 0,
            zip: ZipWriter::new(Cursor::new(Vec::new())),
            #[cfg(target_arch = "wasm32")]
            reading: None,
        }
    }

    fn prepare(&mut self, name: &Path, doc: &Doc, options: &Options) -> Result<(), String> {
        let [w, h] = doc.size();
        if w * h > LIMIT {
            return Err("Batch inputs must be under 16 megapixels".into());
        }
        let layer = engine::Layer {
            blend: Default::default(),
            name: String::new(),
            pixels: doc.flat_pixels(),
            visible: true,
            opacity: 255,
        };
        let mut flat = Doc {
            active: 0,
            layers: vec![layer],
        };
        if options.cutout && !flat.cutout(32) {
            self.unchanged += 1;
        }
        if options.enhance {
            flat.enhance();
        }
        self.current = Some((stem(name), flat));
        self.preset = 0;
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn next_image(&mut self, options: &Options) -> Result<bool, String> {
        let Some(path) = self.inputs.next() else {
            return Ok(true);
        };
        if path.metadata().map_err(|e| e.to_string())?.len() > 32 << 20 {
            return Err("Choose files under 32 MB".into());
        }
        self.prepare(&path, &files::load_limited(&path, LIMIT)?, options)?;
        self.ctx.request_repaint();
        Ok(false)
    }

    #[cfg(target_arch = "wasm32")]
    fn next_image(&mut self, options: &Options) -> Result<bool, String> {
        if let Some(inbox) = &self.reading {
            if let Some(incoming) = inbox.take() {
                self.reading = None;
                let (name, bytes, _) = incoming?;
                self.prepare(
                    &name,
                    &files::decode_limited(&name, &bytes, LIMIT)?,
                    options,
                )?;
                self.ctx.request_repaint();
            }
        } else if let Some(file) = self.inputs.next() {
            if file.size() > (32u32 << 20) as f64 {
                return Err("Choose files under 32 MB".into());
            }
            let inbox = web::Inbox::default();
            web::read(file, false, inbox.clone(), self.ctx.clone());
            self.reading = Some(inbox);
        } else {
            return Ok(true);
        }
        Ok(false)
    }

    fn step(&mut self, options: &Options) -> Result<bool, String> {
        let Some((name, source)) = &self.current else {
            return self.next_image(options);
        };
        self.ctx.request_repaint();
        let Some(i) = (self.preset..PRESETS.len()).find(|i| options.sizes[*i]) else {
            self.current = None;
            return Ok(false);
        };
        self.preset = i + 1;
        let [w, h] = match i {
            0 => source.size(),
            5 => options.custom,
            _ => PRESETS[i].1,
        };
        if !engine::fits(w, h, 1) || w * h > LIMIT {
            return Err("Use up to 16 megapixels per output".into());
        }
        let doc = frame(source.clone(), [w, h], options.crop);
        let ext = options.ext;
        self.bytes += 512;
        self.count += 1;
        let file = format!("{:03}-{name}-{}-{w}x{h}.{ext}", self.count, PRESETS[i].0);
        self.zip
            .start_file(
                file,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )
            .map_err(|e| e.to_string())?;
        files::write_image(
            &doc,
            ext,
            options.quality,
            &mut Entry {
                writer: &mut self.zip,
                used: &mut self.bytes,
            },
        )
        .map_err(|e| e.to_string())?;
        Ok(false)
    }
}

impl Editor {
    fn start_files(&mut self, ctx: &Context, inputs: Vec<Source>) {
        if !(1..=32).contains(&inputs.len()) {
            self.status = "Choose 1 to 32 images".into();
            return;
        }
        self.status.clear();
        self.batch.job = Some(Job::new(ctx, inputs));
    }

    pub(super) fn poll_batch(&mut self) {
        #[cfg(target_arch = "wasm32")]
        if let Some(list) = self.web.batch_files.take() {
            let files = (0..list.length().min(33))
                .filter_map(|i| list.get(i))
                .collect();
            self.start_files(&self.web.ctx.clone(), files);
        }
        let Some(mut job) = self.batch.job.take() else {
            return;
        };
        match job.step(&self.batch.options) {
            Ok(false) => self.batch.job = Some(job),
            Ok(true) => match job.zip.finish() {
                Ok(out) => {
                    self.batch.ready = Some(out.into_inner());
                    self.status = format!("ZIP ready · {} images", job.count);
                    if job.unchanged > 0 {
                        self.status
                            .push_str(&format!(" · {} backgrounds unchanged", job.unchanged));
                    }
                }
                Err(e) => self.status = e.to_string(),
            },
            Err(e) => self.status = e,
        }
    }

    pub(super) fn batch_controls(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(5., 4.);
        ui.spacing_mut().button_padding = vec2(6., 4.);
        ui.spacing_mut().interact_size.y = 23.;
        if let Some(job) = &self.batch.job {
            ui.label(format!("Packing ZIP · {} images", job.count));
            if ui.button("Cancel").clicked() {
                self.batch.job = None;
            }
            return;
        }
        if let Some(bytes) = &self.batch.ready {
            ui.label(format!(
                "ZIP ready · {:.1} MB",
                bytes.len() as f64 / 1048576.
            ));
            if ui.button("Save ZIP").clicked() {
                #[cfg(target_arch = "wasm32")]
                let result = web::download("RatiPaint.zip", "zip", bytes)
                    .map_err(|_| "Download failed".to_string());
                #[cfg(not(target_arch = "wasm32"))]
                let result = {
                    let Some(path) = FileDialog::new()
                        .set_file_name("RatiPaint.zip")
                        .add_filter("ZIP", &["zip"])
                        .save_file()
                    else {
                        return;
                    };
                    files::save_zip(&path, bytes)
                };
                match result {
                    Ok(()) => {
                        self.batch.ready = None;
                        self.status = if cfg!(target_arch = "wasm32") {
                            "Download requested"
                        } else {
                            "ZIP saved"
                        }
                        .into();
                    }
                    Err(e) => self.status = e,
                }
            }
            if ui.button("Discard ZIP").clicked() {
                self.batch.ready = None;
                self.status.clear();
            }
            return;
        }
        let options = &mut self.batch.options;
        for (i, (label, [w, h])) in PRESETS.into_iter().enumerate() {
            ui.horizontal(|ui| {
                ui.checkbox(&mut options.sizes[i], label);
                if i == 5 {
                    ui.spacing_mut().interact_size.x = 43.;
                    let before = options.custom;
                    ui.add(DragValue::new(&mut options.custom[0]).range(1..=8192));
                    ui.label("×");
                    ui.add(DragValue::new(&mut options.custom[1]).range(1..=8192));
                    if before != options.custom {
                        options.sizes[i] = true;
                    }
                } else if i > 0 {
                    ui.weak(format!("{w} × {h}"));
                }
            });
        }
        if options.sizes[1..].contains(&true) {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut options.crop, false, "Fit & pad");
                ui.selectable_value(&mut options.crop, true, "Fill & crop");
            });
        }
        ui.horizontal(|ui| {
            for (ext, title) in [("png", "PNG"), ("jpg", "JPEG"), ("webp", "WebP")] {
                ui.selectable_value(&mut options.ext, ext, title);
            }
        });
        if options.ext == "jpg" {
            ui.spacing_mut().slider_width = 86.;
            ui.add(Slider::new(&mut options.quality, 1..=100).text("Quality"));
        }
        ui.checkbox(&mut options.enhance, "Auto enhance");
        ui.checkbox(&mut options.cutout, "Remove background");
        if !options.sizes.contains(&true) {
            ui.label("Select at least one size");
            return;
        }
        if options.sizes[5] && options.custom[0] * options.custom[1] > LIMIT {
            ui.label("Use up to 16 megapixels");
            return;
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Canvas ZIP").clicked() {
                let mut job = Job::new(ui.ctx(), vec![]);
                let name = self.path.as_deref().unwrap_or(Path::new("Untitled"));
                match job.prepare(name, &self.doc, &self.batch.options) {
                    Ok(()) => {
                        self.status.clear();
                        self.batch.job = Some(job);
                    }
                    Err(e) => self.status = e,
                }
            }
            if ui.button("Files to ZIP…").clicked() {
                #[cfg(target_arch = "wasm32")]
                self.web.pick_batch();
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(paths) = Self::image_dialog().pick_files() {
                    self.start_files(ui.ctx(), paths);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fit_or_crop_preserves_source() {
        let mut doc = Doc::new(4, 2);
        doc.fill([0, 0], [255, 0, 0, 255]);
        let mut job = Job::new(&Context::default(), vec![]);
        job.prepare(Path::new("art.png"), &doc, &Options::default())
            .unwrap();
        let src = job.current.unwrap().1;
        let pad = frame(src.clone(), [4, 4], false).composite();
        assert_eq!(pad[(0, 0)][3], 0);
        assert_eq!(pad[(0, 1)].0, [255, 0, 0, 255]);
        let crop = frame(src, [4, 4], true).composite();
        assert!(crop.pixels().all(|p| p.0 == [255, 0, 0, 255]));
        assert_eq!(doc.size(), [4, 2]);
    }

    #[test]
    fn zip_entry_stops_before_limit() {
        let mut used = ZIP_LIMIT - 2;
        let mut buffer = vec![];
        let mut entry = Entry {
            writer: &mut buffer,
            used: &mut used,
        };
        entry.write_all(&[1, 2]).unwrap();
        assert!(entry.write_all(&[3]).is_err());
        assert_eq!(buffer, [1, 2]);
    }

    #[test]
    fn multi_size_zip_roundtrip() {
        use std::io::Read;
        for ext in ["png", "jpg", "webp"] {
            let mut job = Job::new(&Context::default(), vec![]);
            let options = Options {
                ext,
                custom: [3, 5],
                sizes: [true, false, false, false, false, true],
                ..Default::default()
            };
            for _ in 0..2 {
                job.prepare(Path::new("../../bad\\:name.jpg"), &Doc::new(6, 6), &options)
                    .unwrap();
                while !job.step(&options).unwrap() {}
            }
            let mut zip = zip::ZipArchive::new(job.zip.finish().unwrap()).unwrap();
            assert_eq!(zip.len(), 4);
            for i in 0..4 {
                let mut file = zip.by_index(i).unwrap();
                assert!(!file.name().contains(['/', '\\', ':']));
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).unwrap();
                let image = files::decode(Path::new(file.name()), &bytes).unwrap();
                assert_eq!(image.size(), if i % 2 == 0 { [6, 6] } else { [3, 5] });
            }
        }
    }
}
