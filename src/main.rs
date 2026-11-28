#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod atlas;

use atlas::{clean_names, crop, parse, Frame};
use eframe::egui::{
    self, Color32, ColorImage, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions,
};
use image::{ImageFormat, RgbaImage};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

fn main() -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 740.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Atlas Unpacker",
        opts,
        Box::new(|_cc| Ok(Box::new(App::new()))),
    )
}

struct App {
    pending: Vec<PathBuf>, // files given on the command line, loaded on the first frame
    image: Option<RgbaImage>,
    image_path: Option<PathBuf>,
    json: Option<serde_json::Value>,
    json_path: Option<PathBuf>,
    frames: Vec<Frame>,
    atlas_tex: Option<TextureHandle>,
    sel: Option<usize>,
    sel_tex: Option<TextureHandle>,
    sel_dirty: bool,
    restore: bool,
    outlines: bool,
    zoom: f32,
    filter: String,
    status: String,
    error: bool,
}

impl App {
    fn new() -> Self {
        Self {
            pending: std::env::args().skip(1).map(PathBuf::from).collect(),
            image: None,
            image_path: None,
            json: None,
            json_path: None,
            frames: vec![],
            atlas_tex: None,
            sel: None,
            sel_tex: None,
            sel_dirty: false,
            restore: false,
            outlines: true,
            zoom: 1.0,
            filter: String::new(),
            status: "Drop an atlas image and its .json file here, or use the Open buttons.".into(),
            error: false,
        }
    }

    fn say(&mut self, msg: impl Into<String>, error: bool) {
        self.status = msg.into();
        self.error = error;
    }

    fn load_paths(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        for p in &paths {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_lowercase();
            let r = if ext == "json" {
                self.load_json(p)
            } else {
                self.load_image(ctx, p)
            };
            if let Err(e) = r {
                self.say(e, true);
                return;
            }
        }
        // Auto-pair: look for the missing half next to the file that was opened.
        if let Some(ip) = self.image_path.clone() {
            if self.json.is_none() {
                let j = ip.with_extension("json");
                if j.exists() {
                    let _ = self.load_json(&j);
                }
            }
        }
        if let Some(jp) = self.json_path.clone() {
            if self.image.is_none() {
                for ext in ["png", "webp", "jpg", "jpeg"] {
                    let i = jp.with_extension(ext);
                    if i.exists() {
                        let _ = self.load_image(ctx, &i);
                        break;
                    }
                }
            }
        }
        self.rebuild();
    }

    fn load_image(&mut self, ctx: &egui::Context, p: &Path) -> Result<(), String> {
        let img = image::open(p)
            .map_err(|e| format!("Cannot open {}: {e}", p.display()))?
            .to_rgba8();
        let (w, h) = (img.width() as usize, img.height() as usize);
        let max = ctx.input(|i| i.max_texture_side);
        self.atlas_tex = if w <= max && h <= max {
            let ci = ColorImage::from_rgba_unmultiplied([w, h], img.as_raw());
            Some(ctx.load_texture("atlas", ci, TextureOptions::NEAREST))
        } else {
            None // too big for the GPU preview; exporting still works
        };
        self.zoom = (900.0 / w as f32).clamp(0.05, 1.0);
        self.image = Some(img);
        self.image_path = Some(p.to_path_buf());
        self.sel = None;
        self.sel_tex = None;
        Ok(())
    }

    fn load_json(&mut self, p: &Path) -> Result<(), String> {
        let text =
            std::fs::read_to_string(p).map_err(|e| format!("Cannot read {}: {e}", p.display()))?;
        let v = serde_json::from_str(&text)
            .map_err(|e| format!("Invalid JSON in {}: {e}", p.display()))?;
        self.json = Some(v);
        self.json_path = Some(p.to_path_buf());
        self.sel = None;
        self.sel_tex = None;
        Ok(())
    }

    fn rebuild(&mut self) {
        let (Some(json), Some(ip)) = (&self.json, &self.image_path) else {
            let missing = if self.image.is_none() {
                "image"
            } else {
                "JSON"
            };
            self.say(format!("Loaded. Now add the {missing} file."), false);
            return;
        };
        let name = ip.file_name().and_then(|n| n.to_str()).unwrap_or("");
        match parse(json, name) {
            Ok(f) => {
                let n = f.len();
                self.frames = f;
                self.say(format!("{n} sprites found."), false);
            }
            Err(e) => {
                self.frames.clear();
                self.say(e, true);
            }
        }
    }

