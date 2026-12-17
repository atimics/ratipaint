use super::*;
use ecolor::Hsva;
use engine::Blend;
use std::sync::Weak;

type Thumb = (Weak<image::RgbaImage>, TextureHandle);
#[derive(Default)]
pub(super) struct Paint {
    hue: f32,
    hex: String,
    previous: Option<[u8; 3]>,
    recent: Vec<[u8; 3]>,
    thumbs: Vec<Thumb>,
    choosing: bool,
    rename: Option<Rename>,
}

struct Rename {
    pixels: Weak<image::RgbaImage>,
    index: usize,
    name: String,
    focus: bool,
}

fn rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    Hsva::new(h, s, v, 1.)
        .to_rgb()
        .map(|c| (c * 255.).round() as u8)
}

fn tint([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn parse_hex(input: &str) -> Option<[u8; 3]> {
    let input = input.trim();
    let hex = input.strip_prefix('#').unwrap_or(input);
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        3 => Some([n >> 8, n >> 4, n].map(|v| (v & 15) as u8 * 17)),
        6 => Some([n >> 16, n >> 8, n].map(|v| v as u8)),
        _ => None,
    }
}

fn hex_label([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn percent_label(value: u8) -> String {
    if value == 1 {
        "<1%".into()
    } else {
        format!("{}%", (u16::from(value) * 100 + 127) / 255)
    }
}

pub(super) fn opacity(value: &mut u8, min: u8) -> Slider<'_> {
    Slider::new(value, min..=255)
        .custom_formatter(|v, _| percent_label(v as u8))
        .custom_parser(|s| {
            let text = s.trim().trim_end_matches('%').trim();
            if text == "<1" {
                return Some(1.);
            }
            let percent = text.parse::<f64>().ok()?;
            percent.is_finite().then_some(percent * 255. / 100.)
        })
}

fn field(ui: &mut Ui, rect: Rect, n: u32, m: u32, color: impl Fn(f32, f32) -> Color32) {
    let mut mesh = Mesh::default();
    for j in 0..=m {
        for i in 0..=n {
            let (u, v) = (i as f32 / n as f32, j as f32 / m as f32);
            mesh.colored_vertex(rect.min + rect.size() * vec2(u, v), color(u, v));
            let k = j * (n + 1) + i;
            if i < n && j < m {
                mesh.add_triangle(k, k + 1, k + n + 1);
                mesh.add_triangle(k + n + 1, k + 1, k + n + 2);
            }
        }
    }
    ui.painter().add(mesh);
}

impl Paint {
    fn color_entry(&mut self, ui: &mut Ui, color: &mut [u8; 3]) {
        ui.strong("Color");
        for &rgb in &self.recent {
            let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.), Sense::click());
            ui.painter().circle_filled(rect.center(), 9., tint(rgb));
            ui.painter().circle_stroke(
                rect.center(),
                9.,
                (1., if response.hovered() { TEXT } else { MUTED }),
            );
            if response
                .on_hover_text(format!("Recent  ·  {}", hex_label(rgb)))
                .clicked()
            {
                *color = rgb;
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let id = ui.id().with("hex");
            if !ui.memory(|m| m.had_focus_last_frame(id)) {
                self.hex = hex_label(*color);
            }
            let mut edit = TextEdit::singleline(&mut self.hex)
                .id(id)
                .font(TextStyle::Monospace)
                .desired_width(65.)
                .char_limit(16)
                .show(ui);
            if edit.response.gained_focus() {
                edit.state
                    .cursor
                    .set_char_range(Some(text::CCursorRange::two(
                        text::CCursor::new(0),
                        text::CCursor::new(self.hex.chars().count()),
                    )));
                edit.state.store(ui.ctx(), id);
            }
            let parsed = parse_hex(&self.hex);
            if edit.response.lost_focus()
                && !ui.input(|i| i.key_pressed(Key::Escape))
                && let Some(rgb) = parsed
            {
                *color = rgb;
            }
            let invalid = parsed.is_none();
            if invalid {
                ui.painter().rect_stroke(
                    edit.response.rect,
                    4.,
                    (1., ui.visuals().error_fg_color),
                    StrokeKind::Inside,
                );
            }
            edit.response.on_hover_text("Hex color  ·  #RGB or #RRGGBB");
            let (rect, _) = ui.allocate_exact_size(vec2(30., 20.), Sense::hover());
            ui.painter()
                .rect_filled(rect, 4., tint(parsed.unwrap_or(*color)));
            ui.painter()
                .rect_stroke(rect, 4., (1., MUTED), StrokeKind::Inside);
        });
    }

    fn picker(&mut self, ui: &mut Ui, color: &mut [u8; 3], height: f32) {
        ui.horizontal(|ui| self.color_entry(ui, color));
        let mut hsv = Hsva::from_rgb(color.map(|x| x as f32 / 255.));
        if hsv.s > 0. && hsv.v > 0. {
            self.hue = hsv.h
        }
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let sv = Rect::from_min_max(rect.min, rect.max - vec2(25., 0.));
        let hue = Rect::from_min_max(rect.right_top() - vec2(16., 0.), rect.max);
        for (area, id) in [(sv, "sv"), (hue, "hue")] {
            let response = ui
                .interact(area, ui.id().with(id), Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::Crosshair);
            if let Some(pos) = response.interact_pointer_pos() {
                let rel = (area.clamp(pos) - area.min) / area.size();
                if area == sv {
                    hsv.s = rel.x;
                    hsv.v = 1. - rel.y
                } else {
                    self.hue = rel.y.min(0.9999)
                }
                *color = rgb(self.hue, hsv.s, hsv.v);
            }
        }
        field(ui, sv, 20, 12, |s, v| tint(rgb(self.hue, s, 1. - v)));
        field(ui, hue, 1, 12, |_, h| tint(rgb(h, 1., 1.)));
        let p = sv.min + sv.size() * vec2(hsv.s, 1. - hsv.v);
        let bar = Rect::from_center_size(
            hue.center_top() + vec2(0., self.hue * height),
            vec2(21., 5.),
        );
        for (w, ink) in [(4., Color32::from_black_alpha(140)), (1.8, Color32::WHITE)] {
            ui.painter().circle_stroke(p, 5., (w, ink));
            ui.painter()
                .rect_stroke(bar, 1., (w, ink), StrokeKind::Middle);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            let side = (ui.available_width() - 45.) / 10.;
            for hex in [
                0x141923, 0xffffff, 0xf96071, 0xff9d59, 0xffd663, 0xa5dc7c, 0x34cdba, 0x5ca4fe,
                0x9f87ff, 0xff8ece,
            ] {
                let [_, r, g, b] = (hex as u32).to_be_bytes();
                let (rect, res) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
                if res.clicked() {
                    *color = [r, g, b]
                }
                ui.painter()
                    .rect_filled(rect, 5., Color32::from_rgb(r, g, b));
                if *color == [r, g, b] || res.hovered() {
                    ui.painter().rect_stroke(
                        rect.expand(1.),
                        6.,
                        (1., Color32::WHITE),
                        StrokeKind::Outside,
                    );
                }
            }
        });
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 12.) / 3.;
            for (label, v) in ["R ", "G ", "B "].into_iter().zip(color.iter_mut()) {
                ui.add_sized([width, 24.], DragValue::new(v).prefix(label).range(0..=255));
            }
        });
        if !ui.input(|i| i.pointer.any_down())
            && !ui.ctx().wants_keyboard_input()
            && let Some(previous) = self.previous.replace(*color)
            && previous != *color
        {
            self.recent.retain(|rgb| *rgb != previous && *rgb != *color);
            self.recent.insert(0, previous);
            self.recent.truncate(3);
        }
    }
    fn thumb(&mut self, ui: &Ui, img: &Arc<image::RgbaImage>) -> TextureId {
        self.thumbs.retain(|(w, _)| w.strong_count() > 0);
        let key = Arc::downgrade(img);
        if let Some((_, t)) = self.thumbs.iter().find(|(w, _)| w.ptr_eq(&key)) {
            return t.id();
        }
        let (w, h) = img.dimensions();
        let mut thumb = ColorImage::new([72, 48], BG);
        let scale = (w as f32 / 72.).max(h as f32 / 48.);
        for y in 0..48 {
            for x in 0..72 {
                let a = (x as f32 - 35.5) * scale + w as f32 / 2.;
                let b = (y as f32 - 23.5) * scale + h as f32 / 2.;
                if a >= 0. && b >= 0. && a < w as f32 && b < h as f32 {
                    let pixel = img[(a as u32, b as u32)].0;
                    let gray = if (x / 6 + y / 6) % 2 == 0 { 146 } else { 120 };
                    let blend = |v: u8| {
                        ((v as u32 * pixel[3] as u32 + gray * (255 - pixel[3] as u32)) / 255) as u8
                    };
                    thumb[(x, y)] =
                        Color32::from_rgb(blend(pixel[0]), blend(pixel[1]), blend(pixel[2]));
                }
            }
        }
        let tex = ui
            .ctx()
            .load_texture("layer", thumb, TextureOptions::LINEAR);
        let id = tex.id();
        if self.thumbs.len() >= 32 {
            drop(self.thumbs.remove(0));
        }
        self.thumbs.push((key, tex));
        id
    }
}

