use std::path::{Path, PathBuf};

use cs_engine::logging;
use eframe::egui;
use rfd::FileDialog;

use crate::file_actions;
use crate::{FileAction, PendingAction, PropertyEditor, Viewer, new_empty_canvas};

impl Viewer {
    pub(super) fn open_file(&mut self, path: &Path) {
        match file_actions::load_circuit(&mut self.canvas, path) {
            Ok(source) => {
                self.reset_document_state(source);
                self.fit_on_first_frame = true;
                logging::log_sim(format!("Circuit loaded: {}", path.display()));
            }
            Err(error) => self.open_error = Some(error),
        }
    }

    fn reset_document_state(&mut self, source: String) {
        self.cached_canvas = None;
        self.circuit_settings.finish(&mut self.canvas);
        self.show_circuit_settings = false;
        self.component_library.sync(&self.canvas);
        self.peripheral_monitors.close_all();
        self.instruments.reset();
        self.memory.reset();
        self.peripheral_monitors.prepare_run(&self.canvas);
        self.canvas.set_active_device_id(None);
        self.show_properties = false;
        self.property_editor = PropertyEditor::default();
        self.clipboard_text = None;
        self.editor_error = None;
        self.pin_generator = None;
        self.pin_editor = None;
        self.document_modified = false;
        self.watched_registers.clear();
        self.watched_mcu_uid = None;
        self.monitor_uid = None;
        self.register_snapshot = None;
        self.registers_received = false;
        self.source = Some(source);
        self.open_error = None;
        self.save_error = None;
        self.image_export_error = None;
    }

    fn new_circuit(&mut self) {
        let show_grid = self.canvas.show_grid();
        let show_component_rect = self.canvas.show_component_rect();
        self.canvas = new_empty_canvas();
        self.canvas.set_show_grid(show_grid);
        self.canvas.set_show_component_rect(show_component_rect);
        self.reset_document_state(self.canvas.to_circ1());
        self.fit_on_first_frame = false;
    }

    pub(super) fn request_new(&mut self) {
        self.request_replacement(PendingAction::New);
    }

    pub(super) fn request_open(&mut self, path: PathBuf) {
        self.request_replacement(PendingAction::Open(path));
    }

    /// Simülasyon sürerken geçişi erteler; değişiklik varsa kullanıcı kararını bekler.
    fn request_replacement(&mut self, action: PendingAction) {
        if self.import_dialog.is_some() {
            return;
        }
        self.component_library.cancel();
        self.circuit_settings.finish(&mut self.canvas);
        self.pin_generator = None;
        self.pin_editor = None;
        self.finish_editor_pointer();
        if self.simulation.is_some() || self.canvas.is_modified() {
            self.pending_action = Some(action);
            if self.simulation.is_some() {
                self.stop_simulation();
            }
        } else {
            match action {
                PendingAction::New => self.new_circuit(),
                PendingAction::Open(path) => self.open_file(&path),
                PendingAction::Close => unreachable!("close uses the window-close guard"),
            }
        }
    }

    pub(super) fn choose_circuit(&mut self) {
        if let Some(path) = FileDialog::new()
            .add_filter("Circuit", &["circ1", "sim1", "sim2"])
            .pick_file()
        {
            self.request_open(path);
        }
    }

    pub(super) fn file_action(&mut self, action: FileAction, ctx: &egui::Context) {
        match action {
            FileAction::New => self.request_new(),
            FileAction::Open => self.choose_circuit(),
            FileAction::Save => self.save_or_save_as(ctx),
            FileAction::SaveAs => self.begin_save_as(ctx),
        }
    }

    pub(super) fn save_or_save_as(&mut self, ctx: &egui::Context) {
        if self.canvas.file_path().is_none() {
            self.begin_save_as(ctx);
        } else {
            self.save_error = self.save_circuit().err();
        }
    }

    pub(super) fn choose_image_export(&mut self) {
        let suggested = self.canvas.file_path().map_or_else(
            || PathBuf::from("circuit.png"),
            |path| Path::new(path).with_extension("png"),
        );
        let mut picker = FileDialog::new()
            .set_title("Save Circuit as Image")
            .add_filter("PNG image", &["png"])
            .add_filter("JPEG image", &["jpg", "jpeg"])
            .add_filter("BMP image", &["bmp"])
            .add_filter("SVG image", &["svg"]);
        if let Some(parent) = suggested.parent().filter(|p| !p.as_os_str().is_empty()) {
            picker = picker.set_directory(parent);
        }
        if let Some(name) = suggested.file_name().and_then(|name| name.to_str()) {
            picker = picker.set_file_name(name);
        }
        if let Some(path) = picker.save_file() {
            self.image_export_error =
                file_actions::export_circuit_image(&self.canvas, &self.palette, &path).err();
        }
    }

    fn save_circuit(&mut self) -> Result<(), String> {
        let path = PathBuf::from(self.canvas.file_path().ok_or("No circuit file is open")?);
        let source = self.source.as_mut().ok_or("No circuit source is open")?;
        file_actions::save_circuit(&mut self.canvas, source, &path)?;
        self.document_modified = false;
        Ok(())
    }

