use crate::engine::{Blend, Doc, Layer, fits};
use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits, RgbaImage,
    codecs::{jpeg::JpegEncoder, webp::WebPEncoder},
};
use std::{
    io::{BufRead, Cursor, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::Arc,
};

#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter},
    time::{SystemTime, UNIX_EPOCH},
};

type FileResult<T> = Result<T, Box<dyn std::error::Error>>;
const MAGIC: &[u8; 8] = b"RPAINT\0\x01";

const BLENDS: &[u8; 8] = b"RPAINT\0\x02";

fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load(path: &Path) -> Result<Doc, String> {
    load_limited(path, u32::MAX)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_limited(path: &Path, limit: u32) -> Result<Doc, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let info = file.metadata().map_err(|e| e.to_string())?;
    if !info.is_file() {
        return Err("Choose an image file".into());
    }
    read_file(path, BufReader::new(file), info.len(), limit).map_err(|e| e.to_string())
}

#[cfg(any(test, target_arch = "wasm32"))]
pub fn decode(name: &Path, bytes: &[u8]) -> Result<Doc, String> {
    decode_limited(name, bytes, u32::MAX)
}

#[cfg(any(test, target_arch = "wasm32"))]
pub fn decode_limited(name: &Path, bytes: &[u8], limit: u32) -> Result<Doc, String> {
    read_file(name, Cursor::new(bytes), bytes.len() as u64, limit).map_err(|e| e.to_string())
}

fn read_file(path: &Path, reader: impl BufRead + Seek, len: u64, limit: u32) -> FileResult<Doc> {
    if len > 384 << 20 {
        return Err("Choose an image file under 384 MB".into());
    }
    if extension(path) == "rpaint" {
        return read_project(reader, limit);
    }
    let mut input = ImageReader::new(reader).with_guessed_format()?;
    if !matches!(
        input.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    ) {
        return Err("Open a PNG, JPEG, WebP or .rpaint project".into());
    }
    input.limits(limits(8192, 8192));
    let mut decoder = input.into_decoder()?;
    let (w, h) = decoder.dimensions();
    if !fits(w, h, 1) || w * h > limit {
        return Err("Image is too large".into());
    }
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(Doc {
        active: 0,
        layers: vec![Layer {
            blend: Blend::Normal,
            visible: true,
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            opacity: 255,
            pixels: image.into_rgba8().into(),
        }],
    })
}

fn limits(w: u32, h: u32) -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits
}

fn bytes<const N: usize>(input: &mut impl Read) -> std::io::Result<[u8; N]> {
    let mut buf = [0; N];
    input.read_exact(&mut buf)?;
    Ok(buf)
}

fn decode_layer(data: &[u8], w: u32, h: u32) -> FileResult<RgbaImage> {
    if !data.ends_with(b"\0\0\0\0IEND\xae\x42\x60\x82") {
        return Err("Incomplete layer".into());
    }
    let mut png = ImageReader::with_format(Cursor::new(data), ImageFormat::Png);
    png.limits(limits(w, h));
    let decoder = png.into_decoder()?;
    if decoder.dimensions() != (w, h) || decoder.color_type() != image::ColorType::Rgba8 {
        return Err("Invalid layer image".into());
    }
    let mut pixels = RgbaImage::new(w, h);
    decoder.read_image(&mut pixels)?;
    Ok(pixels)
}

