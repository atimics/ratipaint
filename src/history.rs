use super::{Doc, Editor};
use image::RgbaImage;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

const TILE: u32 = 32;
const STEPS: usize = 80;
const BUDGET: usize = if cfg!(target_arch = "wasm32") {
    64 << 20
} else {
    256 << 20
};

pub(super) struct Snapshot {
    revision: u64,
    change: Change,
}

enum Change {
    Document(Doc),
    Stroke(Stroke),
}

struct Stroke {
    layer: usize,
    active: usize,
    tiles: HashMap<[u32; 2], Box<[u8]>>,
    bytes: usize,
}

fn rows([w, h]: [u32; 2], [x, y]: [u32; 2]) -> impl Iterator<Item = std::ops::Range<usize>> {
    let width = (w - x).min(TILE) as usize * 4;
    (y..(y + TILE).min(h)).map(move |line| {
        let offset = (line * w + x) as usize * 4;
        offset..offset + width
    })
}

impl Stroke {
    fn capture(&mut self, image: &RgbaImage, from: [i32; 2], to: [i32; 2], diameter: u32) -> bool {
        let before = self.bytes;
        let [w, h] = image.dimensions().into();
        let [x0, y0] = from.map(f64::from);
        let [x1, y1] = to.map(f64::from);
        let r = (f64::from(diameter) + 1.) / 2.;
        let at_y = |y: f64| x0 + (x1 - x0) * ((y - y0) / (y1 - y0)).clamp(0., 1.);
        let first = |v: f64| (v as u32 / TILE) * TILE;
        let top = first(y0.min(y1) - r);
        let bottom = ((y0.max(y1) + r) as u32).min(h - 1);
        for y in (top..=bottom).step_by(TILE as usize) {
            let (a, b) = if y0 == y1 {
                (x0, x1)
            } else {
                (at_y(f64::from(y) - r), at_y(f64::from(y + TILE - 1) + r))
            };
            let left = first(a.min(b) - r);
            let right = ((a.max(b) + r) as u32).min(w - 1);
            for x in (left..=right).step_by(TILE as usize) {
                self.tiles.entry([x, y]).or_insert_with(|| {
                    let size = ((w - x).min(TILE) * (h - y).min(TILE) * 4) as usize;
                    let mut data = Vec::with_capacity(size);
                    for range in rows([w, h], [x, y]) {
                        data.extend_from_slice(&image.as_raw()[range]);
                    }
                    self.bytes += size;
                    data.into_boxed_slice()
                });
            }
        }
        before != self.bytes
    }

    fn swap(&mut self, doc: &mut Doc) {
        let size = doc.size();
        let pixels = Arc::make_mut(&mut doc.layers[self.layer].pixels)
            .as_flat_samples_mut()
            .samples;
        for (&origin, tile) in &mut self.tiles {
            let mut offset = 0;
            for range in rows(size, origin) {
                let end = offset + range.len();
                pixels[range].swap_with_slice(&mut tile[offset..end]);
                offset = end;
            }
        }
        std::mem::swap(&mut self.active, &mut doc.active);
    }
}

impl Snapshot {
    pub(super) fn document(&self) -> Option<&Doc> {
        match &self.change {
            Change::Document(doc) => Some(doc),
            Change::Stroke(_) => None,
        }
    }

    fn bytes(&self, seen: &mut HashSet<*const RgbaImage>) -> usize {
        match &self.change {
            Change::Stroke(stroke) => stroke.bytes,
            Change::Document(doc) => doc
                .layers
                .iter()
                .filter(|l| seen.insert(Arc::as_ptr(&l.pixels)))
                .map(|l| l.pixels.len())
                .sum(),
        }
    }
}

