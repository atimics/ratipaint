mod batch;
mod design;
mod engine;
mod files;
mod finish;
mod photo;
mod selection;
mod studio;
mod tools;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
fn main() {}

use eframe::egui::*;
use engine::Doc;
#[cfg(not(target_arch = "wasm32"))]
use rfd::FileDialog;
use std::{collections::HashSet, path::PathBuf, sync::Arc};

#[cfg(not(target_arch = "wasm32"))]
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
const SAMPLING: TextureOptions = TextureOptions {
    minification: TextureFilter::Linear,
    ..TextureOptions::NEAREST
};
const BG: Color32 = Color32::from_rgb(19, 21, 27);

#[derive(PartialEq, Clone, Copy)]
enum Tool {
    Brush,
    Eraser,
    Fill,
    Pick,
    Select,
    Move,
    Pan,
}
use Tool::*;

const TOOLS: [(Tool, &str, Key); 7] = [
    (Brush, "Brush", Key::B),
    (Eraser, "Eraser", Key::E),
    (Fill, "Fill", Key::F),
    (Pick, "Pick", Key::I),
    (Select, "Select", Key::C),
    (Move, "Move", Key::M),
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
    fit: bool,
    inspector: bool,
    panel: studio::Inspector,
    batch: batch::Batch,
    design: design::Design,
    finish: finish::Finish,
    #[cfg(target_arch = "wasm32")]
    web: web::Browser,
    #[cfg(not(target_arch = "wasm32"))]
    clipboard: Option<arboard::Clipboard>,
    movement: Option<[i32; 2]>,
}