    fn refresh_selected(&mut self, ctx: &egui::Context) {
        self.sel_dirty = false;
        self.sel_tex = None;
        let (Some(i), Some(img)) = (self.sel, &self.image) else {
            return;
        };
        if let Some(c) = self.frames.get(i).and_then(|f| crop(img, f, self.restore)) {
            let ci = ColorImage::from_rgba_unmultiplied(
                [c.width() as usize, c.height() as usize],
                c.as_raw(),
            );
            self.sel_tex = Some(ctx.load_texture("sel", ci, TextureOptions::NEAREST));
        }
    }

    fn base_name(&self) -> String {
        let p = self.image_path.as_ref().or(self.json_path.as_ref());
        p.and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("atlas")
            .to_string()
    }

    fn export_folder(&mut self) {
        let Some(dir) = rfd::FileDialog::new()
            .set_title("Choose output folder")
            .pick_folder()
        else {
            return;
        };
        let Some(img) = &self.image else { return };
        let names = clean_names(&self.frames);
        let (mut ok, mut bad) = (0, 0);
        for (f, name) in self.frames.iter().zip(&names) {
            let Some(c) = crop(img, f, self.restore) else {
                bad += 1;
                continue;
            };
            let path = dir.join(name);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if c.save(&path).is_ok() {
                ok += 1
            } else {
                bad += 1
            }
        }
        let msg = format!(
            "Exported {ok} sprites to {}{}",
            dir.display(),
            if bad > 0 {
                format!(" ({bad} skipped)")
            } else {
                String::new()
            }
        );
        self.say(msg, bad > 0);
    }

    fn export_zip(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Save ZIP")
            .set_file_name(format!("{}_sprites.zip", self.base_name()))
            .add_filter("ZIP", &["zip"])
            .save_file()
        else {
            return;
        };
        let r = self.write_zip(&path);
        match r {
            Ok(n) => self.say(format!("Wrote {n} sprites to {}", path.display()), false),
            Err(e) => self.say(format!("ZIP failed: {e}"), true),
        }
    }

    fn write_zip(&self, path: &Path) -> Result<usize, String> {
        let img = self.image.as_ref().ok_or("no image")?;
        let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        let names = clean_names(&self.frames);
        let mut n = 0;
        for (f, name) in self.frames.iter().zip(names) {
            let Some(c) = crop(img, f, self.restore) else {
                continue;
            };
            let mut buf = Vec::new();
            c.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
                .map_err(|e| e.to_string())?;
            zw.start_file(name, opts).map_err(|e| e.to_string())?;
            zw.write_all(&buf).map_err(|e| e.to_string())?;
            n += 1;
        }
        zw.finish().map_err(|e| e.to_string())?;
        Ok(n)
    }