    pub(super) fn save_circuit_as(&mut self, path: &Path) -> Result<(), String> {
        let current = self.canvas.file_path().map(PathBuf::from);
        let source = self.source.as_mut().ok_or("No circuit source is open")?;
        file_actions::save_circuit_as(&mut self.canvas, source, current.as_deref(), path)?;
        self.document_modified = false;
        if let Err(error) = self.component_library.refresh(&mut self.canvas) {
            self.component_library.error = Some(error);
        }
        Ok(())
    }

    pub(super) fn begin_save_as(&mut self, ctx: &egui::Context) {
        let suggested = if let Some(path) = self.canvas.file_path() {
            let path = Path::new(path);
            let mut name = path.file_stem().unwrap_or_default().to_os_string();
            name.push("-edited.circ1");
            path.with_file_name(name)
        } else {
            PathBuf::from("untitled.circ1")
        };
        self.save_error = None;
        let mut picker = FileDialog::new().add_filter("Circuit", &["circ1", "sim1"]);
        if let Some(parent) = suggested.parent().filter(|p| !p.as_os_str().is_empty()) {
            picker = picker.set_directory(parent);
        }
        if let Some(name) = suggested.file_name().and_then(|name| name.to_str()) {
            picker = picker.set_file_name(name);
        }
        self.finish_save_as(ctx, picker.save_file());
    }

    /// Seçici iptalinde bekleyen açma/kapatma işlemini tamamlamaz.
    pub(super) fn finish_save_as(&mut self, ctx: &egui::Context, path: Option<PathBuf>) {
        let Some(path) = path else {
            return;
        };
        match self.save_circuit_as(&path) {
            Ok(()) => {
                self.save_error = None;
                self.finish_pending_action(ctx);
            }
            Err(error) => self.save_error = Some(error),
        }
    }

    pub(super) fn finish_pending_action(&mut self, ctx: &egui::Context) {
        match self.pending_action.take() {
            Some(PendingAction::New) => self.new_circuit(),
            Some(PendingAction::Open(path)) => self.open_file(&path),
            Some(PendingAction::Close) => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            None => {}
        }
    }

    pub(super) fn guard_window_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| input.viewport().close_requested()) && !self.allow_close {
            self.circuit_settings.finish(&mut self.canvas);
            self.import_dialog = None;
            self.finish_editor_pointer();
            if self.simulation.is_some() || self.canvas.is_modified() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.pending_action = Some(PendingAction::Close);
                self.stop_simulation();
            }
        }
    }

    pub(super) fn show_import_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.import_dialog.take() else {
            return;
        };
        let mut import = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("import_circuit")).show(ctx, |ui| {
            ui.heading("Import circuit");
            ui.label("Choose a .circ1, .sim1 or .sim2 file.");
            ui.label(dialog.path.display().to_string());
            if ui.button("Choose file...").clicked() {
                if let Some(path) = FileDialog::new()
                    .add_filter("Circuit", &["circ1", "sim1", "sim2"])
                    .pick_file()
                {
                    dialog.path = path;
                    dialog.error = None;
                }
            }
            if let Some(error) = &dialog.error {
                ui.label(format!("Import error: {error}"));
            }
            ui.horizontal(|ui| {
                import = ui.button("Import").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if cancel {
            return;
        }
        if import {
            if self.simulation.is_some() {
                dialog.error = Some("Stop simulation before importing.".into());
            } else if dialog.path.as_os_str().is_empty() {
                dialog.error = Some("Choose a circuit file.".into());
            } else {
                match self.canvas.import_circuit_path(&dialog.path) {
                    Ok(_) => {
                        self.document_modified = self.canvas.is_modified();
                        self.show_properties = false;
                        self.property_editor = PropertyEditor::default();
                        return;
                    }
                    Err(error) => dialog.error = Some(error.to_string()),
                }
            }
        }
        self.import_dialog = Some(dialog);
    }

    pub(super) fn show_save_dialogs(&mut self, ctx: &egui::Context) {
        if self.simulation.is_some() {
            return;
        }
        if self.pending_action.is_some() {
            let mut save = false;
            let mut save_as = false;
            let mut discard = false;
            let mut cancel = false;
            egui::Modal::new(egui::Id::new("unsaved_circuit")).show(ctx, |ui| {
                ui.heading("Unsaved circuit changes");
                ui.label("Save changes before continuing?");
                if let Some(error) = &self.save_error {
                    ui.label(format!("Save error: {error}"));
                }
                if let Some(error) = &self.editor_error {
                    ui.label(format!("Edit error: {error}"));
                }
                ui.horizontal(|ui| {
                    save = ui.button("Save").clicked();
                    save_as = ui.button("Save As").clicked();
                    discard = ui.button("Discard").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
            if save {
                if self.canvas.file_path().is_none() {
                    self.begin_save_as(ctx);
                } else {
                    match self.save_circuit() {
                        Ok(()) => {
                            self.save_error = None;
                            self.finish_pending_action(ctx);
                        }
                        Err(error) => self.save_error = Some(error),
                    }
                }
            } else if save_as {
                self.begin_save_as(ctx);
            } else if discard {
                self.save_error = None;
                self.finish_pending_action(ctx);
            } else if cancel {
                self.pending_action = None;
                self.save_error = None;
            }
        }
    }
}