impl Editor {
    fn blend_choices(&mut self, ui: &mut Ui, height: f32) {
        let i = self.doc.active;
        let current = self.doc.layers[i].blend;
        ui.vertical(|ui| {
            let button_height = (height + 48.) / 4.;
            ui.horizontal(|ui| {
                ui.strong("Blend mode");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Back").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        self.paint.choosing = false;
                    }
                });
            });
            let width = (ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.;
            ui.spacing_mut().button_padding.x = 3.;
            for row in Blend::MODES.chunks(3) {
                ui.horizontal(|ui| {
                    for &(mode, name) in row {
                        if ui
                            .add_sized(
                                [width, button_height],
                                Button::new(name).selected(current == mode),
                            )
                            .clicked()
                        {
                            if mode != current {
                                self.run(Cmd::Blend(mode));
                            }
                            self.paint.choosing = false;
                        }
                    }
                });
            }
        });
    }

    pub(super) fn start_rename(&mut self) {
        let index = self.doc.active;
        let layer = &self.doc.layers[index];
        self.paint.rename = Some(Rename {
            pixels: Arc::downgrade(&layer.pixels),
            index,
            name: layer.name.clone(),
            focus: true,
        });
        self.paint.choosing = false;
    }

    fn blend_row(&mut self, ui: &mut Ui) {
        let i = self.doc.active;
        let layer = &self.doc.layers[i];
        if let Some(mut input) = self.paint.rename.take()
            && i == input.index
            && input.pixels.ptr_eq(&Arc::downgrade(&layer.pixels))
        {
            let mut edit = TextEdit::singleline(&mut input.name)
                .char_limit(160)
                .desired_width(ui.available_width() - 116.)
                .show(ui);
            if input.focus {
                input.focus = false;
                edit.response.request_focus();
                edit.state
                    .cursor
                    .set_char_range(Some(text::CCursorRange::two(
                        text::CCursor::new(0),
                        text::CCursor::new(input.name.chars().count()),
                    )));
                edit.state.store(ui.ctx(), edit.response.id);
            }
            let name = input.name.trim();
            if !name.is_empty()
                && (ui.button("OK").clicked() || ui.input(|i| i.key_pressed(Key::Enter)))
            {
                if name != layer.name {
                    self.edit(|d| d.layers[i].name = name.into());
                }
            } else if !ui.button("Cancel").clicked() && !ui.input(|i| i.key_pressed(Key::Escape)) {
                self.paint.rename = Some(input);
            }
            return;
        }
        ui.label("Blend");
        let label = Blend::MODES[layer.blend as usize].1;
        let button = Button::new(label).selected(self.paint.choosing);
        let response = ui.add_sized([ui.available_width() - 76., 26.], button);
        let p = response.rect.right_center() - vec2(12., 1.);
        ui.painter().add(Shape::line(
            vec![p - vec2(4., 2.), p + vec2(0., 2.), p + vec2(4., -2.)],
            Stroke::new(1.5, TEXT),
        ));
        if response.clicked() {
            self.paint.choosing = !self.paint.choosing;
        }
        if ui.button("Rename").clicked() {
            self.start_rename();
        }
    }

    pub(super) fn paint_controls(&mut self, ui: &mut Ui) {
        let height = (ui.available_height() * 0.20).clamp(70., 150.);
        if self.paint.choosing {
            self.blend_choices(ui, height);
        } else {
            self.paint.picker(ui, &mut self.color, height);
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong("Layers");
            ui.colored_label(MUTED, self.doc.layers.len().to_string());
            let [w, h] = self.doc.size();
            if engine::fits(w, h, self.doc.layers.len() + 1) {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("+ Add").clicked() {
                        self.run(Cmd::Add)
                    }
                    if ui.button("Duplicate").clicked() {
                        self.run(Cmd::Duplicate)
                    }
                });
            }
        });
        let i = self.doc.active;
        let n = self.doc.layers.len();
        ui.horizontal(|ui| self.blend_row(ui));
        let mut alpha = self.doc.layers[i].opacity;
        ui.spacing_mut().slider_width = ui.available_width() - 116.;
        let slider = ui.add(opacity(&mut alpha, 0).text("Opacity"));
        if slider.changed() {
            if slider.drag_started()
                || slider.gained_focus()
                || !ui.data(|d| d.get_temp(slider.id).unwrap_or(false))
            {
                self.checkpoint();
                ui.data_mut(|d| d.insert_temp(slider.id, true));
            }
            self.doc.layers[i].opacity = alpha;
            self.texture = None;
        }
        if !slider.dragged() && !slider.has_focus() {
            ui.data_mut(|d| d.remove::<bool>(slider.id));
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 6.;
            if i + 1 < n && ui.button("Up").clicked() {
                self.run(Cmd::Raise)
            }
            if i > 0 && ui.button("Down").clicked() {
                self.run(Cmd::Lower)
            }
            if self.doc.can_merge_down() && ui.button("Merge").on_hover_text("Merge down").clicked()
            {
                self.run(Cmd::Merge)
            }
            if n > 1 && ui.button("Delete").clicked() {
                self.edit(Doc::remove)
            }
        });
        self.layers(ui);
    }

    fn layers(&mut self, ui: &mut Ui) {
        let n = self.doc.layers.len();
        let old = self.doc.active;
        let room = ui.available_height();
        let rows = if room >= 34. * n as f32 {
            n
        } else {
            ((room - 32.) / 34.).max(1.) as usize
        };
        let row_space = if rows < n { room - 32. } else { room };
        let step = (row_space / rows as f32).clamp(31., 41.);
        let page = (n - 1 - old) / rows;
        let end = n - page * rows;
        for j in (end.saturating_sub(rows)..end).rev() {
            let l = &self.doc.layers[j];
            let active = j == old;
            let ink = if active {
                ACCENT
            } else if l.visible {
                TEXT
            } else {
                MUTED
            };
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), step - 5.), Sense::hover());
            let (eye, body) = rect.split_left_right_at_x(rect.left() + 30.);
            let toggle = ui
                .interact(eye, ui.id().with(("eye", j)), Sense::click())
                .on_hover_text(if l.visible {
                    "Hide layer"
                } else {
                    "Show layer"
                });
            let row = ui
                .interact(body, ui.id().with(("layer", j)), Sense::click())
                .on_hover_text(&l.name);
            if active || row.hovered() || toggle.hovered() {
                ui.painter()
                    .rect_filled(rect, 5., if active { SELECTED } else { SURFACE });
            }
            let c = eye.center();
            let stroke = Stroke::new(1.4, if toggle.hovered() { ACCENT } else { ink });
            ui.painter().add(Shape::line(
                [
                    (-8, 0),
                    (-4, -4),
                    (0, -5),
                    (4, -4),
                    (8, 0),
                    (4, 4),
                    (0, 5),
                    (-4, 4),
                    (-8, 0),
                ]
                .map(|(x, y)| c + vec2(x as f32, y as f32))
                .to_vec(),
                stroke,
            ));
            if l.visible {
                ui.painter().circle_filled(c, 2.5, stroke.color);
            } else {
                ui.painter()
                    .line_segment([c - vec2(7., 7.), c + vec2(7., 7.)], stroke);
            }
            let thumb = Rect::from_center_size(body.left_center() + vec2(20., 0.), vec2(36., 24.));
            let texture = self.paint.thumb(ui, &l.pixels);
            ui.painter().image(
                texture,
                thumb,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
            ui.painter()
                .rect_stroke(thumb, 1., (1., LINE), StrokeKind::Outside);
            let text = body.shrink2(vec2(48., 0.));
            let title = ui.painter().layout(
                l.name.clone(),
                FontId::proportional(13.),
                ink,
                f32::INFINITY,
            );
            ui.painter().with_clip_rect(text).galley(
                text.left_center() - vec2(0., title.size().y / 2.),
                title,
                ink,
            );
            ui.painter().text(
                body.right_center() - vec2(7., 0.),
                Align2::RIGHT_CENTER,
                percent_label(l.opacity),
                FontId::monospace(11.),
                ink,
            );
            if row.clicked() {
                self.doc.active = j;
                if row.double_clicked() {
                    self.start_rename();
                }
            }
            if toggle.clicked() {
                self.edit(|d| d.layers[j].visible = !d.layers[j].visible)
            }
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
        if old != self.doc.active {
            self.finish = Default::default();
            self.panel.clear()
        }
    }
}

