use super::*;
use image::RgbaImage;

const MAX_STEPS: usize = 6;
struct Effect {
    name: &'static str,
    parameter: &'static str,
    range: std::ops::RangeInclusive<i32>,
    initial: i32,
    run: fn(&mut Doc, i32),
}

const fn effect(
    name: &'static str,
    parameter: &'static str,
    range: std::ops::RangeInclusive<i32>,
    initial: i32,
    run: fn(&mut Doc, i32),
) -> Effect {
    Effect {
        name,
        parameter,
        range,
        initial,
        run,
    }
}

static REGISTRY: &[Effect] = &[
    effect("Posterize", "Levels", 2..=32, 5, posterize),
    effect("Pixelate", "Pixels", 2..=128, 12, |d, n| {
        blocks(d, n, false)
    }),
    effect("Halftone", "Pixels", 3..=64, 9, |d, n| blocks(d, n, true)),
    effect("Threshold", "Level", 1..=255, 128, threshold),
    effect("Edges", "Gain", 1..=8, 2, |d, n| relief(d, n, false)),
    effect("Emboss", "Depth", 1..=8, 2, |d, n| relief(d, n, true)),
    effect("Contrast", "Percent", -100..=100, 25, |d, n| {
        d.adjust(0, n, 0, 0)
    }),
    effect("Saturation", "Percent", -100..=100, 30, |d, n| {
        d.adjust(0, 0, n, 0)
    }),
    effect("Warmth", "Percent", -100..=100, 20, |d, n| {
        d.adjust(0, 0, 0, n)
    }),
];

fn pixels(doc: &mut Doc) -> &mut RgbaImage {
    Arc::make_mut(&mut doc.layers[doc.active].pixels)
}

fn gray([r, g, b, _]: [u8; 4]) -> i32 {
    (54 * i32::from(r) + 183 * i32::from(g) + 19 * i32::from(b) + 128) >> 8
}

fn posterize(doc: &mut Doc, levels: i32) {
    let steps = levels - 1;
    let table: [u8; 256] = std::array::from_fn(|v| {
        let index = (v as i32 * steps + 127) / 255;
        ((index * 255 + steps / 2) / steps) as u8
    });
    for p in pixels(doc).pixels_mut().filter(|p| p[3] != 0) {
        for c in &mut p.0[..3] {
            *c = table[*c as usize];
        }
    }
}

fn threshold(doc: &mut Doc, level: i32) {
    for p in pixels(doc).pixels_mut().filter(|p| p[3] != 0) {
        let color = if gray(p.0) >= level { 255 } else { 0 };
        p.0[..3].fill(color);
    }
}

fn blocks(doc: &mut Doc, size: i32, dots: bool) {
    let image = pixels(doc);
    let (w, h) = image.dimensions();
    for y in (0..h).step_by(size as usize) {
        for x in (0..w).step_by(size as usize) {
            let right = (x + size as u32).min(w);
            let bottom = (y + size as u32).min(h);
            let mut sum = [0; 3];
            let mut total = 0;
            for j in y..bottom {
                for i in x..right {
                    let p = image[(i, j)].0.map(u32::from);
                    for c in 0..3 {
                        sum[c] += p[c] * p[3];
                    }
                    total += p[3];
                }
            }
            if total == 0 {
                continue;
            }
            let [r, g, b] = sum.map(|v| ((v + total / 2) / total) as u8);
            let ink = 1. - gray([r, g, b, 255]) as f32 / 255.;
            let radius = (ink.min(1. - ink) / std::f32::consts::PI).sqrt();
            for j in y..bottom {
                for i in x..right {
                    let p = &mut image[(i, j)];
                    if p[3] == 0 {
                        continue;
                    }
                    if dots {
                        let axis = |v: u32, len: u32| {
                            let z = ((v as f32 + 0.5) / len as f32 - 0.5).abs();
                            if ink > 0.5 { 0.5 - z } else { z }
                        };
                        let u = axis(i - x, right - x);
                        let v = axis(j - y, bottom - y);
                        let dot =
                            ((radius - (u * u + v * v).sqrt()) * size as f32 + 0.5).clamp(0., 1.);
                        let white = if ink > 0.5 { dot } else { 1. - dot };
                        p.0[..3].fill(if ink == 0. {
                            255
                        } else {
                            (255. * white).round() as u8
                        });
                    } else {
                        p.0[..3].copy_from_slice(&[r, g, b]);
                    }
                }
            }
        }
    }
}

