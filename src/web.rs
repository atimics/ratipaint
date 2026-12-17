mod ai;
mod recovery;
use super::*;
use js_sys::{Array, Uint8Array};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Blob, BlobPropertyBag, HtmlAnchorElement, HtmlInputElement, Url};

fn document() -> web_sys::Document {
    web_sys::window().unwrap().document().unwrap()
}

#[wasm_bindgen]
pub async fn start() -> Result<(), JsValue> {
    let canvas = document()
        .get_element_by_id("canvas")
        .ok_or("Missing canvas")?
        .dyn_into()?;
    let options = eframe::WebOptions {
        webgl_context_option: eframe::WebGlContextOption::WebGl2,
        ..Default::default()
    };
    let recovery = recovery::restore().await;
    let failed = recovery.is_err();
    let recovered = matches!(recovery, Ok(Some(_)));
    let (doc, path) = if let Ok(Some(doc)) = recovery {
        doc
    } else if web_sys::window().unwrap().location().search()? == "?example=afterglow" {
        let path = PathBuf::from("Afterglow.rpaint");
        let doc = files::decode(&path, include_bytes!("../web/Afterglow.rpaint"))?;
        (doc, Some(path))
    } else {
        (Doc::new(1200, 900), None)
    };
    eframe::WebRunner::new()
        .start(
            canvas,
            options,
            Box::new(move |cc| {
                let mut app = Editor::with_document(&cc.egui_ctx, doc, path);
                if recovered {
                    app.web.initial = false;
                    app.counter = 1;
                    app.rev = 1;
                    app.status = "Recovered pre-AI project · Save project to keep it".into();
                } else if failed {
                    app.status = "Could not recover the interrupted project".into();
                }
                Ok(Box::new(app))
            }),
        )
        .await?;
    if recovered {
        recovery::recovered();
    }
    Ok(())
}

type Incoming = Result<(PathBuf, Vec<u8>, bool), String>;
pub(super) type Inbox = Rc<RefCell<Option<Incoming>>>;

pub(super) fn read(file: web_sys::File, place: bool, inbox: Inbox, ctx: Context) {
    spawn_local(async move {
        let result = if file.size() > (384u32 << 20) as f64 {
            Err("Choose an image under 384 MB".into())
        } else {
            JsFuture::from(file.array_buffer())
                .await
                .map(|buf| (file.name().into(), Uint8Array::new(&buf).to_vec(), place))
                .map_err(|_| "Could not read image".into())
        };
        inbox.replace(Some(result));
        ctx.request_repaint();
    });
}

pub(super) struct Browser {
    pub(super) ctx: Context,
    pub(super) batch_files: Rc<RefCell<Option<web_sys::FileList>>>,
    ai: ai::Ai,
    initial: bool,
    input: HtmlInputElement,
    place: Rc<Cell<bool>>,
    inbox: Inbox,
    dirty: Rc<Cell<bool>>,
    next: Option<Doc>,
    clipboard: Option<image::RgbaImage>,
}

impl Browser {
    pub(super) fn has_copy(&self) -> bool {
        self.clipboard.is_some()
    }
    pub(super) fn new(ctx: &Context) -> Self {
        let input: HtmlInputElement = document().create_element("input").unwrap().unchecked_into();
        input.set_type("file");
        input.set_accept(".rpaint,.png,.jpg,.jpeg,.webp");
        let inbox = Inbox::default();
        let batch_files = Rc::new(RefCell::new(None));
        let dirty = Rc::new(Cell::new(false));
        let place = Rc::new(Cell::new(false));
        let change = Closure::wrap(Box::new({
            let selected = batch_files.clone();
            let (inbox, ctx, place) = (inbox.clone(), ctx.clone(), place.clone());
            move |event: web_sys::Event| {
                let input: HtmlInputElement = event.target().unwrap().unchecked_into();
                if input.multiple() {
                    selected.replace(input.files());
                    ctx.request_repaint();
                } else if let Some(file) = input.files().and_then(|f| f.get(0)) {
                    read(file, place.get(), inbox.clone(), ctx.clone())
                }
            }
        }) as Box<dyn FnMut(web_sys::Event)>);
        input.set_onchange(Some(change.as_ref().unchecked_ref()));
        change.forget();
        let paste = Closure::wrap(Box::new({
            let (inbox, ctx) = (inbox.clone(), ctx.clone());
            move |e: web_sys::ClipboardEvent| {
                if let Some(file) = e
                    .clipboard_data()
                    .and_then(|d| d.files())
                    .and_then(|f| f.get(0))
                {
                    e.prevent_default();
                    read(file, true, inbox.clone(), ctx.clone())
                }
            }
        }) as Box<dyn FnMut(web_sys::ClipboardEvent)>);
        document()
            .add_event_listener_with_callback_and_bool(
                "paste",
                paste.as_ref().unchecked_ref(),
                true,
            )
            .unwrap();
        paste.forget();
        let warn = Closure::wrap(Box::new({
            let dirty = dirty.clone();
            move |e: web_sys::BeforeUnloadEvent| {
                if dirty.get() {
                    e.prevent_default();
                    e.set_return_value("Unsaved edits")
                }
            }
        }) as Box<dyn FnMut(web_sys::BeforeUnloadEvent)>);
        web_sys::window()
            .unwrap()
            .add_event_listener_with_callback("beforeunload", warn.as_ref().unchecked_ref())
            .unwrap();
        warn.forget();
        Self {
            ctx: ctx.clone(),
            ai: Default::default(),
            initial: true,
            input,
            batch_files,
            place,
            inbox,
            dirty,
            next: None,
            clipboard: None,
        }
    }

