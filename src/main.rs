mod engine;
mod files;

use eframe::egui::*;
use engine::Doc;
use rfd::FileDialog;
use std::{collections::HashSet, path::PathBuf, sync::Arc};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1180., 780.])
            .with_min_inner_size([840., 580.]),
        ..Default::default()
    };
    eframe::run_native(
        "RatiPaint",
        options,
        Box::new(|cc| {
            Ok(Box::new(Editor::new(
                &cc.egui_ctx,
                std::env::args_os().nth(1).map(PathBuf::from),
            )))
        }),
    )
}

const ACCENT: Color32 = Color32::from_rgb(107, 228, 200);
const PANEL: Color32 = Color32::from_rgb(32, 35, 43);
const BG: Color32 = Color32::from_rgb(19, 21, 27);

#[derive(PartialEq, Clone, Copy)]
enum Tool {
    Brush,
    Eraser,
    Fill,
    Pick,
    Crop,
    Pan,
}
use Tool::*;

const TOOLS: [(Tool, &str, Key); 6] = [
    (Brush, "Brush", Key::B),
    (Eraser, "Eraser", Key::E),
    (Fill, "Fill", Key::F),
    (Pick, "Pick", Key::I),
    (Crop, "Crop", Key::C),
    (Pan, "Pan", Key::H),
];

enum Action {
    New,
    Open(PathBuf),
    Close,
    Resize,
}
type Snapshot = (Doc, u64);

struct Editor {
    doc: Doc,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    rev: u64,
    counter: u64,
    saved: u64,
    path: Option<PathBuf>,
    pending: Option<Action>,
    dimensions: [u32; 2],
    status: String,
    tool: Tool,
    color: [u8; 3],
    size: u32,
    strength: u8,
    last: Option<[i32; 2]>,
    crop: Option<[u32; 4]>,
    zoom: f32,
    pan: Vec2,
    texture: Option<TextureHandle>,
    checker: TextureHandle,
    composite: image::RgbaImage,
}

impl Editor {
    fn new(ctx: &Context, path: Option<PathBuf>) -> Self {
        let mut style = Style {
            visuals: Visuals::dark(),
            ..Default::default()
        };
        style.spacing.item_spacing = vec2(6., 7.);
        style.spacing.button_padding = vec2(9., 5.);
        style.spacing.interact_size = vec2(30., 26.);
        style.visuals.panel_fill = PANEL;
        style.visuals.extreme_bg_color = BG;
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(49, 54, 66);
        style.visuals.widgets.inactive.fg_stroke.color = Color32::from_gray(222);
        style.visuals.selection.bg_fill = Color32::from_rgb(29, 86, 83);
        style.visuals.selection.stroke = Stroke::new(1., ACCENT);
        style.visuals.interact_cursor = Some(CursorIcon::PointingHand);
        ctx.set_style(style);
        let mut app = Self {
            doc: Doc::new(1200, 900),
            undo: vec![],
            redo: vec![],
            rev: 0,
            counter: 0,
            saved: 0,
            path: None,
            pending: None,
            dimensions: [1200, 900],
            status: String::new(),
            tool: Brush,
            color: [29, 33, 44],
            size: 22,
            strength: 255,
            last: None,
            crop: None,
            zoom: 0.,
            pan: Vec2::ZERO,
            texture: None,
            checker: ctx.load_texture(
                "transparency",
                ColorImage::from_gray([2, 2], &[178, 207, 207, 178]),
                TextureOptions::NEAREST_REPEAT,
            ),
            composite: Default::default(),
        };
        if let Some(p) = path {
            app.open(p)
        }
        app
    }

    fn reset(&mut self, doc: Doc, path: Option<PathBuf>) {
        self.doc = doc;
        self.path = path;
        self.undo.clear();
        self.redo.clear();
        self.saved = self.rev;
        self.zoom = 0.;
        self.status.clear();
        self.invalidate();
    }

    fn invalidate(&mut self) {
        self.texture = None;
        self.last = None;
        self.crop = None;
    }

    fn checkpoint(&mut self) {
        self.invalidate();
        self.status.clear();
        self.undo.push((self.doc.clone(), self.rev));
        self.counter += 1;
        self.rev = self.counter;
        self.redo.clear();
        let mut seen = HashSet::new();
        let mut bytes = 0;
        for (i, (doc, _)) in self.undo.iter().enumerate().rev() {
            for layer in &doc.layers {
                if seen.insert(Arc::as_ptr(&layer.pixels)) {
                    bytes += layer.pixels.len()
                }
            }
            if bytes > 256 * 1024 * 1024 || self.undo.len() - i > 80 {
                self.undo.drain(..=i);
                break;
            }
        }
    }

