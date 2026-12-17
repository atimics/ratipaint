use super::*;
use studio::Tab;

#[derive(Default)]
pub(super) struct Finder {
    pub open: bool,
    focus: bool,
    query: String,
    index: usize,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Cmd {
    Search,
    New,
    Open,
    Place,
    Paste,
    Save(bool),
    Export(bool),
    Undo,
    Redo,
    Resize,
    Rotate,
    Flip,
    Gray,
    Invert,
    Fit,
    Zoom(i8),
    PickTool(Tool),
    Panel(Tab),
    Effects,
    Filter(usize),
    Blend(engine::Blend),
    Rename,
    Add,
    Duplicate,
    Raise,
    Lower,
    Merge,
    Visibility,
    Enhance,
    Cutout,
    Outline,
    Shadow,
    Backdrop,
    Deselect,
    Crop,
    Heal,
}
use Cmd::*;

const SHORTCUTS: &[(Cmd, Key, bool)] = &[
    (Search, Key::K, false),
    (Open, Key::O, false),
    (New, Key::N, false),
    (Save(false), Key::S, false),
    (Save(true), Key::S, true),
    (Export(false), Key::E, false),
    (Export(true), Key::E, true),
    (Undo, Key::Z, false),
    (Redo, Key::Z, true),
    (Redo, Key::Y, false),
    (Fit, Key::Num0, false),
];

impl Cmd {
    pub(super) fn from_key(key: Key, shift: bool) -> Option<Self> {
        SHORTCUTS
            .iter()
            .find(|(_, k, s)| *k == key && *s == shift)
            .map(|&(cmd, _, _)| cmd)
    }

    pub(super) fn shortcut(self, ui: &Ui) -> String {
        if let PickTool(t) = self
            && let Some((_, _, key)) = TOOLS.iter().find(|(tool, _, _)| *tool == t)
        {
            return key.name().into();
        }
        match self {
            Crop => return "Enter".into(),
            Deselect => return "Esc".into(),
            _ => {}
        }
        let Some(&(_, key, shift)) = SHORTCUTS.iter().find(|(cmd, _, _)| *cmd == self) else {
            return String::new();
        };
        let modifiers = Modifiers {
            shift,
            ..Modifiers::COMMAND
        };
        ui.ctx()
            .format_shortcut(&KeyboardShortcut::new(modifiers, key))
    }

