use cs_engine::canvas::Point;
use cs_engine::canvas::scene::HitTarget;
use cs_engine::theme::{ColorId, ColorTheme};
use eframe::egui;

use crate::editor_menu::EditorCommand;
use crate::simulation::{Pointer, View};
use crate::{
    FileAction, ImportDialog, KeyboardInput, MainMenuAction, MainMenuState, PinEditor,
    PinGenerator, PropertyEditor, Viewer, canvas_input, canvas_render, editor_menu, main_mcu_uid,
    main_menu, theme_color,
};

impl Viewer {
    /// Yerleştirme, editör ve canlı giriş sırası aynı olmalıdır: tüketilmiş bir olay
    /// sonraki aşamada ikinci kez devreyi değiştirmemelidir.
    pub(super) fn show_canvas(
        &mut self,
        ctx: &egui::Context,
        menu_state: &MainMenuState,
        action: Option<MainMenuAction>,
        menu_command: Option<EditorCommand>,
        placement_enabled: bool,
        window_move_only: bool,
    ) -> Option<FileAction> {
        let mut shortcut_action = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            let size = ui.available_size();
            if size.x < 1.0 || size.y < 1.0 {
                if self.canvas_cursor.take().is_some() {
                    ctx.request_repaint();
                }
                self.finish_editor_pointer();
                if self.pointer_captured {
                    if let Some(worker) = &self.simulation {
                        if let Err(error) = worker.pointer(Pointer::Cancel) {
                            self.simulation_error = Some(error);
                        }
                    }
                    self.pointer_captured = false;
                }
                if self.keyboard.focused {
                    if let Some(worker) = &self.simulation {
                        if let Err(error) = worker.release_keys() {
                            self.simulation_error = Some(error);
                        }
                    }
                    self.keyboard = KeyboardInput::default();
                }
                return;
            }
            self.canvas
                .set_view_size(f64::from(size.x), f64::from(size.y));
            if self.fit_on_first_frame {
                self.canvas.zoom_to_fit();
                self.fit_on_first_frame = false;
            }
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            if action.is_none() {
                shortcut_action = main_menu::file_shortcut(ctx, response.has_focus(), menu_state);
            }
            let active_worker = self.simulation.as_ref().filter(|worker| {
                self.simulation_started && !worker.is_stopping() && !self.simulation_stopped
            });
            if let Err(error) =
                canvas_input::canvas_input(&mut self.canvas, ui, &response, active_worker)
            {
                self.simulation_error = Some(error);
            }
            let cursor = response
                .hover_pos()
                .map(|pos| canvas_input::canvas_coordinates(&self.canvas, rect, pos));
            if self.canvas_cursor != cursor {
                self.canvas_cursor = cursor;
                ctx.request_repaint();
            }
            let editing_enabled = self.simulation.is_none() && self.pending_action.is_none();
            let editing_enabled = editing_enabled && self.pin_generator.is_none();
            let editing_enabled = editing_enabled && self.pin_editor.is_none();
            let editing_enabled = editing_enabled && self.import_dialog.is_none();
            let monitoring_enabled = self.pending_action.is_none()
                && self.pin_generator.is_none()
                && self.pin_editor.is_none()
                && self.import_dialog.is_none()
                && self.editor_pointer.is_none()
                && !self.canvas.scene().drawing();
            let (placed, placement_consumed) = self.component_library.canvas_input(
                &mut self.canvas,
                ui,
                &response,
                placement_enabled,
            );
            if placed {
                self.document_modified = self.canvas.is_modified();
                self.property_editor = PropertyEditor::default();
            }
            let (changed, consumed) = canvas_input::editor_pointer_input(
                &mut self.canvas,
                ui,
                &response,
                &mut self.editor_pointer,
                editing_enabled && !placement_consumed,
            );
            if changed {
                self.document_modified = self.canvas.is_modified();
            }
            let normal_editing = editing_enabled
                && !placement_consumed
                && !consumed
                && !self.canvas.scene().drawing()
                && !self.canvas.is_linking_exposed()
                && !self.canvas.is_board_layout();
            let menu_monitoring = monitoring_enabled
                && !placement_consumed
                && !consumed
                && !self.canvas.is_linking_exposed()
                && !self.canvas.is_board_layout();
            canvas_input::select_on_click(&mut self.canvas, &response, normal_editing);
            let commands = editor_menu::handle(
                &mut self.canvas,
                ui,
                &response,
                normal_editing && self.editor_pointer.is_none(),
                menu_monitoring,
                &mut self.clipboard_text,
                menu_command,
            );
            if commands.changed {
                self.document_modified = self.canvas.is_modified();
                self.property_editor = PropertyEditor::default();
            }
            if commands.attempted {
                self.editor_error = commands.error;
            }
            if commands.removed {
                self.show_properties = false;
                self.property_editor = PropertyEditor::default();
            }
            if commands.properties {
                self.show_properties = true;
            }
            if commands.import {
                self.component_library.cancel();
                self.import_dialog = Some(ImportDialog::default());
            }
            if commands.export_image {
                self.choose_image_export();
            }
            if let Some(uid) = commands.main_mcu {
                if self.monitor_uid.is_none() && main_mcu_uid(&self.canvas) != Some(uid.as_str()) {
                    self.clear_monitor_data();
                }
                self.canvas.set_active_device_id(Some(uid));
            }
            if let Some(uid) = commands.mcu_monitor {
                self.open_mcu_monitor(Some(uid));
            }
            if let Some(port) = commands.peripheral_monitor {
                self.peripheral_monitors.open(port);
            }
            if let Some(uid) = commands.instrument {
                self.instruments.open(&self.canvas, &uid);
            }
            if let Some((uid, action)) = commands.memory {
                self.memory_action(uid, action);
            }
            if let Some((uid, action)) = commands.sd_card {
                self.sd_card_action(&uid, action);
            }
            if let Some((uid, action)) = commands.media {
                self.media_action(&uid, action);
            }
            if let Some(uid) = commands.generate_pins {
                self.pin_generator = Some(PinGenerator::new(uid));
            }
            if let Some((uid, pin)) = commands.edit_package_pin {
                match PinEditor::new(&self.canvas, uid, &pin) {
                    Ok(editor) => self.pin_editor = Some(editor),
                    Err(error) => self.editor_error = Some(error),
                }
            }
            if let Some(uid) = commands.select_exposed {
                self.component_library.cancel();
                self.canvas.start_linking(&uid);
                response.request_focus();
            }
            if let Some(uid) = commands.board_layout {
                self.component_library.cancel();
                self.show_properties = false;
                self.show_circuit_settings = false;
                self.ac_sweep.open = false;
                self.dc_sweep.open = false;
                self.canvas.enter_board_layout(&uid);
                self.document_modified = self.canvas.is_modified();
                response.request_focus();
            }
            if let Some((uid, action)) = commands.package_file {
                self.package_file_action(&uid, action);
            }
            if let Some((uid, preset)) = commands.footprint {
                self.apply_footprint(&uid, preset);
            }
            let serial_click_enabled = self.pending_action.is_none()
                && self.pin_generator.is_none()
                && self.pin_editor.is_none()
                && self.import_dialog.is_none()
                && self.editor_pointer.is_none()
                && !self.canvas.scene().drawing()
                && !placement_consumed
                && !consumed
                && !self.canvas.is_linking_exposed()
                && !self.canvas.is_board_layout();
            if let Some(port) =
                canvas_input::serial_monitor_on_click(&self.canvas, &response, serial_click_enabled)
            {
                self.peripheral_monitors.open(port);
            }
            if let Some((uid, action)) = commands.mcu_file {
                self.mcu_file_action(&uid, action);
            }
            if canvas_input::delete_on_key(
                &mut self.canvas,
                ui,
                &response,
                normal_editing && self.editor_pointer.is_none() && !response.context_menu_opened(),
            ) {
                self.document_modified = self.canvas.is_modified();
                self.show_properties = false;
                self.property_editor = PropertyEditor::default();
            }
            if canvas_input::inspect_double_click(&mut self.canvas, &response, normal_editing) {
                self.show_properties = true;
            }
            if let Some(worker) = &self.simulation {
                if self.simulation_started && !worker.is_stopping() && !self.simulation_stopped {
                    if let Err(error) = canvas_input::pointer_input(
                        &self.canvas,
                        ui,
                        &response,
                        &mut self.pointer_captured,
                        worker,
                    ) {
                        self.simulation_error = Some(error);
                    }
                    if let Err(error) =
                        canvas_input::keyboard_input(ui, &response, &mut self.keyboard, worker)
                    {
                        self.simulation_error = Some(error);
                    }
                }
            }
            let dpr = ctx.pixels_per_point();
            let width = (size.x * dpr).round() as u32;
            let height = (size.y * dpr).round() as u32;
            let view = View {
                width,
                height,
                dpr: f64::from(dpr),
                logical_width: f64::from(size.x),
                logical_height: f64::from(size.y),
                center: self.canvas.viewport().center(),
                zoom: self.canvas.viewport().zoom(),
                show_grid: self.canvas.show_grid(),
                show_component_rect: self.canvas.show_component_rect(),
            };
            if let Some(worker) = &self.simulation {
                if !worker.is_stopping() && !self.simulation_stopped && self.last_view != Some(view)
                {
                    match worker.set_view(view) {
                        Ok(()) => self.last_view = Some(view),
                        Err(error) => self.simulation_error = Some(error),
                    }
                }
            }
            let preview = if placement_enabled {
                self.component_library
                    .take_preview(&self.canvas, ui, &response)
            } else {
                None
            };
            let result = self.draw(
                width,
                height,
                f64::from(dpr),
                Some(view),
                preview.as_ref().map(|(_, item)| item),
                window_move_only,
            );
            self.component_library.restore_preview(preview);
            match result {
                Ok(id) => {
                    ui.painter().image(
                        id,
                        rect,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                    canvas_render::paint_canvas_origin(ui, &self.canvas, rect, &self.palette);
                    if editing_enabled {
                        let band = self.canvas.band_item_rect();
                        if self.canvas.banding() {
                            let color = theme_color(
                                ColorTheme::qt_palette(ui.visuals().dark_mode).highlight,
                            );
                            let band = egui::Rect::from_min_size(
                                rect.min + egui::vec2(band.x as f32, band.y as f32),
                                egui::vec2(band.w as f32, band.h as f32),
                            );
                            ui.painter().rect_stroke(
                                band,
                                0.0,
                                egui::Stroke::new(1.0_f32, color),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let (r, g, b, a) =
                            ColorTheme::get_rgba(ColorId::MsgErrorBg, ui.visuals().dark_mode);
                        let red = egui::Color32::from_rgba_unmultiplied(r, g, b, a);
                        for wire in self
                            .canvas
                            .scene()
                            .wires()
                            .iter()
                            .filter(|w| w.selected && w.closed())
                        {
                            let points: Vec<_> = wire
                                .points
                                .iter()
                                .map(|p| {
                                    let item = self.canvas.viewport().map_from_circuit(*p);
                                    rect.min + egui::vec2(item.x as f32, item.y as f32)
                                })
                                .collect();
                            ui.painter().add(egui::Shape::line(
                                points,
                                egui::Stroke::new(if wire.is_bus { 3.5_f32 } else { 1.5_f32 }, red),
                            ));
                        }
                        if self.canvas.scene().drawing() && response.hovered() {
                            if let Some(pos) = response.hover_pos() {
                                let local = pos - rect.min;
                                let scene = self.canvas.viewport().map_to_circuit(Point::new(
                                    f64::from(local.x),
                                    f64::from(local.y),
                                ));
                                if matches!(
                                    self.canvas.scene().hit_top(scene),
                                    Some(HitTarget::Wire { .. })
                                ) {
                                    if let Some(point) =
                                        self.canvas.scene().draft_editor_snap_target(scene)
                                    {
                                        let item = self.canvas.viewport().map_from_circuit(point);
                                        let center =
                                            rect.min + egui::vec2(item.x as f32, item.y as f32);
                                        let radius = (1.5 * self.canvas.viewport().zoom()) as f32;
                                        ui.painter().circle_filled(center, radius, red);
                                    }
                                }
                            }
                        }
                    }
                }
                Err(error) => {
                    ui.label(error);
                }
            }
        });
        shortcut_action
    }
}
