use super::*;
#[cfg(not(target_arch = "wasm32"))]
use arboard::{Clipboard, ImageData};
use image::RgbaImage;

impl Editor {
    #[cfg(not(target_arch = "wasm32"))]
    fn clipboard(&mut self) -> Result<&mut Clipboard, arboard::Error> {
        if self.clipboard.is_none() {
            self.clipboard = Some(Clipboard::new()?)
        }
        Ok(self.clipboard.as_mut().unwrap())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn copy_pixels(&mut self, pixels: RgbaImage) -> Result<(), String> {
        let data = ImageData {
            width: pixels.width() as usize,
            height: pixels.height() as usize,
            bytes: pixels.into_raw().into(),
        };
        self.clipboard()
            .and_then(|c| c.set_image(data))
            .map_err(|e| e.to_string())
    }
    fn copy(&mut self, cut: bool) {
        if !self.doc.layers[self.doc.active].visible {
            self.status = "Layer hidden".into();
            return;
        }
        let [w, h] = self.doc.size();
        let rect = self.crop.unwrap_or([0, 0, w, h]);
        let pixels = self.doc.extract(rect);
        if let Err(e) = self.copy_pixels(pixels) {
            self.status = e;
            return;
        }
        if cut {
            self.edit(|doc| doc.clear(rect));
            self.status = "Cut".into()
        } else {
            self.status = "Copied".into();
            self.crop = None;
        }
    }

    pub(super) fn place(&mut self, pixels: RgbaImage, name: String) {
        let mut doc = self.doc.clone();
        if doc.place(pixels, name) {
            self.edit(|d| *d = doc);
            self.tool = Move
        } else {
            self.status = "Image or layer limit reached".into()
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn paste(&mut self) {
        let Ok(data) = self.clipboard().and_then(|c| c.get_image()) else {
            self.status = "No image available on the clipboard".into();
            return;
        };
        if data.width <= 8192
            && data.height <= 8192
            && let Some(image) = RgbaImage::from_raw(
                data.width as u32,
                data.height as u32,
                data.bytes.into_owned(),
            )
        {
            self.place(image, format!("Pasted {}", self.doc.layers.len()));
        } else {
            self.status = "Invalid or oversized clipboard image".into()
        }
    }

    pub(super) fn transfer(&mut self, ctx: &Context) {
        if ctx.input(|i| i.events.contains(&Event::Cut)) {
            self.copy(true)
        } else if ctx.input(|i| i.events.contains(&Event::Copy)) {
            self.copy(false)
        } else if !cfg!(target_arch = "wasm32")
            && ctx.input(|i| i.modifiers.command && i.key_released(Key::V))
        {
            self.paste()
        } else if let Some(rect) = self.crop
            && self.doc.layers[self.doc.active].visible
            && ctx.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
        {
            self.edit(|d| d.clear(rect))
        }
    }

    pub(super) fn move_layer(&mut self, at: [i32; 2], start: bool) {
        if start {
            self.last = Some(at);
            self.movement = None;
            return;
        }
        let Some([x, y]) = self.last else { return };
        let delta = [at[0] - x, at[1] - y];
        if self.movement == Some(delta) || (delta == [0, 0] && self.movement.is_none()) {
            return;
        }
        if self.movement.is_none() {
            self.checkpoint();
            self.last = Some([x, y]);
        }
        let Some(original) = self.undo.last().and_then(Snapshot::document) else {
            return;
        };
        self.doc
            .shift(&original.layers[original.active].pixels, delta);
        #[cfg(target_arch = "wasm32")]
        if self.movement.is_none() {
            self.trim_history();
        }
        self.movement = Some(delta);
        self.texture = None;
    }

    pub(super) fn selection_bar(&mut self, ui: &mut Ui, rect: [u32; 4]) {
        ui.label(format!("{} × {} px", rect[2], rect[3]));
        if ui.button("Crop").clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
            self.edit(|d| d.crop(rect));
            self.zoom = 0.;
            self.tool = Brush;
            return;
        }
        if self.doc.layers[self.doc.active].visible {
            if self.doc.layers[self.doc.active].opacity > 0
                && ui
                    .button("Heal")
                    .on_hover_text("Replace selection with nearby texture")
                    .clicked()
            {
                self.try_edit(
                    |d| d.heal(rect),
                    "Select a smaller area with pixels around it",
                );
            }
            if ui.button("Cut").clicked() {
                self.copy(true)
            }
            if ui.button("Copy").clicked() {
                self.copy(false)
            }
            if ui.button("Clear").clicked() {
                self.edit(|d| d.clear(rect))
            }
        }
        if ui.button("Cancel").clicked() {
            self.crop = None
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn place_file(&mut self) {
        let Some(path) = Self::image_dialog().pick_file() else {
            return;
        };
        match files::load(&path) {
            Ok(doc) => {
                let name = path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                self.place(doc.into_pixels(), name)
            }
            Err(e) => self.status = e,
        }
    }
}

#[test]
fn place_move_clear_use_one_undo_per_edit() {
    let ctx = Context::default();
    let mut app = Editor::new(&ctx, None);
    app.reset(Doc::new(7, 5), None);
    let ink = image::Rgba([50, 20, 10, 255]);
    app.place(RgbaImage::from_pixel(1, 1, ink), "Dot".into());
    assert!(app.tool == Move);
    app.gesture([3, 2], true);
    app.gesture([15, 5], false);
    app.gesture([2, 1], false);
    assert_eq!(app.doc.composite()[(2, 1)], ink);
    assert_eq!(app.undo.len(), 2);
    app.tool = Select;
    app.last = None;
    app.gesture([2, 1], true);
    app.gesture([1, 0], false);
    assert_eq!(app.crop, Some([1, 0, 2, 2]));
    app.edit(|d| d.clear([1, 0, 2, 2]));
    assert_eq!(app.doc.composite()[(2, 1)].0, [255; 4]);
    app.history(true);
    assert_eq!(app.doc.composite()[(2, 1)], ink);
    app.history(true);
    assert_eq!(app.doc.composite()[(3, 2)], ink);
    app.history(true);
    assert_eq!(app.doc.layers.len(), 2);
}