    pub(super) fn hint(self, ui: &Ui, label: &str) -> String {
        format!("{label}  ·  {}", self.shortcut(ui))
    }
}

const ITEMS: &[(Cmd, &str, &str)] = &[
    (
        Panel(Tab::Photo),
        "Photo adjustments",
        "light contrast color saturation warmth detail",
    ),
    (Effects, "Effects", "filters stylize recipe presets"),
    (
        Panel(Tab::Design),
        "Design",
        "text watermark border frame gradient collage",
    ),
    (
        Panel(Tab::Paint),
        "Paint & layers",
        "color swatches hex rgb opacity",
    ),
    (Panel(Tab::Batch), "Batch export", "zip convert sizes"),
    #[cfg(target_arch = "wasm32")]
    (Panel(Tab::Ai), "AI", "model generate edit"),
    (Enhance, "Enhance", "auto contrast"),
    (Cutout, "Remove background", "cutout transparent"),
    (Resize, "Resize image", "scale dimensions"),
    (Rotate, "Rotate clockwise", "90 degrees"),
    (Flip, "Flip horizontally", "mirror"),
    (Gray, "Grayscale", "black and white monochrome"),
    (Invert, "Invert colors", "negative"),
    (Crop, "Crop selection", "trim"),
    (Heal, "Heal selection", "remove object"),
    (Deselect, "Deselect", "clear selection"),
    (Outline, "Outline subject", "stroke"),
    (Shadow, "Drop shadow", "effect"),
    (Backdrop, "Add backdrop", "background color"),
    (Rename, "Rename layer", "title"),
    (Add, "New layer", "add transparent"),
    (Duplicate, "Duplicate layer", "copy"),
    (Visibility, "Toggle layer visibility", "hide show"),
    (Raise, "Raise layer", "move up"),
    (Lower, "Lower layer", "move down"),
    (Merge, "Merge layer down", "combine"),
    (Undo, "Undo", "history"),
    (Redo, "Redo", "history"),
    (Fit, "Fit to window", "zoom"),
    (Zoom(0), "Actual size", "zoom 100%"),
    (Zoom(1), "Zoom in", "magnify"),
    (Zoom(-1), "Zoom out", "reduce"),
    (New, "New canvas", "create"),
    (Open, "Open file", "import"),
    (Place, "Place image", "import as layer"),
    (Paste, "Paste", "clipboard"),
    (Save(false), "Save project", "rpaint download"),
    #[cfg(not(target_arch = "wasm32"))]
    (Save(true), "Save project as", "copy"),
    (Export(false), "Export PNG", "download"),
    (Export(true), "Export JPEG", "jpg download"),
];

fn matches(editor: &Editor, query: &str) -> Vec<(Cmd, &'static str)> {
    let query = query.to_lowercase();
    let mut found = ITEMS
        .iter()
        .copied()
        .chain(TOOLS.map(|(t, label, _)| {
            (
                PickTool(t),
                label,
                match t {
                    Tool::Pick => "tool eyedropper color sample",
                    Tool::Select => "tool rectangle crop selection",
                    Tool::Pan => "tool hand",
                    _ => "tool",
                },
            )
        }))
        .chain(
            effects::names()
                .enumerate()
                .map(|(i, label)| (Filter(i), label, "effect recipe filter")),
        )
        .chain(engine::Blend::MODES.map(|(mode, name)| (Blend(mode), name, "layer blend mode")))
        .filter(|(cmd, _, _)| editor.available(*cmd))
        .filter_map(|(cmd, label, hints)| {
            let title = label.to_lowercase();
            let keys = format!("{title} {hints}");
            query
                .split_whitespace()
                .all(|w| keys.contains(w))
                .then_some((!title.starts_with(query.trim()), cmd, label))
        })
        .collect::<Vec<_>>();
    found.sort_by_key(|entry| entry.0);
    found
        .into_iter()
        .map(|(_, cmd, title)| (cmd, title))
        .collect()
}

impl Editor {
    pub(super) fn available(&self, cmd: Cmd) -> bool {
        let d = &self.doc;
        let i = d.active;
        let n = d.layers.len();
        let [w, h] = d.size();
        let add = engine::fits(w, h, n + 1);
        let shown = d.layers[i].visible && d.layers[i].opacity != 0;
        match cmd {
            Undo => !self.undo.is_empty(),
            Redo => !self.redo.is_empty(),
            Add | Place | Duplicate => add,
            Paste => add && self.has_copy(),
            Raise => i + 1 < n,
            Lower => i > 0,
            Merge => d.can_merge_down(),
            Filter(_) => shown && self.effects.can_add(),
            Blend(mode) => d.layers[i].blend != mode,
            Deselect | Crop => self.crop.is_some(),
            Heal => shown && self.crop.is_some(),
            Outline | Shadow | Backdrop => shown && add,
            Gray | Invert | Enhance | Cutout => shown,
            _ => true,
        }
    }