fn read_project(mut input: impl BufRead, limit: u32) -> FileResult<Doc> {
    let has_modes = match &bytes(&mut input)? {
        MAGIC => false,
        BLENDS => true,
        _ => return Err("Invalid or unsupported RatiPaint project".into()),
    };
    let w = u32::from_le_bytes(bytes(&mut input)?);
    let h = u32::from_le_bytes(bytes(&mut input)?);
    let [count, active] = bytes(&mut input)?.map(usize::from);
    if active >= count || !fits(w, h, count) || w * h * count as u32 > limit {
        return Err("Invalid project size or layer count".into());
    }
    let mut layers = Vec::with_capacity(count);
    for _ in 0..count {
        let [visible, opacity] = bytes(&mut input)?;
        let blend = if has_modes {
            let [code] = bytes(&mut input)?;
            Blend::MODES
                .get(usize::from(code))
                .ok_or("Unsupported layer blend mode")?
                .0
        } else {
            Blend::Normal
        };
        let mut name = vec![0; u16::from_le_bytes(bytes(&mut input)?) as usize];
        input.read_exact(&mut name)?;
        let len = u32::from_le_bytes(bytes(&mut input)?);
        if visible > 1 || len > 5 * w * h + 65536 {
            return Err("Invalid layer header".into());
        }
        let pixels = if let Some(data) = input.fill_buf()?.get(..len as usize) {
            let pixels = decode_layer(data, w, h)?;
            input.consume(len as usize);
            pixels
        } else {
            let mut data = Vec::new();
            (&mut input).take(u64::from(len)).read_to_end(&mut data)?;
            if data.len() != len as usize {
                return Err("Incomplete layer".into());
            }
            decode_layer(&data, w, h)?
        };
        layers.push(Layer {
            blend,
            name: String::from_utf8(name)?,
            visible: visible == 1,
            opacity,
            pixels: pixels.into(),
        });
    }
    if input.read(&mut [0])? != 0 {
        return Err("Unexpected data after layers".into());
    }
    Ok(Doc { layers, active })
}

fn write_project(doc: &Doc, out: &mut (impl Write + Seek)) -> FileResult<()> {
    let [w, h] = doc.size();
    let has_modes = doc.layers.iter().any(|l| l.blend != Blend::Normal);
    out.write_all(if has_modes { BLENDS } else { MAGIC })?;
    out.write_all(&w.to_le_bytes())?;
    out.write_all(&h.to_le_bytes())?;
    out.write_all(&[doc.layers.len() as u8, doc.active as u8])?;
    for layer in &doc.layers {
        if layer.pixels.dimensions() != (w, h) {
            return Err("Layer size differs from canvas".into());
        }
        out.write_all(&[u8::from(layer.visible), layer.opacity])?;
        if has_modes {
            out.write_all(&[layer.blend as u8])?;
        }
        out.write_all(&u16::try_from(layer.name.len())?.to_le_bytes())?;
        out.write_all(layer.name.as_bytes())?;
        let offset = out.stream_position()?;
        out.write_all(&[0; 4])?;
        write_png(out, [w, h], Some(&layer.pixels), doc)?;
        let end = out.stream_position()?;
        let len = u32::try_from(end - offset - 4)?;
        out.seek(SeekFrom::Start(offset))?;
        out.write_all(&len.to_le_bytes())?;
        out.seek(SeekFrom::Start(end))?;
    }
    Ok(())
}

impl Doc {
    fn single_layer(&self) -> Option<&Arc<RgbaImage>> {
        let mut visible = self.layers.iter().filter(|l| l.visible && l.opacity > 0);
        let layer = visible.next()?;
        (layer.opacity == 255 && visible.next().is_none()).then_some(&layer.pixels)
    }

    pub fn flat_pixels(&self) -> Arc<RgbaImage> {
        self.single_layer()
            .cloned()
            .unwrap_or_else(|| self.composite().into())
    }

    pub fn into_pixels(self) -> RgbaImage {
        let pixels = self.flat_pixels();
        drop(self);
        Arc::unwrap_or_clone(pixels)
    }
}

fn write_png(
    out: &mut impl Write,
    [w, h]: [u32; 2],
    pixels: Option<&RgbaImage>,
    doc: &Doc,
) -> FileResult<()> {
    let mut png = png::Encoder::new(out, w, h);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.set_deflate_compression(png::DeflateCompression::Level(1));
    let mut encoder = png.write_header()?;
    let mut stream = encoder.stream_writer_with_size(64 * 1024)?;
    if let Some(image) = pixels {
        stream.write_all(image)?;
    } else {
        for y in (0..h).step_by(32) {
            stream.write_all(&doc.composite_region([0, y, w, 32.min(h - y)]))?;
        }
    }
    stream.finish()?;
    encoder.finish()?;
    Ok(())
}