    fn edit(&mut self, f: impl FnOnce(&mut Doc)) {
        self.checkpoint();
        f(&mut self.doc);
    }

    fn history(&mut self, back: bool) {
        let (mut_from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        if let Some((doc, rev)) = mut_from.pop() {
            if doc.size() != self.doc.size() {
                self.zoom = 0.
            }
            to.push((std::mem::replace(&mut self.doc, doc), self.rev));
            self.rev = rev;
            self.status.clear();
            self.invalidate()
        }
    }

    fn open(&mut self, p: PathBuf) {
        match files::load(&p) {
            Ok(doc) => self.reset(doc, Some(p)),
            Err(e) => self.status = e,
        }
    }

    fn request(&mut self, action: Action) {
        self.last = None;
        match action {
            Action::Open(p) if self.rev == self.saved => self.open(p),
            other => {
                self.dimensions = self.doc.size();
                self.pending = Some(other)
            }
        }
    }

    fn browse(&mut self) {
        if let Some(p) = FileDialog::new()
            .add_filter("Images", &["rpaint", "png", "jpeg", "jpg", "webp"])
            .pick_file()
        {
            self.request(Action::Open(p))
        }
    }

    fn write(&mut self, export: bool, save_as: bool) -> bool {
        let ext = if export { "png" } else { "rpaint" };
        let current = self.path.as_ref();
        let target = current
            .filter(|p| {
                !save_as
                    && !export
                    && p.extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("rpaint"))
            })
            .cloned()
            .or_else(|| {
                let stem = current
                    .and_then(|p| p.file_stem()?.to_str())
                    .unwrap_or("Untitled");
                let dialog = FileDialog::new().set_file_name(format!("{stem}.{ext}"));
                if export {
                    dialog.add_filter("Image", &["png", "jpg", "jpeg"])
                } else {
                    dialog.add_filter("Project", &["rpaint"])
                }
                .save_file()
            });
        let Some(p) = target else { return false };
        let suffix = p
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if if export {
            !matches!(&*suffix, "png" | "jpeg" | "jpg")
        } else {
            suffix != "rpaint"
        } {
            self.status = if export {
                "Use .png or .jpg"
            } else {
                "Use .rpaint"
            }
            .into();
            return false;
        }
        match files::save(&self.doc, &p) {
            Ok(()) => {
                self.status = format!(
                    "{} {}",
                    if export { "Exported" } else { "Saved" },
                    p.file_name().unwrap_or_default().to_string_lossy()
                );
                if !export {
                    self.path = Some(p);
                    self.saved = self.rev
                }
                true
            }
            Err(e) => {
                self.status = e;
                false
            }
        }
    }

