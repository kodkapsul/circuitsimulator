use eframe::egui;
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

use crate::package_pins::Footprint;
use crate::{
    McuFileAction, MediaAction, MemoryAction, PackageFileAction, PropertyEditor, SdCardAction,
    Viewer, file_actions, media, memory, package_files,
};

impl Viewer {
    pub(super) fn mcu_file_action(&mut self, uid: &str, action: McuFileAction) {
        let result = if matches!(action, McuFileAction::ReloadFirmware) {
            file_actions::reload_mcu_firmware(&mut self.canvas, uid).map(Some)
        } else {
            let selected = match action {
                McuFileAction::LoadFirmware => file_actions::pick_firmware_file(),
                McuFileAction::LoadEeprom => FileDialog::new()
                    .set_title(action.title())
                    .add_filter("EEPROM", &["data", "hex", "bin"])
                    .pick_file(),
                McuFileAction::SaveEeprom => FileDialog::new()
                    .set_title(action.title())
                    .add_filter("EEPROM", &["data", "bin"])
                    .save_file(),
                McuFileAction::ReloadFirmware => unreachable!(),
            };
            file_actions::apply_selected_mcu_file(
                &mut self.canvas,
                uid,
                action,
                selected.as_deref(),
            )
        };
        match result {
            Ok(Some(changed)) => {
                self.editor_error = None;
                if changed {
                    self.document_modified = self.canvas.is_modified();
                    self.property_editor = PropertyEditor::default();
                }
            }
            Ok(None) => {}
            Err(error) => self.editor_error = Some(error),
        }
    }

    pub(super) fn memory_action(&mut self, uid: String, action: MemoryAction) {
        self.editor_error = None;
        if matches!(action, MemoryAction::Open) {
            self.memory.open(&self.canvas, uid);
            return;
        }
        let picker = FileDialog::new().set_title(match action {
            MemoryAction::Load => "Load memory data",
            MemoryAction::Save => "Save memory data",
            MemoryAction::Open => unreachable!(),
        });
        let selected = match action {
            MemoryAction::Load => picker
                .add_filter("Memory data", &["data", "hex", "ihx", "bin"])
                .pick_file(),
            MemoryAction::Save => picker
                .add_filter("Memory data", &["data", "bin"])
                .save_file(),
            MemoryAction::Open => unreachable!(),
        };
        let Some(path) = selected else {
            return;
        };
        let result = match action {
            MemoryAction::Load => {
                memory::load(&mut self.canvas, &uid, &path, self.simulation.is_some())
            }
            MemoryAction::Save => {
                if let Some(worker) = &self.simulation {
                    if self.simulation_started && !self.simulation_stopped && !worker.is_stopping()
                    {
                        worker.export_memory(uid, path).map(|()| false)
                    } else {
                        Err(
                            "Live memory is unavailable while simulation is starting or stopping."
                                .into(),
                        )
                    }
                } else {
                    self.canvas
                        .memory_item_info(&uid)
                        .ok_or_else(|| format!("Memory component '{uid}' no longer exists"))
                        .and_then(|info| memory::save(&path, &info.data))
                        .map(|()| false)
                }
            }
            MemoryAction::Open => unreachable!(),
        };
        match result {
            Ok(true) => {
                self.document_modified = self.canvas.is_modified();
                self.property_editor = PropertyEditor::default();
                self.memory.simulation_changed();
            }
            Ok(false) => {}
            Err(error) => self.editor_error = Some(error),
        }
    }

    pub(super) fn sd_card_action(&mut self, uid: &str, action: SdCardAction) {
        self.editor_error = None;
        let path = match action {
            SdCardAction::Load => {
                let Some(path) = FileDialog::new()
                    .set_title("Load SD card image")
                    .add_filter("Disk image", &["img"])
                    .pick_file()
                else {
                    return;
                };
                Some(path)
            }
            SdCardAction::Eject => None,
        };
        match file_actions::apply_sd_card_action(
            &mut self.canvas,
            uid,
            path.as_deref(),
            self.simulation.is_some(),
        ) {
            Ok(true) => {
                self.document_modified = self.canvas.is_modified();
                self.property_editor = PropertyEditor::default();
            }
            Ok(false) => {}
            Err(error) => self.editor_error = Some(error),
        }
    }

