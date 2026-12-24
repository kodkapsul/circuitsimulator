use std::collections::VecDeque;
use std::time::Duration;

use cs_engine::canvas::Canvas;
use cs_engine::canvas::scene::Part;
use cs_engine::logging::{self, LogEntry};
use eframe::egui;

use crate::simulation::{Event as SimulationEvent, Worker};
use crate::{KeyboardInput, MAX_SIMULATION_LOG_ENTRIES, Viewer, canvas_input, main_mcu_uid};

pub(super) fn append_simulation_log(
    log: &mut VecDeque<LogEntry>,
    entries: impl IntoIterator<Item = LogEntry>,
) {
    for entry in entries {
        if log.len() == MAX_SIMULATION_LOG_ENTRIES {
            log.pop_front();
        }
        log.push_back(entry);
    }
}

/// Değişmemiş belgede özgün metni kullanır; düzenlemeler varsa işçiye güncel belgeyi verir.
pub(super) fn simulation_source(canvas: &Canvas, original: &str) -> String {
    if canvas.is_modified() {
        canvas.to_circ1()
    } else {
        original.to_owned()
    }
}

/// Önce bütün hedefleri doğrular; tek bir geçersiz MCU diğer EEPROM'ları yarım güncellemez.
pub(super) fn apply_eeprom_images(
    canvas: &mut Canvas,
    images: &[(String, Vec<u8>)],
) -> Result<(), String> {
    for (id, bytes) in images {
        match canvas.scene().item_by_id(id).map(|item| &item.kind) {
            Some(Part::Mcu(mcu))
                if mcu.save_eepr && mcu.mcu.device.eeprom().len() == bytes.len() => {}
            _ => return Err(format!("Cannot restore EEPROM for MCU '{id}'")),
        }
    }
    for (id, bytes) in images {
        if let Some(item) = canvas.scene_mut().item_by_id_mut(id) {
            if let Part::Mcu(mcu) = &mut item.kind {
                mcu.mcu.device.replace_eeprom(bytes);
            }
        }
    }
    Ok(())
}

impl Viewer {
    pub(super) fn finish_editor_pointer(&mut self) {
        if canvas_input::finish_editor_pointer(&mut self.canvas, &mut self.editor_pointer) {
            self.document_modified = self.canvas.is_modified();
        }
    }

    pub(super) fn clear_monitor_data(&mut self) {
        self.register_snapshot = None;
        self.registers_received = false;
        self.last_register_request = None;
        self.watched_registers.clear();
        self.watched_mcu_uid = None;
        self.register_filter.clear();
    }

    pub(super) fn open_mcu_monitor(&mut self, uid: Option<String>) {
        let previous = self
            .monitor_uid
            .as_deref()
            .or_else(|| main_mcu_uid(&self.canvas));
        let target = uid.as_deref().or_else(|| main_mcu_uid(&self.canvas));
        if previous != target {
            self.clear_monitor_data();
        }
        self.monitor_uid = uid;
        self.show_registers = true;
    }

    pub(super) fn set_animations(&mut self, logic: bool, current: bool) {
        if let Some(worker) = &self.simulation {
            if let Err(error) = worker.set_animations(logic, current) {
                self.simulation_error = Some(error);
                return;
            }
        }
        self.circuit_settings.finish(&mut self.canvas);
        self.canvas.update_circ_settings(|settings| {
            settings.animate_logic = logic;
            settings.animate_curr = current;
        });
        self.document_modified = self.canvas.is_modified();
    }

