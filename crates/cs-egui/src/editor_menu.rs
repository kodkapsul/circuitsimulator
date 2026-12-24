use cs_engine::canvas::scene::{HitTarget, Part};
use cs_engine::canvas::{Canvas, Point};
use cs_engine::components::ShapeKind;
use eframe::egui;

use crate::package_pins::Footprint;
use crate::peripheral_monitor::{self, MonitorPort};
use crate::{
    McuFileAction, MediaAction, MemoryAction, PackageFileAction, SdCardAction, main_mcu_uid,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditorCommand {
    Copy,
    Cut,
    Paste,
    RequestPaste,
    Undo,
    Redo,
    Import,
    ExportImage,
    Remove,
    Properties,
    RotateCw,
    RotateCcw,
    Rotate180,
    MirrorVertical,
    MirrorHorizontal,
}

/// UI'ya dönen eylemler, dosya pencerelerinin menü kodundan ayrı yönetilmesini sağlar.
#[derive(Default)]
pub(super) struct EditorCommandResult {
    pub(super) changed: bool,
    pub(super) removed: bool,
    pub(super) properties: bool,
    pub(super) import: bool,
    pub(super) export_image: bool,
    pub(super) attempted: bool,
    pub(super) error: Option<String>,
    pub(super) mcu_file: Option<(String, McuFileAction)>,
    pub(super) main_mcu: Option<String>,
    pub(super) mcu_monitor: Option<String>,
    pub(super) peripheral_monitor: Option<MonitorPort>,
    pub(super) instrument: Option<String>,
    pub(super) memory: Option<(String, MemoryAction)>,
    pub(super) sd_card: Option<(String, SdCardAction)>,
    pub(super) media: Option<(String, MediaAction)>,
    pub(super) generate_pins: Option<String>,
    pub(super) edit_package_pin: Option<(String, String)>,
    pub(super) select_exposed: Option<String>,
    pub(super) board_layout: Option<String>,
    pub(super) package_file: Option<(String, PackageFileAction)>,
    pub(super) footprint: Option<(String, Footprint)>,
}

/// Sağ tık, kısayol ve ana menü komutlarını aynı seçim ve düzenleme kurallarıyla işler.
pub(super) fn handle(
    canvas: &mut Canvas,
    ui: &egui::Ui,
    response: &egui::Response,
    enabled: bool,
    monitoring_enabled: bool,
    clipboard_text: &mut Option<String>,
    menu_command: Option<EditorCommand>,
) -> EditorCommandResult {
    let paste_position_id = response.id.with("paste_position");
    let pending_paste_id = response.id.with("pending_paste");
    let package_pin_id = response.id.with("package_pin_target");
    let inversion_pin_id = response.id.with("inversion_pin_target");
    let pass = ui.ctx().cumulative_pass_nr();
    if (enabled || monitoring_enabled) && response.clicked_by(egui::PointerButton::Secondary) {
        if let Some(pos) = response.interact_pointer_pos() {
            let local = pos - response.rect.min;
            let scene = canvas
                .viewport()
                .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
            ui.ctx()
                .data_mut(|data| data.insert_temp(paste_position_id, scene));
            let package_pin = match canvas.scene().hit_top(scene) {
                Some(HitTarget::Pin { index, pin })
                    if matches!(canvas.scene().items()[index].kind, Part::SubPackage(_)) =>
                {
                    pin.id
                        .strip_prefix(&format!("{}-", pin.item_id))
                        .map(|local| (pin.item_id.clone(), local.to_owned()))
                }
                _ => None,
            };
            ui.ctx()
                .data_mut(|data| data.insert_temp(package_pin_id, package_pin));
            let inversion_pin = match canvas.scene().hit_top(scene) {
                Some(HitTarget::Pin { pin, .. })
                    if canvas.scene().supports_pin_inversion(&pin.id) =>
                {
                    Some(pin.id)
                }
                _ => None,
            };
            ui.ctx()
                .data_mut(|data| data.insert_temp(inversion_pin_id, inversion_pin));
            match canvas.scene().hit_top(scene) {
                Some(HitTarget::Body { index })
                | Some(HitTarget::Label { index, .. })
                | Some(HitTarget::Pin { index, .. }) => {
                    if !canvas.scene().items()[index].selected {
                        canvas.scene_mut().select_only(index);
                    }
                }
                Some(HitTarget::Wire { index, .. }) => {
                    if !canvas.scene().wires()[index].selected {
                        canvas.scene_mut().select_only_wire(index);
                    }
                }
                None => {
                    canvas.scene_mut().clear_selection();
                }
            }
            response.request_focus();
        }
    }

    let has_item = canvas.scene().items().iter().any(|item| item.selected);
    let has_selection = canvas.scene().any_selected();
    let mcu_uid = canvas.single_selected_item_uid().and_then(|uid| {
        canvas
            .scene()
            .item_by_id(uid)
            .and_then(|item| matches!(item.kind, Part::Mcu(_)).then(|| uid.to_owned()))
    });
    let serial_uid = canvas.single_selected_item_uid().and_then(|uid| {
        canvas.scene().item_by_id(uid).and_then(|item| {
            matches!(
                item.kind,
                Part::SerialTerm(_) | Part::SerialPort(_) | Part::Esp01(_)
            )
            .then(|| uid.to_owned())
        })
    });
    let instrument_uid = canvas.single_selected_item_uid().and_then(|uid| {
        canvas.scene().item_by_id(uid).and_then(|item| {
            matches!(item.kind, Part::Oscope(_) | Part::LogicAnalyzer(_)).then(|| uid.to_owned())
        })
    });
    let memory_uid = canvas.single_selected_item_uid().and_then(|uid| {
        canvas.scene().item_by_id(uid).and_then(|item| {
            matches!(
                item.kind,
                Part::Memory(_) | Part::DynamicMemory(_) | Part::I2CRam(_)
            )
            .then(|| uid.to_owned())
        })
    });
    let sd_card = canvas.single_selected_item_uid().and_then(|uid| {
        canvas.scene().item_by_id(uid).and_then(|item| {
            if let Part::SdCard(card) = &item.kind {
                Some((uid.to_owned(), !card.file.is_empty()))
            } else {
                None
            }
        })
    });
    let media_target = canvas.single_selected_item_uid().and_then(|uid| {
        canvas
            .scene()
            .item_by_id(uid)
            .and_then(|item| match &item.kind {
                Part::WaveGen(_) => Some((uid.to_owned(), false, false)),
                Part::Shape(shape) if shape.shape_kind == ShapeKind::Image => {
                    Some((uid.to_owned(), true, shape.image_pixmap.is_some()))
                }
                _ => None,
            })
    });
    let package_uid = canvas.single_selected_item_uid().and_then(|uid| {
        canvas
            .scene()
            .item_by_id(uid)
            .and_then(|item| matches!(item.kind, Part::SubPackage(_)).then(|| uid.to_owned()))
    });
    let mut command = menu_command.filter(|_| enabled);
    let mut mcu_action = None;
    let mut main_mcu = None;
    let mut mcu_monitor = None;
    let mut peripheral_monitor = None;
    let mut instrument = None;
    let mut memory = None;
    let mut sd_action = None;
    let mut media = None;
    let mut generate_pins = None;
    let mut edit_package_pin = None;
    let mut select_exposed = None;
    let mut board_layout = None;
    let mut invert_pin = None;
    let mut package_file = None;
    let mut footprint = None;
    let mut paste_position =
        matches!(command, Some(EditorCommand::RequestPaste)).then(|| canvas.last_scene());
    if response.context_menu_opened() || enabled || monitoring_enabled {
        response.context_menu(|ui| {
            if !enabled && !monitoring_enabled {
                ui.close_menu();
                return;
            }
            let pin_target = ui.ctx().data(|data| {
                data.get_temp::<Option<(String, String)>>(package_pin_id)
                    .flatten()
            });
            if let Some((uid, pin)) = pin_target {
                if ui
                    .add_enabled(enabled, egui::Button::new("Edit Pin..."))
                    .clicked()
                {
                    edit_package_pin = Some((uid, pin));
                    ui.close_menu();
                }
                ui.separator();
            }
            let pin_target = ui
                .ctx()
                .data(|data| data.get_temp::<Option<String>>(inversion_pin_id).flatten());
            if let Some(pin) = pin_target {
                let inverted = canvas.is_pin_inverted(&pin);
                if ui
                    .add_enabled(enabled, egui::Button::new("Invert Pin").selected(inverted))
                    .clicked()
                {
                    invert_pin = Some((pin, !inverted));
                    ui.close_menu();
                }
                ui.separator();
            }
            if let Some(uid) = &mcu_uid {
                if ui
                    .add_enabled(
                        enabled,
                        egui::Button::new("Main MCU")
                            .selected(main_mcu_uid(canvas) == Some(uid.as_str())),
                    )
                    .clicked()
                {
                    main_mcu = Some(uid.clone());
                    ui.close_menu();
                }
                let has_eeprom = canvas.scene().item_by_id(uid).is_some_and(|item| {
                    matches!(&item.kind, Part::Mcu(mcu) if !mcu.mcu.device.eeprom().is_empty())
                });
                for action in [
                    McuFileAction::LoadFirmware,
                    McuFileAction::ReloadFirmware,
                    McuFileAction::LoadEeprom,
                    McuFileAction::SaveEeprom,
                ] {
                    let active = match action {
                        McuFileAction::ReloadFirmware => canvas.firmware_path_for(uid).is_some(),
                        McuFileAction::LoadEeprom | McuFileAction::SaveEeprom => has_eeprom,
                        McuFileAction::LoadFirmware => true,
                    };
                    if ui
                        .add_enabled(enabled && active, egui::Button::new(action.title()))
                        .clicked()
                    {
                        mcu_action = Some((uid.clone(), action));
                        ui.close_menu();
                    }
                }
                if ui
                    .add_enabled(monitoring_enabled, egui::Button::new("Open MCU monitor"))
                    .clicked()
                {
                    mcu_monitor = Some(uid.clone());
                    ui.close_menu();
                }
                let ports = peripheral_monitor::ports_for(canvas, uid);
                ui.add_enabled_ui(monitoring_enabled && !ports.is_empty(), |ui| {
                    ui.menu_button("Open Monitor", |ui| {
                        for port in ports {
                            if ui.button(&port.name).clicked() {
                                peripheral_monitor = Some(port);
                                ui.close_menu();
                            }
                        }
                    });
                });
                if peripheral_monitor.is_some() {
                    ui.close_menu();
                }
                ui.separator();
            }
            if let Some(uid) = &serial_uid {
                if ui
                    .add_enabled(monitoring_enabled, egui::Button::new("Open Serial Monitor"))
                    .clicked()
                {
                    peripheral_monitor = peripheral_monitor::ports_for(canvas, uid)
                        .into_iter()
                        .next();
                    ui.close_menu();
                }
                ui.separator();
            }
            if let Some(uid) = &instrument_uid {
                let label = match &canvas
                    .scene()
                    .item_by_id(uid)
                    .expect("selected instrument")
                    .kind
                {
                    Part::Oscope(_) => "Open Oscilloscope Window",
                    _ => "Open Logic Analyzer Window",
                };
                if ui
                    .add_enabled(monitoring_enabled, egui::Button::new(label))
                    .clicked()
                {
                    instrument = Some(uid.clone());
                    ui.close_menu();
                }
                ui.separator();
            }
            if let Some(uid) = &memory_uid {
                for (label, action, active) in [
                    ("Show Memory Table", MemoryAction::Open, monitoring_enabled),
                    ("Load data...", MemoryAction::Load, enabled),
                    ("Save data...", MemoryAction::Save, monitoring_enabled),
                ] {
                    if ui.add_enabled(active, egui::Button::new(label)).clicked() {
                        memory = Some((uid.clone(), action));
                        ui.close_menu();
                    }
                }
                ui.separator();
            }
            if let Some((uid, inserted)) = &sd_card {
                for (label, action, active) in [
                    ("Load .img File...", SdCardAction::Load, enabled),
                    ("Eject SD card", SdCardAction::Eject, enabled && *inserted),
                ] {
                    if ui.add_enabled(active, egui::Button::new(label)).clicked() {
                        sd_action = Some((uid.clone(), action));
                        ui.close_menu();
                    }
                }
                ui.separator();
            }
            if let Some((uid, image, available)) = &media_target {
                if *image {
                    if ui
                        .add_enabled(enabled, egui::Button::new("Load Image..."))
                        .clicked()
                    {
                        media = Some((uid.clone(), MediaAction::LoadImage));
                        ui.close_menu();
                    }
                    if ui
                        .add_enabled(
                            monitoring_enabled && *available,
                            egui::Button::new("Save Image..."),
                        )
                        .clicked()
                    {
                        media = Some((uid.clone(), MediaAction::SaveImage));
                        ui.close_menu();
                    }
                } else if ui
                    .add_enabled(enabled, egui::Button::new("Load Audio File..."))
                    .clicked()
                {
                    media = Some((uid.clone(), MediaAction::LoadAudio));
                    ui.close_menu();
                }
                ui.separator();
            }
            if let Some(uid) = &package_uid {
                if ui
                    .add_enabled(enabled, egui::Button::new("Edit Board Layout"))
                    .clicked()
                {
                    board_layout = Some(uid.clone());
                    ui.close_menu();
                }
                if ui
                    .add_enabled(enabled, egui::Button::new("Select Exposed Components"))
                    .clicked()
                {
                    select_exposed = Some(uid.clone());
                    ui.close_menu();
                }
                for (label, action, active) in [
                    ("Load Package...", PackageFileAction::Load, enabled),
                    (
                        "Save Package...",
                        PackageFileAction::Save,
                        monitoring_enabled,
                    ),
                ] {
                    if ui.add_enabled(active, egui::Button::new(label)).clicked() {
                        package_file = Some((uid.clone(), action));
                        ui.close_menu();
                    }
                }
                if ui
                    .add_enabled(enabled, egui::Button::new("Generate Pins..."))
                    .clicked()
                {
                    generate_pins = Some(uid.clone());
                    ui.close_menu();
                }
                ui.add_enabled_ui(enabled, |ui| {
                    ui.menu_button("Footprints", |ui| {
                        for preset in Footprint::ALL {
                            if ui.button(preset.label()).clicked() {
                                footprint = Some((uid.clone(), preset));
                                ui.close_menu();
                            }
                        }
                    });
                });
                if footprint.is_some() {
                    ui.close_menu();
                }
                ui.separator();
            }
            if !enabled {
                ui.label("Circuit editing is disabled during simulation.");
                return;
            }
            if !has_selection {
                for (label, shortcut, item, active) in [
                    ("Paste", "Ctrl+V", EditorCommand::RequestPaste, true),
                    ("Undo", "Ctrl+Z", EditorCommand::Undo, canvas.can_undo()),
                    ("Redo", "Ctrl+Y", EditorCommand::Redo, canvas.can_redo()),
                ] {
                    if ui
                        .add_enabled(active, egui::Button::new(label).shortcut_text(shortcut))
                        .clicked()
                    {
                        command = Some(item);
                        paste_position = ui
                            .ctx()
                            .data(|data| data.get_temp::<Point>(paste_position_id));
                        ui.close_menu();
                    }
                }
                ui.separator();
                if ui.button("Import Circuit").clicked() {
                    command = Some(EditorCommand::Import);
                    ui.close_menu();
                }
                if ui.button("Save Circuit as Image...").clicked() {
                    command = Some(EditorCommand::ExportImage);
                    ui.close_menu();
                }
                return;
            }
            for (label, shortcut, item, active) in [
                ("Copy", "Ctrl+C", EditorCommand::Copy, has_item),
                ("Cut", "Ctrl+X", EditorCommand::Cut, has_item),
                ("Remove", "Del", EditorCommand::Remove, true),
                (
                    "Edit Properties",
                    "Ctrl+E",
                    EditorCommand::Properties,
                    has_item,
                ),
            ] {
                if ui
                    .add_enabled(active, egui::Button::new(label).shortcut_text(shortcut))
                    .clicked()
                {
                    command = Some(item);
                    ui.close_menu();
                }
            }
            ui.separator();
            for (label, shortcut, item) in [
                ("Rotate CW", "Ctrl+R", EditorCommand::RotateCw),
                ("Rotate CCW", "Ctrl+Shift+R", EditorCommand::RotateCcw),
                ("Rotate 180", "", EditorCommand::Rotate180),
                ("Vertical Mirror", "Ctrl+L", EditorCommand::MirrorVertical),
                (
                    "Horizontal Mirror",
                    "Ctrl+Shift+L",
                    EditorCommand::MirrorHorizontal,
                ),
            ] {
                if ui
                    .add_enabled(has_item, egui::Button::new(label).shortcut_text(shortcut))
                    .clicked()
                {
                    command = Some(item);
                    ui.close_menu();
                }
            }
        });
    }
    if command.is_some()
        || mcu_action.is_some()
        || main_mcu.is_some()
        || mcu_monitor.is_some()
        || peripheral_monitor.is_some()
        || instrument.is_some()
        || memory.is_some()
        || sd_action.is_some()
        || media.is_some()
    {
        response.request_focus();
    }

    let mut pasted_text = None;
    if enabled && response.has_focus() && !response.context_menu_opened() && command.is_none() {
        command = ui.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Copy if has_item => Some(EditorCommand::Copy),
                egui::Event::Cut if has_item => Some(EditorCommand::Cut),
                egui::Event::Paste(text) => {
                    pasted_text = Some(text.clone());
                    Some(EditorCommand::Paste)
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.command && !modifiers.alt && !modifiers.shift => match key {
                    egui::Key::Z if canvas.can_undo() => Some(EditorCommand::Undo),
                    egui::Key::Y if canvas.can_redo() => Some(EditorCommand::Redo),
                    egui::Key::E if has_item => Some(EditorCommand::Properties),
                    egui::Key::R if has_item => Some(EditorCommand::RotateCw),
                    egui::Key::L if has_item => Some(EditorCommand::MirrorVertical),
                    _ => None,
                },
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.command && !modifiers.alt && modifiers.shift && has_item => {
                    match key {
                        egui::Key::R => Some(EditorCommand::RotateCcw),
                        egui::Key::L => Some(EditorCommand::MirrorHorizontal),
                        _ => None,
                    }
                }
                _ => None,
            })
        });
    }

    let pending_paste = ui.ctx().data_mut(|data| {
        let pending = data.get_temp::<(Point, u64)>(pending_paste_id);
        if pending.is_some_and(|(_, requested)| pass > requested) {
            data.remove::<(Point, u64)>(pending_paste_id);
        }
        pending
            .filter(|(_, requested)| pass == requested + 1)
            .map(|(pos, _)| pos)
    });
    let mut result = EditorCommandResult {
        attempted: command.is_some()
            || invert_pin.is_some()
            || mcu_action.is_some()
            || main_mcu.is_some()
            || mcu_monitor.is_some()
            || peripheral_monitor.is_some(),
        mcu_file: mcu_action,
        main_mcu,
        mcu_monitor,
        peripheral_monitor,
        instrument,
        memory,
        sd_card: sd_action,
        media,
        generate_pins,
        edit_package_pin,
        select_exposed,
        board_layout,
        package_file,
        footprint,
        ..Default::default()
    };
    if let Some((pin, inverted)) = invert_pin {
        match canvas.edit_pin_inverted(&pin, inverted) {
            Ok(change) => result.changed = change.history,
            Err(error) => result.error = Some(error.to_owned()),
        }
    }
    match command {
        Some(EditorCommand::Copy | EditorCommand::Cut) => match canvas.selection_for_clipboard() {
            Ok(Some((source, origin))) => {
                let text = format!(
                    "CS-CIRCUIT-CLIPBOARD/1\n{} {}\n{}",
                    origin.x, origin.y, source
                );
                ui.ctx().copy_text(text.clone());
                *clipboard_text = Some(text);
                if matches!(command, Some(EditorCommand::Cut)) {
                    result.changed = canvas.cut_selection().history;
                    result.removed = result.changed;
                }
            }
            Ok(None) => result.error = Some("Cannot copy the selected component.".into()),
            Err(error) => result.error = Some(error.to_string()),
        },
        Some(EditorCommand::RequestPaste) => {
            if let Some(position) = paste_position {
                ui.ctx()
                    .data_mut(|data| data.insert_temp(pending_paste_id, (position, pass)));
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                ui.ctx().request_repaint();
            } else {
                result.error = Some("Cannot determine the paste position.".into());
            }
        }
        Some(EditorCommand::Paste) => {
            let position = pending_paste.or_else(|| {
                ui.input(|input| input.pointer.hover_pos())
                    .filter(|pos| response.rect.contains(*pos))
                    .map(|pos| {
                        let local = pos - response.rect.min;
                        canvas
                            .viewport()
                            .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)))
                    })
            });
            if let Some(scene) = position {
                let parsed = pasted_text
                    .as_deref()
                    .and_then(|text| text.strip_prefix("CS-CIRCUIT-CLIPBOARD/1\n"))
                    .and_then(|text| text.split_once('\n'))
                    .and_then(|(coords, source)| {
                        let (x, y) = coords.split_once(' ')?;
                        Some((source, Point::new(x.parse().ok()?, y.parse().ok()?)))
                    });
                match parsed {
                    Some((source, origin)) => {
                        match canvas.paste_from_clipboard(source, origin, scene) {
                            Ok(change) => result.changed = change.history,
                            Err(error) => result.error = Some(error.to_string()),
                        }
                    }
                    None => {
                        result.error =
                            Some("Clipboard does not contain a valid circuit selection.".into())
                    }
                }
            } else {
                result.error = Some("Move the pointer over the canvas before pasting.".into());
            }
        }
        Some(EditorCommand::Undo) => result.changed = canvas.undo().history,
        Some(EditorCommand::Redo) => result.changed = canvas.redo().history,
        Some(EditorCommand::Import) => result.import = true,
        Some(EditorCommand::ExportImage) => result.export_image = true,
        Some(EditorCommand::Remove) => {
            result.changed = canvas.delete_selected().history;
            result.removed = result.changed;
        }
        Some(EditorCommand::Properties) => result.properties = true,
        Some(EditorCommand::RotateCw) => result.changed = canvas.rotate_cw().history,
        Some(EditorCommand::RotateCcw) => result.changed = canvas.rotate_ccw().history,
        Some(EditorCommand::Rotate180) => result.changed = canvas.rotate_selected(180.0).history,
        Some(EditorCommand::MirrorVertical) => result.changed = canvas.flip_h().history,
        Some(EditorCommand::MirrorHorizontal) => result.changed = canvas.flip_v().history,
        None => {}
    }
    result
}
