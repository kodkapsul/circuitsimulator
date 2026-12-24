use std::path::Path;
use std::time::{Duration, Instant};

use cs_engine::canvas::scene::Part;
use cs_engine::canvas::{Canvas, MemoryItemInfo};
use cs_engine::components::ComponentChange;
use cs_engine::memdata;
use eframe::egui;

use crate::simulation::Worker;

const REFRESH_INTERVAL: Duration = Duration::from_millis(250);

fn replace_data(
    canvas: &mut Canvas,
    uid: &str,
    mut data: Vec<u8>,
    simulation_active: bool,
) -> Result<bool, String> {
    if simulation_active || canvas.sim_running() {
        return Err("Stop the simulation before editing memory.".into());
    }
    let current = canvas
        .memory_item_info(uid)
        .ok_or_else(|| format!("Memory component '{uid}' no longer exists"))?;
    if data.len() != current.data.len() {
        return Err("Memory capacity changed; reload the table.".into());
    }
    if data == current.data {
        return Ok(false);
    }
    data.truncate(
        data.iter()
            .rposition(|&byte| byte != 0)
            .map_or(0, |i| i + 1),
    );
    let change = canvas.apply_component_edit(ComponentChange::document(uid), move |scene| {
        let Some(item) = scene.item_by_id_mut(uid) else {
            return false;
        };
        let target = match &mut item.kind {
            Part::Memory(memory) => &mut memory.data,
            Part::DynamicMemory(memory) => &mut memory.data,
            Part::I2CRam(memory) => &mut memory.data,
            _ => return false,
        };
        *target = data;
        true
    });
    if !change.history {
        return Err(format!("Cannot update memory component '{uid}'"));
    }
    Ok(true)
}

pub fn load(canvas: &mut Canvas, uid: &str, path: &Path, active: bool) -> Result<bool, String> {
    if active || canvas.sim_running() {
        return Err("Stop the simulation before loading memory.".into());
    }
    let mut data = canvas
        .memory_item_info(uid)
        .ok_or_else(|| format!("Memory component '{uid}' no longer exists"))?
        .data;
    memdata::load_bytes_checked(path, &mut data)?;
    replace_data(canvas, uid, data, false)
}

pub fn save(path: &Path, data: &[u8]) -> Result<(), String> {
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !extension.eq_ignore_ascii_case("data") && !extension.eq_ignore_ascii_case("bin") {
        return Err("Use a .data or .bin file name for memory export.".into());
    }
    memdata::save_bytes_new(path, data)
}

#[derive(Default)]
pub struct MemoryWindow {
    uid: Option<String>,
    info: Option<MemoryItemInfo>,
    pending: Option<String>,
    last_request: Option<Instant>,
    received_live: bool,
    sync_draft: bool,
    selected: usize,
    draft: String,
    error: Option<String>,
}