pub(super) fn write_image(
    doc: &Doc,
    ext: &str,
    quality: u8,
    out: &mut impl Write,
) -> FileResult<()> {
    let [w, h] = doc.size();
    match ext {
        "png" => write_png(out, [w, h], doc.single_layer().map(AsRef::as_ref), doc)?,
        "webp" => WebPEncoder::new_lossless(out).write_image(
            &doc.flat_pixels(),
            w,
            h,
            image::ExtendedColorType::Rgba8,
        )?,
        "jpg" | "jpeg" => {
            let mut pixels = doc.flat_pixels();
            if pixels.pixels().any(|p| p[3] != 255) {
                for pixel in Arc::make_mut(&mut pixels).pixels_mut() {
                    let a = u16::from(pixel[3]);
                    for c in &mut pixel.0[..3] {
                        *c = (255 - ((255 - u16::from(*c)) * a + 127) / 255) as u8;
                    }
                    pixel[3] = 255;
                }
            }
            JpegEncoder::new_with_quality(out, quality).encode_image(&*pixels)?;
        }
        _ => return Err("Save as .rpaint, .png, .jpg or .jpeg".into()),
    }
    Ok(())
}

fn encode(doc: &Doc, ext: &str, quality: u8, out: &mut (impl Write + Seek)) -> FileResult<()> {
    if doc.active >= doc.layers.len() {
        return Err("No active layer".into());
    }
    let [w, h] = doc.size();
    if !fits(w, h, doc.layers.len()) {
        return Err("Project is too large".into());
    }
    if ext == "rpaint" {
        write_project(doc, out)
    } else {
        write_image(doc, ext, quality, out)
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub fn encode_bytes(doc: &Doc, ext: &str) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    encode(doc, &ext.to_ascii_lowercase(), 94, &mut out).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn save(doc: &Doc, path: &Path) -> Result<(), String> {
    atomic(path, |writer| encode(doc, &extension(path), 94, writer))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn save_zip(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if extension(path) != "zip" {
        return Err("Use .zip".into());
    }
    atomic(path, |writer| Ok(writer.write_all(bytes)?))
}

#[cfg(not(target_arch = "wasm32"))]
fn atomic(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> FileResult<()>,
) -> Result<(), String> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = path.with_file_name(format!(".ratipaint-{}-{nonce}.tmp", std::process::id()));
    let mut options = File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    let replace = || -> FileResult<()> {
        let mut writer = BufWriter::new(file);
        write(&mut writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        fs::rename(&tmp, path)?;
        Ok(())
    };
    replace().map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn example() -> Doc {
        let layer = Layer {
            blend: Blend::Normal,
            name: "Ink 水".into(),
            visible: true,
            opacity: 255,
            pixels: RgbaImage::from_pixel(8, 6, Rgba([12, 34, 56, 0])).into(),
        };
        let mut top = layer.clone();
        top.opacity = 72;
        top.visible = false;
        top.pixels = RgbaImage::from_pixel(8, 6, Rgba([255, 171, 4, 221])).into();
        Doc {
            active: 1,
            layers: vec![layer, top],
        }
    }

    #[test]
    fn project_versions_blends_and_flat_export() {
        let path = Path::new("ink.rpaint");
        let mut doc = Doc::new(4, 4);
        let old = encode_bytes(&doc, "rpaint").unwrap();
        assert!(old.starts_with(MAGIC));
        assert_eq!(decode(path, &old).unwrap().layers[1].blend, Blend::Normal);
        doc.fill([1, 1], [221, 81, 33, 255]);
        doc.layers[1].blend = Blend::Difference;
        doc.layers[1].name = "Orange".into();
        let mut data = encode_bytes(&doc, "rpaint").unwrap();
        assert!(data.starts_with(BLENDS));
        let next = decode(path, &data).unwrap();
        assert_eq!(next.layers[1].blend, Blend::Difference);
        assert_eq!(next.layers[1].name, "Orange");
        assert_eq!(next.composite(), doc.composite());
        let flat = decode(Path::new("flat.png"), &encode_bytes(&next, "png").unwrap()).unwrap();
        assert_eq!(flat.composite()[(1, 1)].0, [34, 174, 222, 255]);
        data[20] = 255;
        assert!(decode(path, &data).is_err());
    }

    #[test]
    fn flat_exports_share_visible_pixels_and_keep_all_rows() {
        let mut doc = example();
        assert!(Arc::ptr_eq(&doc.flat_pixels(), &doc.layers[0].pixels));
        doc.layers[0].opacity = 127;
        assert!(!Arc::ptr_eq(&doc.flat_pixels(), &doc.layers[0].pixels));
        let mut doc = Doc::new(75, 73);
        doc.layers[1].blend = Blend::Multiply;
        doc.layers[1].opacity = 121;
        doc.stroke([1, 1], [73, 72], 13, [75, 52, 100, 246], false);
        for ext in ["png", "rpaint", "webp"] {
            let bytes = encode_bytes(&doc, ext).unwrap();
            let output = decode(Path::new(&format!("test.{ext}")), &bytes).unwrap();
            assert_eq!(doc.composite(), output.composite());
        }
    }

    #[test]
    fn in_memory_formats() {
        let doc = example();
        for ext in ["rpaint", "PNG", "jpg"] {
            let name = format!("ink.{ext}");
            let path = Path::new(&name);
            let bytes = encode_bytes(&doc, ext).unwrap();
            assert!(decode_limited(path, &bytes, 47).is_err());
            let loaded = decode(path, &bytes).unwrap();
            assert_eq!(loaded.size(), doc.size());
            match ext {
                "rpaint" => {
                    assert_eq!(loaded.active, doc.active);
                    assert_eq!(loaded.layers[1].pixels, doc.layers[1].pixels);
                    assert!(!loaded.layers[1].visible);
                    assert!(decode(path, &bytes[..bytes.len() - 1]).is_err());
                }
                "PNG" => assert_eq!(loaded.composite(), doc.composite()),
                _ => assert!(loaded.composite()[(0, 0)].0.iter().all(|&c| c >= 253)),
            }
        }
        assert!(encode_bytes(&doc, "txt").is_err());
        assert!(decode(Path::new("bad.png"), b"bad").is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn path(ext: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("ratipaint-test-{}.{ext}", std::process::id()))
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn layered_roundtrip_and_failed_replace() {
        let file = path("RPAINT");
        let mut doc = example();
        save(&doc, &file).unwrap();
        let loaded = load(&file).unwrap();
        assert_eq!(loaded.active, 1);
        assert_eq!(loaded.layers.len(), 2);
        for (a, b) in loaded.layers.iter().zip(&doc.layers) {
            assert_eq!(
                (&a.name, a.visible, a.opacity, &a.pixels),
                (&b.name, b.visible, b.opacity, &b.pixels)
            );
        }
        let data = fs::read(&file).unwrap();
        assert_eq!(data, encode_bytes(&doc, "rpaint").unwrap());
        doc.layers[1].name = "x".repeat(65536);
        assert!(save(&doc, &file).is_err());
        assert_eq!(fs::read(&file).unwrap(), data);
        assert!(read_project(&data[..data.len() - 1], u32::MAX).is_err());
        fs::remove_file(file).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn rotates_jpeg_from_exif() {
        use image::ImageEncoder;
        let file = path("rotated.jpg");
        let mut encoder = JpegEncoder::new(File::create(&file).unwrap());
        let rotate_90 = vec![
            73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        encoder.set_exif_metadata(rotate_90).unwrap();
        encoder.encode_image(&example().composite()).unwrap();
        drop(encoder);
        let loaded = load(&file).unwrap();
        fs::remove_file(file).unwrap();
        assert_eq!(loaded.size(), [6, 8]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn flat_formats() {
        let doc = example();
        for ext in ["png", "JPEG", "webp"] {
            let file = path(ext);
            if ext == "webp" {
                doc.composite().save(&file).unwrap();
            } else {
                save(&doc, &file).unwrap();
            }
            let loaded = load(&file).unwrap();
            fs::remove_file(file).unwrap();
            assert_eq!(loaded.size(), [8, 6]);
            let pixel = loaded.layers[0].pixels[(0, 0)];
            if ext == "JPEG" {
                assert!(pixel.0.iter().all(|&c| c >= 253));
            } else {
                assert_eq!(pixel[3], 0);
            }
        }
    }
}
