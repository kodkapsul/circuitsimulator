use std::time::{Duration, Instant};

use cs_engine::i18n;
use cs_engine::settings;
use cs_engine::theme::ColorTheme;
use eframe::egui;

use crate::{
    ImportDialog, MainMenuAction, MainMenuState, MonitorTab, PropertyEditor,
    REGISTER_REFRESH_INTERVAL, Viewer, app_settings, canvas_render, file_actions, main_mcu_uid,
    main_menu, monitor, properties, theme_color,
};

impl Viewer {
    fn show_toolbar(&mut self, ctx: &egui::Context, can_edit: bool) {
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Experimental circuit viewer");
                if ui
                    .add_enabled(can_edit && self.source.is_some(), egui::Button::new(i18n::tr("Circuit Settings")))
                    .clicked()
                {
                    self.show_circuit_settings = true;
                }
                if ui.button("+").clicked() {
                    self.canvas.zoom_in();
                }
                if ui.button("-").clicked() {
                    self.canvas.zoom_out();
                }
                if ui.button("Fit").clicked() {
                    self.canvas.zoom_to_fit();
                }
                ui.toggle_value(&mut self.show_simulation_log, "Console");
                if self.simulation.is_some() {
                    ui.toggle_value(&mut self.simulation_info.visible, i18n::tr("Simulation Info"));
                }
                if ui.toggle_value(&mut self.show_registers, "MCU monitor").clicked() && self.show_registers {
                    self.open_mcu_monitor(None);
                }
                if ui
                    .add_enabled(
                        self.simulation.is_none()
                            && self.import_dialog.is_none()
                            && self.editor_pointer.is_none()
                            && !self.canvas.scene().drawing()
                            && self.document_modified,
                        egui::Button::new("Save"),
                    )
                    .clicked()
                {
                    self.save_or_save_as(ctx);
                }
                if ui
                    .add_enabled(
                        self.simulation.is_none()
                            && self.import_dialog.is_none()
                            && self.editor_pointer.is_none()
                            && !self.canvas.scene().drawing()
                            && self.source.is_some(),
                        egui::Button::new("Save As"),
                    )
                    .clicked()
                {
                    self.begin_save_as(ctx);
                }
                if self.simulation.is_none() {
                    if ui
                        .add_enabled(
                            self.pending_action.is_none()
                                && self.import_dialog.is_none()
                                && self.editor_pointer.is_none()
                                && !self.canvas.scene().drawing()
                                && !self.canvas.is_linking_exposed()
                                && !self.canvas.is_board_layout()
                                && self.canvas.scene().any_selected(),
                            egui::Button::new("Delete"),
                        )
                        .clicked()
                        && self.canvas.delete_selected().history
                    {
                        self.document_modified = self.canvas.is_modified();
                        self.show_properties = false;
                        self.property_editor = PropertyEditor::default();
                    }
                    if ui
                        .add_enabled(
                            self.editor_pointer.is_none()
                                && self.import_dialog.is_none()
                                && !self.canvas.scene().drawing()
                                && self.canvas.can_undo(),
                            egui::Button::new("Undo"),
                        )
                        .clicked()
                    {
                        self.canvas.undo();
                        self.document_modified = self.canvas.is_modified();
                        self.property_editor = PropertyEditor::default();
                    }
                    if ui
                        .add_enabled(
                            self.editor_pointer.is_none()
                                && self.import_dialog.is_none()
                                && !self.canvas.scene().drawing()
                                && self.canvas.can_redo(),
                            egui::Button::new("Redo"),
                        )
                        .clicked()
                    {
                        self.canvas.redo();
                        self.document_modified = self.canvas.is_modified();
                        self.property_editor = PropertyEditor::default();
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(self.import_dialog.is_none(), egui::Button::new("Open"))
                    .clicked()
                    && self.import_dialog.is_none()
                {
                    self.choose_circuit();
                }
                ui.label("or drop a circuit file");
            });
            if let Some(path) = self.canvas.file_path() {
                let modified = if self.document_modified { " (unsaved)" } else { "" };
                ui.label(format!("Viewing: {path}{modified}"));
            } else if self.source.is_some() {
                let modified = if self.document_modified { " (unsaved)" } else { "" };
                ui.label(format!("Viewing: Untitled{modified}"));
            }
            if let Some(error) = &self.open_error {
                ui.label(format!("Error: {error}"));
            }
            if let Some(error) = &self.editor_error {
                ui.label(format!("Edit error: {error}"));
            }
            if let Some(error) = &self.simulation_error {
                ui.label(format!("Simulation error: {error}"));
            }
            if let Some(error) = &self.save_error {
                ui.label(format!("Save error: {error}"));
            }
            if let Some(error) = &self.image_export_error {
                ui.label(format!("Image export error: {error}"));
            }
            if self.source.is_some() {
                ui.label("Experimental: stopping discards runtime state; running may modify external files.");
            }
            if self.canvas.is_linking_exposed() {
                ui.horizontal(|ui| {
                    ui.label("Select exposed components: click to toggle; click empty space or press Esc to finish.");
                    if ui.button("Done").clicked() {
                        self.canvas.stop_linking();
                    }
                });
            }
            if self.canvas.is_board_layout() {
                ui.horizontal(|ui| {
                    ui.label("Board layout: drag components onto the board; press R to rotate.");
                    let selected = self.canvas.scene().items().iter().any(|item| item.selected);
                    if ui.add_enabled(selected, egui::Button::new("Rotate")).clicked() {
                        self.canvas.rotate_cw();
                        self.document_modified = self.canvas.is_modified();
                    }
                    if ui.add_enabled(selected, egui::Button::new("Mirror Vertical")).clicked() {
                        self.canvas.flip_h();
                        self.document_modified = self.canvas.is_modified();
                    }
                    if ui.add_enabled(selected, egui::Button::new("Mirror Horizontal")).clicked() {
                        self.canvas.flip_v();
                        self.document_modified = self.canvas.is_modified();
                    }
                    if ui.button("Done").clicked() {
                        self.finish_editor_pointer();
                        self.canvas.exit_board_layout();
                        self.document_modified = self.canvas.is_modified();
                    }
                });
            }
            if let Some(frame) = &self.simulation_frame {
                if let Some(warning) = &frame.warning {
                    ui.label(format!("Simulation warning: {warning}"));
                }
            }
        });
    }

    fn show_mcu_monitor(&mut self, ctx: &egui::Context) {
        if self.show_registers {
            let active_worker = self.simulation.as_ref().filter(|worker| {
                self.simulation_started && !worker.is_stopping() && !self.simulation_stopped
            });
            if let Some(worker) = active_worker {
                if !self.register_request_pending
                    && self
                        .last_register_request
                        .is_none_or(|last| last.elapsed() >= REGISTER_REFRESH_INTERVAL)
                {
                    let uid = self
                        .monitor_uid
                        .as_deref()
                        .or_else(|| main_mcu_uid(&self.canvas));
                    match worker.request_registers(uid) {
                        Ok(()) => {
                            self.register_request_pending = true;
                            self.last_register_request = Some(Instant::now());
                        }
                        Err(error) => self.simulation_error = Some(error),
                    }
                }
            }
            let mut open = self.show_registers;
            let title = self
                .monitor_uid
                .as_deref()
                .or_else(|| main_mcu_uid(&self.canvas))
                .or_else(|| self.register_snapshot.as_ref().map(|s| s.id.as_str()))
                .unwrap_or("MCU monitor");
            egui::Window::new(title)
                .id(egui::Id::new("mcu_monitor"))
                .open(&mut open)
                .default_width(520.0)
                .default_height(650.0)
                .show(ctx, |ui| match &self.register_snapshot {
                    Some(snapshot) => {
                        if let Some(status) = snapshot.status {
                            ui.horizontal(|ui| {
                                ui.strong("STATUS");
                                for bit in (0..8).rev() {
                                    let name = snapshot
                                        .status_bits
                                        .get(bit)
                                        .filter(|name| !name.is_empty())
                                        .cloned()
                                        .unwrap_or_else(|| format!("{bit}"));
                                    let set = status & (1 << bit) != 0;
                                    let palette = ColorTheme::qt_palette(ui.visuals().dark_mode);
                                    let fill = if set {
                                        theme_color(palette.highlight)
                                    } else {
                                        theme_color(palette.alternate_base)
                                    };
                                    egui::Frame::new()
                                        .fill(fill)
                                        .inner_margin(egui::Margin::symmetric(5, 2))
                                        .show(ui, |ui| {
                                            let mut label = egui::RichText::new(name).strong();
                                            if set {
                                                label = label
                                                    .color(theme_color(palette.highlighted_text));
                                            }
                                            ui.label(label);
                                        });
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            ui.strong("PC");
                            if let Some(pc) = snapshot.pc {
                                let pc = if self.monitor_byte_pc {
                                    pc.saturating_mul(u32::from(snapshot.word_size.max(1)))
                                } else {
                                    pc
                                };
                                ui.monospace(format!("{pc}  0x{pc:04X}"));
                            } else {
                                ui.label("Unavailable");
                            }
                            ui.checkbox(&mut self.monitor_byte_pc, "Byte PC");
                            if self.monitor_tab == MonitorTab::Flash {
                                ui.checkbox(&mut self.monitor_follow_pc, "Follow PC");
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.monitor_tab, MonitorTab::Watch, "Watch");
                            ui.selectable_value(
                                &mut self.monitor_tab,
                                MonitorTab::Registers,
                                "Registers",
                            );
                            ui.selectable_value(&mut self.monitor_tab, MonitorTab::Ram, "RAM");
                            ui.selectable_value(&mut self.monitor_tab, MonitorTab::Flash, "Flash");
                            ui.selectable_value(
                                &mut self.monitor_tab,
                                MonitorTab::Eeprom,
                                "EEPROM",
                            );
                            ui.label("Read-only");
                        });
                        ui.separator();
                        match self.monitor_tab {
                            MonitorTab::Watch => monitor::watch_table(
                                ui,
                                &snapshot.registers,
                                &mut self.watched_registers,
                            ),
                            MonitorTab::Ram => monitor::memory_grid(ui, &snapshot.ram, "mcu_ram"),
                            MonitorTab::Eeprom => {
                                monitor::memory_grid(ui, &snapshot.eeprom, "mcu_eeprom")
                            }
                            MonitorTab::Flash => monitor::flash_grid(
                                ui,
                                snapshot,
                                self.monitor_byte_pc,
                                self.monitor_follow_pc,
                            ),
                            MonitorTab::Registers => {
                                if snapshot.registers.is_empty() {
                                    ui.label("Register data is not available for this device.");
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.label("Filter:");
                                        ui.text_edit_singleline(&mut self.register_filter);
                                    });
                                    monitor::register_table(
                                        ui,
                                        &snapshot.registers,
                                        &self.register_filter,
                                        &mut self.watched_registers,
                                    );
                                }
                            }
                        };
                    }
                    None if active_worker.is_some() && !self.registers_received => {
                        ui.label("Reading MCU registers...");
                    }
                    None if active_worker.is_some() => {
                        ui.label("The selected MCU is not available in the running circuit.");
                    }
                    None => {
                        ui.label("Start a simulation to inspect MCU registers.");
                    }
                });
            self.show_registers = open;
        }
    }

    fn show_simulation_console(&mut self, ctx: &egui::Context) {
        if self.show_simulation_log {
            egui::TopBottomPanel::bottom("simulation_console")
                .resizable(true)
                .default_height(140.0)
                .height_range(60.0..=500.0)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Simulation console (last 1000 entries)");
                        if ui.button("Clear").clicked() {
                            self.simulation_log.clear();
                        }
                    });
                    egui::ScrollArea::vertical()
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for entry in &self.simulation_log {
                                ui.label(&entry.text);
                            }
                        });
                });
        }
    }

    fn show_settings_windows(&mut self, ctx: &egui::Context) {
        if self.show_properties && self.simulation.is_none() {
            let mut open = self.show_properties;
            let mut changed = false;
            egui::Window::new("Properties")
                .id(egui::Id::new("component_properties"))
                .open(&mut open)
                .resizable(true)
                .default_width(380.0)
                .show(ctx, |ui| {
                    changed = properties::properties_contents(
                        ui,
                        &mut self.canvas,
                        &mut self.property_editor,
                    );
                });
            if changed {
                self.document_modified = self.canvas.is_modified();
            }
            self.show_properties = open;
        }
        if self.show_circuit_settings && self.simulation.is_none() {
            let mut open = self.show_circuit_settings;
            if self.circuit_settings.show(ctx, &mut self.canvas, &mut open) {
                self.document_modified = self.canvas.is_modified();
            }
            self.show_circuit_settings = open;
        }
        if self.app_settings.open {
            if let Some(draft) = self.app_settings.show(ctx) {
                match settings::try_edit(|current| app_settings::copy_supported(current, &draft)) {
                    Ok(()) => {
                        let applied = settings::get();
                        i18n::set_locale(&applied.language);
                        self.canvas.set_show_grid(applied.draw_grid);
                        self.canvas
                            .set_show_component_rect(applied.show_component_rects);
                        self.cached_canvas = None;
                        self.app_settings.open = false;
                        ctx.request_repaint();
                    }
                    Err(error) => {
                        self.app_settings.error = Some(format!("Cannot save settings: {error}"));
                    }
                }
            }
        }
    }
}