impl MemoryWindow {
    pub fn open(&mut self, canvas: &Canvas, uid: String) {
        self.info = canvas.memory_item_info(&uid);
        self.error = self
            .info
            .is_none()
            .then(|| format!("Memory component '{uid}' no longer exists"));
        self.uid = Some(uid);
        self.selected = 0;
        self.draft = self
            .info
            .as_ref()
            .and_then(|info| info.data.first())
            .map(|byte| format!("{byte:02X}"))
            .unwrap_or_default();
        self.last_request = None;
        self.received_live = false;
        self.sync_draft = false;
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn edits_all_memory_types_are_persistent_undoable_and_guarded() {
        let mut canvas = Canvas::empty();
        let ids = [
            canvas.scene_mut().add_memory(0.0, 0.0),
            canvas.scene_mut().add_dynamic_memory(100.0, 0.0),
            canvas.scene_mut().add_i2c_ram(200.0, 0.0),
        ];
        canvas
            .try_set_prop_text_for(&ids[0], "DataBits".into(), "16".into())
            .unwrap();
        canvas.mark_saved();
        assert_eq!(canvas.memory_item_info(&ids[0]).unwrap().word_bytes, 2);
        for uid in ids {
            let mut data = canvas.memory_item_info(&uid).unwrap().data;
            data[1] = 0xA5;
            assert!(replace_data(&mut canvas, &uid, data.clone(), true).is_err());
            assert_eq!(canvas.memory_item_info(&uid).unwrap().data[1], 0);
            assert!(replace_data(&mut canvas, &uid, data.clone(), false).unwrap());
            assert!(canvas.is_modified());
            assert_eq!(canvas.memory_item_info(&uid).unwrap().data[1], 0xA5);
            assert!(!replace_data(&mut canvas, &uid, data, false).unwrap());
            let saved = canvas.to_circ1();
            let mut restored = Canvas::empty();
            restored.load_circ1(&saved, None).unwrap();
            assert_eq!(restored.memory_item_info(&uid).unwrap().data[1], 0xA5);
            canvas.undo();
            assert_eq!(canvas.memory_item_info(&uid).unwrap().data[1], 0);
            canvas.redo();
            assert_eq!(canvas.memory_item_info(&uid).unwrap().data[1], 0xA5);
        }
        assert!(replace_data(&mut canvas, "missing", vec![1], false).is_err());
    }

    #[test]
    fn imports_report_errors_without_changing_memory_and_exports_do_not_overwrite() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("cs-egui-memory-{}-{unique}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let input = dir.join("input.data");
        let output = dir.join("output.bin");
        let hex = dir.join("input.hex");
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_memory(0.0, 0.0);
        canvas.mark_saved();
        fs::write(&input, "1, 255, 7").unwrap();
        assert!(load(&mut canvas, &uid, &input, true).is_err());
        assert!(load(&mut canvas, &uid, &input, false).unwrap());
        let original = canvas.memory_item_info(&uid).unwrap().data;
        assert_eq!(&original[..3], &[1, 255, 7]);
        fs::write(&input, "1, invalid, 3").unwrap();
        assert!(load(&mut canvas, &uid, &input, false).is_err());
        assert_eq!(canvas.memory_item_info(&uid).unwrap().data, original);
        fs::write(&input, "256").unwrap();
        assert!(load(&mut canvas, &uid, &input, false).is_err());
        fs::write(&hex, ":00000004FC\n:00000001FF\n").unwrap();
        assert!(load(&mut canvas, &uid, &hex, false).is_err());
        fs::write(&hex, ":020000040001F9\n:0100000001FE\n:00000001FF\n").unwrap();
        assert!(load(&mut canvas, &uid, &hex, false).is_err());
        assert_eq!(canvas.memory_item_info(&uid).unwrap().data, original);
        save(&output, &original).unwrap();
        assert!(save(&output, &[0]).is_err());
        assert_eq!(fs::read(&output).unwrap(), original);
        assert!(save(&dir.join("bad.hex"), &original).is_err());
        fs::write(&hex, ":03000000010203F7\n:00000001FF\n").unwrap();
        assert!(load(&mut canvas, &uid, &hex, false).unwrap());
        assert_eq!(
            &canvas.memory_item_info(&uid).unwrap().data[..3],
            &[1, 2, 3]
        );
        canvas.undo();
        assert_eq!(canvas.memory_item_info(&uid).unwrap().data, original);
        fs::remove_file(input).unwrap();
        fs::remove_file(output).unwrap();
        fs::remove_file(hex).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn stale_worker_data_does_not_replace_another_memory() {
        let mut canvas = Canvas::empty();
        let first = canvas.scene_mut().add_memory(0.0, 0.0);
        let second = canvas.scene_mut().add_memory(100.0, 0.0);
        let mut window = MemoryWindow::default();
        window.open(&canvas, first.clone());
        window.pending = Some(first.clone());
        window.open(&canvas, second.clone());
        window.receive(first, Some(vec![123]));
        assert!(!window.received_live);
        assert_eq!(window.uid.as_deref(), Some(second.as_str()));
        assert_eq!(window.info.unwrap().data[0], 0);
    }
}

impl MemoryWindow {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn simulation_changed(&mut self) {
        self.info = None;
        self.pending = None;
        self.last_request = None;
        self.received_live = false;
        self.sync_draft = true;
        self.error = None;
    }

    pub fn receive(&mut self, uid: String, data: Option<Vec<u8>>) {
        if self.pending.as_deref() != Some(&uid) {
            return;
        }
        self.pending = None;
        if self.uid.as_deref() != Some(&uid) {
            return;
        }
        match (self.info.as_mut(), data) {
            (Some(info), Some(data)) => {
                info.data = data;
                if self.sync_draft {
                    self.selected = self.selected.min(info.data.len().saturating_sub(1));
                    self.draft = info
                        .data
                        .get(self.selected)
                        .map(|byte| format!("{byte:02X}"))
                        .unwrap_or_default();
                    self.sync_draft = false;
                }
                self.received_live = true;
                self.error = None;
            }
            _ => {
                self.info = None;
                self.received_live = false;
                self.error = Some(format!("Live memory for '{uid}' is unavailable."));
            }
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        canvas: &mut Canvas,
        worker: Option<&Worker>,
        live_ready: bool,
        can_edit: bool,
    ) -> bool {
        let Some(uid) = self.uid.clone() else {
            return false;
        };
        let active = worker.is_some();
        if self
            .last_request
            .is_none_or(|last| last.elapsed() >= REFRESH_INTERVAL)
        {
            if let Some(worker) = worker {
                if live_ready && self.pending.is_none() {
                    if self.info.is_none() {
                        self.info = canvas.memory_item_info(&uid);
                    }
                    match worker.request_memory(&uid) {
                        Ok(()) => {
                            self.pending = Some(uid.clone());
                            self.last_request = Some(Instant::now());
                        }
                        Err(error) => {
                            self.info = None;
                            self.error = Some(error);
                            self.last_request = Some(Instant::now());
                        }
                    }
                }
            } else {
                let info = canvas.memory_item_info(&uid);
                if info.is_none() {
                    self.error = Some(format!("Memory component '{uid}' no longer exists"));
                } else if self.info.is_none() {
                    self.error = None;
                }
                if let Some(info) = &info
                    && (self.sync_draft || self.selected >= info.data.len())
                {
                    self.selected = self.selected.min(info.data.len().saturating_sub(1));
                    self.draft = info
                        .data
                        .get(self.selected)
                        .map(|byte| format!("{byte:02X}"))
                        .unwrap_or_default();
                    self.sync_draft = false;
                }
                self.info = info;
                self.last_request = Some(Instant::now());
            }
        }
        ctx.request_repaint_after(REFRESH_INTERVAL);
        let mut open = true;
        let mut apply = false;
        let title = self
            .info
            .as_ref()
            .map(|info| info.title.as_str())
            .unwrap_or("Memory Table");
        egui::Window::new(title)
            .id(egui::Id::new("memory_table"))
            .open(&mut open)
            .default_width(650.0)
            .default_height(420.0)
            .show(ctx, |ui| {
                if active {
                    ui.label("Live memory (read-only while simulation is running or paused).");
                }
                if let Some(error) = &self.error {
                    ui.label(format!("Error: {error}"));
                }
                if let Some(info) = self.info.as_ref().filter(|_| !active || self.received_live) {
                    ui.label(format!(
                        "{} bytes, {} byte(s) per word",
                        info.data.len(),
                        info.word_bytes
                    ));
                    ui.horizontal(|ui| {
                        ui.label(format!("Address 0x{:04X}:", self.selected));
                        ui.add_enabled(
                            can_edit && !active,
                            egui::TextEdit::singleline(&mut self.draft).desired_width(42.0),
                        );
                        apply = ui
                            .add_enabled(can_edit && !active, egui::Button::new("Apply hex byte"))
                            .clicked();
                    });
                    let old = self.selected;
                    crate::monitor::memory_grid_selectable(
                        ui,
                        &info.data,
                        "component_memory",
                        Some(&mut self.selected),
                    );
                    if self.selected != old {
                        if let Some(byte) = info.data.get(self.selected) {
                            self.draft = format!("{byte:02X}");
                        }
                        self.error = None;
                    }
                } else if self.error.is_none() {
                    ui.label("Waiting for memory data...");
                }
            });
        if !open {
            self.uid = None;
            self.info = None;
        }
        if apply {
            let result = (|| {
                let info = canvas
                    .memory_item_info(&uid)
                    .ok_or_else(|| format!("Memory component '{uid}' no longer exists"))?;
                let mut data = info.data;
                memdata::edit_memory_cell(
                    &mut data,
                    self.selected,
                    &self.draft,
                    memdata::MemoryCellFormat::Hex,
                )
                .ok_or("Enter a hexadecimal byte from 00 to FF.")?;
                replace_data(canvas, &uid, data, active || !can_edit)
            })();
            match result {
                Ok(changed) => {
                    self.error = None;
                    self.last_request = None;
                    return changed;
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        false
    }
}
