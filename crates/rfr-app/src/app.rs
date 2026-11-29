// SPDX-License-Identifier: LGPL-3.0-or-later

//! The application window: top bar, formula browser (left), inspector (right), timeline and
//! explore lane (bottom, later stages), view (center), status bar; file handling, undo and the
//! keyboard shortcuts.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use egui::{RichText, Ui};
use rfr_core::doc::Document;

use crate::browser::{Browser, with_formula};
use crate::doc::Doc;
use crate::export::Export;
use crate::help::{Help, Tab};
use crate::inspector::{self, Action as InspectorAction};
use crate::layers::{self, Selection};
use crate::prefs::Prefs;
use crate::viewport::Viewport;
use crate::{icons, theme, widgets};

#[derive(Clone, Debug)]
enum Action {
    New,
    Open,
    OpenPath(PathBuf),
    /// An image of a parameter file (.upr, .par): the file and the image's name.
    OpenUprImage(PathBuf, String),
    Save,
    SaveAs,
    Export,
    Undo,
    Redo,
    ResetView,
    ToggleJulia,
    AddBookmark,
    Quit,
}

/// What to do once unsaved changes are saved or discarded.
#[derive(Clone, Debug)]
enum Pending {
    Close,
    Replace(Box<Action>),
}

pub struct App {
    prefs: Prefs,
    prefs_open: bool,
    help: Help,
    show_timeline: bool,
    show_explore: bool,
    doc: Doc,
    /// The layer (or mask) the browser and the inspector edit.
    selection: Selection,
    viewport: Viewport,
    browser: Browser,
    export: Export,
    timeline: crate::timeline::Timeline,
    anim_export: crate::anim_export::AnimExport,
    queue: crate::queue_window::QueueWindow,
    net: crate::net_window::NetWindow,
    scripts: crate::script_window::ScriptWindow,
    explorer: crate::explorer::Explorer,
    /// Gradient editor window: outside (false) or inside (true) coloring.
    gradient_window: Option<bool>,
    title: String,
    pending: Option<Pending>,
    allow_close: bool,
    denoiser: Option<String>,
    denoiser_rx: Option<Receiver<String>>,
    /// Indexing of the formula folders: entries found and the time it took.
    scan_rx: Option<Receiver<(usize, Duration)>>,
    /// The images of an opened parameter file to choose from.
    upr: Option<UprPicker>,
    /// A parameter file to open once the formula folders are indexed.
    pending_upr: Option<PathBuf>,
    editor: crate::editor::Editor,
    /// Notes of the last import (what did not carry over), shown in a window.
    import_notes: Option<(String, Vec<String>)>,
    status: Option<(String, Instant, bool)>,
    auto_iter: crate::auto_iter::AutoIterations,
    bookmarks: crate::bookmarks::Bookmarks,
}

struct UprPicker {
    path: PathBuf,
    images: Vec<rfr_core::io::ImportedImage>,
    search: String,
    /// Library generation the images were converted with.
    generation: u64,
}

impl UprPicker {
    fn read(p: &Path) -> Result<UprPicker, String> {
        let generation = rfr_core::formula::library::generation();
        Ok(UprPicker { path: p.to_path_buf(), images: rfr_core::io::read_parameter_file(p)?, search: String::new(), generation })
    }
}

/// A magnification with four significant digits at any size (`1.234e250`).
pub fn fmt_zoom(z: rfr_core::math::fx::Fx) -> String {
    let l = z.log10();
    if !l.is_finite() {
        return "0".into();
    }
    let e = l.floor();
    format!("{:.3}e{}", 10f64.powf(l - e), e as i64)
}