fn trim(live: Option<&Doc>, first: &mut Vec<Snapshot>, second: &mut Vec<Snapshot>, budget: usize) {
    let current = || {
        live.into_iter()
            .flat_map(|doc| &doc.layers)
            .map(|layer| Arc::as_ptr(&layer.pixels))
            .collect::<HashSet<_>>()
    };
    let mut seen = current();
    let mut remaining = budget;
    let mut steps = STEPS;
    let mut prune = |stack: &mut Vec<Snapshot>, seen: &mut HashSet<_>| {
        let mut keep = 0;
        for entry in stack.iter().rev().take(steps) {
            let bytes = entry.bytes(seen);
            if bytes > remaining && steps != STEPS {
                break;
            }
            remaining = remaining.saturating_sub(bytes);
            steps -= 1;
            keep += 1;
        }
        stack.drain(..stack.len() - keep);
    };
    let before = first.len();
    prune(first, &mut seen);
    if !second.is_empty() && before != first.len() {
        // The rejected snapshot may have inserted pixels shared by the other stack.
        seen = current();
        for entry in first.iter() {
            entry.bytes(&mut seen);
        }
    }
    prune(second, &mut seen);
}

impl Editor {
    pub(super) fn trim_history(&mut self) {
        trim(
            cfg!(target_arch = "wasm32").then_some(&self.doc),
            &mut self.undo,
            &mut self.redo,
            BUDGET,
        );
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(super) fn trim_for_inference(&mut self) {
        trim(Some(&self.doc), &mut self.undo, &mut self.redo, 16 << 20);
    }

    fn record(&mut self, change: Change) {
        self.invalidate();
        self.status.clear();
        self.undo.push(Snapshot {
            change,
            revision: self.rev,
        });
        self.counter += 1;
        self.rev = self.counter;
        self.redo.clear();
        self.trim_history();
    }

    pub(super) fn checkpoint(&mut self) {
        self.record(Change::Document(self.doc.clone()));
    }

    pub(super) fn start_stroke(&mut self) {
        self.record(Change::Stroke(Stroke {
            layer: self.doc.active,
            active: self.doc.active,
            tiles: HashMap::new(),
            bytes: 0,
        }));
    }

    pub(super) fn capture_stroke(&mut self, from: [i32; 2], to: [i32; 2]) -> bool {
        let Some(Snapshot {
            change: Change::Stroke(stroke),
            ..
        }) = self.undo.last_mut()
        else {
            return false;
        };
        stroke.capture(&self.doc.layers[stroke.layer].pixels, from, to, self.size)
    }

    pub(super) fn history(&mut self, back: bool) {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(mut entry) = from.pop() else {
            return;
        };
        match &mut entry.change {
            Change::Document(doc) => {
                if doc.size() != self.doc.size() {
                    self.zoom = 0.;
                }
                std::mem::swap(doc, &mut self.doc);
            }
            Change::Stroke(stroke) => stroke.swap(&mut self.doc),
        }
        std::mem::swap(&mut self.rev, &mut entry.revision);
        to.push(entry);
        trim(
            cfg!(target_arch = "wasm32").then_some(&self.doc),
            to,
            from,
            BUDGET,
        );
        self.status.clear();
        self.invalidate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Brush, Eraser, Move};
    use eframe::egui::Context;

    fn editor(w: u32, h: u32) -> Editor {
        let mut app = Editor::new(&Context::default(), None);
        app.reset(Doc::new(w, h), None);
        app
    }

    fn stroke(app: &mut Editor, start: [i32; 2], end: [i32; 2]) {
        app.gesture(start, true);
        app.gesture(end, false);
        app.last = None;
    }

    #[test]
    fn retained_brush_bytes() {
        let mut app = editor(2048, 2048);
        app.size = 22;
        let storage = app.doc.layers[1].pixels.as_raw().as_ptr();
        for i in 0..30 {
            let (x, y) = (96 + 61 * i, 64 + 51 * i);
            stroke(&mut app, [x, y], [x + 30, y]);
        }
        let mut seen = HashSet::new();
        for layer in &app.doc.layers {
            seen.insert(Arc::as_ptr(&layer.pixels));
        }
        let bytes: usize = app.undo.iter().map(|s| s.bytes(&mut seen)).sum();
        eprintln!(
            "Retained undo bytes beyond live pixels: {bytes}. Undo steps: {}",
            app.undo.len()
        );
        assert!(bytes < 1024 * 1024);
        assert_eq!(app.undo.len(), 30);
        let expected = (*app.doc.layers[1].pixels).clone();
        for _ in 0..30 {
            app.history(true);
        }
        assert!(app.doc.layers[1].pixels.as_raw().iter().all(|&c| c == 0));
        assert_eq!(app.rev, app.saved);
        for _ in 0..30 {
            app.history(false);
        }
        assert_eq!(*app.doc.layers[1].pixels, expected);
        assert_eq!(app.doc.layers[1].pixels.as_raw().as_ptr(), storage);
    }

    #[test]
    fn shared_layers_edge_tiles_and_changed_selection() {
        let mut app = editor(95, 67);
        app.edit(Doc::duplicate);
        let blank = app.doc.layers[1].pixels.clone();
        assert!(Arc::ptr_eq(&blank, &app.doc.layers[2].pixels));
        app.size = 9;
        app.gesture([94, 66], true);
        for point in [[0, 0], [-50, 300], [95, 0], [0, 62], [94, 66]] {
            app.gesture(point, false);
        }
        app.last = None;
        app.doc.active = 0;
        let painted = (*app.doc.layers[2].pixels).clone();
        assert_ne!(*blank, painted);
        assert_eq!(blank, app.doc.layers[1].pixels);
        let after = Arc::downgrade(&app.doc.layers[2].pixels);
        app.history(true);
        assert!(after.upgrade().is_none());
        assert_eq!(app.doc.active, 2);
        assert_eq!(app.doc.layers[2].pixels, blank);
        app.history(false);
        assert_eq!(app.doc.active, 0);
        assert_eq!(*app.doc.layers[2].pixels, painted);
    }

    #[test]
    fn stroke_revisits_and_limits() {
        let mut app = editor(64, 64);
        app.size = 3;
        for n in 0..90 {
            app.color = [n, 0, 0];
            app.gesture([15, 15], true);
            app.gesture([17, 17], false);
            app.gesture([15, 15], false);
            app.last = None;
        }
        assert_eq!(app.undo.len(), 80);
        for _ in 0..80 {
            app.history(true);
        }
        assert_eq!(app.rev, 10);
        assert_eq!(app.doc.layers[1].pixels[(15, 15)][0], 9);
        for _ in 0..40 {
            app.history(false);
        }
        let tile_bytes = (TILE * TILE * 4) as usize;
        let mut seen = HashSet::new();
        assert_eq!(app.undo.last().unwrap().bytes(&mut seen), tile_bytes);
        trim(None, &mut app.undo, &mut app.redo, tile_bytes * 43);
        assert_eq!((app.undo.len(), app.redo.len()), (40, 3));
        app.history(false);
        assert_eq!(app.doc.layers[1].pixels[(15, 15)][0], 50);
        app.history(true);
        assert_eq!(app.doc.layers[1].pixels[(15, 15)][0], 49);
    }

    #[test]
    fn inference_keeps_shared_layers_and_releases_old_edits() {
        let mut app = editor(1024, 1024);
        let oldest = Arc::downgrade(&app.doc.layers[1].pixels);
        for i in 1..=8 {
            app.edit(|d| Arc::make_mut(&mut d.layers[1].pixels)[(0, 0)][0] = i);
        }
        for _ in 0..5 {
            app.edit(Doc::duplicate);
        }
        app.saved = app.rev;
        app.trim_for_inference();
        assert!(oldest.upgrade().is_none());
        assert_eq!(app.undo.len(), 9);
        assert_eq!(app.rev, app.saved);
        for _ in 0..9 {
            app.history(true);
        }
        assert_eq!(app.doc.layers.len(), 2);
        assert_eq!(app.doc.layers[1].pixels[(0, 0)][0], 4);
        for _ in 0..9 {
            app.history(false);
        }
        assert_eq!(app.doc.layers.len(), 7);
        assert_eq!(app.rev, app.saved);
    }

    #[test]
    fn cancel_after_inference_trim_keeps_last_oversized_edit() {
        let mut app = editor(2049, 2048);
        app.edit(|d| Arc::make_mut(&mut d.layers[1].pixels)[(0, 0)][0] = 123);
        let edited = app.rev;
        app.trim_for_inference();
        assert_eq!(app.rev, edited);
        assert_eq!(app.doc.layers[1].pixels[(0, 0)][0], 123);
        app.history(true);
        assert_eq!(app.rev, app.saved);
        assert_eq!(app.doc.layers[1].pixels[(0, 0)][0], 0);
        app.history(false);
        assert_eq!(app.rev, edited);
        assert_eq!(app.doc.layers[1].pixels[(0, 0)][0], 123);
    }

    #[test]
    fn preserve_last_undo_and_independent_redo_chain() {
        let mut app = editor(64, 64);
        app.edit(Doc::invert);
        app.edit(Doc::invert);
        app.edit(|d| d.layers[1].opacity = 88);
        app.history(true);
        let expected = app.doc.layers[1].pixels.clone();
        trim(Some(&app.doc), &mut app.undo, &mut app.redo, 1);
        assert_eq!((app.undo.len(), app.redo.len()), (1, 1));
        app.history(false);
        assert_eq!(app.doc.layers[1].opacity, 88);
        app.history(true);
        app.history(true);
        assert_ne!(app.doc.layers[1].pixels, expected);
        app.history(false);
        assert_eq!(app.doc.layers[1].pixels, expected);
    }

    #[test]
    fn rejected_snapshot_cannot_hide_charges_for_redo() {
        let mut app = editor(64, 64);
        app.edit(Doc::invert);
        app.edit(|d| d.layers[1].opacity = 111);
        app.edit(Doc::invert);
        app.history(true);
        let shared = app.undo.first().unwrap().document().unwrap().clone();
        app.redo.last_mut().unwrap().change = Change::Document(shared);
        trim(Some(&app.doc), &mut app.undo, &mut app.redo, 1);
        assert_eq!((app.undo.len(), app.redo.len()), (1, 0));
    }

    #[test]
    fn long_diagonal_only_copies_nearby_tiles() {
        let mut app = editor(1024, 1024);
        stroke(&mut app, [1023, 0], [0, 1023]);
        let bytes = app.undo[0].bytes(&mut HashSet::new());
        assert!(bytes < 524288);
        app.history(true);
        assert!(app.doc.layers[1].pixels.as_raw().iter().all(|&c| c == 0));
    }

    #[test]
    fn mixed_history_and_branch_fidelity() {
        let mut app = editor(93, 74);
        let before = Arc::downgrade(&app.doc.layers[1].pixels);
        let buffer = app.doc.layers[1].pixels.as_raw().as_ptr();
        stroke(&mut app, [4, 7], [87, 68]);
        assert!(before.upgrade().is_none());
        assert_eq!(buffer, app.doc.layers[1].pixels.as_raw().as_ptr());
        let painted = app.doc.clone();
        app.edit(|d| d.layers[1].opacity = 111);
        app.saved = app.rev;
        app.tool = Eraser;
        stroke(&mut app, [92, 67], [-25, 1]);
        let erased = app.doc.clone();
        assert_ne!(painted.layers[1].pixels, erased.layers[1].pixels);
        app.tool = Move;
        stroke(&mut app, [0, 0], [8, 2]);
        let moved = app.doc.composite();
        app.edit(Doc::rotate);
        let rotated = app.doc.composite();
        app.history(true);
        assert_eq!(app.doc.composite(), moved);
        app.history(true);
        assert_eq!(app.doc.composite(), erased.composite());
        app.history(true);
        assert_eq!(app.rev, app.saved);
        assert_eq!(app.doc.layers[1].pixels, painted.layers[1].pixels);
        assert_eq!(app.doc.layers[1].opacity, 111);
        app.history(true);
        assert_eq!(app.doc.composite(), painted.composite());
        app.history(true);
        assert_eq!(app.rev, 0);
        for _ in 0..5 {
            app.history(false);
        }
        assert_eq!(app.doc.composite(), rotated);
        app.history(true);
        let old_revision = app.counter;
        app.tool = Brush;
        stroke(&mut app, [1, 1], [8, 8]);
        assert!(app.redo.is_empty());
        assert!(app.rev > old_revision);
        assert_eq!(app.doc.size(), [93, 74]);
    }
}