    pub(super) fn media_action(&mut self, uid: &str, action: MediaAction) {
        self.editor_error = None;
        let picker = FileDialog::new().set_title(match action {
            MediaAction::LoadAudio => "Load Audio File",
            MediaAction::LoadImage => "Load Image",
            MediaAction::SaveImage => "Save Image",
        });
        let path = match action {
            MediaAction::LoadAudio => picker.add_filter("WAV audio", &["wav"]).pick_file(),
            MediaAction::LoadImage => picker
                .add_filter("Image", &["png", "jpg", "jpeg", "bmp"])
                .pick_file(),
            MediaAction::SaveImage => picker
                .add_filter("PNG image", &["png"])
                .set_file_name("image.png")
                .save_file(),
        };
        let Some(path) = path else {
            return;
        };
        let result = match action {
            MediaAction::LoadAudio => {
                media::load_audio(&mut self.canvas, uid, &path, self.simulation.is_some())
            }
            MediaAction::LoadImage => {
                media::load_image(&mut self.canvas, uid, &path, self.simulation.is_some())
            }
            MediaAction::SaveImage => media::save_image(&self.canvas, uid, &path).map(|()| false),
        };
        match result {
            Ok(true) => {
                self.document_modified = self.canvas.is_modified();
                self.property_editor = PropertyEditor::default();
            }
            Ok(false) => {}
            Err(error) => self.editor_error = Some(error),
        }
    }

    pub(super) fn package_file_action(&mut self, uid: &str, action: PackageFileAction) {
        self.editor_error = None;
        if matches!(action, PackageFileAction::Load)
            && (self.simulation.is_some() || self.canvas.sim_running())
        {
            self.editor_error = Some("Stop the simulation before loading a package.".into());
            return;
        }
        let picker = FileDialog::new()
            .set_title(match action {
                PackageFileAction::Load => "Load Package",
                PackageFileAction::Save => "Save Package",
            })
            .add_filter("Package", &["package"]);
        let selected = match action {
            PackageFileAction::Load => picker.pick_file(),
            PackageFileAction::Save => picker.set_file_name("package.package").save_file(),
        };
        let Some(path) = selected else {
            return;
        };
        if matches!(action, PackageFileAction::Load)
            && MessageDialog::new()
                .set_title("Load Package")
                .set_description("Loading replaces the package. Wires connected to removed pins will be removed. You can undo this change.")
                .set_level(MessageLevel::Warning)
                .set_buttons(MessageButtons::OkCancel)
                .show() != MessageDialogResult::Ok
        {
            return;
        }
        let result = match action {
            PackageFileAction::Load => {
                package_files::load(&mut self.canvas, uid, &path, self.simulation.is_some())
            }
            PackageFileAction::Save => {
                package_files::save(&self.canvas, uid, &path).map(|()| false)
            }
        };
        match result {
            Ok(true) => {
                self.document_modified = self.canvas.is_modified();
                self.property_editor = PropertyEditor::default();
            }
            Ok(false) => {}
            Err(error) => self.editor_error = Some(error),
        }
    }

    pub(super) fn apply_footprint(&mut self, uid: &str, footprint: Footprint) {
        self.editor_error = None;
        if self.simulation.is_some() || self.canvas.sim_running() {
            self.editor_error =
                Some("Stop the simulation before changing the package footprint.".into());
            return;
        }
        if MessageDialog::new()
            .set_title("Replace package footprint")
            .set_description("This replaces the package and its pins. Existing connections may move or be removed. You can undo this change.")
            .set_level(MessageLevel::Warning)
            .set_buttons(MessageButtons::OkCancel)
            .show() != MessageDialogResult::Ok
        {
            return;
        }
        match footprint.apply(&mut self.canvas, uid, self.simulation.is_some()) {
            Ok(true) => {
                self.document_modified = self.canvas.is_modified();
                self.property_editor = PropertyEditor::default();
            }
            Ok(false) => {}
            Err(error) => self.editor_error = Some(error),
        }
    }

    pub(super) fn show_pin_generator(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.pin_generator.take() else {
            return;
        };
        match dialog.show(ctx, &mut self.canvas, self.simulation.is_some()) {
            Some(true) => {
                self.document_modified = self.canvas.is_modified();
                self.property_editor = PropertyEditor::default();
            }
            Some(false) => {}
            None => self.pin_generator = Some(dialog),
        }
    }

    pub(super) fn show_pin_editor(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.pin_editor.take() else {
            return;
        };
        match dialog.show(ctx, &mut self.canvas, self.simulation.is_some()) {
            Some(true) => {
                self.document_modified = self.canvas.is_modified();
                self.property_editor = PropertyEditor::default();
            }
            Some(false) => {}
            None => self.pin_editor = Some(dialog),
        }
    }
}