#[test]
fn blend_and_rename_undo_separately() {
    let ctx = Context::default();
    let mut editor = Editor::new(&ctx, None);
    editor.reset(Doc::new(3, 3), None);
    editor.edit(|d| d.layers[1].blend = Blend::SoftLight);
    editor.start_rename();
    let mut frame = |events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(260., 474.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                editor.controls(ui);
                assert!(ui.min_rect().width() <= 260.5);
            });
        });
    };
    frame(vec![]);
    frame(vec![Event::Text("Clouds".into())]);
    frame(vec![Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    assert_eq!(editor.doc.layers[1].name, "Clouds");
    editor.history(true);
    assert_eq!(editor.doc.layers[1].name, "Layer 1");
    assert_eq!(editor.doc.layers[1].blend, Blend::SoftLight);
    editor.history(true);
    assert_eq!(editor.doc.layers[1].blend, Blend::Normal);
    editor.history(false);
    assert_eq!(editor.doc.layers[1].blend, Blend::SoftLight);
}

#[test]
fn hex_accepts_web_colors_and_rejects_broken_input() {
    assert_eq!(parse_hex("#9Af"), Some([153, 170, 255]));
    assert_eq!(parse_hex(" 00B2cE "), Some([0, 178, 206]));
    for bad in ["", "##AAA", "#fe0f", "+abcdE", "é0000", "#00zx12"] {
        assert_eq!(parse_hex(bad), None);
    }
}