    fn action_bar(&mut self, ui: &mut Ui) {
        let Some(action) = self.pending.take() else {
            return;
        };
        let resize = matches!(action, Action::Resize);
        let dirty = self.rev != self.saved && !resize;
        let label = match action {
            Action::New => "New canvas",
            Action::Resize => "Resize",
            Action::Open(_) => "Open",
            Action::Close => "Close",
        };
        let mut valid = true;
        if matches!(action, Action::New | Action::Resize) {
            ui.label(label);
            for v in &mut self.dimensions {
                ui.add(DragValue::new(v).range(1..=8192).suffix(" px"));
            }
            valid = engine::fits(
                self.dimensions[0],
                self.dimensions[1],
                if resize { self.doc.layers.len() } else { 2 },
            );
            if !valid {
                ui.label("Too large");
            }
        }
        if dirty {
            ui.colored_label(ACCENT, "Unsaved edits");
        }
        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }
        let apply = valid
            && if dirty {
                ui.button(format!("Discard and {}", label.to_lowercase()))
                    .clicked()
                    || (ui.button("Save first").clicked() && self.write(false, false))
            } else {
                ui.button("Apply").clicked() || ui.input(|i| i.key_pressed(Key::Enter))
            };
        if !apply {
            self.pending = Some(action);
            return;
        }
        let [w, h] = self.dimensions;
        match action {
            Action::New => self.reset(Doc::new(w, h), None),
            Action::Open(p) => self.open(p),
            Action::Close => {
                self.saved = self.rev;
                ui.ctx().send_viewport_cmd(ViewportCommand::Close)
            }
            Action::Resize => {
                self.edit(|d| d.resize(w, h));
                self.zoom = 0.
            }
        }
    }

    fn shortcuts(&mut self, ctx: &Context) {
        if ctx.wants_keyboard_input() || self.pending.is_some() || self.last.is_some() {
            return;
        }
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.first()?.path.clone()) {
            self.request(Action::Open(p));
            return;
        }
        let pressed = |k| ctx.input(|i| i.key_pressed(k));
        if ctx.input(|i| i.modifiers.command) {
            let shift = ctx.input(|i| i.modifiers.shift);
            if pressed(Key::Z) {
                self.history(!shift)
            }
            if pressed(Key::O) {
                self.browse()
            }
            if pressed(Key::N) {
                self.request(Action::New)
            }
            if pressed(Key::S) {
                self.write(false, shift);
            }
            if pressed(Key::E) {
                self.write(true, true);
            }
            if pressed(Key::Num0) {
                self.zoom = 0.
            }
        } else {
            for (tool, _, key) in TOOLS {
                if pressed(key) {
                    self.tool = tool;
                    self.crop = None
                }
            }
            if pressed(Key::Escape) {
                self.crop = None
            }
            if pressed(Key::OpenBracket) {
                self.size = self.size.saturating_sub(2).max(1)
            }
            if pressed(Key::CloseBracket) {
                self.size = (self.size + 2).min(512)
            }
        }
    }

    fn top(&mut self, ui: &mut Ui) {
        ui.colored_label(ACCENT, RichText::new("RatiPaint").strong().size(17.));
        ui.separator();
        if self.pending.is_some() {
            self.action_bar(ui);
            return;
        }
        if let Some(rect) = self.crop {
            ui.label(format!("{} × {} px", rect[2], rect[3]));
            if ui.button("Apply crop").clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                self.edit(|d| d.crop(rect));
                self.zoom = 0.;
                self.tool = Brush
            }
            if ui.button("Cancel").clicked() {
                self.crop = None
            }
            return;
        }
        if ui.button("New").clicked() {
            self.request(Action::New)
        }
        if ui.button("Open").clicked() {
            self.browse()
        }
        if ui
            .button("Save")
            .on_hover_text("Save project · Shift + click for Save As")
            .clicked()
        {
            self.write(false, ui.input(|i| i.modifiers.shift));
        }
        if ui.button("Export").on_hover_text("PNG or JPEG").clicked() {
            self.write(true, true);
        }
        ui.separator();
        if !self.undo.is_empty() && ui.button("Undo").clicked() {
            self.history(true)
        }
        if !self.redo.is_empty() && ui.button("Redo").clicked() {
            self.history(false)
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Resize").clicked() {
                self.request(Action::Resize)
            }
            if ui
                .button("Flip")
                .on_hover_text("Flip horizontally")
                .clicked()
            {
                self.edit(Doc::flip)
            }
            if ui
                .button("Rotate")
                .on_hover_text("Rotate 90° clockwise")
                .clicked()
            {
                self.edit(Doc::rotate);
                self.zoom = 0.
            }
        });
    }

    fn tools(&mut self, ui: &mut Ui) {
        for (tool, label, key) in TOOLS {
            let (rect, r) = ui.allocate_exact_size(vec2(60., 59.), Sense::click());
            if r.clicked() {
                self.tool = tool;
                self.crop = None
            }
            let active = tool == self.tool;
            if active || r.hovered() {
                ui.painter().rect_filled(
                    rect,
                    6.,
                    if active {
                        ui.visuals().selection.bg_fill
                    } else {
                        Color32::from_gray(58)
                    },
                );
            }
            let ink = if active {
                ACCENT
            } else {
                Color32::from_gray(205)
            };
            ui.painter().text(
                rect.center() + vec2(0., 15.),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(12.),
                ink,
            );
            let pt = |x: f32, y: f32| rect.center() + vec2(x, y - 9.);
            let line = |coords: &[(i8, i8)]| {
                ui.painter().add(Shape::line(
                    coords
                        .iter()
                        .map(|&(x, y)| pt(x as f32, y as f32))
                        .collect(),
                    Stroke::new(1.7, ink),
                ));
            };
            match tool {
                Brush => {
                    line(&[(-5, 1), (7, -10), (10, -7), (-1, 5), (-5, 1)]);
                    line(&[(-5, 2), (-8, 3), (-10, 10), (-3, 8), (-1, 5)])
                }
                Eraser => {
                    line(&[(-4, 8), (-10, 2), (2, -10), (10, -2), (0, 8), (-4, 8)]);
                    line(&[(-5, -3), (3, 5)]);
                    line(&[(0, 8), (10, 8)])
                }
                Pick => {
                    line(&[
                        (-9, 9),
                        (-8, 4),
                        (4, -8),
                        (7, -9),
                        (9, -7),
                        (8, -4),
                        (-4, 8),
                        (-9, 9),
                    ]);
                    line(&[(0, -8), (8, 0)])
                }
                Fill => {
                    line(&[(-10, 1), (-2, -7), (7, 2), (-1, 10), (-10, 1)]);
                    line(&[(-8, -10), (0, -2)]);
                    line(&[(-10, 1), (6, 1)]);
                    ui.painter().circle_filled(pt(9., 7.), 2., ink);
                }
                Crop => {
                    line(&[(-6, -11), (-6, 6), (11, 6)]);
                    line(&[(-11, -6), (6, -6), (6, 11)])
                }
                Pan => {
                    for d in [-1, 1] {
                        line(&[(4 * d, -4), (9 * d, 0), (4 * d, 4)]);
                        line(&[(-4, 4 * d), (0, 9 * d), (4, 4 * d)])
                    }
                    line(&[(0, -9), (0, 9)]);
                    line(&[(-9, 0), (9, 0)])
                }
            }
            r.on_hover_text(key.name());
        }
    }

    fn controls(&mut self, ui: &mut Ui) {
        let [r, g, b] = self.color;
        ui.horizontal(|ui| {
            ui.strong("Color");
            ui.monospace(format!("#{r:02X}{g:02X}{b:02X}"));
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::hover());
            ui.painter()
                .rect_filled(rect, 4., Color32::from_rgb(r, g, b));
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            for hex in [
                0x1d212c, 0xffffff, 0xff635f, 0xffa657, 0xffdd66, 0x7fdc90, 0x22bcb1, 0x447fff,
                0x995eea, 0xf660b3,
            ] {
                let [_, r, g, b] = (hex as u32).to_be_bytes();
                let (rect, res) = ui.allocate_exact_size(Vec2::splat(19.), Sense::click());
                if res.clicked() {
                    self.color = [r, g, b]
                }
                ui.painter()
                    .rect_filled(rect, 4., Color32::from_rgb(r, g, b));
                if self.color == [r, g, b] || res.hovered() {
                    ui.painter().rect_stroke(
                        rect.expand(1.),
                        5.,
                        (1., Color32::WHITE),
                        StrokeKind::Outside,
                    );
                }
            }
        });
        ui.horizontal(|ui| {
            for (label, v) in ["R", "G", "B"].into_iter().zip(&mut self.color) {
                ui.label(label);
                ui.add(DragValue::new(v).range(0..=255));
            }
        });
        ui.separator();
        ui.spacing_mut().slider_width = 110.;
        ui.add(
            Slider::new(&mut self.size, 1..=512)
                .logarithmic(true)
                .suffix(" px")
                .text("Size"),
        );
        ui.add(Slider::new(&mut self.strength, 1..=255).text("Alpha"));
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong("Layers");
            let [w, h] = self.doc.size();
            if engine::fits(w, h, self.doc.layers.len() + 1) {
                if ui.button("+ Add").clicked() {
                    self.edit(Doc::add)
                }
                if ui.button("Duplicate").clicked() {
                    self.edit(Doc::duplicate)
                }
            }
        });
        let i = self.doc.active;
        let n = self.doc.layers.len();
        let visible = self.doc.layers[i].visible;
        let mut opacity = self.doc.layers[i].opacity;
        let slider = ui.add(Slider::new(&mut opacity, 0..=255).text("Opacity"));
        if slider.changed() {
            if !slider.dragged()
                || slider.drag_started()
                || !ui.data(|d| d.get_temp(slider.id).unwrap_or(false))
            {
                self.checkpoint();
                ui.data_mut(|d| d.insert_temp(slider.id, true));
            }
            self.doc.layers[i].opacity = opacity;
            self.texture = None;
        }
        if !slider.dragged() {
            ui.data_mut(|d| d.remove::<bool>(slider.id));
        }
        ui.horizontal(|ui| {
            if i + 1 < n && ui.button("↑").clicked() {
                self.edit(|d| d.move_layer(true))
            }
            if i > 0 && ui.button("↓").clicked() {
                self.edit(|d| d.move_layer(false))
            }
            if i > 0 && visible && self.doc.layers[i - 1].visible && ui.button("Merge ↓").clicked()
            {
                self.edit(Doc::merge_down)
            }
            if n > 1 && ui.button("Delete").clicked() {
                self.edit(Doc::remove)
            }
        });
        if self.doc.layers[self.doc.active].visible {
            ui.horizontal(|ui| {
                if ui.button("Grayscale").clicked() {
                    self.edit(Doc::grayscale)
                }
                if ui.button("Invert").clicked() {
                    self.edit(Doc::invert)
                }
            });
        }
        ui.separator();
        let n = self.doc.layers.len();
        let rows = ((ui.available_height() - 42.) / 34.).max(1.) as usize;
        let page = (n - 1 - self.doc.active) / rows;
        let end = n - page * rows;
        for j in (end.saturating_sub(rows)..end).rev() {
            ui.horizontal(|ui| {
                let mut show = self.doc.layers[j].visible;
                if ui
                    .checkbox(&mut show, "")
                    .on_hover_text("Visible")
                    .changed()
                {
                    self.edit(|d| d.layers[j].visible = show)
                }
                let button = Button::new(&self.doc.layers[j].name)
                    .selected(self.doc.active == j)
                    .truncate();
                if ui.add_sized([ui.available_width(), 26.], button).clicked() {
                    self.doc.active = j
                }
            });
        }
        if rows < n {
            ui.horizontal(|ui| {
                ui.label(format!("{} / {}", page + 1, n.div_ceil(rows)));
                if page > 0 && ui.button("Previous").clicked() {
                    self.doc.active = end
                }
                if end > rows && ui.button("Next").clicked() {
                    self.doc.active = end - rows - 1
                }
            });
        }
    }

    fn gesture(&mut self, at: [i32; 2], start: bool) {
        let [r, g, b] = self.color;
        let color = [r, g, b, self.strength];
        let [w, h] = self.doc.size();
        match self.tool {
            Pick => {
                if let Some(pixel) = self.composite.get_pixel_checked(at[0] as u32, at[1] as u32) {
                    let [r, g, b, _] = pixel.0;
                    self.color = [r, g, b];
                    self.tool = Brush;
                }
            }
            Crop => {
                let [x, y] = *self.last.get_or_insert(at);
                let a = at[0].clamp(0, w as i32 - 1);
                let b = at[1].clamp(0, h as i32 - 1);
                self.crop = Some([
                    x.min(a) as u32,
                    y.min(b) as u32,
                    x.abs_diff(a) + 1,
                    y.abs_diff(b) + 1,
                ]);
            }
            Pan => {}
            _ if !self.doc.layers[self.doc.active].visible => self.status = "Layer hidden".into(),
            Fill => self.edit(|d| d.fill(at, color)),
            Brush | Eraser => {
                if start {
                    self.checkpoint()
                }
                if self.last != Some(at) {
                    self.doc.stroke(
                        self.last.unwrap_or(at),
                        at,
                        self.size,
                        color,
                        self.tool == Eraser,
                    );
                    self.texture = None;
                    self.last = Some(at);
                }
            }
        }
    }

    fn canvas(&mut self, ui: &mut Ui) {
        let (area, res) = ui.allocate_exact_size(ui.available_size(), Sense::drag());
        let [w, h] = self.doc.size();
        let size = vec2(w as f32, h as f32);
        if self.zoom == 0. {
            self.zoom = ((area.size() - Vec2::splat(48.)) / size)
                .min_elem()
                .min(32.);
            self.pan = Vec2::ZERO;
            ui.ctx().request_repaint()
        }
        let center = area.center();
        let (p, space, delta, factor, pressed, down, middle) = ui.input(|i| {
            (
                i.pointer.interact_pos().unwrap_or(Pos2::ZERO),
                i.key_down(Key::Space),
                i.pointer.delta(),
                i.zoom_delta() * (i.smooth_scroll_delta.y / 300.).exp(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.middle_down(),
            )
        });
        let hover = res.hovered() && self.pending.is_none();
        let pan = space || self.tool == Pan || middle;
        if hover && factor != 1. {
            let old = self.zoom;
            self.zoom = (old * factor).clamp(0.01, 64.);
            self.pan += (p - center - self.pan) * (1. - self.zoom / old)
        }
        if pan && ((res.dragged() && !pressed) || (middle && hover)) {
            self.pan += delta
        }
        let limit = (area.size() + size * self.zoom) * 0.5 - Vec2::splat(25.);
        self.pan = self.pan.clamp(-limit, limit);
        let rect = Rect::from_center_size(center + self.pan, size * self.zoom);
        let inside = hover && rect.contains(p);
        if hover {
            ui.ctx().set_cursor_icon(if pan {
                CursorIcon::Grab
            } else {
                CursorIcon::Crosshair
            });
        }
        if !pan && self.pending.is_none() && ((inside && pressed) || self.last.is_some()) {
            let q = (p - rect.min) / self.zoom;
            let at = [q.x.floor() as i32, q.y.floor() as i32];
            if self.last.is_some() || (at[0] < w as i32 && at[1] < h as i32) {
                self.gesture(at, pressed);
                ui.ctx().request_repaint();
            }
        }
        if !down || pan {
            self.last = None
        }
        let tex = self.texture.get_or_insert_with(|| {
            self.composite = self.doc.composite();
            let max = ui.input(|i| i.max_texture_side as u32);
            let reduced;
            let pixels = if w.max(h) > max {
                reduced = image::imageops::thumbnail(&self.composite, w.min(max), h.min(max));
                &reduced
            } else {
                &self.composite
            };
            let bitmap = ColorImage::from_rgba_unmultiplied(
                [pixels.width() as usize, pixels.height() as usize],
                pixels,
            );
            ui.ctx().load_texture(
                "canvas",
                bitmap,
                TextureOptions {
                    minification: TextureFilter::Linear,
                    ..TextureOptions::NEAREST
                },
            )
        });
        let painter = ui.painter_at(area);
        painter.rect_filled(rect.expand(2.), 1., Color32::BLACK);
        painter.image(
            self.checker.id(),
            rect,
            Rect::from_min_size(Pos2::ZERO, rect.size() / 20.),
            Color32::WHITE,
        );
        painter.image(
            tex.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        if let Some([x, y, w, h]) = self.crop {
            let selection = Rect::from_min_size(
                rect.min + vec2(x as f32, y as f32) * self.zoom,
                vec2(w as f32, h as f32) * self.zoom,
            );
            painter.rect_stroke(selection, 0., (3., Color32::BLACK), StrokeKind::Middle);
            painter.rect_stroke(selection, 0., (1., ACCENT), StrokeKind::Middle);
        }
        if inside && !pan && matches!(self.tool, Brush | Eraser) {
            let radius = self.size as f32 * self.zoom * 0.5;
            painter.circle_stroke(p, radius + 1., (1., Color32::WHITE));
            painter.circle_stroke(p, radius, (1., Color32::BLACK));
        }
    }

    fn frame(&mut self, ctx: &Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.rev != self.saved {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.request(Action::Close)
        }
        self.shortcuts(ctx);
        let panel = Frame::NONE.fill(PANEL).inner_margin(10.);
        TopBottomPanel::top("actions").frame(panel).show(ctx, |ui| {
            ui.horizontal(|ui| self.top(ui));
        });
        TopBottomPanel::bottom("info").frame(panel).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let [w, h] = self.doc.size();
                if ui.button("Fit").clicked() {
                    self.zoom = 0.
                }
                if ui.button("100%").clicked() {
                    self.zoom = 1.;
                    self.pan = Vec2::ZERO
                }
                ui.monospace(format!("{:.0}%  ·  {w} × {h} px", self.zoom * 100.));
                ui.separator();
                if self.saved != self.rev {
                    ui.colored_label(ACCENT, "Edited");
                }
                let name = self
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name()?.to_str())
                    .unwrap_or("Untitled");
                ui.add(
                    Label::new(if self.status.is_empty() {
                        name
                    } else {
                        &self.status
                    })
                    .truncate(),
                );
            });
        });
        let enabled = self.pending.is_none();
        SidePanel::left("tools")
            .resizable(false)
            .exact_width(80.)
            .frame(panel)
            .show(ctx, |ui| {
                ui.add_enabled_ui(enabled, |ui| self.tools(ui));
            });
        SidePanel::right("inspector")
            .resizable(false)
            .exact_width(252.)
            .frame(panel)
            .show(ctx, |ui| {
                ui.add_enabled_ui(enabled, |ui| self.controls(ui));
            });
        CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(ctx, |ui| self.canvas(ui));
    }
}

impl eframe::App for Editor {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.frame(ctx)
    }
}