impl Editor {
    fn has_copy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            true
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.web.has_copy()
        }
    }
    fn new(ctx: &Context, path: Option<PathBuf>) -> Self {
        let mut style = Style {
            visuals: Visuals::dark(),
            ..Default::default()
        };
        style.spacing.item_spacing = vec2(6., 7.);
        style.spacing.button_padding = vec2(9., 5.);
        style.spacing.interact_size = vec2(30., 26.);
        style.visuals.panel_fill = PANEL;
        style.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_gray(202);
        style.visuals.extreme_bg_color = BG;
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(49, 54, 66);
        style.visuals.widgets.inactive.fg_stroke.color = Color32::from_gray(222);
        style.visuals.selection.bg_fill = Color32::from_rgb(29, 86, 83);
        style.visuals.selection.stroke = Stroke::new(1., ACCENT);
        style.visuals.interact_cursor = Some(CursorIcon::PointingHand);
        ctx.set_theme(Theme::Dark);
        ctx.set_style_of(Theme::Dark, style);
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
            fit: true,
            inspector: false,
            panel: Default::default(),
            batch: Default::default(),
            design: Default::default(),
            finish: Default::default(),
            #[cfg(target_arch = "wasm32")]
            web: web::Browser::new(ctx),
            #[cfg(not(target_arch = "wasm32"))]
            clipboard: None,
            movement: None,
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
        self.panel.clear();
        self.finish = Default::default();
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

    #[cfg(not(target_arch = "wasm32"))]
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

    #[cfg(not(target_arch = "wasm32"))]
    fn image_dialog() -> FileDialog {
        FileDialog::new().add_filter("Images", &["rpaint", "png", "jpeg", "jpg", "webp"])
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn browse(&mut self) {
        if let Some(p) = Self::image_dialog().pick_file() {
            self.request(Action::Open(p))
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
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
        let invalid = if export {
            !matches!(&*suffix, "png" | "jpeg" | "jpg")
        } else {
            suffix != "rpaint"
        };
        if invalid {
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
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.first()?.path.clone()) {
            self.request(Action::Open(p));
            return;
        }
        self.transfer(ctx);
        let keys = ctx.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        for (key, modifiers) in keys {
            if modifiers.command || modifiers.ctrl {
                match key {
                    Key::Z => self.history(!modifiers.shift),
                    Key::O => self.browse(),
                    Key::N => self.request(Action::New),
                    Key::S | Key::E => {
                        self.write(key == Key::E, modifiers.shift);
                    }
                    Key::Num0 => self.zoom = 0.,
                    _ => {}
                }
            } else {
                if let Some((tool, _, _)) = TOOLS.iter().find(|(_, _, k)| *k == key) {
                    self.tool = *tool;
                    self.crop = None
                }
                match key {
                    Key::Escape => self.crop = None,
                    Key::OpenBracket => self.size = self.size.saturating_sub(2).max(1),
                    Key::CloseBracket => self.size = (self.size + 2).min(512),
                    _ => {}
                }
            }
            if self.pending.is_some() {
                break;
            }
        }
    }

    fn top(&mut self, ui: &mut Ui) {
        let compact = ui.max_rect().width() < 810.;
        if ui.ctx().screen_rect().width() < 660. {
            if ui
                .button(if self.inspector { "Canvas" } else { "Controls" })
                .clicked()
            {
                self.inspector = !self.inspector
            }
        } else {
            ui.colored_label(ACCENT, RichText::new("RatiPaint").strong().size(17.));
        }
        ui.separator();
        if self.pending.is_some() {
            self.action_bar(ui);
            return;
        }
        if let Some(rect) = self.crop {
            self.selection_bar(ui, rect);
            return;
        }
        ui.spacing_mut().button_padding.x = 7.;
        if ui.button("New").clicked() {
            self.request(Action::New)
        }
        if ui.button("Open").clicked() {
            self.browse()
        }
        if ui
            .button("Save")
            .on_hover_text(if cfg!(target_arch = "wasm32") {
                "Download project"
            } else {
                "Save project · Shift + click for Save As"
            })
            .clicked()
        {
            self.write(false, ui.input(|i| i.modifiers.shift));
        }
        if cfg!(target_arch = "wasm32") {
            if ui.button("PNG").on_hover_text("Export PNG").clicked() {
                self.write(true, false);
            }
            if ui.button("JPG").on_hover_text("Export JPEG").clicked() {
                self.write(true, true);
            }
        } else if ui.button("Export").on_hover_text("PNG or JPEG").clicked() {
            self.write(true, true);
        }
        let [w, h] = self.doc.size();
        if engine::fits(w, h, self.doc.layers.len() + 1) {
            if ui
                .button("Place")
                .on_hover_text("Add image as a layer")
                .clicked()
            {
                self.place_file()
            }
            if (!cfg!(target_arch = "wasm32") || self.has_copy()) && ui.button("Paste").clicked() {
                self.paste()
            }
        }
        ui.separator();
        if !self.undo.is_empty() && ui.button("Undo").clicked() {
            self.history(true)
        }
        if !self.redo.is_empty() && ui.button("Redo").clicked() {
            self.history(false)
        }
        let mut transform = |ui: &mut Ui| {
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
        };
        if compact {
            transform(ui);
        } else {
            ui.with_layout(Layout::right_to_left(Align::Center), transform);
        }
    }

    fn tools(&mut self, ui: &mut Ui) {
        for (tool, label, key) in TOOLS {
            let (rect, r) = ui.allocate_exact_size(vec2(60., 57.), Sense::click());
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
                Select => {
                    for x in [-1, 1] {
                        for y in [-1, 1] {
                            line(&[(4 * x, 8 * y), (10 * x, 8 * y), (10 * x, 3 * y)]);
                        }
                    }
                }
                Pan => line(&[
                    (-6, 7),
                    (-11, -1),
                    (-9, -3),
                    (-5, 0),
                    (-5, -8),
                    (-2, -8),
                    (-2, -2),
                    (-2, -10),
                    (1, -10),
                    (1, -2),
                    (1, -8),
                    (4, -8),
                    (4, -1),
                    (4, -5),
                    (7, -5),
                    (7, 4),
                    (4, 10),
                    (-4, 10),
                    (-6, 7),
                ]),
                Move => {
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

    fn paint_controls(&mut self, ui: &mut Ui) {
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
            ui.spacing_mut().button_padding.x = 7.;
            if i + 1 < n && ui.button("Up").clicked() {
                self.edit(|d| d.move_layer(true))
            }
            if i > 0 && ui.button("Down").clicked() {
                self.edit(|d| d.move_layer(false))
            }
            if i > 0
                && visible
                && self.doc.layers[i - 1].visible
                && ui.button("Merge").on_hover_text("Merge down").clicked()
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
        let old_active = self.doc.active;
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
        if old_active != self.doc.active {
            self.finish = Default::default();
            self.panel.clear()
        }
    }

    fn gesture(&mut self, at: [i32; 2], start: bool) {
        let [r, g, b] = self.color;
        let color = [r, g, b, self.strength];
        let [w, h] = self.doc.size();
        match self.tool {
            Pick => {
                let pixel = self
                    .doc
                    .composite_region([at[0] as u32, at[1] as u32, 1, 1])[(0, 0)];
                let [r, g, b, _] = pixel.0;
                self.color = [r, g, b];
                self.tool = Brush;
            }
            Select => {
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
            Move => self.move_layer(at, start),
            Fill => self.edit(|d| d.fill(at, color)),
            Brush | Eraser => {
                if start {
                    let old = self.texture.take();
                    self.checkpoint();
                    self.texture = old;
                }
                if self.last != Some(at) {
                    let from = self.last.unwrap_or(at);
                    self.doc
                        .stroke(from, at, self.size, color, self.tool == Eraser);
                    self.refresh_stroke(from, at);
                    self.last = Some(at);
                }
            }
        }
    }

    fn refresh_stroke(&mut self, from: [i32; 2], to: [i32; 2]) {
        let Some(texture) = &mut self.texture else {
            return;
        };
        let size = self.doc.size();
        if texture.size() != size.map(|v| v as usize) {
            self.texture = None;
            return;
        }
        let radius = self.size as i32 / 2 + 1;
        let bounds = |i: usize| {
            let limit = size[i] as i32;
            let start = (from[i].min(to[i]) - radius).clamp(0, limit);
            let end = (from[i].max(to[i]) + radius + 1).clamp(0, limit);
            (start as u32, (end - start) as u32)
        };
        let (x, w) = bounds(0);
        let (y, h) = bounds(1);
        if w > 0 && h > 0 {
            let pixels = self.doc.composite_region([x, y, w, h]);
            let bitmap = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &pixels);
            texture.set_partial([x as usize, y as usize], bitmap, SAMPLING)
        }
    }

    fn canvas(&mut self, ui: &mut Ui) {
        let (area, res) = ui.allocate_exact_size(ui.available_size(), Sense::drag());
        let [w, h] = self.doc.size();
        let size = vec2(w as f32, h as f32);
        if area.width() <= 50. || area.height() <= 50. {
            self.last = None;
            return;
        }
        if self.zoom == 0. || self.fit {
            let fit = ((area.size() - Vec2::splat(48.)) / size)
                .min_elem()
                .clamp(0.001, 32.);
            if self.zoom != fit {
                ui.ctx().request_repaint()
            }
            self.zoom = fit;
            self.fit = true;
            self.pan = Vec2::ZERO;
        }
        let center = area.center();
        let (p, space, delta, factor, pressed, down, middle) = ui.input(|i| {
            (
                i.pointer.latest_pos(),
                i.key_down(Key::Space),
                i.pointer.delta(),
                i.zoom_delta() * (i.smooth_scroll_delta.y / 300.).exp(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.middle_down(),
            )
        });
        let hover = res.hovered() && self.pending.is_none() && p.is_some();
        if p.is_none() {
            self.last = None
        }
        let p = p.unwrap_or(center);
        let pan = space || self.tool == Pan || middle;
        if hover && factor != 1. {
            self.fit = false;
            let old = self.zoom;
            self.zoom = (old * factor).clamp(0.01, 64.);
            self.pan += (p - center - self.pan) * (1. - self.zoom / old)
        }
        if pan && ((res.dragged() && !pressed) || (middle && hover)) {
            self.fit = false;
            self.pan += delta
        }
        let limit = (area.size() + size * self.zoom) * 0.5 - Vec2::splat(25.);
        self.pan = self.pan.clamp(-limit, limit);
        let rect = Rect::from_center_size(center + self.pan, size * self.zoom);
        let inside = hover && rect.contains(p);
        if hover {
            ui.ctx().set_cursor_icon(if pan {
                CursorIcon::Grab
            } else if self.tool == Move {
                CursorIcon::Move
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
            let composite = self.panel.composite(&self.doc, self.crop);
            let max = ui.input(|i| i.max_texture_side as u32);
            let reduced;
            let pixels = if w.max(h) > max {
                reduced = image::imageops::thumbnail(&composite, w.min(max), h.min(max));
                &reduced
            } else {
                &composite
            };
            let bitmap = ColorImage::from_rgba_unmultiplied(
                [pixels.width() as usize, pixels.height() as usize],
                pixels,
            );
            ui.ctx().load_texture("canvas", bitmap, SAMPLING)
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
        self.poll_batch();
        if ctx.input(|i| i.viewport().close_requested()) && self.rev != self.saved {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.request(Action::Close)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let size = ctx.screen_rect().size() * ctx.zoom_factor();
            let scale = (size.x / 410.).min(size.y / 630.).clamp(0.45, 1.);
            if (ctx.zoom_factor() - scale).abs() > 0.002 {
                ctx.set_zoom_factor(scale)
            }
            self.web_input(ctx);
        }
        self.shortcuts(ctx);
        let panel = Frame::NONE.fill(PANEL).inner_margin(10.);
        TopBottomPanel::top("actions").frame(panel).show(ctx, |ui| {
            if ui.available_width() < 810. {
                ui.horizontal_wrapped(|ui| self.top(ui));
            } else {
                ui.horizontal(|ui| self.top(ui));
            }
        });
        TopBottomPanel::bottom("info").frame(panel).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let [w, h] = self.doc.size();
                if ui.button("Fit").clicked() {
                    self.zoom = 0.
                }
                if ui.button("100%").clicked() {
                    self.fit = false;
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
        let narrow = ctx.screen_rect().width() < 660.;
        if narrow && self.inspector {
            CentralPanel::default().frame(panel).show(ctx, |ui| {
                ui.set_max_width(252.);
                ui.add_enabled_ui(enabled, |ui| self.controls(ui));
            });
            return;
        }
        if !narrow {
            SidePanel::right("inspector")
                .resizable(false)
                .exact_width(252.)
                .frame(panel)
                .show(ctx, |ui| {
                    ui.add_enabled_ui(enabled, |ui| self.controls(ui));
                });
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(ctx, |ui| self.canvas(ui));
    }
}

impl eframe::App for Editor {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.frame(ctx);
        #[cfg(target_arch = "wasm32")]
        self.guard();
    }
}

#[test]
fn stroke_undo_redo_and_replacement_guard() {
    let ctx = Context::default();
    let mut app = Editor::new(&ctx, None);
    app.reset(Doc::new(100, 80), None);
    let start = pos2(470., 380.);
    let end = pos2(585., 380.);
    let mouse = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let frame = |app: &mut Editor, events| {
        let input = RawInput {
            system_theme: Some(Theme::Light),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1180., 780.))),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| app.frame(ctx))
    };
    frame(&mut app, vec![]);
    assert_eq!(ctx.style().visuals.selection.stroke.color, ACCENT);
    frame(
        &mut app,
        vec![Event::PointerMoved(start), mouse(start, true)],
    );
    let drag = frame(&mut app, vec![Event::PointerMoved(end)]);
    assert!(
        drag.textures_delta
            .set
            .iter()
            .any(|(id, d)| *id == app.texture.as_ref().unwrap().id() && d.pos.is_some())
    );
    frame(&mut app, vec![mouse(end, false)]);
    assert_eq!(app.undo.len(), 1);
    let painted = app.doc.composite();
    assert_eq!(painted[(50, 40)].0, [29, 33, 44, 255]);
    let undo = |shift| {
        [true, false]
            .map(|pressed| Event::Key {
                key: Key::Z,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers {
                    command: true,
                    ctrl: true,
                    shift,
                    ..Default::default()
                },
            })
            .to_vec()
    };
    frame(&mut app, undo(false));
    assert_eq!(app.doc.composite()[(50, 40)].0, [255; 4]);
    assert_eq!(app.saved, app.rev);
    frame(&mut app, undo(true));
    assert_eq!(app.doc.composite(), painted);
    app.request(Action::Open(PathBuf::new()));
    assert!(matches!(app.pending, Some(Action::Open(_))));
    let mut input = RawInput::default();
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .events
        .push(ViewportEvent::Close);
    let close = ctx.run(input, |ctx| app.frame(ctx));
    assert!(
        close.viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .any(|c| matches!(c, ViewportCommand::CancelClose))
    );
    frame(
        &mut app,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(app.pending.is_none());
    assert_ne!(app.saved, app.rev);
    assert_eq!(app.doc.composite(), painted);
    frame(&mut app, vec![Event::PointerMoved(end), mouse(end, true)]);
    let before = app.doc.composite();
    frame(&mut app, vec![Event::PointerGone]);
    assert!(app.last.is_none());
    assert_eq!(app.doc.composite(), before);
}