    pub(super) fn run(&mut self, cmd: Cmd) {
        if self.pending.is_some() || !self.available(cmd) {
            return;
        }
        if self.search.open {
            self.search = Default::default();
            self.inspector = false;
        }
        match cmd {
            Search => {
                self.search.open = true;
                self.search.focus = true;
                self.inspector = true;
            }
            New => self.request(Action::New),
            Open => self.browse(),
            Place => self.place_file(),
            Paste => self.paste(),
            Save(shift) => {
                self.write(false, shift);
            }
            Export(jpg) => {
                self.write(true, jpg);
            }
            Undo | Redo => self.history(cmd == Undo),
            Resize => self.request(Action::Resize),
            Rotate => {
                self.edit(Doc::rotate);
                self.zoom = 0.;
            }
            Flip => self.edit(Doc::flip),
            Gray => self.edit(Doc::grayscale),
            Invert => self.edit(Doc::invert),
            Fit => self.zoom = 0.,
            Zoom(0) => {
                self.fit = false;
                self.zoom = 1.;
                self.pan = Vec2::ZERO;
            }
            Zoom(step) => {
                let old = self.zoom.max(0.01);
                self.zoom = (old * if step > 0 { 1.25 } else { 0.8 }).clamp(0.01, 64.);
                self.fit = false;
                self.pan *= self.zoom / old;
            }
            PickTool(t) => {
                self.tool = t;
                self.inspector = false;
                self.crop = None
            }
            Effects | Panel(_) => {
                self.panel.tab = if let Panel(tab) = cmd {
                    tab
                } else {
                    Tab::Photo
                };
                self.panel.effects = cmd == Effects;
                self.inspector = true;
            }
            Filter(index) => {
                self.effects.add(index);
                self.run(Effects);
            }
            Blend(mode) => self.edit(|d| d.layers[d.active].blend = mode),
            Rename => {
                self.run(Panel(Tab::Paint));
                self.start_rename();
            }
            Add => self.edit(Doc::add),
            Duplicate => self.edit(Doc::duplicate),
            Raise | Lower => self.edit(|d| d.move_layer(cmd == Raise)),
            Merge => self.edit(Doc::merge_down),
            Visibility => self.edit(|d| d.layers[d.active].visible = !d.layers[d.active].visible),
            Enhance => self.apply_photo(Doc::enhance),
            Cutout => {
                let tolerance = self.panel.tolerance;
                self.try_edit(|d| d.cutout(tolerance), "No edge background found")
            }
            Outline | Backdrop | Shadow => {
                let color = self.color;
                self.edit(|d| match cmd {
                    Outline => d.outline(8, color),
                    Backdrop => d.backdrop(color),
                    _ => d.shadow(8, 8, 128),
                });
            }
            Deselect => self.crop = None,
            Crop => {
                let rect = self.crop.unwrap();
                self.edit(|d| d.crop(rect));
                self.zoom = 0.;
                self.tool = Brush
            }
            Heal => {
                let rect = self.crop.unwrap();
                self.try_edit(
                    |d| d.heal(rect),
                    "Select a smaller area with pixels around it",
                )
            }
        }
    }

    pub(super) fn search_button(&mut self, ui: &mut Ui, mobile: bool) {
        let wide = !mobile && ui.ctx().screen_rect().width() >= 1080.;
        let width = if mobile {
            30.
        } else if wide {
            134.
        } else {
            81.
        };
        let (rect, res) = ui.allocate_exact_size(vec2(width, 30.), Sense::click());
        ui.painter()
            .rect_filled(rect, 6., if self.search.open { SELECTED } else { BG });
        ui.painter().rect_stroke(
            rect,
            6.,
            (1., if res.hovered() { ACCENT } else { LINE }),
            StrokeKind::Inside,
        );
        if wide {
            let badge = Rect::from_center_size(rect.right_center() - vec2(29., 0.), vec2(46., 20.));
            ui.painter().rect_filled(badge, 4., SURFACE);
            ui.painter().text(
                badge.center(),
                Align2::CENTER_CENTER,
                Cmd::Search.shortcut(ui),
                FontId::proportional(11.),
                TEXT,
            );
        }
        let ink = if self.search.open || res.hovered() {
            ACCENT
        } else {
            TEXT
        };
        let center = rect.left_center() + vec2(12., -1.);
        ui.painter().circle_stroke(center, 5., (1.6, ink));
        ui.painter()
            .line_segment([center + vec2(4., 4.), center + vec2(9., 9.)], (1.6, ink));
        if !mobile {
            ui.painter().text(
                rect.left_center() + vec2(29., 0.),
                Align2::LEFT_CENTER,
                "Search",
                FontId::proportional(13.),
                ink,
            );
        }
        if res
            .on_hover_text(Cmd::Search.hint(ui, "Search commands"))
            .clicked()
        {
            if self.search.open {
                self.search = Default::default();
                self.inspector = false;
            } else {
                self.run(Cmd::Search)
            }
        }
    }

