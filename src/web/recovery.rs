use super::*;
use image::{RgbaImage, imageops};
use std::path::Path;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = RatiAI)]
    fn stage(project: Checkpoint, name: &str, height: u32, dirty: bool);
    #[wasm_bindgen(js_namespace = RatiAI, catch)]
    async fn recoveryHeader() -> Result<Array, JsValue>;
    #[wasm_bindgen(js_namespace = RatiAI, catch)]
    async fn recoveryPart(index: u32) -> Result<Uint8Array, JsValue>;
    #[wasm_bindgen(js_namespace = RatiAI)]
    pub(super) fn recovered();
}

#[wasm_bindgen]
pub struct Checkpoint {
    doc: Doc,
    next: u32,
    rows: u32,
}

pub(super) fn prepare(doc: &Doc, path: Option<&Path>, dirty: bool, initial: bool) {
    if !dirty && (path.is_none() || initial) {
        return;
    }
    let [w, h] = doc.size();
    let name = path.and_then(Path::to_str).unwrap_or("");
    let rows = (512 * 1024 / (w * doc.layers.len() as u32)).max(1);
    stage(
        Checkpoint {
            doc: doc.clone(),
            next: 0,
            rows,
        },
        name,
        h,
        dirty,
    );
}

#[wasm_bindgen]
impl Checkpoint {
    pub fn stripe(&mut self) -> Result<Option<Vec<u8>>, JsValue> {
        let [w, h] = self.doc.size();
        if self.next == h {
            return Ok(None);
        }
        let rows = self.rows.min(h - self.next);
        let mut part = self.doc.clone();
        if rows != h {
            for layer in &mut part.layers {
                layer.pixels = imageops::crop_imm(&*layer.pixels, 0, self.next, w, rows)
                    .to_image()
                    .into();
            }
        }
        self.next += rows;
        Ok(Some(files::encode_bytes(&part, "rpaint")?))
    }
}

pub(super) async fn restore() -> Result<Option<(Doc, Option<PathBuf>)>, JsValue> {
    let header = recoveryHeader().await?;
    if header.length() == 0 {
        return Ok(None);
    }
    let name = header.get(0).as_string().ok_or("Invalid project name")?;
    let height = header.get(1).as_f64().ok_or("Invalid height")? as u32;
    let count = header.get(2).as_f64().ok_or("Invalid part count")? as u32;
    if count == 0 || count > height || height > 8192 {
        return Err("Invalid project size".into());
    }
    let mut restored: Option<Doc> = None;
    let mut offset = 0;
    for i in 0..count {
        let bytes = recoveryPart(i).await?;
        let part =
            files::decode_limited(Path::new("Recovery.rpaint"), &bytes.to_vec(), 512 * 1024)?;
        let [w, rows] = part.size();
        if !engine::fits(w, height, part.layers.len()) || offset + rows > height {
            return Err("Invalid project size".into());
        }
        let doc = restored.get_or_insert_with(|| {
            let mut doc = part.clone();
            for layer in &mut doc.layers {
                layer.pixels = RgbaImage::new(w, height).into();
            }
            doc
        });
        if doc.active != part.active || doc.layers.len() != part.layers.len() || doc.size()[0] != w
        {
            return Err("Mismatched project layers".into());
        }
        for (out, layer) in doc.layers.iter_mut().zip(part.layers) {
            let pixels = Arc::make_mut(&mut out.pixels).as_mut();
            let start = (offset * w * 4) as usize;
            pixels[start..start + layer.pixels.len()].copy_from_slice(&layer.pixels);
        }
        offset += rows;
    }
    if offset != height {
        return Err("Incomplete project".into());
    }
    Ok(restored.map(|doc| (doc, (!name.is_empty()).then(|| name.into()))))
}