    fn save_selected(&mut self) {
        let (Some(i), Some(img)) = (self.sel, &self.image) else {
            return;
        };
        let Some(f) = self.frames.get(i) else { return };
        let Some(c) = crop(img, f, self.restore) else {
            return;
        };
        let default = clean_names(std::slice::from_ref(f))
            .remove(0)
            .replace('/', "_");
        if let Some(p) = rfd::FileDialog::new()
            .set_file_name(default)
            .add_filter("PNG", &["png"])
            .save_file()
        {
            match c.save(&p) {
                Ok(_) => self.say(format!("Saved {}", p.display()), false),
                Err(e) => self.say(format!("Save failed: {e}"), true),
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut paths = std::mem::take(&mut self.pending);
        ctx.input(|i| paths.extend(i.raw.dropped_files.iter().filter_map(|f| f.path.clone())));
        if !paths.is_empty() {
            self.load_paths(ctx, paths);
        }
        if self.sel_dirty {
            self.refresh_selected(ctx);
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open image…").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("Image", &["png", "jpg", "jpeg", "webp", "gif", "bmp"])
                        .pick_file()
                    {
                        self.load_paths(ctx, vec![p]);
                    }
                }
                if ui.button("Open JSON…").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("JSON", &["json"])
                        .pick_file()
                    {
                        self.load_paths(ctx, vec![p]);
                    }
                }
                ui.separator();
                if ui
                    .checkbox(&mut self.restore, "Restore trimmed padding")
                    .changed()
                {
                    self.sel_dirty = true;
                }
                ui.separator();
                let has = !self.frames.is_empty() && self.image.is_some();
                if ui
                    .add_enabled(has, egui::Button::new("Export all to folder…"))
                    .clicked()
                {
                    self.export_folder();
                }
                if ui
                    .add_enabled(has, egui::Button::new("Export all as ZIP…"))
                    .clicked()
                {
                    self.export_zip();
                }
            });
        });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            let color = if self.error {
                Color32::from_rgb(220, 80, 70)
            } else {
                ui.visuals().text_color()
            };
            ui.colored_label(color, &self.status);
        });

        egui::SidePanel::left("list")
            .default_width(240.0)
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter sprites…")
                        .desired_width(f32::INFINITY),
                );
                ui.separator();
                let q = self.filter.to_lowercase();
                let idxs: Vec<usize> = self
                    .frames
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| q.is_empty() || f.name.to_lowercase().contains(&q))
                    .map(|(i, _)| i)
                    .collect();
                let row_h =
                    ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y;
                egui::ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .show_rows(ui, row_h, idxs.len(), |ui, range| {
                        for k in range {
                            let i = idxs[k];
                            if ui
                                .selectable_label(self.sel == Some(i), &self.frames[i].name)
                                .clicked()
                            {
                                self.sel = Some(i);
                                self.sel_dirty = true;
                            }
                        }
                    });
            });

        let mut save = false;
        egui::SidePanel::right("sel")
            .default_width(260.0)
            .show(ctx, |ui| {
                ui.heading("Selected sprite");
                match self.sel.and_then(|i| self.frames.get(i)) {
                    None => {
                        ui.label("Click a sprite in the list or on the atlas.");
                    }
                    Some(f) => {
                        ui.label(&f.name);
                        ui.weak(format!(
                            "atlas: x {} y {} · {}×{}{}",
                            f.x,
                            f.y,
                            f.w,
                            f.h,
                            if f.rotated { " · rotated" } else { "" }
                        ));
                        if f.src_w != f.w || f.src_h != f.h {
                            ui.weak(format!("original size {}×{}", f.src_w, f.src_h));
                        }
                        ui.add_space(6.0);
                        if let Some(t) = &self.sel_tex {
                            let sz = t.size_vec2();
                            let scale = (ui.available_width() / sz.x).min(300.0 / sz.y).min(8.0);
                            let scale = if scale >= 1.0 { scale.floor() } else { scale };
                            ui.image((t.id(), sz * scale));
                        }
                        ui.add_space(6.0);
                        save = ui.button("Save PNG…").clicked();
                    }
                }
            });
        if save {
            self.save_selected();
        }

        let mut hit: Option<usize> = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Zoom");
                ui.add(egui::Slider::new(&mut self.zoom, 0.05..=8.0).logarithmic(true));
                ui.checkbox(&mut self.outlines, "Outlines");
            });
            ui.separator();
            let Some(tex) = self.atlas_tex.clone() else {
                let msg = if self.image.is_some() {
                    "Atlas is too large for the preview, but export still works."
                } else {
                    "No atlas loaded."
                };
                ui.centered_and_justified(|ui| ui.label(msg));
                return;
            };
            egui::ScrollArea::both().show(ui, |ui| {
                let z = self.zoom;
                let (resp, painter) = ui.allocate_painter(tex.size_vec2() * z, Sense::click());
                painter.rect_filled(resp.rect, 0.0, Color32::from_gray(40));
                painter.image(
                    tex.id(),
                    resp.rect,
                    Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                let to_rect = |f: &Frame| {
                    let (w, h) = f.region();
                    Rect::from_min_size(
                        resp.rect.min + egui::vec2(f.x as f32, f.y as f32) * z,
                        egui::vec2(w as f32, h as f32) * z,
                    )
                };
                if self.outlines {
                    let s = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 60, 90, 200));
                    for (i, f) in self.frames.iter().enumerate() {
                        if Some(i) != self.sel {
                            painter.rect_stroke(to_rect(f), 0.0, s, StrokeKind::Inside);
                        }
                    }
                }
                if let Some(f) = self.sel.and_then(|i| self.frames.get(i)) {
                    painter.rect_stroke(
                        to_rect(f),
                        0.0,
                        Stroke::new(2.0_f32, Color32::from_rgb(80, 160, 255)),
                        StrokeKind::Outside,
                    );
                }
                if resp.clicked() {
                    if let Some(p) = resp.interact_pointer_pos() {
                        let a = (p - resp.rect.min) / z;
                        hit = self.frames.iter().rposition(|f| {
                            let (w, h) = f.region();
                            a.x >= f.x as f32
                                && a.x < (f.x + w) as f32
                                && a.y >= f.y as f32
                                && a.y < (f.y + h) as f32
                        });
                    }
                }
            });
        });
        if hit.is_some() {
            self.sel = hit;
            self.sel_dirty = true;
        }
    }
}