fn is_upr(p: &Path) -> bool {
    rfr_core::io::is_parameter_file(p)
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        let prefs = Prefs::load();
        widgets::set_closed_sections(&prefs.closed_sections);
        icons::install(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, prefs.font_percent);
        cc.egui_ctx.set_zoom_factor(prefs.ui_scale_percent as f32 / 100.0);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let s = match rfr_core::render::oidn::library() {
                Ok(p) => format!("Denoiser: {}", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
                Err(e) => format!("Denoiser not available: {e}"),
            };
            let _ = tx.send(s);
        });
        let mut app = App {
            prefs,
            prefs_open: false,
            help: Help::default(),
            show_timeline: false,
            timeline: Default::default(),
            anim_export: Default::default(),
            queue: crate::queue_window::QueueWindow::new(),
            net: crate::net_window::NetWindow::new(),
            scripts: Default::default(),
            explorer: Default::default(),
            show_explore: false,
            doc: Doc::new(Document::for_formula("rfract:Mandelbrot")),
            selection: Selection::layer(vec![0]),
            viewport: Viewport::new(cc),
            browser: Browser::default(),
            export: Export::default(),
            gradient_window: None,
            title: String::new(),
            pending: None,
            allow_close: false,
            denoiser: None,
            denoiser_rx: Some(rx),
            scan_rx: None,
            upr: None,
            pending_upr: None,
            editor: Default::default(),
            import_notes: None,
            status: None,
            auto_iter: Default::default(),
            bookmarks: Default::default(),
        };
        app.rescan_formulas(&cc.egui_ctx);
        if let Some(p) = initial {
            app.open_path(&p);
        }
        app
    }

    /// Indexes the formula folders in the background (the library swaps them in when done).
    fn rescan_formulas(&mut self, ctx: &egui::Context) {
        let folders = self.prefs.formula_folders.clone();
        if folders.is_empty() && rfr_core::formula::library::generation() == 0 {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let t = Instant::now();
            let n = rfr_core::formula::library::set_user_folders(&folders);
            let _ = tx.send((n, t.elapsed()));
            ctx.request_repaint();
        });
        self.scan_rx = Some(rx);
    }

    fn notify(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now(), false));
    }

    fn warn(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now(), true));
    }

    fn save_prefs(&mut self) {
        if let Err(e) = self.prefs.save() {
            self.warn(format!("Could not save the preferences: {e}"));
        }
    }

    fn remember_dir(&mut self, p: &Path) {
        if let Some(d) = p.parent() {
            self.prefs.last_dir = Some(d.to_path_buf());
        }
    }

    /// Reads a parameter file: one image opens directly, several show the image list.
    fn open_upr(&mut self, p: &Path) {
        // Its formulas come from the formula folders: wait for them.
        if self.scan_rx.is_some() {
            self.pending_upr = Some(p.to_path_buf());
            self.notify(format!("{}: waiting for the formula folders…", p.display()));
            return;
        }
        match UprPicker::read(p) {
            Ok(u) if u.images.len() == 1 => {
                let name = u.images[0].name.clone();
                self.upr = Some(u);
                self.load_upr_image(p, &name);
            }
            Ok(u) => {
                self.notify(format!("{}: {} images; pick one", p.display(), u.images.len()));
                self.upr = Some(u);
                self.remember_dir(p);
            }
            Err(e) => self.warn(e),
        }
    }

    /// Loads image `name` of the parameter file in the picker (read again if it changed).
    fn load_upr_image(&mut self, p: &Path, name: &str) {
        let generation = rfr_core::formula::library::generation();
        if self.upr.as_ref().is_none_or(|u| u.path != p || u.generation != generation) {
            match UprPicker::read(p) {
                Ok(u) => self.upr = Some(u),
                Err(e) => return self.warn(e),
            }
        }
        let Some(im) = self.upr.as_ref().and_then(|u| u.images.iter().find(|i| i.name == name)).cloned() else {
            return self.warn(format!("{}: no image '{name}'", p.display()));
        };
        self.doc.load(im.doc, None);
        self.selection = Selection::layer(vec![0]);
        self.remember_dir(p);
        self.prefs.add_recent(p.to_path_buf());
        self.save_prefs();
        if im.notes.is_empty() {
            self.notify(format!("Imported {name} from {}", p.display()));
            self.import_notes = None;
        } else {
            self.warn(format!("Imported {name}: {} thing(s) did not carry over exactly (see the notes window)", im.notes.len()));
            self.import_notes = Some((name.to_string(), im.notes));
        }
    }

    /// The formula editor and the requests for new formulas from the browser.
    fn editor_window(&mut self, ctx: &egui::Context) {
        if let Some(kind) = self.browser.new_formula.take() {
            match rfr_core::formula::library::user_folders().first() {
                None => self.warn("Add a formula folder in File › Preferences first; new formulas go there"),
                Some(folder) => match self.editor.new_formula(folder, kind) {
                    Ok(id) => {
                        if let Some(e) = rfr_core::formula::library::library().get(&id)
                            && let Err(err) = self.editor.open_entry(e)
                        {
                            self.warn(err);
                        }
                        // A new fractal formula goes onto the selected layer right away, a 3D formula
                        // onto a selected 3D object layer.
                        if kind == rfr_core::formula::ProgramKind::Fractal
                            && let Ok(d) = crate::browser::with_formula(&self.doc.doc, &self.selection, &id)
                        {
                            self.doc.replace(d);
                        }
                        if kind == rfr_core::formula::ProgramKind::Object {
                            let mut d = self.doc.doc.clone();
                            if let Some(l) = crate::layers::target_mut(&mut d, &self.selection).filter(|l| l.kind == rfr_core::doc::LayerKind::Object)
                            {
                                l.object.shape = rfr_core::doc::ObjectShape::Formula;
                                l.object.formula = id.clone();
                                l.object.params.clear();
                                self.doc.replace(d);
                            }
                        }
                        self.notify(format!("New formula {id}"));
                    }
                    Err(e) => self.warn(e),
                },
            }
        }
        match self.editor.show(ctx) {
            Some(crate::editor::EditorAction::Message(m)) => self.notify(m),
            Some(crate::editor::EditorAction::Warn(m)) => self.warn(m),
            Some(crate::editor::EditorAction::Use(id)) => {
                let lib = rfr_core::formula::library::library();
                if let Some(e) = lib.get(&id) {
                    let kind = e.kind;
                    if let Err(err) = self.editor.open_entry(e) {
                        self.warn(err);
                    }
                    if kind == rfr_core::formula::ProgramKind::Fractal {
                        match crate::browser::with_formula(&self.doc.doc, &self.selection, &id) {
                            Ok(d) => {
                                self.doc.replace(d);
                                self.notify(format!("Copied to {id}; the layer uses the copy"));
                            }
                            Err(err) => self.warn(err),
                        }
                    } else if kind == rfr_core::formula::ProgramKind::Object {
                        self.notify(format!("Copied to {id}; pick it as the formula of a 3D object layer"));
                    } else {
                        self.notify(format!("Copied to {id}; pick it in the coloring or transformation list"));
                    }
                }
            }
            None => {}
        }
    }

    /// The image list of an opened parameter file.
    fn upr_window(&mut self, ctx: &egui::Context) {
        let mut pick = None;
        let mut open = true;
        // Convert again when the formula folders changed (formulas found or gone).
        if let Some(u) = &self.upr
            && u.generation != rfr_core::formula::library::generation()
        {
            let search = u.search.clone();
            if let Ok(mut fresh) = UprPicker::read(&u.path.clone()) {
                fresh.search = search;
                self.upr = Some(fresh);
            }
        }
        if let Some(u) = &mut self.upr {
            let title = format!("Parameter file – {}", u.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
            egui::Window::new(title).id(egui::Id::new("upr-picker")).open(&mut open).default_width(320.0).default_height(420.0).show(ctx, |ui| {
                ui.add(egui::TextEdit::singleline(&mut u.search).hint_text(format!("{}  Search", icons::SEARCH)).desired_width(f32::INFINITY))
                    .on_hover_text("Filter the images by name");
                let q = u.search.trim().to_lowercase();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for im in u.images.iter().filter(|i| q.is_empty() || i.name.to_lowercase().contains(&q)) {
                        let tip = if im.notes.is_empty() {
                            format!("{} layer(s). Click to open this image.", im.doc.layers.len())
                        } else {
                            format!(
                                "{} layer(s). Click to open this image.\nDoes not carry over exactly:\n{}",
                                im.doc.layers.len(),
                                im.notes.join("\n")
                            )
                        };
                        let label =
                            if im.notes.is_empty() { RichText::new(&im.name) } else { RichText::new(format!("{}  {}", im.name, icons::WARNING)) };
                        if ui.selectable_label(false, label).on_hover_text(tip).clicked() {
                            pick = Some(im.name.clone());
                        }
                    }
                });
            });
        }
        if !open {
            self.upr = None;
        }
        if let (Some(name), Some(u)) = (pick, &self.upr) {
            let p = u.path.clone();
            self.run(Action::OpenUprImage(p, name), ctx);
        }
        let mut notes_open = true;
        if let Some((name, notes)) = &self.import_notes {
            egui::Window::new(format!("Import notes – {name}")).id(egui::Id::new("import-notes")).open(&mut notes_open).default_width(420.0).show(
                ctx,
                |ui| {
                    ui.label(RichText::new("These parts of the image could not be carried over exactly:").color(theme::TEXT_MUTED));
                    for n in notes {
                        ui.label(format!("•  {n}"));
                    }
                },
            );
        }
        if !notes_open {
            self.import_notes = None;
        }
    }

    fn open_path(&mut self, p: &Path) {
        if is_upr(p) {
            return self.open_upr(p);
        }
        match rfr_core::io::open(p) {
            Ok(d) => {
                let is_png = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
                // A PNG is a picture, not the document file: saving asks for a new name.
                self.doc.load(d, if is_png { None } else { Some(p.to_path_buf()) });
                self.remember_dir(p);
                self.prefs.add_recent(p.to_path_buf());
                self.save_prefs();
                self.notify(format!("Opened {}", p.display()));
            }
            Err(e) => self.warn(e),
        }
    }

    fn save_to(&mut self, p: PathBuf) {
        let p = if p.extension().is_none() { p.with_extension("rfr") } else { p };
        match rfr_core::io::save(&self.doc.doc, &p) {
            Ok(()) => {
                self.remember_dir(&p);
                self.prefs.add_recent(p.clone());
                self.save_prefs();
                self.notify(format!("Saved {}", p.display()));
                self.doc.mark_saved(p);
            }
            Err(e) => self.warn(format!("Could not save: {e}")),
        }
    }

    /// Runs an action; actions that would drop unsaved changes ask first.
    fn run(&mut self, a: Action, ctx: &egui::Context) {
        // A parameter file only opens its image list; picking an image replaces the document.
        let replaces = match &a {
            Action::OpenPath(p) => !is_upr(p),
            Action::New | Action::Open | Action::OpenUprImage(..) => true,
            _ => false,
        };
        if replaces && self.doc.modified() && self.pending.is_none() {
            self.pending = Some(Pending::Replace(Box::new(a)));
            return;
        }
        match a {
            Action::New => {
                let mut d = Document::for_formula("rfract:Mandelbrot");
                d.image = self.doc.doc.image.clone();
                self.doc.load(d, None);
                self.notify("New document");
            }
            Action::Open => {
                if let Some(p) = self
                    .prefs
                    .dialog()
                    .add_filter("RFract documents, images and parameter files", &["rfr", "png", "upr", "par", "ifs", "l"])
                    .pick_file()
                {
                    if is_upr(&p) {
                        // Pick the image first; the unsaved-changes question comes with the pick.
                        self.open_upr(&p);
                    } else {
                        self.open_path(&p);
                    }
                }
            }
            Action::OpenPath(p) => self.open_path(&p),
            Action::OpenUprImage(p, name) => self.load_upr_image(&p, &name),
            Action::Save => match self.doc.path.clone() {
                Some(p) => self.save_to(p),
                None => self.run(Action::SaveAs, ctx),
            },
            Action::SaveAs => {
                let name = self
                    .doc
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "fractal.rfr".into());
                if let Some(p) = self.prefs.dialog().add_filter("RFract document", &["rfr"]).set_file_name(name).save_file() {
                    self.save_to(p);
                }
            }
            Action::Export => {
                if self.export.busy() {
                    self.notify("An export is already running");
                    return;
                }
                let stem =
                    self.doc.path.as_ref().and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "fractal".into());
                if let Some(p) = self.prefs.dialog().add_filter("PNG image", &["png"]).set_file_name(format!("{stem}.png")).save_file() {
                    let p = if p.extension().is_none() { p.with_extension("png") } else { p };
                    self.remember_dir(&p);
                    match self.export.start(&self.doc.doc, p, self.viewport.gpu_context()) {
                        Ok(()) => self.notify("Exporting…"),
                        Err(e) => self.warn(format!("Cannot export: {e}")),
                    }
                }
            }
            Action::Undo => {
                if !self.doc.undo() {
                    self.notify("Nothing to undo");
                }
            }
            Action::Redo => {
                if !self.doc.redo() {
                    self.notify("Nothing to redo");
                }
            }
            Action::AddBookmark => {
                let m = crate::bookmarks::add_current(&mut self.doc.doc);
                self.notify(m);
            }
            Action::ResetView => {
                let id = self.doc.doc.active_layer().map(|l| l.formula.clone()).unwrap_or_default();
                if let Some(e) = rfr_core::formula::library::library().get(&id) {
                    let julia = self.doc.doc.active_layer().is_some_and(|l| l.julia);
                    let v = &mut self.doc.doc.view;
                    v.rotation = 0.0;
                    if julia {
                        v.radius = 1.6.into();
                        v.set_center([0.0, 0.0]);
                    } else {
                        v.radius = e.view.radius.into();
                        v.set_center(e.view.center);
                    }
                    self.notify("View reset to the formula's suggested view");
                }
            }
            Action::ToggleJulia => {
                let layer = layers::target(&self.doc.doc, &self.selection);
                let on = layer.is_some_and(|l| l.julia);
                let seed = if on { None } else { self.viewport.hover.or_else(|| layer.map(|l| l.seed)) };
                if let Some(m) = self.viewport.set_julia(&mut self.doc.doc, &self.selection, seed) {
                    self.notify(m);
                }
            }
            Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) -> Option<Action> {
        use egui::{Key, Modifiers as M};
        let typing = ctx.egui_wants_keyboard_input();
        ctx.input_mut(|i| {
            let shift_cmd = M::COMMAND | M::SHIFT;
            if i.consume_key(shift_cmd, Key::S) {
                return Some(Action::SaveAs);
            }
            if i.consume_key(shift_cmd, Key::Z) || i.consume_key(M::COMMAND, Key::Y) {
                return Some(Action::Redo);
            }
            if i.consume_key(M::COMMAND, Key::N) {
                return Some(Action::New);
            }
            if i.consume_key(M::COMMAND, Key::O) {
                return Some(Action::Open);
            }
            if i.consume_key(M::COMMAND, Key::S) {
                return Some(Action::Save);
            }
            if i.consume_key(M::COMMAND, Key::E) {
                return Some(Action::Export);
            }
            if !typing && i.consume_key(M::COMMAND, Key::Z) {
                return Some(Action::Undo);
            }
            if i.consume_key(M::COMMAND, Key::B) {
                return Some(Action::AddBookmark);
            }
            if i.consume_key(M::COMMAND, Key::Q) {
                return Some(Action::Quit);
            }
            if i.consume_key(M::NONE, Key::F1) {
                self.help.open = !self.help.open;
            }
            if i.consume_key(M::COMMAND, Key::Comma) {
                self.prefs_open = true;
            }
            if !typing && i.consume_key(M::NONE, Key::J) {
                return Some(Action::ToggleJulia);
            }
            if !typing && i.consume_key(M::NONE, Key::Home) {
                return Some(Action::ResetView);
            }
            if !typing && i.consume_key(M::NONE, Key::F) {
                self.viewport.fly = !self.viewport.fly;
            }
            if !typing && i.consume_key(M::NONE, Key::O) {
                self.viewport.show_orbit = !self.viewport.show_orbit;
            }
            if !typing && i.consume_key(M::NONE, Key::I) {
                self.viewport.show_inset = !self.viewport.show_inset;
            }
            None
        })
    }

    fn top_bar(&mut self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new(icons::PALETTE).color(theme::ACCENT).size(theme::fs(19.0)));
            ui.label(RichText::new("RFract").strong().size(theme::fs(15.0)));
            ui.add_space(10.0);
            ui.menu_button("File", |ui| {
                ui.set_min_width(230.0);
                let item = |ui: &mut Ui, t: &str, k: &str| ui.add(egui::Button::new(t).shortcut_text(k));
                if item(ui, &format!("{}  New", icons::NEW), "Ctrl+N").on_hover_text("A new document with the Mandelbrot set").clicked() {
                    action = Some(Action::New);
                }
                if item(ui, &format!("{}  Open…", icons::OPEN), "Ctrl+O")
                    .on_hover_text("RFract documents (.rfr) and PNG images rendered by RFract")
                    .clicked()
                {
                    action = Some(Action::Open);
                }
                ui.menu_button("Open recent", |ui| {
                    if self.prefs.recent.is_empty() {
                        ui.label(RichText::new("Nothing yet").color(theme::TEXT_MUTED));
                    }
                    for p in self.prefs.recent.clone() {
                        if ui
                            .button(p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())
                            .on_hover_text(p.display().to_string())
                            .clicked()
                        {
                            action = Some(Action::OpenPath(p));
                        }
                    }
                });
                ui.separator();
                if item(ui, &format!("{}  Save", icons::SAVE), "Ctrl+S").on_hover_text("Save the document (.rfr)").clicked() {
                    action = Some(Action::Save);
                }
                if item(ui, "Save as…", "Ctrl+Shift+S").on_hover_text("Save the document under a new name").clicked() {
                    action = Some(Action::SaveAs);
                }
                if item(ui, &format!("{}  Export image…", icons::EXPORT), "Ctrl+E")
                    .on_hover_text("Render at the image size (Image section) and save a PNG that also holds the document")
                    .clicked()
                {
                    action = Some(Action::Export);
                }
                if item(ui, "Render queue…", "").on_hover_text("Images and animations rendered one after the other (for example overnight)").clicked()
                {
                    self.queue.open = true;
                }
                if item(ui, "Scripts…", "")
                    .on_hover_text("Lua scripts that build and change documents, render images and animations and fill the render queue")
                    .clicked()
                {
                    self.scripts.open();
                }
                if item(ui, "Network render…", "")
                    .on_hover_text("Renders the image or the animation on other computers of the network (render clients)")
                    .clicked()
                {
                    self.net.open_for(&self.doc.doc, self.doc.path.as_deref());
                }
                ui.separator();
                if item(ui, "Preferences…", "Ctrl+,").on_hover_text("Interface size, preview quality, formula folders").clicked() {
                    self.prefs_open = true;
                }
                if item(ui, "Quit", "Ctrl+Q").on_hover_text("Close RFract").clicked() {
                    action = Some(Action::Quit);
                }
            });
            ui.menu_button("Edit", |ui| {
                ui.set_min_width(200.0);
                if ui
                    .add_enabled(self.doc.can_undo(), egui::Button::new(format!("{}  Undo", icons::UNDO)).shortcut_text("Ctrl+Z"))
                    .on_hover_text("Undo the last change (also view changes)")
                    .clicked()
                {
                    action = Some(Action::Undo);
                }
                if ui
                    .add_enabled(self.doc.can_redo(), egui::Button::new(format!("{}  Redo", icons::REDO)).shortcut_text("Ctrl+Shift+Z"))
                    .on_hover_text("Redo the undone change")
                    .clicked()
                {
                    action = Some(Action::Redo);
                }
            });
            ui.menu_button("View", |ui| {
                ui.set_min_width(220.0);
                if ui
                    .add(egui::Button::new(format!("{}  Reset view", icons::RESET)).shortcut_text("Home"))
                    .on_hover_text("Back to the formula's suggested view")
                    .clicked()
                {
                    action = Some(Action::ResetView);
                }
                if ui
                    .add(egui::Button::new("Julia / Mandelbrot").shortcut_text("J"))
                    .on_hover_text("Switch to the Julia set of the point under the cursor, or back")
                    .clicked()
                {
                    action = Some(Action::ToggleJulia);
                }
                ui.add(egui::Checkbox::new(&mut self.viewport.fly, "Fly mode  (F)")).on_hover_text(
                    "Hold the left mouse button to fly into the fractal toward the cursor, the right button to fly out; the wheel sets the speed. \
                     Over a 3D terrain: W/A/S/D or the arrow keys move the camera, E/Q up and down, Shift faster, dragging looks around",
                );
                ui.separator();
                ui.checkbox(&mut self.viewport.cycling, "Cycle colors")
                    .on_hover_text("Turn the gradients in the view (the document keeps its colors)");
                ui.add(egui::Slider::new(&mut self.viewport.cycle_speed, -2.0..=2.0).text("turns per second"))
                    .on_hover_text("Speed and direction of the color cycling");
                ui.separator();
                ui.checkbox(&mut self.show_timeline, "Timeline")
                    .on_hover_text("Show the animation timeline below the view: keyframes, playback, timing, export");
                ui.checkbox(&mut self.show_explore, "Explore lane")
                    .on_hover_text("Show the explore lane below the view: presets, random fractals, mutations of the document and snapshots");
                ui.separator();
                ui.checkbox(&mut self.bookmarks.open, "Bookmarks")
                    .on_hover_text("Saved locations of this document: go back to them, update, rename, reorder (Ctrl+B adds the current view)");
                ui.checkbox(&mut self.viewport.show_lights, "Light gizmos")
                    .on_hover_text("Show the circles of the light sources in the view (drag one to move its light)");
                ui.separator();
                ui.add(egui::Checkbox::new(&mut self.viewport.show_orbit, "Orbit display  (O)"))
                    .on_hover_text("Draw the orbit of the point under the cursor for the selected layer: the values of z the formula goes through");
                ui.add(egui::Checkbox::new(&mut self.viewport.show_inset, "Julia preview  (I)"))
                    .on_hover_text("A small Julia set of the point under the cursor in the corner of the view; click it to open that Julia set");
            });
            ui.menu_button("Help", |ui| {
                ui.set_min_width(220.0);
                if ui.add(egui::Button::new("Manual").shortcut_text("F1")).on_hover_text("The user manual inside the program").clicked() {
                    self.help.open = true;
                    self.help.tab = Tab::Manual;
                }
                if ui.button("PDF manual").on_hover_text("Open the PDF version of the manual with the system's viewer").clicked() {
                    match crate::manual::open_pdf() {
                        Ok(p) => self.notify(format!("Opened {}", p.display())),
                        Err(e) => self.warn(e),
                    }
                }
                if ui.button("Shortcuts").on_hover_text("Keyboard and mouse").clicked() {
                    self.help.open = true;
                    self.help.tab = Tab::Shortcuts;
                }
                if ui.button("About RFract").on_hover_text("Version, license and credits").clicked() {
                    self.help.open = true;
                    self.help.tab = Tab::About;
                }
            });
            ui.add_space(12.0);
            if widgets::icon_button(ui, icons::UNDO, "Undo (Ctrl+Z)").clicked() {
                action = Some(Action::Undo);
            }
            if widgets::icon_button(ui, icons::REDO, "Redo (Ctrl+Shift+Z)").clicked() {
                action = Some(Action::Redo);
            }
            if widgets::icon_button(ui, icons::EXPORT, "Export image (Ctrl+E)").clicked() {
                action = Some(Action::Export);
            }
            let cyc =
                egui::Button::new(RichText::new(icons::PLAY).size(theme::fs(15.0))).frame(self.viewport.cycling).min_size(egui::vec2(26.0, 26.0));
            if ui.add(cyc).on_hover_text("Cycle colors: the gradients turn in the view (speed in the View menu)").clicked() {
                self.viewport.cycling = !self.viewport.cycling;
            }
            ui.separator();
            let lbl = |icon: &str, text: &str| format!("{icon}  {text}");
            if ui
                .selectable_label(self.viewport.fly, lbl(icons::FLY, "Fly  F"))
                .on_hover_text(
                    "Fly mode (F): hold the left mouse button to fly toward the cursor, the right button to fly out; the wheel sets the speed. \
                     Record a flight in the animation timeline",
                )
                .clicked()
            {
                self.viewport.fly = !self.viewport.fly;
            }
            if ui
                .selectable_label(self.viewport.show_orbit, lbl(icons::ORBIT, "Orbit  O"))
                .on_hover_text("Orbit display (O): the orbit of the point under the cursor for the selected layer")
                .clicked()
            {
                self.viewport.show_orbit = !self.viewport.show_orbit;
            }
            if ui
                .selectable_label(self.viewport.show_inset, lbl(icons::INSET, "Julia preview  I"))
                .on_hover_text("Julia preview (I): a small Julia set of the point under the cursor in the corner of the view; click it to open that Julia set")
                .clicked()
            {
                self.viewport.show_inset = !self.viewport.show_inset;
            }
            // Julia / Mandelbrot depends on the point under the cursor, so it is shown here with
            // its key and switched with J over the view.
            let julia = layers::target(&self.doc.doc, &self.selection).is_some_and(|l| l.julia);
            let (state, color) = if julia { ("Julia", theme::ACCENT) } else { ("Mandelbrot", theme::TEXT_MUTED) };
            egui::Frame::new().stroke(egui::Stroke::new(1.0, theme::TEXT_MUTED.gamma_multiply(0.5))).corner_radius(4.0).inner_margin(egui::vec2(6.0, 2.0)).show(
                ui,
                |ui| {
                    ui.label(RichText::new(format!("{}  {state}  ·  J", icons::JULIA)).color(color)).on_hover_text(
                        "Julia / Mandelbrot of the selected layer. Press J over the view: switches to the Julia set of the point under the cursor, or back",
                    );
                },
            );
            ui.separator();
            if ui
                .selectable_label(self.show_timeline, lbl(icons::ANIMATION, "Animation"))
                .on_hover_text("Animation timeline below the view: keyframes, flight recording, playback, timing and movie export")
                .clicked()
            {
                self.show_timeline = !self.show_timeline;
            }
            if ui
                .selectable_label(self.show_explore, lbl(icons::EXPLORE, "Explore"))
                .on_hover_text("Explore lane below the view: presets, random fractals, mutations of the document and snapshots")
                .clicked()
            {
                self.show_explore = !self.show_explore;
            }
        });
        action
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            if self.status.as_ref().is_some_and(|(_, t, err)| t.elapsed() > Duration::from_secs(if *err { 15 } else { 6 })) {
                self.status = None;
            }
            if let Some((m, _, err)) = &self.status {
                ui.label(RichText::new(m).color(if *err { theme::WARN } else { theme::TEXT }).size(theme::fs(12.0)));
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            } else if self.viewport.hovered {
                let hint = if self.viewport.object {
                    "Drag: orbit the camera · Wheel: camera distance"
                } else if self.viewport.fly && self.viewport.terrain {
                    "Fly mode (F): W/S forward and back · A/D sideways · E/Q up and down · Shift: faster · Drag: look around · Wheel: speed · Ctrl-drag: orbit"
                } else if self.viewport.fly {
                    "Fly mode (F): hold left: fly in toward the cursor · hold right: fly out · Wheel: speed · Ctrl-drag: orbit a terrain"
                } else if self.viewport.terrain {
                    "Drag: move over the terrain · Wheel: zoom · Ctrl-drag: orbit the camera · Shift+Ctrl-drag: camera up and down · Ctrl-wheel: camera distance · Alt-click: Julia"
                } else {
                    "Drag: move · Wheel: zoom · Shift/right-drag: box zoom · Ctrl-drag: rotate · Double-click: zoom in · Alt-click: Julia"
                };
                ui.label(RichText::new(hint).size(theme::fs(11.5)).color(theme::TEXT_MUTED));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let small = |t: &str| RichText::new(t).size(theme::fs(11.5)).color(theme::TEXT_MUTED);
                let tip = format!("The graphics card RFract renders with. {}", self.denoiser.as_deref().unwrap_or(""));
                ui.label(small(&format!("{} {}", icons::GPU, self.viewport.adapter_name()))).on_hover_text(tip);
                ui.separator();
                ui.label(small(&self.viewport.status())).on_hover_text("Preview size, samples per pixel and the arithmetic the shader uses");
                ui.separator();
                ui.label(small(&format!("zoom {}×", fmt_zoom(self.doc.doc.view.magnification())))).on_hover_text("Magnification of the view");
                if let Some(h) = self.viewport.hover {
                    ui.separator();
                    ui.label(small(&format!("{:.10}, {:.10}", h[0], h[1]))).on_hover_text("Plane coordinate under the cursor");
                }
                if self.viewport.beyond_precision() && !self.viewport.unperturbed.is_empty() {
                    ui.separator();
                    ui.label(RichText::new(format!("{} beyond double precision", icons::WARNING)).size(theme::fs(11.5)).color(theme::WARN))
                        .on_hover_text(format!(
                            "This view is deeper than double precision reaches. These layers cannot use perturbation and show rounding steps:\n{}",
                            self.viewport.unperturbed.join("\n")
                        ));
                }
            });
        });
    }

    fn prefs_window(&mut self, ctx: &egui::Context) {
        if !self.prefs_open {
            return;
        }
        let mut open = true;
        let before = self.prefs.clone();
        let mut rescan = false;
        egui::Window::new("Preferences").open(&mut open).resizable(false).collapsible(false).default_width(420.0).show(ctx, |ui| {
            let d = Prefs::default();
            let p = &mut self.prefs;
            if widgets::section(ui, "Appearance", false).open {
                widgets::grid(ui, "prefs-look", |ui| {
                    widgets::slider_u32(
                        ui,
                        "UI scale",
                        "Size of the whole interface in percent: texts, controls and spacing together",
                        &mut p.ui_scale_percent,
                        50..=200,
                        d.ui_scale_percent,
                    );
                    widgets::slider_u32(
                        ui,
                        "Font size",
                        "Size of the texts only, in percent of the built-in size",
                        &mut p.font_percent,
                        50..=200,
                        d.font_percent,
                    );
                });
            }
            if widgets::section(ui, "Preview", false).open {
                widgets::grid(ui, "prefs-preview", |ui| {
                    widgets::slider_u32(
                        ui,
                        "Resolution",
                        "Preview resolution in percent of the view size. Lower is faster.",
                        &mut p.preview_percent,
                        25..=100,
                        d.preview_percent,
                    );
                    widgets::slider_u32(
                        ui,
                        "While navigating",
                        "Resolution while you drag or zoom, in percent of the preview resolution",
                        &mut p.navigate_percent,
                        10..=100,
                        d.navigate_percent,
                    );
                    widgets::slider_u32(
                        ui,
                        "Samples",
                        "The preview stops refining after this many samples per pixel",
                        &mut p.preview_samples,
                        1..=1024,
                        d.preview_samples,
                    );
                });
            }
            if widgets::section(ui, "Formula folders", false).open {
                ui.label(
                    RichText::new("Folders with your formula files (.ufm, .frm fractals, .ucl colorings, .uxf transformations), searched with their subfolders.")
                        .size(theme::fs(11.5))
                        .color(theme::TEXT_MUTED),
                );
                let mut remove = None;
                for (i, f) in p.formula_folders.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if widgets::icon_button(ui, icons::TRASH, "Remove this folder from the list (the files stay)").clicked() {
                            remove = Some(i);
                        }
                        ui.label(f.display().to_string()).on_hover_text(f.display().to_string());
                    });
                }
                if let Some(i) = remove {
                    p.formula_folders.remove(i);
                }
                ui.horizontal(|ui| {
                    if ui.button(format!("{}  Add folder…", icons::FOLDER_PLUS)).on_hover_text("Choose a folder with formula files").clicked()
                        && let Some(dir) = rfd::FileDialog::new().pick_folder()
                        && !p.formula_folders.contains(&dir)
                    {
                        p.formula_folders.push(dir);
                    }
                    if ui.button(format!("{}  Rescan", icons::REFRESH)).on_hover_text("Read the formula folders again (after you changed files)").clicked() {
                        rescan = true;
                    }
                });
            }
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("Settings folder: {}", crate::prefs::config_dir().display())).size(theme::fs(11.0)).color(theme::TEXT_MUTED),
            );
        });
        self.prefs_open = open;
        let dragging = ctx.input(|i| i.pointer.any_down());
        if self.prefs.font_percent != before.font_percent {
            theme::apply(ctx, self.prefs.font_percent);
        }
        if !dragging && (ctx.zoom_factor() * 100.0).round() as u32 != self.prefs.ui_scale_percent {
            ctx.set_zoom_factor(self.prefs.ui_scale_percent as f32 / 100.0);
        }
        if self.prefs != before {
            self.save_prefs();
        }
        if rescan || self.prefs.formula_folders != before.formula_folders {
            self.rescan_formulas(ctx);
            self.notify("Reading the formula folders…");
        }
    }

    fn gradient_editor(&mut self, ctx: &egui::Context) {
        let Some(inside) = self.gradient_window else { return };
        let mut open = true;
        let title = if inside { "Gradient – inside" } else { "Gradient – outside" };
        egui::Window::new(title).id(egui::Id::new("gradient-editor")).open(&mut open).default_width(440.0).resizable(true).collapsible(false).show(
            ctx,
            |ui| {
                if let Some(l) = layers::target_mut(&mut self.doc.doc, &self.selection) {
                    let g = if inside { &mut l.inside.gradient } else { &mut l.outside.gradient };
                    egui::ScrollArea::vertical().max_height(ctx.content_rect().height() - 160.0).show(ui, |ui| {
                        crate::palette_editor::gradient_editor(ui, g);
                    });
                }
            },
        );
        if !open {
            self.gradient_window = None;
        }
    }

    /// The "save changes?" question before closing or replacing the document.
    fn pending_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending.clone() else { return };
        let mut choice = None;
        egui::Window::new("Unsaved changes").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.label("The document has changes that are not saved.");
            ui.horizontal(|ui| {
                if ui.button("Save").on_hover_text("Save the document first").clicked() {
                    choice = Some(0);
                }
                if ui.button("Discard").on_hover_text("Continue without saving").clicked() {
                    choice = Some(1);
                }
                if ui.button("Cancel").on_hover_text("Keep working on the document").clicked() {
                    choice = Some(2);
                }
            });
        });
        let Some(c) = choice else { return };
        self.pending = None;
        if c == 2 {
            return;
        }
        if c == 0 {
            self.run(Action::Save, ctx);
            if self.doc.modified() {
                return; // saving was cancelled or failed
            }
        }
        match pending {
            Pending::Close => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Pending::Replace(a) => {
                // The document is saved or discarded: run without asking again.
                let saved = self.doc.doc.clone();
                self.doc.load(saved, self.doc.path.clone());
                self.run(*a, ctx);
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(rx) = &self.denoiser_rx
            && let Ok(s) = rx.try_recv()
        {
            self.denoiser = Some(s);
            self.denoiser_rx = None;
        }
        if let Some(rx) = &self.scan_rx
            && let Ok((n, t)) = rx.try_recv()
        {
            self.scan_rx = None;
            let folders = self.prefs.formula_folders.len();
            self.notify(format!("Formula folders: {n} formulas in {folders} folder(s), indexed in {:.1} s", t.as_secs_f64()));
            ctx.request_repaint();
            if let Some(p) = self.pending_upr.take() {
                self.open_upr(&p);
            }
        }
        // Closing with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) && self.doc.modified() && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Close);
        }
        let closed = widgets::closed_sections();
        if closed != self.prefs.closed_sections {
            self.prefs.closed_sections = closed;
            self.save_prefs();
        }
        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if let Some(p) = dropped.into_iter().next() {
            self.run(Action::OpenPath(p), &ctx);
        }
        if let Some(a) = self.shortcuts(&ctx) {
            self.run(a, &ctx);
        }

        egui::Panel::top("topbar").exact_size(46.0).frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(12, 6))).show(
            ui,
            |ui| {
                if let Some(a) = self.top_bar(ui) {
                    self.run(a, &ctx);
                }
            },
        );
        egui::Panel::bottom("status").exact_size(26.0).frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(12, 3))).show(
            ui,
            |ui| {
                self.status_bar(ui);
            },
        );
        let mut picked = None;
        let mut layer_msg = None;
        egui::Panel::left("browser")
            .resizable(true)
            .default_size(280.0)
            .size_range(220.0..=480.0)
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 8)))
            .show(ui, |ui| {
                layer_msg = layers::show(ui, &mut self.doc.doc, &mut self.selection);
                ui.add_space(8.0);
                picked = self.browser.show(ui, &self.doc.doc, &self.selection);
            });
        if let Some(m) = layer_msg {
            self.notify(m);
        }
        if let Some(id) = picked {
            match with_formula(&self.doc.doc, &self.selection, &id) {
                Ok(d) => {
                    self.doc.replace(d);
                    let title = rfr_core::formula::library::library().get(&id).map(|e| e.title.clone()).unwrap_or(id);
                    self.notify(format!("Formula: {title} (Ctrl+Z goes back)"));
                }
                Err(e) => self.warn(e),
            }
        }
        let mut actions = Vec::new();
        egui::Panel::right("inspector")
            .resizable(true)
            .default_size(350.0)
            .size_range(300.0..=540.0)
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(12, 10)))
            .show(ui, |ui| {
                actions = inspector::show(ui, &mut self.doc.doc, &self.selection);
            });
        for a in actions {
            match a {
                InspectorAction::Message(m) => self.notify(m),
                InspectorAction::PickJulia => {
                    self.viewport.picking_julia = true;
                    self.notify("Click a point in the view to see its Julia set");
                }
                InspectorAction::Julia(on) => {
                    let seed = if on { layers::target(&self.doc.doc, &self.selection).map(|l| l.seed) } else { None };
                    if let Some(m) = self.viewport.set_julia(&mut self.doc.doc, &self.selection, seed) {
                        self.notify(m);
                    }
                }
                InspectorAction::EditGradient(inside) => self.gradient_window = Some(inside),
                InspectorAction::EditFormula(id) => {
                    let lib = rfr_core::formula::library::library();
                    match lib.get(&id).map(|e| self.editor.open_entry(e)) {
                        Some(Ok(())) => {}
                        Some(Err(e)) => self.warn(e),
                        None => self.warn(format!("Unknown formula '{id}'")),
                    }
                }
                InspectorAction::Select(s) => self.selection = s,
                InspectorAction::FitDensity => {
                    if rfr_core::render::density::fit_view(&mut self.doc.doc, &self.selection.path) {
                        self.notify("View fitted to the layer");
                    } else {
                        self.notify("Nothing to fit (the layer has no strokes or maps)");
                    }
                }
            }
        }
        // Automatic iteration counts (layers with Auto), after the view has settled.
        let busy = ctx.input(|i| i.pointer.any_down());
        for m in self.auto_iter.update(&mut self.doc.doc, &ctx, busy) {
            self.notify(m);
        }
        if self.show_explore {
            let mut picked = None;
            egui::Panel::bottom("explore")
                .resizable(false)
                .exact_size(self.explorer.lane_height())
                .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(12, 8)))
                .show(ui, |ui| {
                    picked = self.explorer.show(ui, &self.doc.doc, self.viewport.gpu_context());
                });
            if let Some((name, doc)) = picked {
                self.timeline.stop_preview();
                self.doc.replace(doc);
                self.selection = Selection::layer(vec![0]);
                self.notify(format!("Took {name} (Ctrl+Z goes back)"));
            }
        }
        let mut timeline_action = None;
        if self.show_timeline {
            egui::Panel::bottom("timeline")
                .resizable(true)
                .default_size(160.0)
                .size_range(120.0..=420.0)
                .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(12, 8)))
                .show(ui, |ui| {
                    let base = self.doc.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf);
                    if let Some(a) = self.timeline.show(ui, &mut self.doc.doc, &mut self.viewport, base.as_deref()) {
                        timeline_action = Some(a);
                    }
                });
        }
        match timeline_action {
            Some(crate::timeline::TimelineAction::Message(m)) => self.notify(m),
            Some(crate::timeline::TimelineAction::ExportAnimation) => {
                self.timeline.stop_preview();
                let stem = self.doc.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or("animation".into());
                if let Some(p) = self
                    .prefs
                    .dialog()
                    .add_filter("Movie", &["mp4", "mov", "webm", "gif"])
                    .set_file_name(format!("{stem}.mp4"))
                    .set_title("Export animation (.mp4, .mov, .webm, .gif; a name without extension: a folder of PNG images)")
                    .save_file()
                {
                    let ffmpeg = rfr_core::video::ffmpeg_program(None);
                    let base = self.doc.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf);
                    match self.anim_export.start(&self.doc.doc, p, self.viewport.gpu_context(), ffmpeg, base) {
                        Ok(()) => {}
                        Err(e) => self.warn(format!("Animation export failed: {e}")),
                    }
                }
            }
            None => {}
        }
        // The view shows the timeline's frame while previewing.
        if !self.show_timeline {
            self.timeline.stop_preview();
        }
        self.viewport.preview = self.timeline.preview(&self.doc.doc);
        self.viewport.paused = self.export.busy() || self.anim_export.busy() || self.queue.busy() || self.net.local_busy() || self.scripts.busy;
        let mut msg = None;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::CANVAS)).show(ui, |ui| {
            msg = self.viewport.show(ui, frame, &mut self.doc.doc, &self.selection, &self.prefs);
        });
        if let Some(m) = msg {
            self.notify(m);
        }
        if let Some(m) = self.export.update(&ctx) {
            if m.starts_with("Export failed") { self.warn(m) } else { self.notify(m) }
        }
        if let Some(m) = self.queue.poll(self.viewport.gpu_context()) {
            if m.contains("failed") { self.warn(m) } else { self.notify(m) }
        }
        self.queue.show(&ctx, &self.doc.doc, self.doc.path.as_deref(), &self.prefs);
        let run = crate::script_window::RunContext {
            doc: &self.doc.doc,
            doc_dir: self.doc.path.as_deref().and_then(|p| p.parent()),
            gpu: self.viewport.gpu_context(),
        };
        if let Some(out) = self.scripts.show(&ctx, &run, &self.prefs) {
            let n = out.queued.len();
            if n > 0 {
                self.queue.add_jobs(out.queued);
                self.notify(format!("The script added {n} job(s) to the render queue (File › Render queue…)"));
            }
            if let Some(d) = out.doc {
                self.doc.replace(d);
                self.notify("The script changed the document (Undo takes it back)");
            }
        }
        if std::mem::take(&mut self.scripts.show_reference) {
            self.help.open_chapter("14-");
        }
        if let Some(m) = self.net.show(&ctx, &self.doc.doc, &self.prefs, self.viewport.gpu_context()) {
            if m.contains("failed") { self.warn(m) } else { self.notify(m) }
        }
        if let Some(m) = self.anim_export.update(&ctx) {
            if m.contains("failed") { self.warn(m) } else { self.notify(m) }
        }

        if let Some(m) = self.bookmarks.show(&ctx, &mut self.doc.doc, self.viewport.gpu_context()) {
            self.notify(m);
        }
        self.gradient_editor(&ctx);
        self.help.show(&ctx);
        self.prefs_window(&ctx);
        self.upr_window(&ctx);
        self.editor_window(&ctx);
        self.pending_dialog(&ctx);

        // One undo step per gesture.
        if !ctx.input(|i| i.pointer.any_down()) {
            self.doc.commit();
        }
        // Undo, open and delete can leave the selection pointing nowhere.
        layers::fix(&self.doc.doc, &mut self.selection);
        let title = self.doc.title();
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        if self.viewport.busy(&self.prefs) {
            ctx.request_repaint();
        }
    }
}