    pub(super) fn start_simulation(&mut self, ctx: &egui::Context) {
        self.instruments.clear_capture();
        self.circuit_settings.finish(&mut self.canvas);
        self.component_library.cancel();
        self.pin_generator = None;
        self.pin_editor = None;
        self.finish_editor_pointer();
        self.canvas.stop_linking();
        if self.canvas.is_board_layout() {
            self.canvas.exit_board_layout();
            self.document_modified = self.canvas.is_modified();
        }
        let Some(source) = &self.source else {
            self.simulation_error = Some("Open a circuit before starting simulation".into());
            return;
        };
        let source = simulation_source(&self.canvas, source);
        let path = self.canvas.file_path().unwrap_or_default();
        let main_mcu = main_mcu_uid(&self.canvas).map(str::to_owned);
        self.peripheral_monitors.prepare_run(&self.canvas);
        let search = self.canvas.subc_search();
        match Worker::start_with_search(source, path.to_owned(), ctx.clone(), main_mcu, search) {
            Ok(worker) => {
                self.memory.simulation_changed();
                self.simulation_info.reset_gui_load();
                self.simulation_error = worker
                    .set_current_speed(self.simulation_info.current_speed)
                    .err();
                self.simulation = Some(worker);
                self.show_properties = false;
                self.show_circuit_settings = false;
                self.simulation_frame = None;
                self.simulation_started = false;
                self.simulation_paused = false;
                self.simulation_stopped = false;
                self.last_view = None;
                self.keyboard = KeyboardInput::default();
                self.register_snapshot = None;
                self.registers_received = false;
                self.register_request_pending = false;
                self.last_register_request = None;
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(error) => self.simulation_error = Some(format!("Cannot start simulation: {error}")),
        }
    }

    pub(super) fn stop_simulation(&mut self) {
        self.memory.simulation_changed();
        if let Some(worker) = &mut self.simulation {
            if let Err(error) = worker.stop() {
                self.simulation_error = Some(error);
            }
        }
        self.simulation_frame = None;
        self.last_view = None;
        self.pointer_captured = false;
        self.keyboard = KeyboardInput::default();
        self.register_snapshot = None;
        self.registers_received = false;
        self.register_request_pending = false;
        self.last_register_request = None;
    }

    pub(super) fn toggle_simulation_pause(&mut self) {
        if let Some(worker) = &self.simulation {
            let result = if self.simulation_paused {
                worker.resume()
            } else {
                worker.pause()
            };
            if let Err(error) = result {
                self.simulation_error = Some(error);
            }
        }
    }

    pub(super) fn collect_simulation_log(&mut self) {
        append_simulation_log(
            &mut self.simulation_log,
            logging::drain_simulation_entries(),
        );
    }

    /// İşçi olaylarını ve son kareyi UI durumuna taşır; başarısız durum aktarımı
    /// bekleyen belge değişimini iptal eder.
    pub(super) fn poll_simulation(&mut self, ctx: &egui::Context) {
        let Some(worker) = &mut self.simulation else {
            return;
        };
        let mut events = Vec::new();
        while let Some(event) = worker.next_event() {
            events.push(event);
        }
        let finished = worker.is_finished();
        let mut transfer_failed = false;
        if finished {
            if let Err(error) = worker.join() {
                self.simulation_error = Some(error);
                transfer_failed = true;
            }
            while let Some(event) = worker.next_event() {
                events.push(event);
            }
        }
        for event in events {
            match event {
                SimulationEvent::Started => {
                    self.simulation_started = true;
                    self.simulation_paused = false;
                }
                SimulationEvent::Paused => self.simulation_paused = true,
                SimulationEvent::SerialPort {
                    uid,
                    open,
                    operation,
                    error,
                } => {
                    self.peripheral_monitors
                        .serial_status(&uid, open, operation, error);
                }
                SimulationEvent::Registers { uid, snapshot } => {
                    self.register_request_pending = false;
                    let target = self
                        .monitor_uid
                        .as_deref()
                        .or_else(|| main_mcu_uid(&self.canvas));
                    if !worker.is_stopping() && !self.simulation_stopped && uid.as_deref() == target
                    {
                        if let Some(snapshot) = &snapshot
                            && self.watched_mcu_uid.as_deref() != Some(snapshot.id.as_str())
                        {
                            self.watched_registers.clear();
                            self.register_filter.clear();
                            self.watched_mcu_uid = Some(snapshot.id.clone());
                        }
                        self.register_snapshot = snapshot;
                        self.registers_received = true;
                    }
                }
                SimulationEvent::Instruments(snapshot) => self.instruments.receive(snapshot),
                SimulationEvent::Memory { uid, data } => self.memory.receive(uid, data),
                SimulationEvent::ExportMemory(result) => {
                    if let Err(error) = result {
                        self.editor_error = Some(error);
                    }
                }
                SimulationEvent::ExportVcd(result) => self.instruments.export_result(result),
                SimulationEvent::Eeprom(images) => {
                    if let Err(error) = apply_eeprom_images(&mut self.canvas, &images) {
                        self.simulation_error = Some(error);
                        transfer_failed = true;
                        self.pending_action = None;
                    }
                    self.document_modified = self.canvas.is_modified();
                }
                SimulationEvent::Failed(error) => self.simulation_error = Some(error),
                SimulationEvent::Stopped => self.simulation_stopped = true,
            }
        }
        if !worker.is_stopping() && !self.simulation_stopped {
            match worker.take_frame() {
                Ok(Some(frame)) => {
                    self.simulation_frame_revision = self.simulation_frame_revision.wrapping_add(1);
                    self.simulation_frame = Some(frame);
                }
                Ok(None) => {}
                Err(error) => {
                    self.simulation_error = Some(error);
                    if let Err(error) = worker.stop() {
                        self.simulation_error = Some(error);
                    }
                }
            }
        }
        if finished {
            self.memory.simulation_changed();
            if !self.simulation_stopped {
                if self.simulation_error.is_none() {
                    self.simulation_error = Some("Simulation worker stopped unexpectedly".into());
                }
                transfer_failed = true;
            }
            self.simulation = None;
            self.simulation_frame = None;
            self.simulation_started = false;
            self.simulation_paused = false;
            self.last_view = None;
            self.pointer_captured = false;
            self.keyboard = KeyboardInput::default();
            self.register_snapshot = None;
            self.registers_received = false;
            self.register_request_pending = false;
            self.last_register_request = None;
            if transfer_failed {
                self.pending_action = None;
            } else if self.pending_action.is_some() && !self.canvas.is_modified() {
                self.finish_pending_action(ctx);
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}
