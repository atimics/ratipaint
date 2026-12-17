use super::*;
use crate::inference;
use image::RgbaImage;
use js_sys::Float32Array;
use std::sync::Weak;
use std::time::Duration;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = RatiAI)]
    fn info(key: &str) -> String;
    #[wasm_bindgen(js_namespace = RatiAI)]
    fn command(action: &str);
    #[wasm_bindgen(js_namespace = RatiAI)]
    fn run(task: &str, w: u32, h: u32, pixels: Uint8Array, prompt: &str, model: &str);
    #[wasm_bindgen(js_namespace = RatiAI)]
    fn take() -> Option<Uint8Array>;
}

struct Job {
    task: &'static str,
    source: Weak<RgbaImage>,
    revision: u64,
    size: [u32; 2],
    input: Input,
}

enum Input {
    Cutout(Arc<RgbaImage>),
    Repair(Arc<RgbaImage>, [u32; 4]),
    Image,
}

impl Input {
    fn result(
        self,
        data: Uint8Array,
        size: [u32; 2],
        cloud: bool,
    ) -> Result<RgbaImage, &'static str> {
        let [w, h] = size;
        match self {
            Self::Cutout(src) => {
                if data.length() != 320 * 320 * 4 || !data.byte_offset().is_multiple_of(4) {
                    return Err("Invalid cutout mask.");
                }
                let mask = Float32Array::new_with_byte_offset_and_length(
                    &data.buffer(),
                    data.byte_offset(),
                    320 * 320,
                );
                inference::apply_cutout(&src, &mask.to_vec())
            }
            Self::Repair(src, rect) => inference::apply_heal(&src, rect, &data.to_vec()),
            Self::Image if cloud => files::decode_limited(
                std::path::Path::new("Result.png"),
                &data.to_vec(),
                16 * 1024 * 1024,
            )
            .map(Doc::into_pixels)
            .map_err(|_| "Invalid image result"),
            Self::Image => {
                if data.length() != w * h * 4 {
                    return Err("Invalid image result");
                }
                RgbaImage::from_raw(w, h, data.to_vec()).ok_or("Invalid image result")
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Ai {
    mode: usize,
    cloud: bool,
    include: bool,
    prompt: String,
    cloud_prompt: String,
    job: Option<Job>,
    result: Option<RgbaImage>,
    queried: bool,
}

fn action(ui: &mut Ui, text: &str) -> bool {
    ui.add_sized(
        [ui.available_width(), 32.],
        Button::new(RichText::new(text).color(BG)).fill(ACCENT),
    )
    .clicked()
}

fn prompt(ui: &mut Ui, text: &mut String) {
    ui.add(
        TextEdit::singleline(text)
            .desired_width(f32::INFINITY)
            .char_limit(600)
            .hint_text("Describe the image")
            .clip_text(true),
    );
}

impl Editor {
    fn start_ai(&mut self, task: &'static str) {
        let local = matches!(task, "cutout" | "heal" | "upscale" | "generate");
        if local {
            self.trim_for_inference();
        }
        let ai = &mut self.web.ai;
        let src = &self.doc.layers[self.doc.active].pixels;
        let [w, h] = self.doc.size();
        let layer = || {
            (
                Uint8Array::from(src.as_raw().as_slice()),
                Input::Image,
                [w, h],
            )
        };
        let (pixels, input, [cols, rows]) = match task {
            "cutout" => {
                let values = Float32Array::from(inference::cutout(src).as_slice());
                (
                    Uint8Array::new(&values.buffer()),
                    Input::Cutout(src.clone()),
                    [320, 320],
                )
            }
            "heal" => {
                let Some(rect) = self.crop else { return };
                let (data, size) = match inference::heal(src, rect) {
                    Ok(v) => v,
                    Err(message) => {
                        self.status = message.into();
                        command("reset");
                        return;
                    }
                };
                (
                    Uint8Array::from(data.as_slice()),
                    Input::Repair(src.clone(), rect),
                    size,
                )
            }
            "upscale" => layer(),
            "cloud" if ai.include => layer(),
            _ => (Uint8Array::new_with_length(0), Input::Image, [w, h]),
        };
        ai.job = Some(Job {
            task,
            source: Arc::downgrade(src),
            revision: self.rev,
            size: [w, h],
            input,
        });
        let text = match task {
            "generate" => &ai.prompt,
            "cloud" => &ai.cloud_prompt,
            _ => "",
        };
        if local {
            recovery::prepare(
                &self.doc,
                self.path.as_deref(),
                self.rev != self.saved,
                self.web.initial,
            );
        }
        run(task, cols, rows, pixels, text, &info("model"));
        self.web.ctx.request_repaint();
    }

    pub(super) fn poll_ai(&mut self, ctx: &Context) {
        if self.web.ai.job.is_none() {
            return;
        }
        if !info("busy").is_empty() {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        let Some(job) = self.web.ai.job.take() else {
            return;
        };
        let Some(data) = take() else {
            self.status = info("status");
            return;
        };
        let active = self.doc.active;
        let same = self.rev == job.revision
            && job
                .source
                .ptr_eq(&Arc::downgrade(&self.doc.layers[active].pixels));
        let [w, h] = job.size;
        let [x, y] = match job.task {
            "generate" => [512, 512],
            "upscale" => [2 * w, 2 * h],
            _ => [w, h],
        };
        let image = match job.input.result(data, [x, y], job.task == "cloud") {
            Ok(img) => img,
            Err(message) => {
                self.status = message.into();
                command("reset");
                return;
            }
        };
        if !same {
            self.web.ai.result = Some(image);
            self.status = "Document changed · AI result ready".into();
            return;
        }
        if matches!(job.task, "generate" | "cloud") {
            self.place(
                image,
                if job.task == "cloud" {
                    "OpenRouter"
                } else {
                    "NanoDiffuser"
                }
                .into(),
            );
        } else {
            self.edit(|doc| {
                if job.task == "upscale" {
                    doc.resize(x, y);
                }
                doc.duplicate();
                doc.layers[active].visible = false;
                let layer = &mut doc.layers[doc.active];
                layer.pixels = Arc::new(image);
                layer.name = match job.task {
                    "cutout" => "AI cutout",
                    "heal" => "AI repair",
                    _ => "AI upscale",
                }
                .into();
            });
            if job.task == "upscale" {
                self.zoom = 0.;
            }
        }
        self.status = "AI layer added".into();
    }

    pub(crate) fn ai_controls(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(5., 6.);
        ui.spacing_mut().button_padding = vec2(7., 5.);
        let [w, h] = self.doc.size();
        let count = self.doc.layers.len() + 1;
        let more = engine::fits(w, h, count);
        let layer = &self.doc.layers[self.doc.active];
        let shown = layer.visible && layer.opacity > 0;
        let ai = &mut self.web.ai;
        if !ai.queried {
            command("storage");
            ai.queried = true;
        }
        let busy = info("busy");
        if !busy.is_empty() {
            ui.heading(
                if busy == "cloud" || busy == "connect" || busy == "models" {
                    "OpenRouter"
                } else {
                    "On device"
                },
            );
            ui.label(info("status"));
            if busy == "cloud" {
                ui.colored_label(MUTED, "Canceling may still use credits.");
            }
            if ui.button("Cancel").clicked() {
                command("cancel");
            }
            return;
        }
        if ai.result.is_some() {
            ui.label("Document changed during processing.");
            if more && action(ui, "Place result here") {
                let image = ai.result.take().unwrap();
                self.place(image, "AI result".into());
                return;
            }
            if ui.button("Discard result").clicked() {
                ai.result = None
            }
            return;
        }
        ui.horizontal(|ui| {
            if ui
                .selectable_value(&mut ai.cloud, false, "On device")
                .clicked()
            {
                command("reset");
            }
            if ui
                .selectable_value(&mut ai.cloud, true, "OpenRouter")
                .clicked()
            {
                command("reset");
            }
        });
        ui.separator();
        let mut start = None;
        if ai.cloud {
            if info("connected") != "true" {
                ui.strong("OpenRouter");
                ui.label(
                    "Use your account to generate or edit images. Models may use paid credits.",
                );
                ui.colored_label(
                    MUTED,
                    "The key stays in this tab. Review spending limits at sign-in.",
                );
                if action(ui, "Connect OpenRouter") {
                    start = Some("connect");
                    ai.include = false;
                }
            } else {
                ui.horizontal(|ui| {
                    if ui.button("Disconnect").clicked() {
                        command("disconnect");
                        ai.include = false;
                    }
                    ui.hyperlink_to("Manage keys", "https://openrouter.ai/settings/keys");
                });
                if ui
                    .checkbox(&mut ai.include, "Include active layer")
                    .changed()
                {
                    command(if ai.include { "edit" } else { "create" });
                }
                if info("model").is_empty() {
                    if ui.button("Load image models").clicked() {
                        start = Some("models");
                    }
                } else {
                    ui.horizontal(|ui| {
                        if ui.button("<").clicked() {
                            command("prev");
                        }
                        ui.add_sized(
                            [ui.available_width() - 38., 24.],
                            Label::new(info("name")).truncate(),
                        )
                        .on_hover_text(info("model"));
                        if ui.button(">").clicked() {
                            command("next");
                        }
                    });
                    let rate = info("price");
                    ui.colored_label(
                        ACCENT,
                        if rate.is_empty() {
                            "Checking price"
                        } else {
                            &rate
                        },
                    );
                    prompt(ui, &mut ai.cloud_prompt);
                    ui.label(if ai.include {
                        "Sends prompt and active layer to OpenRouter and provider."
                    } else {
                        "Sends only your prompt to OpenRouter and provider."
                    });
                    if !more {
                        ui.colored_label(MUTED, "Layer limit reached");
                    } else if ai.include && !shown {
                        ui.colored_label(MUTED, "Choose a visible layer");
                    } else if !rate.is_empty()
                        && !ai.cloud_prompt.trim().is_empty()
                        && action(
                            ui,
                            if ai.include {
                                "Send layer and prompt"
                            } else {
                                "Send prompt"
                            },
                        )
                    {
                        start = Some("cloud");
                    }
                }
            }
        } else {
            ui.horizontal(|ui| {
                for (i, name) in ["Cutout", "Remove", "Upscale", "Create"].iter().enumerate() {
                    if ui.selectable_value(&mut ai.mode, i, *name).clicked() {
                        command("reset");
                    }
                }
            });
            let (task, label, name, mb) = [
                ("cutout", "Remove background", "U²-NetP", 4.6),
                ("heal", "Erase selected object", "MI-GAN", 28.1),
                ("upscale", "Upscale layer 2×", "Real-ESRGAN", 4.9),
                ("generate", "Create image", "NanoDiffuser", 428.0),
            ][ai.mode];
            let stored = info("stored");
            let cached = stored.contains(task);
            let total = if task == "generate" || stored.contains("runtime") {
                mb
            } else {
                mb + 11.3
            };
            ui.add_space(4.);
            ui.strong(label);
            if task == "generate" {
                prompt(ui, &mut ai.prompt);
                ui.colored_label(MUTED, "512 × 512 · added as a new layer");
            } else {
                ui.add(Label::new(format!("Layer · {}", layer.name)).truncate());
            }
            let limit = if !more {
                "Layer limit reached"
            } else if task != "generate" && !shown {
                "Choose a visible layer"
            } else if task == "upscale" && (w * h > 2097152 || !engine::fits(w * 2, h * 2, count)) {
                "Use a smaller image for 2× (up to 2 MP)"
            } else if task != "generate" && w * h > 16777216 {
                "Use an image up to 16 MP"
            } else if task == "heal" && (self.crop.is_none() || self.crop == Some([0, 0, w, h])) {
                "Use Select to draw around the object"
            } else {
                ""
            };
            let size = if cached {
                "Cached".to_owned()
            } else {
                format!("Up to {total:.1} MB")
            };
            ui.horizontal(|ui| {
                ui.hyperlink_to(
                    name,
                    if task == "generate" {
                        "https://huggingface.co/utkucoban/NanoDiffuser"
                    } else {
                        "https://huggingface.co/olmeange/pictility-models"
                    },
                );
                ui.colored_label(MUTED, size);
            });
            if !limit.is_empty() {
                ui.label(limit);
            } else if (task != "generate" || !ai.prompt.trim().is_empty())
                && action(ui, if cached { label } else { "Download and run" })
            {
                start = Some(task);
            }
            ui.colored_label(MUTED, "Runs locally · no uploads");
            if !stored.is_empty() && ui.button("Clear downloaded models").clicked() {
                command("clear");
            }
        }
        let message = info("status");
        if !message.is_empty() {
            ui.label(message);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(300));
        if let Some(task) = start {
            self.start_ai(task)
        }
    }
}