fn relief(doc: &mut Doc, strength: i32, emboss: bool) {
    let src = doc.layers[doc.active].pixels.clone();
    let (w, h) = src.dimensions();
    for (x, y, p) in pixels(doc).enumerate_pixels_mut() {
        if p[3] == 0 {
            continue;
        }
        let center = gray(p.0);
        let sample = |x, y| {
            let q = src[(x, y)];
            center + (gray(q.0) - center) * i32::from(q[3]) / 255
        };
        let (l, r) = (x.saturating_sub(1), (x + 1).min(w - 1));
        let (t, b) = (y.saturating_sub(1), (y + 1).min(h - 1));
        let a = sample(r, b) - sample(l, t);
        let c = sample(r, t) - sample(l, b);
        let dx = a + c + 2 * (sample(r, y) - sample(l, y));
        let dy = a - c + 2 * (sample(x, b) - sample(x, t));
        let tone = if emboss {
            128 + (dx + dy) * strength / 8
        } else {
            (dx.abs() + dy.abs()) * strength / 4
        };
        p.0[..3].fill(tone.clamp(0, 255) as u8);
    }
}

#[derive(Clone)]
struct Step {
    effect: &'static Effect,
    value: i32,
}

fn parse(recipe: &str) -> Result<Vec<Step>, &'static str> {
    let mut words = recipe.split_whitespace();
    if recipe.len() > 180 || words.next() != Some("RP1") {
        return Err("Paste an RP1 recipe");
    }
    let mut steps = Vec::new();
    for word in words {
        if steps.len() == MAX_STEPS {
            return Err("Use up to six effects");
        }
        let (name, number) = word.split_once('=').ok_or("Invalid effect")?;
        let effect = REGISTRY
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
            .ok_or("Unknown effect")?;
        let value = number
            .parse()
            .ok()
            .filter(|v| effect.range.contains(v))
            .ok_or("Invalid effect value")?;
        steps.push(Step { effect, value });
    }
    if steps.is_empty() {
        return Err("Recipe has no effects");
    }
    Ok(steps)
}

#[derive(Default)]
pub(crate) struct Effects {
    steps: Vec<Step>,
    input: String,
    pub(crate) holding: bool,
}

pub(super) fn names() -> impl Iterator<Item = &'static str> {
    REGISTRY.iter().map(|effect| effect.name)
}

impl Effects {
    pub(super) fn can_add(&self) -> bool {
        self.steps.len() < MAX_STEPS
    }

    pub(super) fn add(&mut self, index: usize) {
        if self.can_add()
            && let Some(effect) = REGISTRY.get(index)
        {
            self.steps.push(Step {
                effect,
                value: effect.initial,
            });
        }
    }

    fn recipe(&self) -> String {
        self.steps.iter().fold("RP1".to_owned(), |s, step| {
            format!("{s} {}={}", step.effect.name, step.value)
        })
    }

    fn render(&self, doc: &Doc, rect: Option<[u32; 4]>) -> Option<Doc> {
        let layer = &doc.layers[doc.active];
        if !layer.visible || layer.opacity == 0 || self.steps.is_empty() {
            return None;
        }
        if let Some([x, y, w, h]) = rect {
            let [width, height] = doc.size();
            if w == 0 || h == 0 || x.saturating_add(w) > width || y.saturating_add(h) > height {
                return None;
            }
        }
        let mut next = doc.clone();
        studio::selected(&mut next, rect, |target| {
            for s in &self.steps {
                (s.effect.run)(target, s.value);
            }
        });
        Some(next)
    }

    pub(crate) fn preview_doc(&self, doc: &Doc, rect: Option<[u32; 4]>) -> Option<Doc> {
        if !self.holding {
            return None;
        }
        self.render(doc, rect)
    }
    #[cfg(test)]
    fn preview(&self, doc: &Doc, rect: Option<[u32; 4]>) -> Option<RgbaImage> {
        self.preview_doc(doc, rect).map(|d| d.composite())
    }

    fn add_controls(&mut self, ui: &mut Ui) {
        if self.steps.len() == MAX_STEPS {
            ui.colored_label(MUTED, "Six effects · remove one to add another");
            return;
        }
        ui.strong("Add effect");
        let width = (ui.available_width() - ui.spacing().item_spacing.x * 2.) / 3.;
        for (row, group) in REGISTRY.chunks(3).enumerate() {
            ui.horizontal(|ui| {
                for (column, effect) in group.iter().enumerate() {
                    if ui
                        .add_sized([width, 23.], Button::new(effect.name))
                        .clicked()
                    {
                        self.add(row * 3 + column);
                    }
                }
            });
        }
        if self.steps.is_empty() {
            ui.separator();
            ui.strong("Presets");
            ui.horizontal(|ui| {
                for (name, text) in [
                    ("Print", "RP1 Contrast=40 Halftone=8"),
                    ("Neon", "RP1 Saturation=75 Posterize=4"),
                    ("Sketch", "RP1 Edges=2 Threshold=96"),
                ] {
                    if ui.add_sized([width, 23.], Button::new(name)).clicked() {
                        self.steps = parse(text).unwrap();
                    }
                }
            });
        }
    }