    pub(super) fn search_controls(&mut self, ui: &mut Ui) {
        let id = ui.id().with("commands");
        let focused =
            self.search.focus || ui.memory(|m| m.has_focus(id)) || !ui.ctx().wants_keyboard_input();
        let key = |k| focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if key(Key::Escape) {
            self.search = Default::default();
            self.inspector = false;
            ui.memory_mut(|m| m.surrender_focus(id));
            return;
        }
        let (prev, next, enter) = (key(Key::ArrowUp), key(Key::ArrowDown), key(Key::Enter));
        ui.horizontal(|ui| {
            let response = ui.add(
                TextEdit::singleline(&mut self.search.query)
                    .id(id)
                    .desired_width(ui.available_width() - 66.)
                    .hint_text("Search commands"),
            );
            if self.search.focus || next || prev {
                response.request_focus();
                self.search.focus = false
            }
            if response.changed() {
                self.search.index = 0
            }
            if ui.button("Close").clicked() {
                self.search = Default::default();
                self.inspector = false;
            }
        });
        if !self.search.open {
            return;
        }
        let list = matches(self, &self.search.query);
        let n = list.len();
        if n == 0 {
            ui.label("No matching commands");
            return;
        }
        let rows = ((ui.available_height() - 42.) / 37.).max(1.) as usize;
        let index = &mut self.search.index;
        *index = (*index + n + usize::from(next) - usize::from(prev)) % n;
        let first = (*index / rows) * rows;
        let mut run = enter.then_some(list[*index].0);
        for (i, &(cmd, label)) in list.iter().enumerate().skip(first).take(rows) {
            let text = if i == *index {
                RichText::new(label).color(ACCENT)
            } else {
                RichText::new(label)
            };
            let shortcut = cmd.shortcut(ui);
            let shortcut = if shortcut.is_empty() { " " } else { &shortcut };
            if ui
                .add_sized(
                    [ui.available_width(), 30.],
                    Button::new(text)
                        .selected(i == *index)
                        .shortcut_text(RichText::new(shortcut).color(MUTED).size(12.)),
                )
                .clicked()
            {
                run = Some(cmd)
            }
        }
        if rows < n {
            ui.horizontal(|ui| {
                ui.label(format!("{} / {}", first / rows + 1, n.div_ceil(rows)));
                if first > 0 && ui.button("Previous").clicked() {
                    *index = first - rows
                }
                if first + rows < n && ui.button("Next").clicked() {
                    *index = first + rows
                }
            });
        }
        if let Some(cmd) = run {
            ui.memory_mut(|m| m.surrender_focus(id));
            self.run(cmd);
        }
    }
}

#[test]
fn registry_matches_aliases_and_guards() {
    let mut app = Editor::new(&Context::default(), None);
    app.reset(Doc::new(9, 7), None);
    assert!(matches(&app, "eyedropper")[0].0 == PickTool(Tool::Pick));
    assert!(matches!(matches(&app, "HALFtone")[0].0, Filter(_)));
    for (i, name) in effects::names().enumerate() {
        assert!(matches(&app, name).iter().any(|(cmd, _)| *cmd == Filter(i)));
    }
    app.run(Blend(engine::Blend::Screen));
    assert!(!app.available(Blend(engine::Blend::Screen)));
    app.run(Undo);
    assert!(matches(&app, "heal").is_empty());
    app.crop = Some([0, 0, 2, 2]);
    assert!(matches(&app, "heal")[0].0 == Heal);
    app.run(Visibility);
    assert!(matches(&app, "invert").is_empty());
    app.run(Undo);
    app.run(Rotate);
    assert_eq!(app.doc.size(), [7, 9]);
    app.run(Undo);
    assert_eq!(app.doc.size(), [9, 7]);
    app.run(Resize);
    app.run(Search);
    assert!(!app.search.open);
}

#[test]
fn search_uses_keys_without_invoking_brush_shortcuts() {
    let ctx = Context::default();
    let mut app = Editor::new(&ctx, None);
    app.reset(Doc::new(9, 7), None);
    let key = |key, modifiers| Event::Key {
        key,
        physical_key: None,
        modifiers,
        pressed: true,
        repeat: false,
    };
    let mut frame = |events| {
        let _ = ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1180., 780.))),
                ..Default::default()
            },
            |ctx| app.frame(ctx),
        );
    };
    frame(vec![key(Key::K, Modifiers::COMMAND)]);
    frame(vec![
        key(Key::E, Modifiers::NONE),
        Event::Text("rotate".into()),
    ]);
    frame(vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(app.tool == Tool::Brush);
    assert!(!app.search.open);
    assert_eq!(app.doc.size(), [7, 9]);
}