    fn pick(&self, place: bool) {
        self.place.set(place);
        self.input.set_multiple(false);
        self.input.set_value("");
        self.input.click();
    }

    pub(super) fn pick_batch(&self) {
        self.input.set_multiple(true);
        self.input.set_value("");
        self.input.click();
    }
}

pub(super) fn download(name: &str, ext: &str, bytes: &[u8]) -> Result<(), JsValue> {
    let options = BlobPropertyBag::new();
    options.set_type(match ext {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    });
    let blob = Blob::new_with_u8_array_sequence_and_options(
        &Array::of1(&Uint8Array::from(bytes)),
        &options,
    )?;
    let anchor: HtmlAnchorElement = document().create_element("a")?.dyn_into()?;
    let url = Url::create_object_url_with_blob(&blob)?;
    anchor.set_href(&url);
    anchor.set_download(name);
    anchor.click();
    let cleanup = Closure::once_into_js(move || {
        let _ = Url::revoke_object_url(&url);
    });
    web_sys::window()
        .unwrap()
        .set_timeout_with_callback_and_timeout_and_arguments_0(cleanup.unchecked_ref(), 10_000)?;
    Ok(())
}

impl Editor {
    pub(super) fn web_input(&mut self, ctx: &Context) {
        if self.pending.is_some() || self.last.is_some() {
            return;
        }
        self.poll_ai(ctx);
        if let Some(file) = ctx.input(|i| i.raw.dropped_files.first().cloned())
            && let Some(bytes) = file.bytes
        {
            self.receive(file.name.into(), &bytes, false);
            return;
        }
        let incoming = self.web.inbox.take();
        match incoming {
            Some(Ok((name, bytes, place))) => self.receive(name, &bytes, place),
            Some(Err(e)) => self.status = e,
            None => {}
        }
    }

    pub(super) fn guard(&mut self) {
        self.web.dirty.set(self.saved != self.rev);
        if self.pending.is_none() {
            self.web.next = None
        }
    }

    fn receive(&mut self, name: PathBuf, bytes: &[u8], place: bool) {
        match files::decode(&name, bytes) {
            Ok(doc) if place => self.place(
                doc.into_pixels(),
                name.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            ),
            Ok(doc) => {
                self.web.next = Some(doc);
                self.request(Action::Open(name))
            }
            Err(e) => self.status = e,
        }
    }

    pub(super) fn browse(&self) {
        self.web.pick(false)
    }
    pub(super) fn place_file(&self) {
        self.web.pick(true)
    }
    pub(super) fn open(&mut self, p: PathBuf) {
        if let Some(doc) = self.web.next.take() {
            self.web.initial = false;
            self.reset(doc, Some(p))
        }
    }

    pub(super) fn write(&mut self, export: bool, alternate: bool) -> bool {
        let ext = match (export, alternate) {
            (false, _) => "rpaint",
            (true, false) => "png",
            (true, true) => "jpg",
        };
        let stem = self
            .path
            .as_ref()
            .and_then(|p| p.file_stem()?.to_str())
            .unwrap_or("Untitled");
        let name = format!("{stem}.{ext}");
        let result = files::encode_bytes(&self.doc, ext).and_then(|bytes| {
            download(&name, ext, &bytes).map_err(|_| "Download failed".to_string())
        });
        if let Err(e) = result {
            self.status = e;
            return false;
        }
        self.status = format!("Download requested · {name}");
        if !export {
            self.path = Some(name.into());
            self.web.initial = false;
            self.saved = self.rev
        }
        true
    }

    pub(super) fn copy_pixels(&mut self, pixels: image::RgbaImage) -> Result<(), String> {
        self.web.ctx.copy_image(ColorImage::from_rgba_unmultiplied(
            [pixels.width() as usize, pixels.height() as usize],
            &pixels,
        ));
        self.web.clipboard = Some(pixels);
        Ok(())
    }

    pub(super) fn paste(&mut self) {
        if let Some(image) = self.web.clipboard.clone() {
            self.place(image, format!("Pasted {}", self.doc.layers.len()))
        } else {
            self.status = "Use Ctrl or Command + V to paste an image".into()
        }
    }
}