    fn stack_controls(&mut self, ui: &mut Ui) {
        let mut remove = None;
        let mut up = None;
        for (i, s) in self.steps.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [84., 22.],
                        Label::new(format!("{}  {}", i + 1, s.effect.name)).truncate(),
                    );
                    let mut value = DragValue::new(&mut s.value).range(s.effect.range.clone());
                    if s.effect.parameter == "Percent" {
                        value = value.suffix("%");
                    } else {
                        value = value.prefix(format!("{} ", s.effect.parameter));
                    }
                    ui.add_sized([ui.available_width() - 65., 22.], value);
                    if i > 0 {
                        if ui.button("Up").on_hover_text("Move earlier").clicked() {
                            up = Some(i);
                        }
                    } else {
                        ui.add_space(32.);
                    }
                    if ui.button("×").on_hover_text("Remove effect").clicked() {
                        remove = Some(i);
                    }
                })
            });
        }
        if let Some(i) = up {
            self.steps.swap(i - 1, i);
        }
        if let Some(i) = remove {
            self.steps.remove(i);
        }
    }

    fn recipe_controls(&mut self, ui: &mut Ui, status: &mut String) {
        ui.horizontal(|ui| {
            let text = TextEdit::singleline(&mut self.input)
                .hint_text("Paste recipe")
                .char_limit(180);
            let width = ui.available_width() - 108.;
            ui.add_sized([width, 24.], text.desired_width(width));
            if !self.input.trim().is_empty() && ui.button("Load").clicked() {
                match parse(self.input.trim()) {
                    Ok(steps) => {
                        self.steps = steps;
                        self.input.clear();
                        status.clear();
                    }
                    Err(message) => *status = message.into(),
                }
            }
            if !self.steps.is_empty() && ui.button("Copy").on_hover_text("Copy recipe").clicked() {
                ui.ctx().copy_text(self.recipe());
            }
        });
    }
}

impl Editor {
    fn apply_stack(&mut self) {
        let rect = self.crop;
        if let Some(next) = self.effects.render(&self.doc, rect)
            && next.layers[next.active].pixels != self.doc.layers[self.doc.active].pixels
        {
            self.edit(|d| *d = next);
            self.crop = rect;
        } else {
            self.status = "No pixels changed".into();
        }
    }