impl eframe::App for Viewer {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let update_start = Instant::now();
        let (window_rect, inner_rect, no_input) = ctx.input(|input| {
            (
                input.viewport().outer_rect,
                input.viewport().inner_rect,
                input.raw.events.is_empty(),
            )
        });
        self.app_state.capture_window(window_rect, inner_rect);
        let window_move_only =
            canvas_render::window_moved_without_input(self.last_window_rect, window_rect, no_input);
        self.last_window_rect = window_rect;
        // İşçi olayları menü ve düzenleme kilitleri hesaplanmadan önce tüketilmelidir.
        self.guard_window_close(ctx);
        self.poll_simulation(ctx);
        self.collect_simulation_log();
        if self.show_simulation_log {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let dropped_files = ctx.input(|input| input.raw.dropped_files.clone());
        match file_actions::dropped_path(&dropped_files) {
            Ok(Some(path))
                if self.pending_action.is_none()
                    && self.import_dialog.is_none()
                    && self.pin_generator.is_none()
                    && self.pin_editor.is_none() =>
            {
                self.request_open(path.to_path_buf())
            }
            Ok(Some(_)) => {}
            Ok(None) => {}
            Err(error) => self.open_error = Some(error.into()),
        }
        let blocked = self.pending_action.is_some()
            || self.pin_generator.is_some()
            || self.pin_editor.is_some()
            || self.import_dialog.is_some()
            || self.editor_pointer.is_some()
            || self.canvas.scene().drawing();
        let can_edit = self.simulation.is_none()
            && !blocked
            && !self.canvas.is_linking_exposed()
            && !self.canvas.is_board_layout();
        let menu_state = MainMenuState {
            can_open: !blocked && !self.canvas.is_board_layout(),
            can_edit,
            can_save: can_edit && self.source.is_some() && self.document_modified,
            has_document: self.source.is_some(),
            has_selection: self.canvas.scene().any_selected(),
            has_item: self.canvas.scene().items().iter().any(|item| item.selected),
            can_undo: self.canvas.can_undo(),
            can_redo: self.canvas.can_redo(),
            show_grid: self.canvas.show_grid(),
            show_console: self.show_simulation_log,
            show_monitor: self.show_registers,
            running: self.simulation.is_some(),
            started: self.simulation_started,
            paused: self.simulation_paused,
            stopping: self.simulation_stopped
                || self
                    .simulation
                    .as_ref()
                    .is_some_and(|worker| worker.is_stopping()),
            animate_logic: self.canvas.circ_settings().animate_logic,
            animate_current: self.canvas.circ_settings().animate_curr,
        };
        let menu_action = egui::TopBottomPanel::top("main_menu")
            .show(ctx, |ui| main_menu::show(ui, &menu_state))
            .inner;
        let status_action = self.status_bar.show(ctx, &menu_state, self.canvas_cursor);
        let action = menu_action.or(status_action);
        let mut menu_command = None;
        match action {
            Some(MainMenuAction::File(action)) => self.file_action(action, ctx),
            Some(MainMenuAction::Import) => {
                self.component_library.cancel();
                self.import_dialog = Some(ImportDialog::default());
            }
            Some(MainMenuAction::ExportImage) => self.choose_image_export(),
            Some(MainMenuAction::AppSettings) => self.app_settings.open(),
            Some(MainMenuAction::Quit) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Some(MainMenuAction::Edit(command)) => menu_command = Some(command),
            Some(MainMenuAction::SelectAll) => {
                self.canvas.select_all();
            }
            Some(MainMenuAction::ZoomIn) => {
                self.canvas.zoom_in();
            }
            Some(MainMenuAction::ZoomOut) => {
                self.canvas.zoom_out();
            }
            Some(MainMenuAction::ZoomFit) => {
                self.canvas.zoom_to_fit();
            }
            Some(MainMenuAction::ToggleGrid) => {
                self.canvas.set_show_grid(!self.canvas.show_grid());
            }
            Some(MainMenuAction::ToggleConsole) => {
                self.show_simulation_log = !self.show_simulation_log;
            }
            Some(MainMenuAction::ToggleMonitor) => {
                self.show_registers = !self.show_registers;
                if self.show_registers {
                    self.open_mcu_monitor(None);
                }
            }
            Some(MainMenuAction::CircuitSettings) => self.show_circuit_settings = true,
            Some(MainMenuAction::AcSweep) => self.ac_sweep.open = true,
            Some(MainMenuAction::DcSweep) => self.dc_sweep.open = true,
            Some(MainMenuAction::ToggleAnimateLogic) => self.set_animations(
                !self.canvas.circ_settings().animate_logic,
                self.canvas.circ_settings().animate_curr,
            ),
            Some(MainMenuAction::ToggleAnimateCurrent) => self.set_animations(
                self.canvas.circ_settings().animate_logic,
                !self.canvas.circ_settings().animate_curr,
            ),
            Some(MainMenuAction::Start) => self.start_simulation(ctx),
            Some(MainMenuAction::PauseResume) => self.toggle_simulation_pause(),
            Some(MainMenuAction::Stop) => self.stop_simulation(),
            None => {}
        }
        self.show_toolbar(ctx, can_edit);
        self.show_mcu_monitor(ctx);
        self.show_simulation_console(ctx);
        self.show_settings_windows(ctx);
        let placement_enabled = self.source.is_some()
            && self.simulation.is_none()
            && self.pending_action.is_none()
            && self.pin_generator.is_none()
            && self.pin_editor.is_none()
            && self.import_dialog.is_none()
            && self.editor_pointer.is_none()
            && !self.canvas.scene().drawing()
            && !self.canvas.is_linking_exposed()
            && !self.canvas.is_board_layout();
        if self.component_library.show(ctx, placement_enabled) {
            if let Err(error) = self.component_library.refresh(&mut self.canvas) {
                self.component_library.error = Some(error);
            }
        }
        self.ac_sweep
            .show(ctx, &self.canvas, self.simulation.is_some());
        self.dc_sweep
            .show(ctx, &self.canvas, self.simulation.is_some());
        self.instruments.show(
            ctx,
            self.simulation_started && !self.simulation_stopped,
            &mut self.gpu,
            &self.render_state,
        );
        let live_ready = self.simulation_started
            && !self.simulation_stopped
            && self
                .simulation
                .as_ref()
                .is_some_and(|worker| !worker.is_stopping());
        if self.memory.show(
            ctx,
            &mut self.canvas,
            self.simulation.as_ref(),
            live_ready,
            can_edit,
        ) {
            self.document_modified = self.canvas.is_modified();
            self.property_editor = PropertyEditor::default();
        }
        if let Some(worker) = &self.simulation {
            if self.simulation_started && !self.simulation_stopped && !worker.is_stopping() {
                if let Some(request) = self.instruments.request() {
                    if let Err(error) = worker.request_instruments(request) {
                        self.simulation_error = Some(error);
                    }
                    if let Some((uid, path)) = self.instruments.take_export() {
                        if let Err(error) = worker.export_vcd(uid, path) {
                            self.instruments.export_result(Err(error));
                        }
                    }
                }
            }
        }
        if let Some(worker) = &self.simulation {
            let enabled =
                self.simulation_started && !worker.is_stopping() && !self.simulation_stopped;
            if let Some(speed) = self.simulation_info.show(
                ctx,
                &self.canvas,
                self.simulation_frame.as_ref(),
                enabled,
            ) {
                if let Err(error) = worker.set_current_speed(speed) {
                    self.simulation_error = Some(error);
                }
            }
        }
        let shortcut_action = self.show_canvas(
            ctx,
            &menu_state,
            action,
            menu_command,
            placement_enabled,
            window_move_only,
        );
        if let Some(action) = shortcut_action {
            self.file_action(action, ctx);
        }
        self.show_save_dialogs(ctx);
        self.show_pin_generator(ctx);
        self.show_pin_editor(ctx);
        self.show_import_dialog(ctx);
        let can_send = self.simulation_started
            && !self.simulation_paused
            && !self.simulation_stopped
            && self
                .simulation
                .as_ref()
                .is_some_and(|worker| !worker.is_stopping())
            && self.pending_action.is_none();
        let can_send = can_send && self.import_dialog.is_none();
        for request in self.peripheral_monitors.show(ctx, &self.canvas, can_send) {
            if let Some(worker) = &self.simulation {
                if let Err(error) = worker.serial_port(request.uid, request.operation) {
                    self.simulation_error = Some(error);
                }
            }
        }
        if self.simulation.is_some() {
            self.simulation_info
                .record_gui_time(update_start, Instant::now());
        }
    }

    fn on_exit(&mut self) {
        if let Err(error) = self.app_state.save() {
            eprintln!("{error}");
        }
    }
}