    pub(crate) fn effects_controls(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(4., 4.);
        ui.spacing_mut().button_padding = vec2(5., 3.);
        ui.spacing_mut().interact_size = vec2(22., 23.);
        let layer = &self.doc.layers[self.doc.active];
        let label = if self.crop.is_some() {
            "Selection"
        } else {
            &layer.name
        };
        let mut back = false;
        ui.horizontal(|ui| {
            back = ui.button("Back").clicked();
            ui.add(
                Label::new(RichText::new(format!("Effects · {label}")).color(ACCENT)).truncate(),
            );
        });
        let mut hold = false;
        if back {
            self.panel.effects = false;
        } else if !layer.visible || layer.opacity == 0 {
            ui.label("Choose a visible layer");
        } else {
            self.effects.add_controls(ui);
            ui.separator();
            self.effects.stack_controls(ui);
            if !self.effects.steps.is_empty() {
                ui.horizontal(|ui| {
                    let [w, h] = self.doc.size();
                    let area = self.crop.map_or(w * h, |[_, _, w, h]| w * h) as usize;
                    let budget = if cfg!(target_arch = "wasm32") {
                        18_000_000
                    } else {
                        42_000_000
                    };
                    if ui.ctx().screen_rect().width() >= 860.
                        && area * self.effects.steps.len() <= budget
                    {
                        hold = ui.button("Hold preview").is_pointer_button_down_on();
                    }
                    if ui
                        .add(Button::new(RichText::new("Apply").color(BG)).fill(ACCENT))
                        .clicked()
                    {
                        self.apply_stack();
                    }
                    if ui.button("Clear").clicked() {
                        self.effects.steps.clear();
                    }
                });
            }
            ui.separator();
            self.effects.recipe_controls(ui, &mut self.status);
        }
        if hold != self.effects.holding {
            self.effects.holding = hold;
            self.texture = None;
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn portable_bounded_recipes() {
        let text = "RP1 Warmth=-80 Contrast=15 Posterize=2 Halftone=4";
        let filters = Effects {
            steps: parse(text).unwrap(),
            ..Default::default()
        };
        assert_eq!(filters.recipe(), text);
        for bad in [
            "RP1",
            "RP2 Edges=1",
            "RP1 Unknown=1",
            "RP1 Pixelate=0",
            "RP1 Posterize=33",
            "RP1 script()",
            "RP1 Contrast=1 Contrast=2 Contrast=3 Contrast=4 Contrast=5 Contrast=6 Contrast=7",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn selection_preview_equals_single_undoable_apply() {
        let mut app = Editor::new(&Context::default(), None);
        let mut original = Doc::new(7, 5);
        original.fill([0, 0], [120, 150, 190, 190]);
        app.reset(original.clone(), None);
        let selection = Some([1, 1, 2, 2]);
        app.crop = selection;
        app.effects.steps = parse("RP1 Contrast=40 Posterize=4").unwrap();
        assert!(app.effects.preview(&app.doc, selection).is_none());
        app.effects.holding = true;
        let preview = app.effects.preview(&app.doc, selection).unwrap();
        assert_eq!(app.doc.composite(), original.composite());
        assert!(app.undo.is_empty());
        app.effects.holding = false;
        app.apply_stack();
        assert_eq!(app.doc.composite(), preview);
        assert_eq!(app.crop, selection);
        assert_eq!(app.undo.len(), 1);
        for (x, y, p) in original.composite().enumerate_pixels() {
            assert_eq!(
                *p != preview[(x, y)],
                (1..3).contains(&x) && (1..3).contains(&y)
            );
        }
        app.history(true);
        assert_eq!(app.doc.composite(), original.composite());
    }

    #[test]
    fn filters_preserve_alpha_and_hidden_data() {
        let mut doc = Doc::new(7, 6);
        doc.fill([0, 0], [92, 101, 68, 160]);
        pixels(&mut doc)[(2, 1)] = Rgba([255, 123, 45, 0]);
        for effect in REGISTRY {
            let mut copy = doc.clone();
            (effect.run)(&mut copy, effect.initial);
            for (before, after) in doc.layers[1]
                .pixels
                .pixels()
                .zip(copy.layers[1].pixels.pixels())
            {
                assert_eq!(before[3], after[3]);
                if before[3] == 0 {
                    assert_eq!(before, after);
                }
            }
            if effect.name == "Pixelate" {
                assert_eq!(doc.layers[1].pixels, copy.layers[1].pixels);
            }
        }
        doc.layers[1].visible = false;
        let fx = Effects {
            steps: parse("RP1 Posterize=3").unwrap(),
            ..Default::default()
        };
        assert!(fx.render(&doc, None).is_none());
    }

    #[test]
    fn stack_order_and_spatial_filters() {
        let mut doc = Doc::new(8, 8);
        doc.fill([0, 0], [0, 0, 0, 255]);
        for y in 0..8 {
            for x in 4..8 {
                pixels(&mut doc)[(x, y)] = Rgba([255; 4]);
            }
        }
        let mut lines = doc.clone();
        relief(&mut lines, 2, false);
        assert_eq!(pixels(&mut lines)[(0, 0)][0], 0);
        assert_eq!(pixels(&mut lines)[(3, 3)][0], 255);
        blocks(&mut doc, 8, true);
        assert!(pixels(&mut doc)[(4, 4)][0] < pixels(&mut doc)[(0, 0)][0]);
        let mut fx = Effects {
            steps: parse("RP1 Threshold=128 Pixelate=8").unwrap(),
            ..Default::default()
        };
        let a = fx.render(&doc, None).unwrap();
        fx.steps.reverse();
        assert_ne!(a.composite(), fx.render(&doc, None).unwrap().composite());
    }

    #[test]
    fn fits_sidebar() {
        let ctx = Context::default();
        let mut app = Editor::new(&ctx, None);
        app.effects.input = "RP1 Posterize=3".into();
        for n in 0..=MAX_STEPS {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 415.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    let rect = ui
                        .scope(|ui| {
                            ui.set_max_width(260.);
                            app.effects_controls(ui);
                        })
                        .response
                        .rect;
                    assert!(
                        rect.width() <= 260.5 && rect.height() <= 415.5,
                        "{n} steps {rect:?}"
                    );
                });
            });
            app.effects
                .steps
                .push(parse("RP1 Saturation=-100").unwrap().remove(0));
        }
    }
}
