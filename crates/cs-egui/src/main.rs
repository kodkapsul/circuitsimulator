use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cs_engine::canvas::events::{BUTTON_LEFT, KEY_ESCAPE, MOD_SHIFT};
use cs_engine::canvas::scene::{HitTarget, Part};
use cs_engine::canvas::vello_draw::{self, color_of};
use cs_engine::canvas::{Canvas, CursorKind, Palette, Point, VelloGpu};
use cs_engine::i18n;
use cs_engine::logging::{self, LogEntry};
use cs_engine::memdata::{self, MEMORY_ROW_BYTES};
use cs_engine::theme::{ColorId, ColorTheme};
use eframe::egui::{self, TextureId};
use eframe::egui_wgpu::RenderState;
use vello::wgpu::{
    DownlevelFlags, Extent3d, FilterMode, Texture, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, TextureView, TextureViewDescriptor,
};
use vello::{AaConfig, RenderParams, Scene};

mod simulation;

use simulation::{
    Event as SimulationEvent, Frame as SimulationFrame, Key as SimulationKey, Pointer,
    RegisterSnapshot, RegisterValue, View, Worker,
};

const MAX_SIMULATION_LOG_ENTRIES: usize = 1_000;
const REGISTER_REFRESH_INTERVAL: Duration = Duration::from_millis(250);

fn append_simulation_log(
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

struct Target {
    _texture: Texture,
    storage_view: TextureView,
    id: TextureId,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct KeyboardInput {
    focused: bool,
    held: HashSet<egui::Key>,
}

#[derive(Default)]
struct PropertyEditor {
    uid: String,
    drafts: HashMap<&'static str, String>,
    error: Option<String>,
}

struct EditorPointer {
    origin: egui::Pos2,
    scene: Point,
    last: Point,
    target: EditorTarget,
    moving: bool,
}

#[derive(Clone, Copy)]
enum EditorTarget {
    Component { interacting: bool },
    Wire,
    Band,
    Draft,
}

enum PendingAction {
    Open(PathBuf),
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum MonitorTab {
    Watch,
    Registers,
    #[default]
    Ram,
    Flash,
    Eeprom,
}

#[derive(PartialEq, Eq)]
struct WatchedRegister {
    name: String,
    address: u16,
}

fn register_row(
    ui: &mut egui::Ui,
    name: &str,
    address: u16,
    value: Option<u8>,
    action: &str,
) -> bool {
    ui.label(name);
    ui.monospace(format!("0x{address:04X}"));
    match value {
        Some(value) => ui.monospace(format!("0x{value:02X}")),
        None => ui.label("Unavailable"),
    };
    let clicked = ui.button(action).clicked();
    ui.end_row();
    clicked
}

fn register_table(
    ui: &mut egui::Ui,
    registers: &[RegisterValue],
    filter: &str,
    watched: &mut Vec<WatchedRegister>,
) {
    let filter = filter.trim().to_ascii_lowercase();
    egui::ScrollArea::vertical()
        .id_salt("mcu_registers")
        .show(ui, |ui| {
            egui::Grid::new("mcu_registers_grid")
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("Register");
                    ui.strong("Address");
                    ui.strong("Value");
                    ui.end_row();
                    for register in registers {
                        if !filter.is_empty()
                            && !register.name.to_ascii_lowercase().contains(&filter)
                        {
                            continue;
                        }
                        let index = watched.iter().position(|entry| {
                            entry.name == register.name && entry.address == register.address
                        });
                        let action = if index.is_some() { "Remove" } else { "Watch" };
                        if register_row(
                            ui,
                            &register.name,
                            register.address,
                            register.value,
                            action,
                        ) {
                            if let Some(index) = index {
                                watched.remove(index);
                            } else {
                                watched.push(WatchedRegister {
                                    name: register.name.clone(),
                                    address: register.address,
                                });
                            }
                        }
                    }
                });
        });
}

fn watch_table(ui: &mut egui::Ui, registers: &[RegisterValue], watched: &mut Vec<WatchedRegister>) {
    if watched.is_empty() {
        ui.label("Add registers from the Registers tab.");
        return;
    }
    let mut remove = None;
    egui::ScrollArea::vertical()
        .id_salt("mcu_watch")
        .show(ui, |ui| {
            egui::Grid::new("mcu_watch_grid")
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("Register");
                    ui.strong("Address");
                    ui.strong("Value");
                    ui.end_row();
                    for (index, entry) in watched.iter().enumerate() {
                        let value = registers
                            .iter()
                            .find(|register| {
                                register.name == entry.name && register.address == entry.address
                            })
                            .and_then(|register| register.value);
                        if register_row(ui, &entry.name, entry.address, value, "Remove") {
                            remove = Some(index);
                        }
                    }
                });
        });
    if let Some(index) = remove {
        watched.remove(index);
    }
}

fn theme_color(rgb: u32) -> egui::Color32 {
    egui::Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

fn memory_grid(ui: &mut egui::Ui, data: &[u8], id: &str) {
    if data.is_empty() {
        ui.label("Memory is not available for this device.");
        return;
    }
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
    let rows = data.len().div_ceil(MEMORY_ROW_BYTES);
    egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, false])
        .show_rows(ui, row_height, rows + 1, |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if row == 0 {
                        ui.add_sized([60.0, row_height], egui::Label::new(""));
                        for col in 0..MEMORY_ROW_BYTES {
                            ui.add_sized(
                                [24.0, row_height],
                                egui::Label::new(
                                    egui::RichText::new(format!("{col:02X}"))
                                        .monospace()
                                        .strong(),
                                ),
                            );
                        }
                    } else {
                        let memory = memdata::memory_row(data, row - 1);
                        ui.add_sized(
                            [60.0, row_height],
                            egui::Label::new(
                                egui::RichText::new(format!("0x{:04X}", memory.address))
                                    .monospace()
                                    .strong(),
                            ),
                        );
                        for byte in memory.bytes {
                            let text = byte.map(|value| format!("{value:02X}")).unwrap_or_default();
                            ui.add_sized(
                                [24.0, row_height],
                                egui::Label::new(egui::RichText::new(text).monospace()),
                            );
                        }
                    }
                });
            }
        });
}

fn flash_grid(ui: &mut egui::Ui, snapshot: &RegisterSnapshot, byte_pc: bool, follow_pc: bool) {
    if snapshot.flash.is_empty() {
        ui.label("Flash is not available for this device.");
        return;
    }
    const WORDS_PER_ROW: usize = 8;
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
    let rows = snapshot.flash.len().div_ceil(WORDS_PER_ROW);
    let multiplier = if byte_pc {
        usize::from(snapshot.word_size.max(1))
    } else {
        1
    };
    let mut scroll = egui::ScrollArea::both()
        .id_salt("mcu_flash")
        .auto_shrink([false, false]);
    if follow_pc {
        if let Some(pc) = snapshot.pc {
            let row = pc as usize / WORDS_PER_ROW + 1;
            scroll = scroll
                .vertical_scroll_offset(row as f32 * (row_height + ui.spacing().item_spacing.y));
        }
    }
    scroll.show_rows(ui, row_height, rows + 1, |ui, range| {
        for row in range {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let base = row.saturating_sub(1) * WORDS_PER_ROW;
                let address = if row == 0 {
                    String::new()
                } else {
                    format!("0x{:04X}", base * multiplier)
                };
                ui.add_sized(
                    [70.0, row_height],
                    egui::Label::new(egui::RichText::new(address).monospace().strong()),
                );
                for col in 0..WORDS_PER_ROW {
                    let text = if row == 0 {
                        format!("{:02X}", col * multiplier)
                    } else {
                        snapshot
                            .flash
                            .get(base + col)
                            .map(|word| format!("{word:04X}"))
                            .unwrap_or_default()
                    };
                    let mut text = egui::RichText::new(text).monospace();
                    if row > 0 && snapshot.pc.is_some_and(|pc| pc as usize == base + col) {
                        let palette = ColorTheme::qt_palette(ui.visuals().dark_mode);
                        text = text
                            .background_color(theme_color(palette.highlight))
                            .color(theme_color(palette.highlighted_text));
                    }
                    ui.add_sized([48.0, row_height], egui::Label::new(text));
                }
            });
        }
    });
}

struct Viewer {
    canvas: Canvas,
    palette: Palette,
    gpu: VelloGpu,
    render_state: RenderState,
    scene: Scene,
    target: Option<Target>,
    fit_on_first_frame: bool,
    path_input: String,
    open_error: Option<String>,
    source: Option<String>,
    simulation: Option<Worker>,
    simulation_frame: Option<SimulationFrame>,
    simulation_error: Option<String>,
    simulation_started: bool,
    simulation_paused: bool,
    simulation_stopped: bool,
    last_view: Option<View>,
    pointer_captured: bool,
    editor_pointer: Option<EditorPointer>,
    keyboard: KeyboardInput,
    simulation_log: VecDeque<LogEntry>,
    show_simulation_log: bool,
    show_registers: bool,
    show_properties: bool,
    property_editor: PropertyEditor,
    clipboard_text: Option<String>,
    editor_error: Option<&'static str>,
    document_modified: bool,
    pending_action: Option<PendingAction>,
    allow_close: bool,
    save_error: Option<String>,
    save_as_path: Option<String>,
    register_snapshot: Option<RegisterSnapshot>,
    registers_received: bool,
    register_request_pending: bool,
    last_register_request: Option<Instant>,
    register_filter: String,
    watched_registers: Vec<WatchedRegister>,
    monitor_tab: MonitorTab,
    monitor_byte_pc: bool,
    monitor_follow_pc: bool,
}

impl Viewer {
    fn new(
        canvas: Canvas,
        render_state: RenderState,
        fit: bool,
        source: Option<String>,
    ) -> Result<Self, String> {
        if !render_state
            .adapter
            .get_downlevel_capabilities()
            .flags
            .contains(DownlevelFlags::COMPUTE_SHADERS)
        {
            return Err(
                "The selected GPU does not support compute shaders required by Vello".into(),
            );
        }
        let gpu = VelloGpu::from_device(
            render_state.device.clone(),
            render_state.queue.clone(),
            render_state.adapter.get_info(),
        )?;
        let path_input = canvas.file_path().unwrap_or_default().to_owned();
        let document_modified = canvas.is_modified();
        if !path_input.is_empty() {
            logging::log_sim(format!("Circuit loaded: {path_input}"));
        }
        Ok(Self {
            canvas,
            palette: Palette::light(),
            gpu,
            render_state,
            scene: Scene::new(),
            target: None,
            fit_on_first_frame: fit,
            path_input,
            open_error: None,
            source,
            simulation: None,
            simulation_frame: None,
            simulation_error: None,
            simulation_started: false,
            simulation_paused: false,
            simulation_stopped: false,
            last_view: None,
            pointer_captured: false,
            editor_pointer: None,
            keyboard: KeyboardInput::default(),
            simulation_log: VecDeque::new(),
            show_simulation_log: true,
            show_registers: false,
            show_properties: false,
            property_editor: PropertyEditor::default(),
            clipboard_text: None,
            editor_error: None,
            document_modified,
            pending_action: None,
            allow_close: false,
            save_error: None,
            save_as_path: None,
            register_snapshot: None,
            registers_received: false,
            register_request_pending: false,
            last_register_request: None,
            register_filter: String::new(),
            watched_registers: Vec::new(),
            monitor_tab: MonitorTab::default(),
            monitor_byte_pc: false,
            monitor_follow_pc: false,
        })
    }

    fn open_file(&mut self, path: &Path) {
        match load_circuit(&mut self.canvas, path) {
            Ok(source) => {
                self.show_properties = false;
                self.property_editor = PropertyEditor::default();
                self.clipboard_text = None;
                self.editor_error = None;
                self.document_modified = false;
                self.watched_registers.clear();
                self.source = Some(source);
                self.path_input = path.to_string_lossy().into_owned();
                self.open_error = None;
                self.save_error = None;
                self.fit_on_first_frame = true;
                logging::log_sim(format!("Circuit loaded: {}", path.display()));
            }
            Err(error) => self.open_error = Some(error),
        }
    }

    fn request_open(&mut self, path: PathBuf) {
        self.finish_editor_pointer();
        if self.simulation.is_some() {
            self.pending_action = Some(PendingAction::Open(path));
            self.stop_simulation();
        } else if self.canvas.is_modified() {
            self.pending_action = Some(PendingAction::Open(path));
        } else {
            self.open_file(&path);
        }
    }

    fn save_circuit(&mut self) -> Result<(), String> {
        let path = PathBuf::from(self.canvas.file_path().ok_or("No circuit file is open")?);
        let source = self.source.as_mut().ok_or("No circuit source is open")?;
        save_circuit(&mut self.canvas, source, &path)?;
        self.document_modified = false;
        Ok(())
    }

    fn save_circuit_as(&mut self, path: &Path) -> Result<(), String> {
        let current = PathBuf::from(self.canvas.file_path().ok_or("No circuit file is open")?);
        let source = self.source.as_mut().ok_or("No circuit source is open")?;
        save_circuit_as(&mut self.canvas, source, &current, path)?;
        self.path_input = path.to_string_lossy().into_owned();
        self.document_modified = false;
        Ok(())
    }

    fn begin_save_as(&mut self) {
        if let Some(path) = self.canvas.file_path() {
            let path = Path::new(path);
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let suggested = path.with_file_name(format!("{stem}-edited.circ1"));
            self.save_as_path = Some(suggested.to_string_lossy().into_owned());
            self.save_error = None;
        }
    }

    fn finish_pending_action(&mut self, ctx: &egui::Context) {
        match self.pending_action.take() {
            Some(PendingAction::Open(path)) => self.open_file(&path),
            Some(PendingAction::Close) => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            None => {}
        }
    }

    fn guard_window_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| input.viewport().close_requested()) && !self.allow_close {
            self.finish_editor_pointer();
            if self.simulation.is_some() || self.canvas.is_modified() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.pending_action = Some(PendingAction::Close);
                self.stop_simulation();
            }
        }
    }

    fn finish_editor_pointer(&mut self) {
        if finish_editor_pointer(&mut self.canvas, &mut self.editor_pointer) {
            self.document_modified = self.canvas.is_modified();
        }
    }

    fn start_simulation(&mut self, ctx: &egui::Context) {
        self.finish_editor_pointer();
        let (Some(source), Some(path)) = (&self.source, self.canvas.file_path()) else {
            self.simulation_error = Some("Open a circuit before starting simulation".into());
            return;
        };
        let source = simulation_source(&self.canvas, source);
        match Worker::start(source, path.to_owned(), ctx.clone()) {
            Ok(worker) => {
                self.simulation = Some(worker);
                self.show_properties = false;
                self.simulation_error = None;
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

    fn stop_simulation(&mut self) {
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

    fn collect_simulation_log(&mut self) {
        append_simulation_log(
            &mut self.simulation_log,
            logging::drain_simulation_entries(),
        );
    }

    fn poll_simulation(&mut self, ctx: &egui::Context) {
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
                SimulationEvent::Registers(snapshot) => {
                    self.register_request_pending = false;
                    if !worker.is_stopping() && !self.simulation_stopped {
                        self.register_snapshot = snapshot;
                        self.registers_received = true;
                    }
                }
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
                Ok(Some(frame)) => self.simulation_frame = Some(frame),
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

    fn show_save_dialogs(&mut self, ctx: &egui::Context) {
        if self.simulation.is_some() {
            return;
        }
        if self.pending_action.is_some() && self.save_as_path.is_none() {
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
                match self.save_circuit() {
                    Ok(()) => {
                        self.save_error = None;
                        self.finish_pending_action(ctx);
                    }
                    Err(error) => self.save_error = Some(error),
                }
            } else if save_as {
                self.begin_save_as();
            } else if discard {
                self.save_error = None;
                self.finish_pending_action(ctx);
            } else if cancel {
                self.pending_action = None;
                self.save_error = None;
            }
        }
        if let Some(mut path) = self.save_as_path.take() {
            let mut save = false;
            let mut cancel = false;
            egui::Modal::new(egui::Id::new("save_circuit_as")).show(ctx, |ui| {
                ui.heading("Save circuit as");
                ui.label("Choose a new .circ1 or .sim1 file in the same folder.");
                ui.text_edit_singleline(&mut path);
                if let Some(error) = &self.save_error {
                    ui.label(format!("Save error: {error}"));
                }
                ui.horizontal(|ui| {
                    save = ui.button("Save").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
            if save {
                match self.save_circuit_as(Path::new(&path)) {
                    Ok(()) => {
                        self.save_error = None;
                        self.finish_pending_action(ctx);
                    }
                    Err(error) => {
                        self.save_error = Some(error);
                        self.save_as_path = Some(path);
                    }
                }
            } else if cancel {
                self.save_error = None;
            } else {
                self.save_as_path = Some(path);
            }
        }
    }

    fn draw(
        &mut self,
        width: u32,
        height: u32,
        dpr: f64,
        simulation_view: Option<View>,
    ) -> Result<TextureId, String> {
        let max_dim = self.gpu.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(format!(
                "Unsupported canvas texture size: {width} x {height}"
            ));
        }
        if self
            .target
            .as_ref()
            .is_none_or(|target| target.width != width || target.height != height)
        {
            let texture = self.gpu.device().create_texture(&TextureDescriptor {
                label: Some("cs-egui-canvas"),
                size: Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8Unorm,
                usage: TextureUsages::STORAGE_BINDING
                    | TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_SRC,
                view_formats: &[TextureFormat::Rgba8UnormSrgb],
            });
            let storage_view = texture.create_view(&TextureViewDescriptor::default());
            let display_view = texture.create_view(&TextureViewDescriptor {
                format: Some(TextureFormat::Rgba8UnormSrgb),
                usage: Some(TextureUsages::TEXTURE_BINDING),
                ..Default::default()
            });
            let mut renderer = self.render_state.renderer.write();
            let id = if let Some(old) = &self.target {
                renderer.update_egui_texture_from_wgpu_texture(
                    self.gpu.device(),
                    &display_view,
                    FilterMode::Nearest,
                    old.id,
                );
                old.id
            } else {
                renderer.register_native_texture(
                    self.gpu.device(),
                    &display_view,
                    FilterMode::Nearest,
                )
            };
            self.target = Some(Target {
                _texture: texture,
                storage_view,
                id,
                width,
                height,
            });
        }

        let target = self.target.as_ref().expect("canvas target initialized");
        let simulation_scene = self
            .simulation_frame
            .as_ref()
            .filter(|frame| simulation_view == Some(frame.view))
            .map(|frame| &frame.scene);
        let scene = if let Some(scene) = simulation_scene {
            scene
        } else {
            vello_draw::record(
                &mut self.scene,
                &self.canvas,
                &self.palette,
                width,
                height,
                dpr,
            );
            &self.scene
        };
        let params = RenderParams {
            base_color: color_of(self.palette.canvas),
            width,
            height,
            antialiasing_method: AaConfig::Area,
        };
        self.gpu
            .render_to_texture(scene, &target.storage_view, &params)?;
        Ok(target.id)
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        if let Some(target) = self.target.take() {
            self.render_state.renderer.write().free_texture(&target.id);
        }
    }
}

fn simulation_source(canvas: &Canvas, original: &str) -> String {
    if canvas.is_modified() {
        canvas.to_circ1()
    } else {
        original.to_owned()
    }
}

fn apply_eeprom_images(canvas: &mut Canvas, images: &[(String, Vec<u8>)]) -> Result<(), String> {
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

fn load_circuit(canvas: &mut Canvas, path: &Path) -> Result<String, String> {
    let path_text = path
        .to_str()
        .ok_or_else(|| format!("Circuit path is not valid Unicode: {}", path.display()))?;
    if path_text.trim().is_empty() {
        return Err("Enter a circuit file path".into());
    }
    let src = fs::read_to_string(path)
        .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
    canvas
        .load_circ1(&src, Some(path_text.to_owned()))
        .map_err(|error| format!("Cannot load {}: {error}", path.display()))?;
    Ok(src)
}

fn save_circuit(canvas: &mut Canvas, source: &mut String, path: &Path) -> Result<(), String> {
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !extension.eq_ignore_ascii_case("circ1") && !extension.eq_ignore_ascii_case("sim1") {
        return Err("Use Save As to preserve the original file format".into());
    }
    let on_disk = fs::read_to_string(path)
        .map_err(|error| format!("Cannot read {} before saving: {error}", path.display()))?;
    if on_disk != *source {
        return Err(format!(
            "{} changed on disk; reload it or save your work elsewhere before overwriting",
            path.display()
        ));
    }
    let updated = canvas.to_circ1();
    fs::write(path, &updated).map_err(|error| {
        format!(
            "Cannot save {}: {error}. The file may have been partially written.",
            path.display()
        )
    })?;
    *source = updated;
    canvas.mark_saved();
    Ok(())
}

fn save_circuit_as(
    canvas: &mut Canvas,
    source: &mut String,
    current: &Path,
    path: &Path,
) -> Result<(), String> {
    fn parent(path: &Path) -> &Path {
        path.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    }
    let path_text = path.to_str().ok_or("The new path is not valid Unicode")?;
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !extension.eq_ignore_ascii_case("circ1") && !extension.eq_ignore_ascii_case("sim1") {
        return Err("The new circuit must use a .circ1 or .sim1 extension".into());
    }
    let old_dir = fs::canonicalize(parent(current))
        .map_err(|error| format!("Cannot access the original circuit folder: {error}"))?;
    let new_dir = fs::canonicalize(parent(path))
        .map_err(|error| format!("Cannot access the destination folder: {error}"))?;
    if old_dir != new_dir {
        return Err("Save the copy in the same folder to preserve relative file paths".into());
    }
    let updated = canvas.to_circ1();
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("Cannot create {}: {error}", path.display()))?;
    file.write_all(updated.as_bytes()).map_err(|error| {
        format!(
            "Cannot save {}: {error}. A partial file may remain.",
            path.display()
        )
    })?;
    canvas.set_file_path(Some(path_text.to_string()));
    canvas.mark_saved();
    *source = updated;
    Ok(())
}

fn dropped_path(files: &[egui::DroppedFile]) -> Result<Option<&Path>, &'static str> {
    match files {
        [] => Ok(None),
        [file] => file
            .path
            .as_deref()
            .map(Some)
            .ok_or("The dropped file has no local path"),
        _ => Err("Drop only one circuit file at a time"),
    }
}

fn inspect_double_click(canvas: &mut Canvas, response: &egui::Response, enabled: bool) -> bool {
    if !enabled || !response.double_clicked_by(egui::PointerButton::Primary) {
        return false;
    }
    let Some(pos) = response.interact_pointer_pos() else {
        return false;
    };
    let local = pos - response.rect.min;
    let scene = canvas
        .viewport()
        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
    let index = match canvas.scene().hit_top(scene) {
        Some(HitTarget::Body { index })
        | Some(HitTarget::Label { index, .. })
        | Some(HitTarget::Pin { index, .. }) => Some(index),
        _ => None,
    };
    if let Some(index) = index {
        canvas.scene_mut().select_only(index);
        true
    } else {
        false
    }
}

fn select_on_click(canvas: &mut Canvas, response: &egui::Response, enabled: bool) {
    if !enabled || !response.clicked_by(egui::PointerButton::Primary) {
        return;
    }
    response.request_focus();
    let Some(pos) = response.interact_pointer_pos() else {
        return;
    };
    let local = pos - response.rect.min;
    let scene = canvas
        .viewport()
        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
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
}

fn finish_editor_pointer(canvas: &mut Canvas, pointer: &mut Option<EditorPointer>) -> bool {
    if canvas.scene().drawing() {
        *pointer = None;
        canvas.mouse_cancel();
        return true;
    }
    let Some(pointer) = pointer.take() else {
        return false;
    };
    if pointer.moving {
        canvas
            .mouse_release(BUTTON_LEFT, pointer.last.x, pointer.last.y, 0)
            .history
    } else {
        if matches!(
            pointer.target,
            EditorTarget::Component { interacting: true }
        ) {
            canvas.mouse_cancel();
        }
        false
    }
}

fn begin_editor_drag(canvas: &mut Canvas, pointer: &EditorPointer) -> bool {
    match pointer.target {
        EditorTarget::Component { .. } => canvas.begin_component_move(pointer.scene),
        EditorTarget::Wire => {
            let Some(HitTarget::Wire { index, .. }) = canvas.scene().hit_top(pointer.scene) else {
                return false;
            };
            if !canvas.scene().wires()[index].selected {
                canvas.scene_mut().select_only_wire(index);
            }
            let origin = canvas.viewport().map_from_circuit(pointer.scene);
            canvas.mouse_press(BUTTON_LEFT, origin.x, origin.y, 0);
            true
        }
        EditorTarget::Band => {
            canvas.scene_mut().clear_selection();
            let origin = canvas.viewport().map_from_circuit(pointer.scene);
            canvas.mouse_press(BUTTON_LEFT, origin.x, origin.y, 0);
            canvas.banding()
        }
        EditorTarget::Draft => false,
    }
}

fn editor_pointer_input(
    canvas: &mut Canvas,
    ui: &egui::Ui,
    response: &egui::Response,
    pointer: &mut Option<EditorPointer>,
    enabled: bool,
) -> (bool, bool) {
    if !enabled {
        return (finish_editor_pointer(canvas, pointer), false);
    }
    let mut changed = false;
    let mut consumed = false;
    let mut request_focus = false;
    ui.input(|input| {
        for event in &input.events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                    ..
                } if pointer.is_none() && response.hovered() && response.rect.contains(*pos) => {
                    let local = *pos - response.rect.min;
                    let item = Point::new(f64::from(local.x), f64::from(local.y));
                    let scene = canvas.viewport().map_to_circuit(item);
                    let mods = if modifiers.shift { MOD_SHIFT } else { 0 };
                    let drawing = canvas.scene().drawing();
                    let hit = canvas.scene().hit_top(scene);
                    let group_node = matches!(&hit, Some(HitTarget::Body { index })
                        if canvas.scene().items()[*index].is_node()
                            && canvas.scene().items()[*index].selected
                            && canvas.scene().selected_count() > 1);
                    let start_wire = match &hit {
                        Some(HitTarget::Pin { pin, .. }) => !pin.unused,
                        Some(HitTarget::Body { index }) => {
                            canvas.scene().items()[*index].is_node()
                                && !modifiers.shift
                                && !group_node
                        }
                        _ => false,
                    };
                    let target = if drawing || start_wire {
                        request_focus = true;
                        if !drawing {
                            canvas.scene_mut().clear_selection();
                            if !canvas.begin_wire_from(scene) {
                                continue;
                            }
                        } else {
                            canvas.mouse_move(item.x, item.y, 0, mods);
                            if canvas.scene().wire_target(scene).is_some() {
                                changed |= canvas.complete_wire_at(scene, modifiers.shift).history;
                            } else {
                                changed |= canvas
                                    .mouse_press(BUTTON_LEFT, item.x, item.y, mods)
                                    .history;
                            }
                        }
                        consumed = true;
                        Some(EditorTarget::Draft)
                    } else {
                        match hit {
                            Some(HitTarget::Body { .. }) => Some(EditorTarget::Component {
                                interacting: canvas.mouse_press_interactive(scene),
                            }),
                            Some(HitTarget::Wire { .. }) => Some(EditorTarget::Wire),
                            None => {
                                request_focus = true;
                                Some(EditorTarget::Band)
                            }
                            _ => None,
                        }
                    };
                    if let Some(target) = target {
                        *pointer = Some(EditorPointer {
                            origin: *pos,
                            scene,
                            last: item,
                            target,
                            moving: false,
                        });
                    }
                }
                egui::Event::PointerMoved(pos) if pointer.is_some() => {
                    let state = pointer.as_mut().expect("pointer is captured");
                    let local = *pos - response.rect.min;
                    state.last = Point::new(f64::from(local.x), f64::from(local.y));
                    if matches!(state.target, EditorTarget::Draft) {
                        if canvas.scene().drawing() {
                            let mods = if input.modifiers.shift { MOD_SHIFT } else { 0 };
                            canvas.mouse_move(state.last.x, state.last.y, 0, mods);
                        }
                        continue;
                    }
                    if !state.moving && pos.distance(state.origin) >= 6.0 {
                        state.moving = begin_editor_drag(canvas, state);
                    }
                    if state.moving {
                        canvas.mouse_move(state.last.x, state.last.y, BUTTON_LEFT, 0);
                        if matches!(state.target, EditorTarget::Band) {
                            consumed = true;
                        } else {
                            changed = true;
                        }
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                    ..
                } if pointer.is_some() => {
                    let mut state = pointer.take().expect("pointer is captured");
                    if matches!(state.target, EditorTarget::Draft) {
                        let local = *pos - response.rect.min;
                        let mods = if modifiers.shift { MOD_SHIFT } else { 0 };
                        changed |= canvas
                            .mouse_release(
                                BUTTON_LEFT,
                                f64::from(local.x),
                                f64::from(local.y),
                                mods,
                            )
                            .history;
                        consumed = true;
                        continue;
                    }
                    if !state.moving && pos.distance(state.origin) >= 6.0 {
                        state.moving = begin_editor_drag(canvas, &state);
                    }
                    if state.moving
                        || matches!(state.target, EditorTarget::Component { interacting: true })
                    {
                        let local = *pos - response.rect.min;
                        if state.moving {
                            canvas.mouse_move(
                                f64::from(local.x),
                                f64::from(local.y),
                                BUTTON_LEFT,
                                0,
                            );
                        }
                        canvas.mouse_release(
                            BUTTON_LEFT,
                            f64::from(local.x),
                            f64::from(local.y),
                            0,
                        );
                        if matches!(state.target, EditorTarget::Band) {
                            consumed = true;
                        } else {
                            changed = true;
                        }
                    }
                }
                egui::Event::PointerGone | egui::Event::WindowFocused(false) => {
                    changed |= finish_editor_pointer(canvas, pointer);
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } if pointer
                    .as_ref()
                    .is_some_and(|state| matches!(state.target, EditorTarget::Band)) =>
                {
                    canvas.mouse_cancel();
                    *pointer = None;
                    consumed = true;
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } if canvas.scene().drawing() => {
                    canvas.key_press(KEY_ESCAPE, 0);
                    *pointer = None;
                    changed = true;
                    consumed = true;
                }
                _ => {}
            }
        }
        if canvas.scene().drawing() {
            if let Some(pos) = input
                .pointer
                .hover_pos()
                .filter(|pos| response.rect.contains(*pos))
            {
                let local = pos - response.rect.min;
                let mods = if input.modifiers.shift { MOD_SHIFT } else { 0 };
                canvas.mouse_move(f64::from(local.x), f64::from(local.y), 0, mods);
            }
        }
    });
    if request_focus {
        response.request_focus();
    }
    if canvas.scene().drawing() && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if pointer
        .as_ref()
        .is_some_and(|state| state.moving && matches!(state.target, EditorTarget::Wire))
    {
        let icon = match canvas.cursor() {
            CursorKind::SplitH => egui::CursorIcon::ResizeHorizontal,
            CursorKind::SplitV => egui::CursorIcon::ResizeVertical,
            CursorKind::SizeAll => egui::CursorIcon::Move,
            _ => egui::CursorIcon::Default,
        };
        ui.ctx().set_cursor_icon(icon);
    } else if response.hovered() {
        if let Some(pos) = response.hover_pos() {
            let local = pos - response.rect.min;
            let scene = canvas
                .viewport()
                .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
            let icon = match canvas.scene().hit_top(scene) {
                Some(HitTarget::Pin { pin, .. }) if !pin.unused => {
                    Some(egui::CursorIcon::Crosshair)
                }
                Some(HitTarget::Body { index }) if canvas.scene().items()[index].is_node() => {
                    Some(egui::CursorIcon::Crosshair)
                }
                Some(HitTarget::Wire { .. }) => Some(egui::CursorIcon::Grab),
                _ => None,
            };
            if let Some(icon) = icon {
                ui.ctx().set_cursor_icon(icon);
            }
        }
    }
    (changed, consumed)
}

fn delete_on_key(
    canvas: &mut Canvas,
    ui: &egui::Ui,
    response: &egui::Response,
    enabled: bool,
) -> bool {
    if enabled
        && response.has_focus()
        && ui.input(|input| {
            input.key_pressed(egui::Key::Delete) || input.key_pressed(egui::Key::Backspace)
        })
    {
        return canvas.delete_selected().history;
    }
    false
}

#[derive(Clone, Copy)]
enum EditorCommand {
    Copy,
    Cut,
    Paste,
    PasteInvalid,
    Undo,
    Redo,
    Remove,
    Properties,
    RotateCw,
    RotateCcw,
    Rotate180,
    MirrorVertical,
    MirrorHorizontal,
}

#[derive(Default)]
struct EditorCommandResult {
    changed: bool,
    removed: bool,
    properties: bool,
    attempted: bool,
    error: Option<&'static str>,
}

fn editor_commands(
    canvas: &mut Canvas,
    ui: &egui::Ui,
    response: &egui::Response,
    enabled: bool,
    clipboard_text: &mut Option<String>,
) -> EditorCommandResult {
    let paste_position_id = response.id.with("paste_position");
    if enabled && response.clicked_by(egui::PointerButton::Secondary) {
        if let Some(pos) = response.interact_pointer_pos() {
            let local = pos - response.rect.min;
            let scene = canvas
                .viewport()
                .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
            ui.ctx()
                .data_mut(|data| data.insert_temp(paste_position_id, scene));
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
    let mut command = None;
    let mut paste_position = None;
    if response.context_menu_opened() || enabled {
        response.context_menu(|ui| {
            if !enabled {
                ui.close_menu();
                return;
            }
            if !has_selection {
                for (label, shortcut, item, active) in [
                    (
                        "Paste",
                        "Ctrl+V",
                        EditorCommand::Paste,
                        clipboard_text.is_some(),
                    ),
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
    if command.is_some() {
        response.request_focus();
    }

    if enabled && response.has_focus() && !response.context_menu_opened() && command.is_none() {
        command = ui.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Copy if has_item => Some(EditorCommand::Copy),
                egui::Event::Cut if has_item => Some(EditorCommand::Cut),
                egui::Event::Paste(text) if clipboard_text.as_ref() == Some(text) => {
                    Some(EditorCommand::Paste)
                }
                egui::Event::Paste(_) => Some(EditorCommand::PasteInvalid),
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

    let mut result = EditorCommandResult {
        attempted: command.is_some(),
        ..Default::default()
    };
    match command {
        Some(EditorCommand::Copy | EditorCommand::Cut) => {
            if let Some(text) = canvas
                .scene()
                .selection_to_circ1()
                .filter(|_| canvas.copy_selection())
            {
                ui.ctx().copy_text(text.clone());
                *clipboard_text = Some(text);
                if matches!(command, Some(EditorCommand::Cut)) {
                    result.changed = canvas.cut_selection().history;
                    result.removed = result.changed;
                }
            } else {
                result.error = Some("Cannot copy the selected component.");
            }
        }
        Some(EditorCommand::Paste) => {
            let position = paste_position.or_else(|| {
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
                result.changed = canvas.paste_at(scene).history;
                if !result.changed {
                    result.error = Some("Cannot paste the copied component.");
                }
            } else {
                result.error = Some("Move the pointer over the canvas before pasting.");
            }
        }
        Some(EditorCommand::PasteInvalid) => {
            result.error =
                Some("The clipboard does not contain a component copied from this circuit.");
        }
        Some(EditorCommand::Undo) => result.changed = canvas.undo().history,
        Some(EditorCommand::Redo) => result.changed = canvas.redo().history,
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

fn properties_contents(
    ui: &mut egui::Ui,
    canvas: &mut Canvas,
    editor: &mut PropertyEditor,
) -> bool {
    ui.label("Press Enter or Apply to change a value.");
    ui.separator();
    let Some(item) = canvas.scene().items().iter().find(|item| item.selected) else {
        ui.label("Double-click a component while the simulation is stopped.");
        return false;
    };
    if editor.uid != item.id {
        editor.uid = item.id.clone();
        editor.drafts.clear();
        editor.error = None;
    }
    let uid = item.id.clone();
    ui.strong(&uid);
    ui.label(i18n::tr(item.type_name()));
    let groups = item.prop_groups();
    let values: HashMap<_, _> = groups
        .iter()
        .flat_map(|group| &group.rows)
        .map(|row| (row.name, item.prop_text(row.name)))
        .collect();
    let editable: HashSet<_> = groups
        .iter()
        .flat_map(|group| &group.rows)
        .filter(|row| item.kind.is_prop_persisted_or_updating(row.name))
        .map(|row| row.name)
        .collect();
    let mut edit = None;
    if let Some(error) = &editor.error {
        ui.label(format!("Error: {error}"));
    }
    egui::ScrollArea::vertical().show(ui, |ui| {
        for group in groups {
            let rows: Vec<_> = group.rows.into_iter().filter(|row| row.visible).collect();
            if rows.is_empty() {
                continue;
            }
            ui.separator();
            ui.strong(i18n::tr(group.name));
            egui::Grid::new(("inspector", &uid, group.name))
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for row in rows {
                        ui.label(i18n::tr(row.caption));
                        let Some(value) = values.get(row.name).and_then(Option::as_ref) else {
                            ui.label("Unavailable");
                            ui.end_row();
                            continue;
                        };
                        ui.horizontal(|ui| {
                            if !row.enabled || !editable.contains(row.name) {
                                ui.label(value);
                                if row.enabled && !editable.contains(row.name) {
                                    ui.label("(runtime only)");
                                }
                            } else if row.kind == "bool" {
                                match value.as_str() {
                                    "true" | "1" | "false" | "0" => {
                                        let mut checked = value == "true" || value == "1";
                                        if ui.checkbox(&mut checked, "").changed() {
                                            edit = Some((row.name, checked.to_string()));
                                        }
                                    }
                                    _ => {
                                        ui.label("Unavailable");
                                    }
                                }
                            } else if row.kind == "enum" && !row.options.is_empty() {
                                let mut selected = value.clone();
                                egui::ComboBox::from_id_salt((&uid, row.name))
                                    .selected_text(i18n::tr(&selected))
                                    .show_ui(ui, |ui| {
                                        for option in &row.options {
                                            ui.selectable_value(
                                                &mut selected,
                                                option.clone(),
                                                i18n::tr(option),
                                            );
                                        }
                                    });
                                if selected != *value {
                                    edit = Some((row.name, selected));
                                }
                            } else {
                                let mut draft = editor
                                    .drafts
                                    .remove(row.name)
                                    .unwrap_or_else(|| value.clone());
                                let response = ui.add(
                                    egui::TextEdit::singleline(&mut draft).desired_width(140.0),
                                );
                                let enter = response.lost_focus()
                                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                                if (ui.button("Apply").clicked() || enter) && draft != *value {
                                    edit = Some((row.name, draft.clone()));
                                }
                                if draft != *value {
                                    editor.drafts.insert(row.name, draft);
                                }
                            }
                        });
                        ui.end_row();
                    }
                });
        }
    });
    if let Some((name, value)) = edit {
        match canvas.try_set_prop_text_for(&uid, name.to_string(), value) {
            Ok(_) => {
                editor.drafts.remove(name);
                editor.error = None;
                return true;
            }
            Err(error) => editor.error = Some(error.to_string()),
        }
    }
    false
}

fn canvas_input(
    canvas: &mut Canvas,
    ui: &egui::Ui,
    response: &egui::Response,
    worker: Option<&Worker>,
) -> Result<(), String> {
    if response.dragged_by(egui::PointerButton::Middle) {
        let delta = response.drag_delta();
        let center = canvas.viewport().center();
        let zoom = canvas.viewport().zoom();
        canvas.set_center(
            center.x - f64::from(delta.x) / zoom,
            center.y - f64::from(delta.y) / zoom,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    let Some(pointer) = response.hover_pos() else {
        return Ok(());
    };
    let anchor = pointer - response.rect.min;
    ui.input(|input| {
        for event in &input.events {
            let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
            } = event
            else {
                continue;
            };
            let scale = match unit {
                egui::MouseWheelUnit::Point => 1.0,
                egui::MouseWheelUnit::Line => 24.0,
                egui::MouseWheelUnit::Page => response.rect.height(),
            };
            let raw_delta = *delta;
            let delta = raw_delta * scale;
            if modifiers.command || modifiers.ctrl || modifiers.mac_cmd {
                let factor = 2f64.powf(f64::from(delta.y) * 5.0 / 700.0);
                canvas.zoom_by(factor, Point::new(f64::from(anchor.x), f64::from(anchor.y)));
            } else if let Some(worker) = worker.filter(|_| modifiers.shift) {
                let amount = if raw_delta.y.abs() >= raw_delta.x.abs() {
                    raw_delta.y
                } else {
                    raw_delta.x
                };
                let amount = match unit {
                    egui::MouseWheelUnit::Point => amount,
                    egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => amount * 120.0,
                };
                let scene = canvas
                    .viewport()
                    .map_to_circuit(Point::new(f64::from(anchor.x), f64::from(anchor.y)));
                if amount != 0.0 {
                    worker.wheel(scene, f64::from(amount))?;
                }
            } else if !input.pointer.button_down(egui::PointerButton::Middle) {
                let center = canvas.viewport().center();
                let zoom = canvas.viewport().zoom();
                canvas.set_center(center.x, center.y - f64::from(delta.y) / zoom);
            }
        }
        Ok(())
    })
}

fn pointer_input(
    canvas: &Canvas,
    ui: &egui::Ui,
    response: &egui::Response,
    captured: &mut bool,
    worker: &Worker,
) -> Result<(), String> {
    let focus_canvas = !*captured
        && response.hovered()
        && ui.input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        ..
                    } if response.rect.contains(*pos)
                )
            })
        });
    if focus_canvas {
        response.request_focus();
    }
    ui.input(|input| {
        for event in &input.events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } if !*captured && response.hovered() && response.rect.contains(*pos) => {
                    let local = *pos - response.rect.min;
                    let scene = canvas
                        .viewport()
                        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
                    worker.pointer(Pointer::Press(scene))?;
                    *captured = true;
                }
                egui::Event::PointerMoved(pos) if *captured => {
                    let local = *pos - response.rect.min;
                    let scene = canvas
                        .viewport()
                        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
                    worker.pointer(Pointer::Move(scene))?;
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    ..
                } if *captured => {
                    let local = *pos - response.rect.min;
                    let scene = canvas
                        .viewport()
                        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
                    worker.pointer(Pointer::Release(scene))?;
                    *captured = false;
                }
                egui::Event::PointerGone | egui::Event::WindowFocused(false) if *captured => {
                    worker.pointer(Pointer::Cancel)?;
                    *captured = false;
                }
                _ => {}
            }
        }
        Ok(())
    })
}

fn keyboard_input(
    ui: &egui::Ui,
    response: &egui::Response,
    keyboard: &mut KeyboardInput,
    worker: &Worker,
) -> Result<(), String> {
    let has_focus = response.has_focus();
    ui.input(|input| {
        let focused = has_focus
            && !input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::WindowFocused(false)));
        if !focused {
            if keyboard.focused {
                worker.release_keys()?;
                keyboard.held.clear();
                keyboard.focused = false;
            }
            return Ok(());
        }
        keyboard.focused = true;
        for (index, event) in input.events.iter().enumerate() {
            let egui::Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                modifiers,
            } = event
            else {
                continue;
            };
            let identity = physical_key.unwrap_or(*key);
            // Keep these IDs outside Qt key codes and Unicode scalar values.
            let code = 0x0200_0000 + identity as i32;
            if *pressed {
                if *repeat
                    || modifiers.ctrl
                    || modifiers.alt
                    || modifiers.command
                    || modifiers.mac_cmd
                {
                    continue;
                }
                let Some(egui::Event::Text(text)) = input.events.get(index + 1) else {
                    continue;
                };
                let mut chars = text.chars();
                let Some(ch) = chars.next().filter(|ch| !ch.is_control()) else {
                    continue;
                };
                if chars.next().is_none() && keyboard.held.insert(identity) {
                    worker.key(SimulationKey::Press { code, ch })?;
                }
            } else if keyboard.held.remove(&identity) {
                worker.key(SimulationKey::Release { code })?;
            }
        }
        Ok(())
    })
}

impl eframe::App for Viewer {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.guard_window_close(ctx);
        self.poll_simulation(ctx);
        self.collect_simulation_log();
        if self.show_simulation_log {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let dropped_files = ctx.input(|input| input.raw.dropped_files.clone());
        match dropped_path(&dropped_files) {
            Ok(Some(path)) if self.pending_action.is_none() && self.save_as_path.is_none() => {
                self.request_open(path.to_path_buf())
            }
            Ok(Some(_)) => {}
            Ok(None) => {}
            Err(error) => self.open_error = Some(error.into()),
        }
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Experimental circuit viewer");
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
                ui.toggle_value(&mut self.show_registers, "MCU monitor");
                if ui
                    .add_enabled(
                        self.simulation.is_none()
                            && self.editor_pointer.is_none()
                            && !self.canvas.scene().drawing()
                            && self.document_modified,
                        egui::Button::new("Save"),
                    )
                    .clicked()
                {
                    self.save_error = self.save_circuit().err();
                }
                if ui
                    .add_enabled(
                        self.simulation.is_none()
                            && self.editor_pointer.is_none()
                            && !self.canvas.scene().drawing()
                            && self.source.is_some(),
                        egui::Button::new("Save As"),
                    )
                    .clicked()
                {
                    self.begin_save_as();
                }
                if self.simulation.is_none() {
                    if ui
                        .add_enabled(
                            self.pending_action.is_none()
                                && self.save_as_path.is_none()
                                && self.editor_pointer.is_none()
                                && !self.canvas.scene().drawing()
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
                if self.simulation.is_none() {
                    if ui
                        .add_enabled(
                            self.editor_pointer.is_none()
                                && !self.canvas.scene().drawing()
                                && self.source.is_some(),
                            egui::Button::new("Run"),
                        )
                        .clicked()
                    {
                        self.start_simulation(ctx);
                    }
                } else if let Some(worker) = &self.simulation {
                    if worker.is_stopping() || self.simulation_stopped {
                        ui.label("Stopping...");
                    } else {
                        if self.simulation_started {
                            let label = if self.simulation_paused {
                                "Resume"
                            } else {
                                "Pause"
                            };
                            if ui.button(label).clicked() {
                                let result = if self.simulation_paused {
                                    worker.resume()
                                } else {
                                    worker.pause()
                                };
                                if let Err(error) = result {
                                    self.simulation_error = Some(error);
                                }
                            }
                        } else {
                            ui.label("Starting...");
                        }
                        if ui.button("Stop").clicked() {
                            self.stop_simulation();
                        }
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Circuit path:");
                let path = ui.add(
                    egui::TextEdit::singleline(&mut self.path_input)
                        .desired_width(350.0)
                        .hint_text("Enter a path or drop a circuit file"),
                );
                let enter =
                    path.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ui.button("Open").clicked() || enter {
                    let path = PathBuf::from(&self.path_input);
                    self.request_open(path);
                }
            });
            if let Some(path) = self.canvas.file_path() {
                let modified = if self.document_modified { " (unsaved)" } else { "" };
                ui.label(format!("Viewing: {path}{modified}"));
            }
            if let Some(error) = &self.open_error {
                ui.label(format!("Error: {error}"));
            }
            if let Some(error) = &self.simulation_error {
                ui.label(format!("Simulation error: {error}"));
            }
            if let Some(error) = &self.save_error {
                ui.label(format!("Save error: {error}"));
            }
            if self.source.is_some() {
                ui.label("Experimental: stopping discards runtime state; running may modify external files.");
            }
            if let Some(frame) = &self.simulation_frame {
                ui.label(format!("Simulated time: {:.3} s", frame.simulated_ps as f64 / 1e12));
                let speed = frame
                    .average_speed_percent
                    .map(|value| format!("{value:.1}%"))
                    .unwrap_or_else(|| "measuring...".into());
                ui.label(format!(
                    "Average speed: {speed} | Target: {:.1}%",
                    frame.target_speed_percent
                ));
                if let Some(warning) = &frame.warning {
                    ui.label(format!("Simulation warning: {warning}"));
                }
            }
        });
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
                    match worker.request_registers() {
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
                .register_snapshot
                .as_ref()
                .map(|s| s.id.as_str())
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
                            MonitorTab::Watch => {
                                watch_table(ui, &snapshot.registers, &mut self.watched_registers)
                            }
                            MonitorTab::Ram => memory_grid(ui, &snapshot.ram, "mcu_ram"),
                            MonitorTab::Eeprom => memory_grid(ui, &snapshot.eeprom, "mcu_eeprom"),
                            MonitorTab::Flash => flash_grid(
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
                                    register_table(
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
                        ui.label("No MCU found in the running circuit.");
                    }
                    None => {
                        ui.label("Start a simulation to inspect MCU registers.");
                    }
                });
            self.show_registers = open;
        }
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
        if self.show_properties && self.simulation.is_none() {
            let mut open = self.show_properties;
            let mut changed = false;
            egui::Window::new("Properties")
                .id(egui::Id::new("component_properties"))
                .open(&mut open)
                .resizable(true)
                .default_width(260.0)
                .show(ctx, |ui| {
                    changed = properties_contents(ui, &mut self.canvas, &mut self.property_editor);
                });
            if changed {
                self.document_modified = self.canvas.is_modified();
            }
            self.show_properties = open;
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            let size = ui.available_size();
            if size.x < 1.0 || size.y < 1.0 {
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
            let active_worker = self.simulation.as_ref().filter(|worker| {
                self.simulation_started && !worker.is_stopping() && !self.simulation_stopped
            });
            if let Err(error) = canvas_input(&mut self.canvas, ui, &response, active_worker) {
                self.simulation_error = Some(error);
            }
            let editing_enabled = self.simulation.is_none()
                && self.pending_action.is_none()
                && self.save_as_path.is_none();
            let (changed, consumed) = editor_pointer_input(
                &mut self.canvas,
                ui,
                &response,
                &mut self.editor_pointer,
                editing_enabled,
            );
            if changed {
                self.document_modified = self.canvas.is_modified();
            }
            let normal_editing = editing_enabled && !consumed && !self.canvas.scene().drawing();
            select_on_click(&mut self.canvas, &response, normal_editing);
            let commands = editor_commands(
                &mut self.canvas,
                ui,
                &response,
                normal_editing && self.editor_pointer.is_none(),
                &mut self.clipboard_text,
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
            if delete_on_key(
                &mut self.canvas,
                ui,
                &response,
                normal_editing && self.editor_pointer.is_none() && !response.context_menu_opened(),
            ) {
                self.document_modified = self.canvas.is_modified();
                self.show_properties = false;
                self.property_editor = PropertyEditor::default();
            }
            if inspect_double_click(&mut self.canvas, &response, normal_editing) {
                self.show_properties = true;
            }
            if let Some(worker) = &self.simulation {
                if self.simulation_started && !worker.is_stopping() && !self.simulation_stopped {
                    if let Err(error) = pointer_input(
                        &self.canvas,
                        ui,
                        &response,
                        &mut self.pointer_captured,
                        worker,
                    ) {
                        self.simulation_error = Some(error);
                    }
                    if let Err(error) = keyboard_input(ui, &response, &mut self.keyboard, worker) {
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
            match self.draw(width, height, f64::from(dpr), Some(view)) {
                Ok(id) => {
                    ui.painter().image(
                        id,
                        rect,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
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
        self.show_save_dialogs(ctx);
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = args.next().map(PathBuf::from);
    if args.next().is_some() {
        return Err("Usage: cs-egui [circuit file]".into());
    }
    let mut canvas = Canvas::new();
    let source = path
        .as_ref()
        .map(|path| load_circuit(&mut canvas, path))
        .transpose()?;
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default().with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Circuit Simulator - experimental viewer",
        options,
        Box::new(move |cc| {
            let state = cc.wgpu_render_state.clone().ok_or_else(|| {
                io::Error::other("The experimental viewer requires the wgpu renderer")
            })?;
            let viewer =
                Viewer::new(canvas, state, path.is_some(), source).map_err(io::Error::other)?;
            Ok(Box::new(viewer))
        }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;
    use std::time::Instant;

    use cs_engine::canvas::{read_texture, readback_stride};
    use eframe::egui::mutex::RwLock;
    use eframe::egui_wgpu::Renderer;
    use vello::util::RenderContext;
    use vello::wgpu::{BufferDescriptor, BufferUsages};

    use super::*;

    fn painted_text(output: &egui::FullOutput) -> Vec<String> {
        fn collect(shape: &egui::Shape, texts: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => texts.push(text.galley.job.text.clone()),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, texts);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        for shape in &output.shapes {
            collect(&shape.shape, &mut texts);
        }
        texts
    }

    fn text_position(output: &egui::FullOutput, text: &str) -> egui::Pos2 {
        fn find(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(shape) if shape.galley.job.text == text => {
                    Some(shape.pos + shape.galley.size() * 0.5)
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text)),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|shape| find(&shape.shape, text))
            .unwrap_or_else(|| panic!("text not painted: {text}"))
    }

    #[test]
    fn register_watch_adds_updates_and_removes_entries() {
        fn frame(
            ctx: &egui::Context,
            registers: &[RegisterValue],
            watched: &mut Vec<WatchedRegister>,
            watch_tab: bool,
            events: Vec<egui::Event>,
        ) -> egui::FullOutput {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if watch_tab {
                            watch_table(ui, registers, watched);
                        } else {
                            register_table(ui, registers, "port", watched);
                        }
                    });
                },
            )
        }
        fn click(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        }

        let ctx = egui::Context::default();
        let mut registers = vec![
            RegisterValue {
                name: "PORTB".into(),
                address: 0x25,
                value: Some(0x12),
            },
            RegisterValue {
                name: "SREG".into(),
                address: 0x5F,
                value: Some(0x80),
            },
        ];
        let mut watched = Vec::new();
        frame(&ctx, &registers, &mut watched, false, vec![]);
        let output = frame(&ctx, &registers, &mut watched, false, vec![]);
        assert!(!painted_text(&output).iter().any(|text| text == "SREG"));
        let pos = text_position(&output, "Watch");
        frame(&ctx, &registers, &mut watched, false, click(pos, true));
        frame(&ctx, &registers, &mut watched, false, click(pos, false));
        assert_eq!(watched.len(), 1);
        assert_eq!(watched[0].name, "PORTB");
        assert_eq!(watched[0].address, 0x25);

        registers[0].value = Some(0xA5);
        frame(&ctx, &registers, &mut watched, true, vec![]);
        let output = frame(&ctx, &registers, &mut watched, true, vec![]);
        let text = painted_text(&output);
        assert!(text.iter().any(|text| text == "PORTB"));
        assert!(text.iter().any(|text| text == "0xA5"));
        let output = frame(&ctx, &[], &mut watched, true, vec![]);
        assert!(
            painted_text(&output)
                .iter()
                .any(|text| text == "Unavailable")
        );
        let pos = text_position(&output, "Remove");
        frame(&ctx, &[], &mut watched, true, click(pos, true));
        frame(&ctx, &[], &mut watched, true, click(pos, false));
        assert!(watched.is_empty());
        let output = frame(&ctx, &[], &mut watched, true, vec![]);
        assert!(
            painted_text(&output)
                .iter()
                .any(|text| text == "Add registers from the Registers tab.")
        );
    }

    #[test]
    fn component_properties_require_double_click_while_stopped() {
        fn frame(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            enabled: bool,
            time: f64,
            events: Vec<egui::Event>,
        ) -> (egui::Rect, bool) {
            let mut rect = egui::Rect::NOTHING;
            let mut selected = false;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 300.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (area, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        rect = area;
                        select_on_click(canvas, &response, enabled);
                        selected = inspect_double_click(canvas, &response, enabled);
                    });
                },
            );
            (rect, selected)
        }
        fn click(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        }

        let ctx = egui::Context::default();
        let mut canvas = Canvas::with_demo_divider();
        let original = canvas.to_circ1();
        let (rect, _) = frame(&ctx, &mut canvas, false, 0.0, vec![]);
        let point = canvas.viewport().map_from_circuit(Point::new(0.0, 0.0));
        let pos = rect.min + egui::vec2(point.x as f32, point.y as f32);
        frame(&ctx, &mut canvas, false, 0.10, click(pos, true));
        frame(&ctx, &mut canvas, false, 0.15, click(pos, false));
        frame(&ctx, &mut canvas, false, 0.20, click(pos, true));
        let (_, selected) = frame(&ctx, &mut canvas, false, 0.25, click(pos, false));
        assert!(!selected);
        assert!(!canvas.scene().any_selected());

        frame(&ctx, &mut canvas, true, 1.00, click(pos, true));
        let (_, selected) = frame(&ctx, &mut canvas, true, 1.05, click(pos, false));
        assert!(!selected);
        assert!(canvas.scene().any_selected());
        frame(&ctx, &mut canvas, true, 1.15, click(pos, true));
        let (_, selected) = frame(&ctx, &mut canvas, true, 1.20, click(pos, false));
        assert!(selected);
        let item = canvas
            .scene()
            .items()
            .iter()
            .find(|item| item.selected)
            .unwrap();
        assert_eq!(item.id, "Resistor-1");
        let value = item.prop_text("Resistance").unwrap();
        let mut editor = PropertyEditor::default();
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                properties_contents(ui, &mut canvas, &mut editor);
            });
        });
        let text = painted_text(&output);
        assert!(text.contains(&"Resistor-1".to_string()));
        assert!(text.contains(&i18n::tr("Resistance")));
        assert!(text.contains(&value));
        assert_eq!(canvas.to_circ1(), original);
        assert!(!canvas.is_modified());
    }

    #[test]
    fn edited_properties_reach_the_simulation_worker() {
        let mut canvas = Canvas::with_demo_divider();
        let original = canvas.to_circ1();
        canvas
            .try_set_prop_text_for("Resistor-1", "Resistance".into(), "2 kΩ".into())
            .unwrap();
        let source = simulation_source(&canvas, &original);
        let mut worker = Worker::start(source, "edited.circ1".into(), egui::Context::default())
            .expect("start worker");
        let (sender, receiver) = std::sync::mpsc::channel();
        worker
            .inspect(move |canvas| {
                let resistance = canvas
                    .scene()
                    .item_by_id("Resistor-1")
                    .unwrap()
                    .resistance();
                sender.send(resistance).unwrap();
            })
            .unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
            2_000.0
        );
        worker.stop().unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn property_window_applies_values_and_reports_invalid_input() {
        fn frame(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            editor: &mut PropertyEditor,
            events: Vec<egui::Event>,
        ) -> (egui::FullOutput, bool) {
            let mut changed = false;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 360.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        changed = properties_contents(ui, canvas, editor);
                    });
                },
            );
            (output, changed)
        }
        fn click(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        }
        let ctx = egui::Context::default();
        let mut canvas = Canvas::with_demo_divider();
        canvas.scene_mut().select_only(1);
        let original = canvas.to_circ1();
        let mut editor = PropertyEditor::default();
        frame(&ctx, &mut canvas, &mut editor, vec![]);
        editor.drafts.insert("Resistance", "not a value".into());
        let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
        let pos = text_position(&output, "Apply");
        let label = text_position(&output, &i18n::tr("Resistance"));
        assert!((pos.y - label.y).abs() < 5.0);
        frame(&ctx, &mut canvas, &mut editor, click(pos, true));
        let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(pos, false));
        assert!(!changed);
        assert!(editor.error.is_some());
        assert_eq!(canvas.to_circ1(), original);

        editor.drafts.insert("Resistance", "2 kΩ".into());
        let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
        let pos = text_position(&output, "Apply");
        frame(&ctx, &mut canvas, &mut editor, click(pos, true));
        let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(pos, false));
        assert!(changed);
        assert!(editor.error.is_none());
        assert_eq!(
            canvas
                .scene()
                .item_by_id("Resistor-1")
                .unwrap()
                .resistance(),
            2_000.0
        );
        assert!(canvas.is_modified());
    }

    #[test]
    fn stopped_canvas_selects_and_deletes_components_and_wires() {
        fn frame(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            enabled: bool,
            time: f64,
            events: Vec<egui::Event>,
        ) -> (egui::Rect, bool) {
            let mut rect = egui::Rect::NOTHING;
            let mut deleted = false;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 300.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (area, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        rect = area;
                        select_on_click(canvas, &response, enabled);
                        deleted = delete_on_key(canvas, ui, &response, enabled);
                    });
                },
            );
            (rect, deleted)
        }
        fn click(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        }
        fn delete_key() -> Vec<egui::Event> {
            [true, false]
                .into_iter()
                .map(|pressed| egui::Event::Key {
                    key: egui::Key::Delete,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .collect()
        }

        let ctx = egui::Context::default();
        let mut canvas = Canvas::empty();
        canvas.scene_mut().add_default_resistor(0.0, 0.0);
        canvas.scene_mut().add_default_resistor(80.0, 0.0);
        canvas.scene_mut().connect_pins(
            "Resistor-1-rPin",
            Point::new(16.0, 0.0),
            "Resistor-2-lPin",
            Point::new(64.0, 0.0),
        );
        canvas.mark_saved();
        let original = canvas.to_circ1();
        let (rect, _) = frame(&ctx, &mut canvas, true, 0.0, vec![]);
        let to_screen = |canvas: &Canvas, point: Point| {
            let mapped = canvas.viewport().map_from_circuit(point);
            rect.min + egui::vec2(mapped.x as f32, mapped.y as f32)
        };
        let component = to_screen(&canvas, Point::new(0.0, 0.0));
        frame(&ctx, &mut canvas, false, 0.1, click(component, true));
        frame(&ctx, &mut canvas, false, 0.2, click(component, false));
        assert!(!canvas.scene().any_selected());

        frame(&ctx, &mut canvas, true, 1.0, click(component, true));
        frame(&ctx, &mut canvas, true, 1.1, click(component, false));
        assert!(canvas.scene().item_by_id("Resistor-1").unwrap().selected);
        assert!(!canvas.is_modified());
        let (_, deleted) = frame(&ctx, &mut canvas, false, 1.2, delete_key());
        assert!(!deleted);
        assert_eq!(canvas.to_circ1(), original);
        let (_, deleted) = frame(&ctx, &mut canvas, true, 1.3, delete_key());
        assert!(deleted);
        assert!(canvas.scene().item_by_id("Resistor-1").is_none());
        assert!(canvas.scene().wires().is_empty());
        assert!(canvas.is_modified());
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);

        let wire = to_screen(&canvas, Point::new(40.0, 0.0));
        frame(&ctx, &mut canvas, true, 2.0, click(wire, true));
        frame(&ctx, &mut canvas, true, 2.1, click(wire, false));
        assert!(canvas.scene().wires()[0].selected);
        let (_, deleted) = frame(&ctx, &mut canvas, true, 2.2, delete_key());
        assert!(deleted);
        assert!(canvas.scene().wires().is_empty());
        assert_eq!(canvas.scene().items().len(), 2);
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);
        assert!(canvas.scene().wires()[0].selected);
        let (_, deleted) = frame(&ctx, &mut canvas, false, 2.3, delete_key());
        assert!(!deleted);
        assert_eq!(canvas.to_circ1(), original);
        let empty = to_screen(&canvas, Point::new(200.0, 100.0));
        frame(&ctx, &mut canvas, true, 3.0, click(empty, true));
        frame(&ctx, &mut canvas, true, 3.1, click(empty, false));
        assert!(!canvas.scene().any_selected());
        assert!(!canvas.is_modified());

        canvas.scene_mut().add_default_resistor(40.0, 60.0);
        assert!(
            canvas
                .scene_mut()
                .splice_and_start(0, Point::new(40.0, 0.0))
        );
        let branch_pin = canvas.scene().hit_pin(Point::new(24.0, 60.0)).unwrap();
        assert!(
            canvas
                .scene_mut()
                .close_wire(&branch_pin, Point::new(24.0, 60.0))
        );
        let original = canvas.to_circ1();
        let node = to_screen(&canvas, Point::new(40.0, 0.0));
        frame(&ctx, &mut canvas, true, 4.0, click(node, true));
        frame(&ctx, &mut canvas, true, 4.1, click(node, false));
        assert!(
            canvas
                .scene()
                .items()
                .iter()
                .any(|item| item.is_node() && item.selected)
        );
        let (_, deleted) = frame(&ctx, &mut canvas, true, 4.2, delete_key());
        assert!(deleted);
        assert!(canvas.scene().wires().is_empty());
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);
    }

    #[test]
    fn context_menu_and_shortcuts_edit_the_target_only_when_enabled() {
        fn frame(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            clipboard: &mut Option<String>,
            enabled: bool,
            time: f64,
            events: Vec<egui::Event>,
        ) -> (egui::FullOutput, egui::Rect, EditorCommandResult) {
            let mut rect = egui::Rect::NOTHING;
            let mut result = EditorCommandResult::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 400.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (area, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        rect = area;
                        result = editor_commands(canvas, ui, &response, enabled, clipboard);
                    });
                },
            );
            (output, rect, result)
        }
        fn click(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        }
        fn key(key: egui::Key, shift: bool) -> Vec<egui::Event> {
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers {
                    ctrl: true,
                    command: true,
                    shift,
                    ..Default::default()
                },
            }]
        }

        let ctx = egui::Context::default();
        let mut canvas = Canvas::empty();
        canvas.scene_mut().add_default_resistor(-80.0, 0.0);
        canvas.scene_mut().add_default_resistor(80.0, 0.0);
        canvas.scene_mut().select_only(0);
        canvas.mark_saved();
        let original = canvas.to_circ1();
        let mut clipboard = None;
        let (_, rect, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 0.0, vec![]);
        let mapped = canvas.viewport().map_from_circuit(Point::new(80.0, 0.0));
        let pos = rect.min + egui::vec2(mapped.x as f32, mapped.y as f32);
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            0.1,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            0.2,
            click(pos, egui::PointerButton::Secondary, false),
        );
        assert!(canvas.scene().item_by_id("Resistor-2").unwrap().selected);
        assert!(!canvas.scene().item_by_id("Resistor-1").unwrap().selected);
        let (output, _, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 0.21, vec![]);
        let rotate = text_position(&output, "Rotate 180");
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            0.3,
            click(rotate, egui::PointerButton::Primary, true),
        );
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            0.4,
            click(rotate, egui::PointerButton::Primary, false),
        );
        assert!(result.changed);
        assert_eq!(
            canvas.scene().item_by_id("Resistor-2").unwrap().rotation,
            180.0
        );
        assert_eq!(
            canvas.scene().item_by_id("Resistor-1").unwrap().rotation,
            0.0
        );
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);

        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            false,
            0.5,
            key(egui::Key::R, false),
        );
        assert!(!result.changed);
        assert_eq!(canvas.to_circ1(), original);
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            0.6,
            key(egui::Key::R, false),
        );
        assert!(result.changed);
        assert_eq!(
            canvas.scene().item_by_id("Resistor-2").unwrap().rotation,
            90.0
        );
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            0.7,
            key(egui::Key::R, true),
        );
        assert!(result.changed);
        assert_eq!(
            canvas.scene().item_by_id("Resistor-2").unwrap().rotation,
            0.0
        );
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            0.8,
            key(egui::Key::L, false),
        );
        assert_eq!(canvas.scene().item_by_id("Resistor-2").unwrap().hflip, -1);
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            0.9,
            key(egui::Key::L, true),
        );
        assert_eq!(canvas.scene().item_by_id("Resistor-2").unwrap().vflip, -1);
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            1.0,
            key(egui::Key::E, false),
        );
        assert!(result.properties);

        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            1.1,
            vec![egui::Event::Copy],
        );
        let copied = clipboard.clone().expect("copied selection");
        let paste_pos = rect.min + egui::vec2(450.0, 250.0);
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            1.2,
            vec![
                egui::Event::PointerMoved(paste_pos),
                egui::Event::Paste(copied),
            ],
        );
        assert!(result.changed);
        assert_eq!(canvas.scene().items().len(), 3);
        canvas.undo();
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            1.3,
            vec![egui::Event::Cut],
        );
        assert!(result.removed);
        assert_eq!(canvas.scene().items().len(), 1);
        let copied = clipboard.clone().unwrap();
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            false,
            1.4,
            vec![egui::Event::Paste(copied.clone())],
        );
        assert!(!result.changed);
        assert_eq!(canvas.scene().items().len(), 1);
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            1.5,
            vec![egui::Event::Paste("unrelated clipboard".into())],
        );
        assert!(!result.changed);
        assert!(result.error.is_some());
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            1.6,
            vec![egui::Event::Paste(copied)],
        );
        assert!(result.changed);
        assert_eq!(canvas.scene().items().len(), 2);
        canvas.undo();
        canvas.undo();
        assert_eq!(canvas.scene().items().len(), 2);

        let start = canvas.scene().pin_scene("Resistor-1-rPin").unwrap();
        let end = canvas.scene().pin_scene("Resistor-2-lPin").unwrap();
        canvas
            .scene_mut()
            .connect_pins("Resistor-1-rPin", start, "Resistor-2-lPin", end);
        let mapped = canvas.viewport().map_from_circuit(Point::zero());
        let wire = rect.min + egui::vec2(mapped.x as f32, mapped.y as f32);
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            2.0,
            click(wire, egui::PointerButton::Secondary, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            2.1,
            click(wire, egui::PointerButton::Secondary, false),
        );
        assert!(canvas.scene().wires()[0].selected);
        assert!(!canvas.scene().items().iter().any(|item| item.selected));
        let before = canvas.to_circ1();
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            false,
            2.2,
            vec![egui::Event::Cut],
        );
        assert!(!result.changed);
        assert_eq!(canvas.to_circ1(), before);
        frame(&ctx, &mut canvas, &mut clipboard, true, 2.3, vec![]);
        let empty = rect.min + egui::vec2(80.0, 60.0);
        let expected = canvas.viewport().map_to_circuit(Point::new(80.0, 60.0));
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            2.4,
            click(empty, egui::PointerButton::Secondary, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            2.5,
            click(empty, egui::PointerButton::Secondary, false),
        );
        assert!(!canvas.scene().any_selected());
        let (output, _, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 2.6, vec![]);
        text_position(&output, "Undo");
        text_position(&output, "Redo");
        let paste = text_position(&output, "Paste");
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            2.7,
            click(paste, egui::PointerButton::Primary, true),
        );
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            2.8,
            click(paste, egui::PointerButton::Primary, false),
        );
        assert!(result.changed);
        assert_eq!(canvas.scene().items().len(), 3);
        let pasted = canvas
            .scene()
            .items()
            .iter()
            .find(|item| item.selected)
            .unwrap();
        assert!((pasted.x - expected.x).abs() <= 4.0);
        assert!((pasted.y - expected.y).abs() <= 4.0);
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            2.9,
            key(egui::Key::Z, false),
        );
        assert!(result.changed);
        assert_eq!(canvas.to_circ1(), before);
        assert!(!canvas.scene().any_selected());
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            false,
            3.0,
            key(egui::Key::Y, false),
        );
        assert!(!result.changed);
        assert_eq!(canvas.to_circ1(), before);
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.1,
            key(egui::Key::Y, false),
        );
        assert!(result.changed);
        assert_eq!(canvas.scene().items().len(), 3);
    }

    #[test]
    fn stopped_canvas_draws_and_cancels_wires() {
        fn frame(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            pointer: &mut Option<EditorPointer>,
            enabled: bool,
            time: f64,
            events: Vec<egui::Event>,
        ) -> egui::Rect {
            frame_with_modifiers(
                ctx,
                canvas,
                pointer,
                enabled,
                time,
                events,
                egui::Modifiers::NONE,
            )
        }
        fn frame_with_modifiers(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            pointer: &mut Option<EditorPointer>,
            enabled: bool,
            time: f64,
            events: Vec<egui::Event>,
            modifiers: egui::Modifiers,
        ) -> egui::Rect {
            let mut rect = egui::Rect::NOTHING;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 400.0),
                    )),
                    time: Some(time),
                    events,
                    modifiers,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (area, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        rect = area;
                        let (_, consumed) =
                            editor_pointer_input(canvas, ui, &response, pointer, enabled);
                        let normal = enabled && !consumed && !canvas.scene().drawing();
                        select_on_click(canvas, &response, normal);
                    });
                },
            );
            rect
        }
        fn click(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        }
        let ctx = egui::Context::default();
        let mut canvas = Canvas::empty();
        canvas.scene_mut().add_default_resistor(0.0, 0.0);
        canvas.scene_mut().add_default_resistor(80.0, 0.0);
        canvas.scene_mut().add_default_resistor(40.0, 80.0);
        canvas.scene_mut().add_default_resistor(240.0, 80.0);
        canvas.scene_mut().add_node(150.0, 80.0);
        canvas.mark_saved();
        let original = canvas.to_circ1();
        let mut pointer = None;
        let rect = frame(&ctx, &mut canvas, &mut pointer, true, 0.0, vec![]);
        let to_screen = |canvas: &Canvas, point: Point| {
            let item = canvas.viewport().map_from_circuit(point);
            rect.min + egui::vec2(item.x as f32, item.y as f32)
        };
        let start = to_screen(&canvas, Point::new(16.0, 0.0));
        let end = to_screen(&canvas, Point::new(64.0, 0.0));
        let corner = to_screen(&canvas, Point::new(40.0, 24.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            false,
            0.1,
            click(start, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            false,
            0.2,
            click(start, false),
        );
        assert!(!canvas.scene().drawing());
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.3,
            click(start, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.4,
            click(start, false),
        );
        assert!(canvas.scene().drawing());
        assert!(!canvas.can_undo());
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.41,
            vec![egui::Event::PointerMoved(corner)],
        );
        let orthogonal = canvas.scene().wires()[0].points.clone();
        frame_with_modifiers(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.42,
            vec![],
            egui::Modifiers {
                shift: true,
                ..egui::Modifiers::NONE
            },
        );
        assert!(
            canvas.scene().wires()[0]
                .points
                .windows(2)
                .any(|p| p[0].x != p[1].x && p[0].y != p[1].y)
        );
        frame(&ctx, &mut canvas, &mut pointer, true, 0.43, vec![]);
        assert_eq!(canvas.scene().wires()[0].points, orthogonal);
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.5,
            click(corner, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.6,
            click(corner, false),
        );
        frame(&ctx, &mut canvas, &mut pointer, true, 0.7, click(end, true));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.8,
            click(end, false),
        );
        assert!(!canvas.scene().drawing());
        let wire = &canvas.scene().wires()[0];
        assert_eq!(wire.start_pin, "Resistor-1-rPin");
        assert_eq!(wire.end_pin.as_deref(), Some("Resistor-2-lPin"));
        assert!(wire.points.iter().any(|point| point.y == 24.0));
        let connected = canvas.to_circ1();
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);
        canvas.redo();
        assert_eq!(canvas.to_circ1(), connected);

        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.0,
            click(start, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.1,
            click(start, false),
        );
        assert!(canvas.scene().drawing());
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.15,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(!canvas.scene().drawing());
        assert_eq!(canvas.to_circ1(), connected);
        let branch = to_screen(&canvas, Point::new(24.0, 80.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.2,
            click(branch, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.3,
            click(branch, false),
        );
        assert!(canvas.scene().drawing());
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.4,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(!canvas.scene().drawing());
        assert_eq!(canvas.to_circ1(), connected);

        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.5,
            click(branch, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.6,
            click(branch, false),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.7,
            vec![egui::Event::WindowFocused(false)],
        );
        assert!(!canvas.scene().drawing());
        assert_eq!(canvas.to_circ1(), connected);

        let segment = canvas.scene().wires()[0]
            .points
            .windows(2)
            .max_by(|a, b| a[0].distance(a[1]).total_cmp(&b[0].distance(b[1])))
            .unwrap();
        let midpoint = Point::new(
            (segment[0].x + segment[1].x) / 2.0,
            (segment[0].y + segment[1].y) / 2.0,
        );
        assert!(matches!(
            canvas.scene().hit_top(midpoint),
            Some(HitTarget::Wire { .. })
        ));
        let wire = to_screen(&canvas, midpoint);
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            2.0,
            click(branch, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            2.1,
            click(branch, false),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            2.2,
            click(wire, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            2.3,
            click(wire, false),
        );
        assert!(!canvas.scene().drawing());
        assert_eq!(canvas.scene().wires().len(), 3);
        assert_eq!(
            canvas
                .scene()
                .items()
                .iter()
                .filter(|item| item.is_node())
                .count(),
            2
        );
        let branched = canvas.to_circ1();
        let mut reloaded = Canvas::empty();
        reloaded.load_circ1(&branched, None).unwrap();
        assert_eq!(reloaded.to_circ1(), branched);
        canvas.undo();
        assert_eq!(canvas.to_circ1(), connected);
        canvas.redo();
        assert_eq!(canvas.to_circ1(), branched);

        let junction = to_screen(&canvas, midpoint);
        let free = to_screen(&canvas, Point::new(224.0, 80.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            3.0,
            click(junction, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            3.1,
            click(junction, false),
        );
        assert!(canvas.scene().drawing());
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            3.2,
            click(junction, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            3.3,
            click(junction, false),
        );
        assert!(canvas.scene().drawing());
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            3.4,
            click(free, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            3.5,
            click(free, false),
        );
        assert!(!canvas.scene().drawing());
        assert!(canvas.scene().pin_connected("Resistor-4-lPin"));
        canvas.undo();
        assert_eq!(canvas.to_circ1(), branched);

        let shift = egui::Modifiers {
            shift: true,
            ..egui::Modifiers::NONE
        };
        for (time, pressed) in [(5.0, true), (5.1, false)] {
            frame_with_modifiers(
                &ctx,
                &mut canvas,
                &mut pointer,
                true,
                time,
                vec![
                    egui::Event::PointerMoved(junction),
                    egui::Event::PointerButton {
                        pos: junction,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: shift,
                    },
                ],
                shift,
            );
        }
        assert!(!canvas.scene().drawing());
        assert!(
            canvas
                .scene()
                .items()
                .iter()
                .any(|item| item.is_node() && item.selected)
        );
        assert!(canvas.delete_selected().history);
        canvas.undo();
        assert_eq!(canvas.to_circ1(), branched);
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            4.0,
            click(free, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            4.1,
            click(free, false),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            4.2,
            click(junction, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            4.3,
            click(junction, false),
        );
        assert!(!canvas.scene().drawing());
        assert!(canvas.scene().pin_connected("Resistor-4-lPin"));
        canvas.undo();
        assert_eq!(canvas.to_circ1(), branched);
    }

    #[test]
    fn region_selection_moves_and_deletes_a_group_without_editing_during_selection() {
        fn frame(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            pointer: &mut Option<EditorPointer>,
            enabled: bool,
            events: Vec<egui::Event>,
        ) -> egui::Rect {
            let mut rect = egui::Rect::NOTHING;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (area, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        rect = area;
                        let (changed, consumed) =
                            editor_pointer_input(canvas, ui, &response, pointer, enabled);
                        assert!(!changed || !canvas.banding());
                        let normal = enabled && !consumed && !canvas.scene().drawing();
                        select_on_click(canvas, &response, normal);
                        delete_on_key(canvas, ui, &response, normal && pointer.is_none());
                    });
                },
            );
            rect
        }
        fn button(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        }
        let ctx = egui::Context::default();
        let mut canvas = Canvas::empty();
        canvas.scene_mut().add_default_resistor(0.0, 0.0);
        canvas.scene_mut().add_default_resistor(80.0, 0.0);
        canvas.scene_mut().add_default_resistor(180.0, 80.0);
        canvas.scene_mut().connect_pins(
            "Resistor-1-rPin",
            Point::new(16.0, 0.0),
            "Resistor-2-lPin",
            Point::new(64.0, 0.0),
        );
        canvas.mark_saved();
        let original = canvas.to_circ1();
        let mut pointer = None;
        let rect = frame(&ctx, &mut canvas, &mut pointer, true, vec![]);
        let viewport = canvas.viewport().clone();
        let screen = |point: Point| {
            let item = viewport.map_from_circuit(point);
            rect.min + egui::vec2(item.x as f32, item.y as f32)
        };
        let start = screen(Point::new(110.0, 30.0));
        let end = screen(Point::new(-30.0, -30.0));
        frame(&ctx, &mut canvas, &mut pointer, false, button(start, true));
        frame(&ctx, &mut canvas, &mut pointer, false, button(end, false));
        assert!(!canvas.scene().any_selected());
        frame(&ctx, &mut canvas, &mut pointer, true, button(start, true));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            vec![egui::Event::PointerMoved(end)],
        );
        assert!(canvas.banding());
        assert!(canvas.band_item_rect().w > 0.0);
        assert_eq!(canvas.scene().selected_count(), 3);
        assert!(!canvas.can_undo());
        frame(&ctx, &mut canvas, &mut pointer, true, button(end, false));
        assert!(!canvas.banding());
        assert_eq!(canvas.scene().selected_count(), 3);
        assert!(!canvas.is_modified());
        for point in [Point::zero(), Point::new(40.0, 0.0)] {
            let from = screen(point);
            let to = from + egui::vec2(24.0, 16.0);
            frame(&ctx, &mut canvas, &mut pointer, true, button(from, true));
            frame(
                &ctx,
                &mut canvas,
                &mut pointer,
                true,
                vec![egui::Event::PointerMoved(to)],
            );
            frame(&ctx, &mut canvas, &mut pointer, true, button(to, false));
            assert_eq!(canvas.scene().item_by_id("Resistor-1").unwrap().x, 24.0);
            assert_eq!(canvas.scene().item_by_id("Resistor-2").unwrap().x, 104.0);
            assert_eq!(canvas.scene().item_by_id("Resistor-3").unwrap().x, 180.0);
            let wire = &canvas.scene().wires()[0];
            assert_eq!(
                wire.points[0],
                canvas.scene().pin_scene(&wire.start_pin).unwrap()
            );
            assert_eq!(
                *wire.points.last().unwrap(),
                canvas
                    .scene()
                    .pin_scene(wire.end_pin.as_ref().unwrap())
                    .unwrap()
            );
            canvas.undo();
            assert_eq!(canvas.to_circ1(), original);
            canvas.redo();
            assert_eq!(canvas.scene().item_by_id("Resistor-1").unwrap().x, 24.0);
            canvas.undo();
        }
        let deletion = || {
            vec![egui::Event::Key {
                key: egui::Key::Delete,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        frame(&ctx, &mut canvas, &mut pointer, false, deletion());
        assert_eq!(canvas.scene().items().len(), 3);
        frame(&ctx, &mut canvas, &mut pointer, true, deletion());
        assert_eq!(canvas.scene().items().len(), 1);
        assert!(canvas.scene().item_by_id("Resistor-3").is_some());
        assert!(canvas.scene().wires().is_empty());
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);
        frame(&ctx, &mut canvas, &mut pointer, true, button(start, true));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            vec![egui::Event::PointerMoved(end)],
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            vec![egui::Event::WindowFocused(false)],
        );
        assert!(pointer.is_none());
        assert!(!canvas.banding());
        assert!(!canvas.is_modified());
    }

    #[test]
    fn stopped_canvas_drag_moves_connected_parts_and_releases_controls() {
        fn frame(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            pointer: &mut Option<EditorPointer>,
            enabled: bool,
            time: f64,
            events: Vec<egui::Event>,
        ) -> (egui::Rect, egui::CursorIcon) {
            let mut rect = egui::Rect::NOTHING;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 400.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (area, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        rect = area;
                        editor_pointer_input(canvas, ui, &response, pointer, enabled);
                        select_on_click(canvas, &response, enabled);
                    });
                },
            );
            (rect, output.platform_output.cursor_icon)
        }
        fn button(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        }
        let ctx = egui::Context::default();
        let mut canvas = Canvas::empty();
        canvas.scene_mut().add_default_resistor(0.0, 0.0);
        canvas.scene_mut().add_default_resistor(80.0, 0.0);
        canvas.scene_mut().connect_pins(
            "Resistor-1-rPin",
            Point::new(16.0, 0.0),
            "Resistor-2-lPin",
            Point::new(64.0, 0.0),
        );
        canvas.scene_mut().add_push(0.0, 80.0);
        canvas.scene_mut().add_ky023(80.0, 80.0);
        canvas.mark_saved();
        let original = canvas.to_circ1();
        let mut pointer = None;
        let (rect, _) = frame(&ctx, &mut canvas, &mut pointer, true, 0.0, vec![]);
        let to_screen = |canvas: &Canvas, point: Point| {
            let item = canvas.viewport().map_from_circuit(point);
            rect.min + egui::vec2(item.x as f32, item.y as f32)
        };
        let start = to_screen(&canvas, Point::new(0.0, 0.0));
        let end = to_screen(&canvas, Point::new(24.0, 16.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.1,
            button(start, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.2,
            vec![egui::Event::PointerMoved(end)],
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.3,
            button(end, false),
        );
        let resistor = canvas.scene().item_by_id("Resistor-1").unwrap();
        assert_eq!((resistor.x, resistor.y), (24.0, 16.0));
        let wire = &canvas.scene().wires()[0];
        assert_eq!(
            wire.points[0],
            canvas.scene().pin_scene("Resistor-1-rPin").unwrap()
        );
        assert_eq!(
            *wire.points.last().unwrap(),
            canvas.scene().pin_scene("Resistor-2-lPin").unwrap()
        );
        assert!(canvas.can_undo());
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);

        let wire_start = to_screen(&canvas, Point::new(40.0, 0.0));
        let wire_end = to_screen(&canvas, Point::new(40.0, 16.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.4,
            button(wire_start, true),
        );
        let (_, cursor) = frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.5,
            vec![egui::Event::PointerMoved(wire_end)],
        );
        assert_eq!(cursor, egui::CursorIcon::ResizeVertical);
        let (_, cursor) = frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.6,
            button(wire_end, false),
        );
        assert_eq!(cursor, egui::CursorIcon::Grab);
        let wire = &canvas.scene().wires()[0];
        assert!(wire.selected);
        assert_eq!(wire.start_pin, "Resistor-1-rPin");
        assert_eq!(wire.end_pin.as_deref(), Some("Resistor-2-lPin"));
        assert_eq!(wire.points[0], Point::new(16.0, 0.0));
        assert_eq!(*wire.points.last().unwrap(), Point::new(64.0, 0.0));
        assert!(wire.points.iter().any(|point| point.y == 16.0));
        let bent = canvas.to_circ1();
        let vertical_start = to_screen(&canvas, Point::new(16.0, 8.0));
        let vertical_end = to_screen(&canvas, Point::new(24.0, 8.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.61,
            button(vertical_start, true),
        );
        let (_, cursor) = frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.62,
            vec![egui::Event::PointerMoved(vertical_end)],
        );
        assert_eq!(cursor, egui::CursorIcon::ResizeHorizontal);
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.63,
            button(vertical_end, false),
        );
        canvas.undo();
        assert_eq!(canvas.to_circ1(), bent);
        let corner = to_screen(&canvas, Point::new(16.0, 16.0));
        let corner_end = to_screen(&canvas, Point::new(24.0, 24.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.7,
            button(corner, true),
        );
        let (_, cursor) = frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.8,
            vec![egui::Event::PointerMoved(corner_end)],
        );
        assert_eq!(cursor, egui::CursorIcon::Move);
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            0.9,
            button(corner_end, false),
        );
        let moved_corner = canvas.to_circ1();
        assert_ne!(moved_corner, bent);
        let wire = &canvas.scene().wires()[0];
        assert_eq!(wire.start_pin, "Resistor-1-rPin");
        assert_eq!(wire.end_pin.as_deref(), Some("Resistor-2-lPin"));
        assert_eq!(wire.points[0], Point::new(16.0, 0.0));
        assert_eq!(*wire.points.last().unwrap(), Point::new(64.0, 0.0));
        assert!(
            wire.points
                .windows(2)
                .all(|p| p[0].x == p[1].x || p[0].y == p[1].y)
        );
        canvas.undo();
        assert_eq!(canvas.to_circ1(), bent);
        canvas.redo();
        assert_eq!(canvas.to_circ1(), moved_corner);
        canvas.undo();
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);

        let push = to_screen(&canvas, Point::new(0.0, 80.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.0,
            button(push, true),
        );
        let Part::Push(push_part) = &canvas.scene().item_by_id("Push-1").unwrap().kind else {
            panic!("expected pushbutton");
        };
        assert!(push_part.pressed);
        let end = to_screen(&canvas, Point::new(24.0, 80.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.1,
            vec![egui::Event::PointerMoved(end)],
        );
        let push_part = canvas.scene().item_by_id("Push-1").unwrap();
        assert_eq!(push_part.x, 24.0);
        let Part::Push(push_part) = &push_part.kind else {
            panic!("expected pushbutton");
        };
        assert!(!push_part.pressed);
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.2,
            button(end, false),
        );
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);

        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.4,
            button(push, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            1.5,
            button(push, false),
        );
        let Part::Push(push_part) = &canvas.scene().item_by_id("Push-1").unwrap().kind else {
            panic!("expected pushbutton");
        };
        assert!(!push_part.pressed);
        assert_eq!(canvas.to_circ1(), original);

        let joystick = to_screen(&canvas, Point::new(80.0, 80.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            2.0,
            button(joystick, true),
        );
        assert!(matches!(
            pointer.as_ref().unwrap().target,
            EditorTarget::Component { interacting: true }
        ));
        let end = to_screen(&canvas, Point::new(104.0, 80.0));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            2.1,
            vec![egui::Event::PointerMoved(end)],
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            2.2,
            vec![egui::Event::WindowFocused(false)],
        );
        assert!(pointer.is_none());
        let joystick_part = canvas.scene().item_by_id("KY023-1").unwrap();
        assert_eq!(joystick_part.x, 104.0);
        let Part::KY023(joystick_part) = &joystick_part.kind else {
            panic!("expected joystick");
        };
        assert_eq!((joystick_part.stick_x, joystick_part.stick_y), (0.0, 0.0));
        assert!(!joystick_part.btn_down);
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);

        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            false,
            3.0,
            button(start, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            false,
            3.1,
            vec![egui::Event::PointerMoved(end)],
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            false,
            3.2,
            button(end, false),
        );
        assert_eq!(canvas.to_circ1(), original);
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            false,
            4.0,
            button(wire_start, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            false,
            4.1,
            vec![egui::Event::PointerMoved(wire_end)],
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            false,
            4.2,
            button(wire_end, false),
        );
        assert_eq!(canvas.to_circ1(), original);
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            5.0,
            button(wire_start, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            5.1,
            vec![egui::Event::PointerMoved(wire_end)],
        );
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            5.2,
            vec![egui::Event::WindowFocused(false)],
        );
        assert!(pointer.is_none());
        assert_ne!(canvas.to_circ1(), original);
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);
    }

    #[test]
    fn simulation_eeprom_is_saved_for_enabled_mcus_and_reloaded() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("components")
            .join("AVR")
            .join("AVR")
            .join("register_test.sim1");
        let original = r#"<circuit version="1.0.0">
<item itemtype="Mcu" CircId="mega328-1" saveEepr="true" />
<item itemtype="Mcu" CircId="mega328-2" saveEepr="false" eeprom="4,5," />
<item itemtype="Mcu" CircId="mega328-3" saveEepr="true" eeprom="9,8," />
</circuit>"#;
        let mut canvas = Canvas::new();
        canvas
            .load_circ1(original, Some(path.to_string_lossy().into_owned()))
            .unwrap();
        let mut worker = Worker::start(
            original.into(),
            path.to_string_lossy().into_owned(),
            egui::Context::default(),
        )
        .unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        worker
            .inspect(move |canvas| {
                let circuit = canvas.running_circuit_mut().expect("running circuit");
                let mut written = 0;
                for (id, mcu) in circuit.mcus_mut() {
                    let bytes: &[u8] = match id {
                        "mega328-1" => &[0, 0, 0, 65],
                        "mega328-2" => &[33, 44],
                        "mega328-3" => &[25, 255, 42],
                        _ => panic!("unexpected MCU: {id}"),
                    };
                    for (address, value) in bytes.iter().copied().enumerate() {
                        mcu.device.set_eeprom(address, value);
                    }
                    written += 1;
                }
                assert_eq!(written, 3);
                sender.send(()).unwrap();
            })
            .unwrap();
        receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        worker.stop().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let images = loop {
            if let Some(event) = worker.next_event() {
                match event {
                    SimulationEvent::Eeprom(images) => break images,
                    SimulationEvent::Failed(error) => panic!("{error}"),
                    _ => {}
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for EEPROM");
            thread::sleep(Duration::from_millis(5));
        };
        worker.join().unwrap();
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].0, "mega328-1");
        assert_eq!(&images[0].1[..4], &[0, 0, 0, 65]);
        assert_eq!(images[1].0, "mega328-3");
        assert_eq!(&images[1].1[..3], &[25, 255, 42]);
        let before = canvas.to_circ1();
        let mut invalid_images = images.clone();
        invalid_images.push(("missing".into(), vec![1]));
        assert!(apply_eeprom_images(&mut canvas, &invalid_images).is_err());
        assert_eq!(canvas.to_circ1(), before);
        apply_eeprom_images(&mut canvas, &images).unwrap();
        let Part::Mcu(disabled) = &canvas.scene().item_by_id("mega328-2").unwrap().kind else {
            panic!("expected MCU");
        };
        assert_eq!(&disabled.mcu.device.eeprom()[..2], &[4, 5]);
        assert!(canvas.is_modified());
        let next_source = simulation_source(&canvas, original);
        assert!(
            next_source.contains("eeprom=\"0,0,0,65,\""),
            "{next_source}"
        );

        let directory = env::temp_dir().join(format!(
            "cs-egui-eeprom-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let saved_path = directory.join("circuit.sim1");
        fs::write(&saved_path, original).unwrap();
        let mut source = original.to_string();
        save_circuit(&mut canvas, &mut source, &saved_path).unwrap();
        let saved = fs::read_to_string(&saved_path).unwrap();
        let mut reloaded = Canvas::new();
        reloaded
            .load_circ1(&saved, Some(path.to_string_lossy().into_owned()))
            .unwrap();
        let item = reloaded.scene().item_by_id("mega328-1").unwrap();
        let Part::Mcu(mcu) = &item.kind else {
            panic!("expected MCU");
        };
        assert_eq!(&mcu.mcu.device.eeprom()[..4], &[0, 0, 0, 65]);
        let item = reloaded.scene().item_by_id("mega328-3").unwrap();
        let Part::Mcu(mcu) = &item.kind else {
            panic!("expected MCU");
        };
        assert_eq!(&mcu.mcu.device.eeprom()[..3], &[25, 255, 42]);
        assert!(
            saved
                .lines()
                .find(|line| line.contains("mega328-3"))
                .unwrap()
                .contains("eeprom=\"25,255,42,\"")
        );
        assert!(
            saved
                .lines()
                .find(|line| line.contains("mega328-2"))
                .unwrap()
                .contains("eeprom=\"\"")
        );
        let mut restarted = Worker::start(
            saved,
            path.to_string_lossy().into_owned(),
            egui::Context::default(),
        )
        .unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        restarted
            .inspect(move |canvas| {
                let images: HashMap<_, _> = canvas
                    .running_circuit()
                    .expect("running circuit")
                    .mcus()
                    .map(|(id, mcu)| (id.to_string(), mcu.device.eeprom().to_vec()))
                    .collect();
                sender.send(images).unwrap();
            })
            .unwrap();
        let images = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(&images["mega328-1"][..4], &[0, 0, 0, 65]);
        assert_eq!(&images["mega328-3"][..3], &[25, 255, 42]);
        restarted.stop().unwrap();
        restarted.join().unwrap();
        fs::remove_file(saved_path).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn saving_edits_preserves_external_changes_and_can_create_a_copy() {
        let directory = env::temp_dir().join(format!(
            "cs-egui-save-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("original.circ1");
        let copy = directory.join("copy.circ1");
        let legacy = directory.join("legacy.sim2");
        let original = Canvas::with_demo_divider().to_circ1();
        fs::write(&path, &original).unwrap();
        fs::write(&legacy, &original).unwrap();
        let mut canvas = Canvas::new();
        let mut source = load_circuit(&mut canvas, &path).unwrap();
        canvas
            .try_set_prop_text_for("Resistor-1", "Resistance".into(), "2 kΩ".into())
            .unwrap();
        save_circuit(&mut canvas, &mut source, &path).unwrap();
        assert!(!canvas.is_modified());
        let mut reloaded = Canvas::new();
        load_circuit(&mut reloaded, &path).unwrap();
        assert_eq!(
            reloaded
                .scene()
                .item_by_id("Resistor-1")
                .unwrap()
                .resistance(),
            2_000.0
        );

        canvas
            .try_set_prop_text_for("Resistor-1", "Resistance".into(), "3 kΩ".into())
            .unwrap();
        fs::write(&path, "changed externally").unwrap();
        assert!(save_circuit(&mut canvas, &mut source, &path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "changed externally");
        assert!(canvas.is_modified());
        assert!(save_circuit(&mut canvas, &mut source, &legacy).is_err());
        assert_eq!(fs::read_to_string(&legacy).unwrap(), original);

        save_circuit_as(&mut canvas, &mut source, &path, &copy).unwrap();
        assert!(!canvas.is_modified());
        assert_eq!(canvas.file_path(), copy.to_str());
        assert!(save_circuit_as(&mut canvas, &mut source, &path, &copy).is_err());
        load_circuit(&mut reloaded, &copy).unwrap();
        assert_eq!(
            reloaded
                .scene()
                .item_by_id("Resistor-1")
                .unwrap()
                .resistance(),
            3_000.0
        );
        fs::remove_file(&path).unwrap();
        fs::remove_file(&copy).unwrap();
        fs::remove_file(&legacy).unwrap();
        fs::remove_dir(&directory).unwrap();
    }

    #[test]
    fn monitor_grids_show_memory_and_follow_flash_pc() {
        let ctx = egui::Context::default();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 180.0),
            )),
            ..Default::default()
        };
        let data: Vec<u8> = (0..17).collect();
        let output = ctx.run(input(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| memory_grid(ui, &data, "test_ram"));
        });
        let text = painted_text(&output);
        assert!(text.iter().any(|text| text == "0x0010"));
        assert!(text.iter().any(|text| text == "10"));

        let mut snapshot = RegisterSnapshot {
            id: "MCU-1".into(),
            pc: Some(80),
            status: None,
            status_bits: Vec::new(),
            word_size: 2,
            ram: Vec::new(),
            flash: vec![0; 128],
            eeprom: Vec::new(),
            registers: Vec::new(),
        };
        snapshot.flash[80] = 0xC0DE;
        let output = ctx.run(input(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                flash_grid(ui, &snapshot, true, true);
            });
        });
        let text = painted_text(&output);
        assert!(text.iter().any(|text| text == "0x00A0"), "{text:?}");
        assert!(text.iter().any(|text| text == "C0DE"), "{text:?}");
    }

    #[test]
    fn simulation_log_keeps_the_latest_entries_in_order() {
        let mut log = VecDeque::new();
        append_simulation_log(
            &mut log,
            (0..MAX_SIMULATION_LOG_ENTRIES + 2).map(|i| LogEntry {
                text: i.to_string(),
                level: logging::LogLevel::Default,
            }),
        );
        assert_eq!(log.len(), MAX_SIMULATION_LOG_ENTRIES);
        assert_eq!(log.front().unwrap().text, "2");
        assert_eq!(log.back().unwrap().text, "1001");
    }

    #[test]
    fn loading_failures_preserve_the_open_circuit() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures");
        let first = fixtures.join("divider.sim1");
        let second = fixtures.join("batch").join("and_ok.sim1");
        let invalid = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let mut canvas = Canvas::new();
        load_circuit(&mut canvas, &first).expect("load first circuit");
        let original = canvas.to_circ1();
        for path in [Path::new(""), invalid.as_path(), &invalid.join("missing")] {
            assert!(load_circuit(&mut canvas, path).is_err());
            assert_eq!(canvas.to_circ1(), original);
            assert_eq!(canvas.file_path(), first.to_str());
        }
        load_circuit(&mut canvas, &second).expect("load second circuit");
        assert_eq!(canvas.file_path(), second.to_str());
        assert_ne!(canvas.to_circ1(), original);
    }

    #[test]
    fn dropped_files_require_one_local_path() {
        let path = PathBuf::from("circuit.sim1");
        let file = egui::DroppedFile {
            path: Some(path.clone()),
            ..Default::default()
        };
        assert_eq!(dropped_path(&[]), Ok(None));
        assert_eq!(
            dropped_path(std::slice::from_ref(&file)),
            Ok(Some(path.as_path()))
        );
        assert!(dropped_path(&[file.clone(), file]).is_err());
        assert!(dropped_path(&[egui::DroppedFile::default()]).is_err());
    }

    fn input_frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        events: Vec<egui::Event>,
    ) -> egui::Rect {
        let mut canvas_rect = egui::Rect::NOTHING;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let size = ui.available_size();
                canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                canvas_rect = rect;
                canvas_input(canvas, ui, &response, None).unwrap();
            });
        });
        canvas_rect
    }

    #[test]
    fn input_pans_and_zooms_without_editing_the_circuit() {
        let mut canvas = Canvas::new();
        let circuit_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("divider.sim1");
        let circuit = fs::read_to_string(&circuit_path).expect("read circuit fixture");
        canvas
            .load_circ1(&circuit, Some(circuit_path.to_string_lossy().into_owned()))
            .expect("load circuit fixture");
        let original = canvas.to_circ1();
        let ctx = egui::Context::default();
        input_frame(&ctx, &mut canvas, vec![]);
        let pointer = egui::pos2(100.0, 80.0);
        let rect = input_frame(&ctx, &mut canvas, vec![egui::Event::PointerMoved(pointer)]);
        let anchor = Point::new(
            f64::from(pointer.x - rect.min.x),
            f64::from(pointer.y - rect.min.y),
        );
        let before = canvas.viewport().map_to_circuit(anchor);
        let initial_zoom = canvas.viewport().zoom();
        input_frame(
            &ctx,
            &mut canvas,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, 1.0),
                modifiers: egui::Modifiers::CTRL,
            }],
        );
        let zoom = canvas.viewport().zoom();
        assert!(
            (zoom - initial_zoom * 2f64.powf(120.0 / 700.0)).abs() < 1e-8,
            "initial zoom {initial_zoom}, resulting zoom {zoom}"
        );
        let after = canvas.viewport().map_to_circuit(anchor);
        assert!((before.x - after.x).abs() < 1e-8);
        assert!((before.y - after.y).abs() < 1e-8);

        let center = canvas.viewport().center();
        input_frame(
            &ctx,
            &mut canvas,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(1.0, -1.0),
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let panned = canvas.viewport().center();
        assert_eq!(panned.x, center.x);
        assert!((panned.y - (center.y + 24.0 / zoom)).abs() < 1e-8);

        input_frame(
            &ctx,
            &mut canvas,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(4.0, 7.0),
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let trackpad = canvas.viewport().center();
        assert_eq!(trackpad.x, panned.x);
        assert!((trackpad.y - (panned.y - 7.0 / zoom)).abs() < 1e-8);

        input_frame(
            &ctx,
            &mut canvas,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 5.0),
                modifiers: egui::Modifiers {
                    shift: true,
                    ..Default::default()
                },
            }],
        );
        let shift_panned = canvas.viewport().center();
        assert!((shift_panned.y - (trackpad.y - 5.0 / zoom)).abs() < 1e-8);

        input_frame(
            &ctx,
            &mut canvas,
            vec![egui::Event::PointerButton {
                pos: pointer,
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        input_frame(
            &ctx,
            &mut canvas,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(1.0, -1.0),
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(canvas.viewport().center(), shift_panned);
        input_frame(
            &ctx,
            &mut canvas,
            vec![egui::Event::PointerMoved(pointer + egui::vec2(20.0, 10.0))],
        );
        let dragged = canvas.viewport().center();
        assert!((dragged.x - (shift_panned.x - 20.0 / zoom)).abs() < 1e-8);
        assert!((dragged.y - (shift_panned.y - 10.0 / zoom)).abs() < 1e-8);

        for _ in 0..3 {
            input_frame(
                &ctx,
                &mut canvas,
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(1.0, -1.0),
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            assert_eq!(canvas.viewport().center(), dragged);
        }

        input_frame(
            &ctx,
            &mut canvas,
            vec![
                egui::Event::PointerButton {
                    pos: pointer + egui::vec2(20.0, 10.0),
                    button: egui::PointerButton::Middle,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerMoved(egui::pos2(1.0, 1.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, 1.0),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(canvas.viewport().center(), dragged);
        input_frame(
            &ctx,
            &mut canvas,
            vec![
                egui::Event::PointerMoved(pointer),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(-1.0, 0.0),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(canvas.viewport().center(), dragged);
        assert_eq!(canvas.to_circ1(), original);
    }

    #[test]
    fn primary_pointer_is_captured_released_and_cancelled() {
        let ctx = egui::Context::default();
        let mut canvas = Canvas::new();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("divider.sim1");
        let mut worker = Worker::start(
            fs::read_to_string(&path).unwrap(),
            path.to_str().unwrap().into(),
            ctx.clone(),
        )
        .unwrap();
        let mut captured = false;
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 240.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    pointer_input(&canvas, ui, &response, &mut captured, &worker).unwrap();
                });
            });
            captured
        };
        let inside = egui::pos2(100.0, 80.0);
        frame(vec![egui::Event::PointerMoved(inside)]);
        assert!(frame(vec![egui::Event::PointerButton {
            pos: inside,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]));
        let outside = egui::pos2(400.0, 300.0);
        assert!(!frame(vec![
            egui::Event::PointerMoved(outside),
            egui::Event::PointerButton {
                pos: outside,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]));
        frame(vec![egui::Event::PointerMoved(inside)]);
        assert!(frame(vec![egui::Event::PointerButton {
            pos: inside,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]));
        assert!(!frame(vec![egui::Event::WindowFocused(false)]));
        worker.stop().unwrap();
    }

    #[test]
    fn primary_pointer_drag_reaches_simulated_joystick() {
        use std::sync::mpsc;

        use cs_engine::components::Part;

        let source = r#"<circuit version="1.0.0">
<item itemtype="KY023" CircId="Joy-1" Pos="0,0" />
</circuit>"#;
        let ctx = egui::Context::default();
        let mut canvas = Canvas::new();
        canvas
            .load_circ1(source, Some("joystick.sim1".into()))
            .unwrap();
        let mut worker = Worker::start(source.into(), "joystick.sim1".into(), ctx.clone()).unwrap();
        worker.pause().unwrap();
        let mut captured = false;
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 240.0),
                )),
                events,
                ..Default::default()
            };
            let mut joystick = egui::Pos2::ZERO;
            let mut zoom = 0.0;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (rect, response) =
                        ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    let p = canvas.viewport().map_from_circuit(Point::new(0.0, -8.0));
                    joystick = rect.min + egui::vec2(p.x as f32, p.y as f32);
                    zoom = canvas.viewport().zoom() as f32;
                    pointer_input(&canvas, ui, &response, &mut captured, &worker).unwrap();
                });
            });
            (joystick, zoom)
        };
        let (start, zoom) = frame(Vec::new());
        frame(vec![egui::Event::PointerMoved(start)]);
        frame(vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        let end = start + egui::vec2(13.0 * zoom, 0.0);
        frame(vec![egui::Event::PointerMoved(end)]);
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                let item = canvas.scene().item_by_id("Joy-1").unwrap();
                let Part::KY023(joy) = &item.kind else {
                    panic!("expected joystick");
                };
                sender.send(joy.stick_x).unwrap();
            })
            .unwrap();
        let x = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!((x - 25.0).abs() < 0.01);
        frame(vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        worker.stop().unwrap();
    }

    #[test]
    fn component_keys_follow_canvas_focus_and_keyboard_text() {
        use std::sync::mpsc;

        use cs_engine::components::Part;

        let source = r#"<circuit version="1.0.0">
<item itemtype="Push" CircId="Push-1" Pos="0,0" Key="f" />
<item itemtype="Switch" CircId="Switch-1" Pos="80,0" Key="s" Checked="false" />
<item itemtype="KeyPad" CircId="Pad-1" Pos="160,0" />
</circuit>"#;
        let ctx = egui::Context::default();
        let mut canvas = Canvas::new();
        canvas.load_circ1(source, Some("keys.sim1".into())).unwrap();
        let mut worker = Worker::start(source.into(), "keys.sim1".into(), ctx.clone()).unwrap();
        worker.pause().unwrap();
        let inspect = |worker: &Worker| {
            let (sender, receiver) = mpsc::channel();
            worker
                .inspect(move |canvas| {
                    let push = canvas.scene().item_by_id("Push-1").unwrap().pressed();
                    let switch = canvas.scene().item_by_id("Switch-1").unwrap().closed();
                    let pad = canvas.scene().item_by_id("Pad-1").unwrap();
                    let Part::KeyPad(pad) = &pad.kind else {
                        panic!("expected keypad");
                    };
                    sender.send((push, switch, pad.pressed)).unwrap();
                })
                .unwrap();
            receiver.recv_timeout(Duration::from_secs(10)).unwrap()
        };
        let mut keyboard = KeyboardInput::default();
        let mut captured = false;
        let mut text = String::new();
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 240.0),
                )),
                events,
                ..Default::default()
            };
            let mut field = egui::Pos2::ZERO;
            let mut canvas_pos = egui::Pos2::ZERO;
            let _ = ctx.run(input, |ctx| {
                egui::TopBottomPanel::top("test-field").show(ctx, |ui| {
                    field = ui.text_edit_singleline(&mut text).rect.center();
                });
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (rect, response) =
                        ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    canvas_pos = rect.center();
                    pointer_input(&canvas, ui, &response, &mut captured, &worker).unwrap();
                    keyboard_input(ui, &response, &mut keyboard, &worker).unwrap();
                });
            });
            (field, canvas_pos, text.clone())
        };
        let click = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let key = |key, pressed, repeat, modifiers| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat,
            modifiers,
        };
        let (field, canvas_pos, _) = frame(Vec::new());
        frame(vec![egui::Event::PointerMoved(canvas_pos)]);
        frame(vec![click(canvas_pos, true)]);
        frame(vec![click(canvas_pos, false)]);
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| sender.send(canvas.to_circ1()).unwrap())
            .unwrap();
        let original = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        let ctrl = egui::Modifiers {
            ctrl: true,
            ..Default::default()
        };
        frame(vec![
            key(egui::Key::Delete, true, false, egui::Modifiers::NONE),
            key(egui::Key::Backspace, true, false, egui::Modifiers::NONE),
            key(egui::Key::X, true, false, ctrl),
            egui::Event::Text("x".into()),
        ]);
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                sender
                    .send((canvas.to_circ1(), canvas.sim_running()))
                    .unwrap()
            })
            .unwrap();
        let (after, running) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(after, original);
        assert!(running);
        frame(vec![
            key(egui::Key::F, true, false, egui::Modifiers::NONE),
            egui::Event::Text("f".into()),
        ]);
        assert!(inspect(&worker).0);

        frame(vec![egui::Event::PointerMoved(field)]);
        frame(vec![click(field, true)]);
        frame(vec![click(field, false)]);
        assert!(!inspect(&worker).0);
        let (_, _, typed) = frame(vec![
            key(egui::Key::F, true, false, egui::Modifiers::NONE),
            egui::Event::Text("f".into()),
        ]);
        assert_eq!(typed, "f");
        assert!(!inspect(&worker).0);
        frame(vec![key(egui::Key::F, false, false, egui::Modifiers::NONE)]);

        frame(vec![egui::Event::PointerMoved(canvas_pos)]);
        frame(vec![click(canvas_pos, true)]);
        frame(vec![click(canvas_pos, false)]);
        let shift = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        frame(vec![
            key(egui::Key::Num3, true, false, shift),
            egui::Event::Text("#".into()),
        ]);
        assert_eq!(inspect(&worker).2, Some((3, 2)));
        frame(vec![egui::Event::Key {
            key: egui::Key::Colon,
            physical_key: Some(egui::Key::Num3),
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(inspect(&worker).2, None);

        frame(vec![
            key(egui::Key::S, true, false, egui::Modifiers::NONE),
            egui::Event::Text("s".into()),
        ]);
        assert!(inspect(&worker).1);
        frame(vec![
            key(egui::Key::S, true, true, egui::Modifiers::NONE),
            egui::Event::Text("s".into()),
        ]);
        assert!(inspect(&worker).1);
        frame(vec![key(egui::Key::S, false, false, egui::Modifiers::NONE)]);

        frame(vec![
            key(egui::Key::F, true, false, egui::Modifiers::NONE),
            egui::Event::Text("f".into()),
        ]);
        assert!(inspect(&worker).0);
        frame(vec![key(egui::Key::F, false, false, ctrl)]);
        assert!(!inspect(&worker).0);
        frame(vec![
            key(egui::Key::F, true, false, ctrl),
            egui::Event::Text("f".into()),
        ]);
        assert!(!inspect(&worker).0);
        frame(vec![key(egui::Key::F, false, false, egui::Modifiers::NONE)]);
        frame(vec![
            key(egui::Key::F, true, false, egui::Modifiers::NONE),
            egui::Event::Text("f".into()),
        ]);
        assert!(inspect(&worker).0);
        frame(vec![egui::Event::WindowFocused(false)]);
        assert!(!inspect(&worker).0);
        worker.stop().unwrap();
    }

    #[test]
    fn shift_wheel_adjusts_live_source_without_panning() {
        use std::sync::mpsc;

        let source = r#"<circuit version="1.0.0">
<item itemtype="VoltSource" CircId="Adj-1" Pos="0,0" />
<item itemtype="Resistor" CircId="R-1" Pos="80,16" Resistance="1000 Ω" />
<item itemtype="Ground" CircId="G-1" Pos="120,16" />
<item itemtype="Connector" CircId="c1" startpinid="Adj-1-outPin" endpinid="R-1-lPin" pointList="28,16,64,16" />
<item itemtype="Connector" CircId="c2" startpinid="R-1-rPin" endpinid="G-1-Gnd" pointList="96,16,120,16" />
</circuit>"#;
        let ctx = egui::Context::default();
        let mut canvas = Canvas::new();
        canvas
            .load_circ1(source, Some("source.sim1".into()))
            .unwrap();
        canvas.set_center(0.0, 0.0);
        let mut worker = Worker::start(source.into(), "source.sim1".into(), ctx.clone()).unwrap();
        worker.pause().unwrap();
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| sender.send(canvas.viewport().center()).unwrap())
            .unwrap();
        let worker_center = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 240.0),
                )),
                events,
                ..Default::default()
            };
            let mut knob = egui::Pos2::ZERO;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (rect, response) =
                        ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    let p = canvas.viewport().map_from_circuit(Point::new(0.0, -8.0));
                    knob = rect.min + egui::vec2(p.x as f32, p.y as f32);
                    canvas_input(&mut canvas, ui, &response, Some(&worker)).unwrap();
                });
            });
            (knob, canvas.viewport().center())
        };
        let (knob, center) = frame(Vec::new());
        frame(vec![egui::Event::PointerMoved(knob)]);
        let shift = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        let (_, after) = frame(vec![
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, -2.0),
                modifiers: shift,
            },
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -1.0),
                modifiers: shift,
            },
        ]);
        assert_eq!(after, center);
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                sender
                    .send((
                        canvas.scene().item_by_id("Adj-1").unwrap().source_value(),
                        canvas.pin_voltage("R-1-lPin"),
                    ))
                    .unwrap();
            })
            .unwrap();
        let (value, voltage) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!((value - 4.85).abs() < 1e-8, "source value: {value}");
        assert!(
            (voltage.unwrap() - 5.0).abs() < 0.01,
            "voltage: {voltage:?}"
        );

        frame(vec![egui::Event::PointerMoved(egui::pos2(20.0, 20.0))]);
        let (_, after_empty) = frame(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -1.0),
            modifiers: shift,
        }]);
        assert_eq!(after_empty, center);
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| sender.send(canvas.viewport().center()).unwrap())
            .unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
            worker_center
        );

        worker.resume().unwrap();
        frame(vec![egui::Event::PointerMoved(knob)]);
        frame(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(-1.0, 0.0),
            modifiers: shift,
        }]);
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                sender
                    .send((
                        canvas.scene().item_by_id("Adj-1").unwrap().source_value(),
                        canvas.pin_voltage("R-1-lPin"),
                    ))
                    .unwrap();
            })
            .unwrap();
        let (value, voltage) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!((value - 4.8).abs() < 1e-8, "source value: {value}");
        assert!((voltage.unwrap() - 4.8).abs() < 0.01);
        worker.stop().unwrap();
    }

    #[test]
    fn shared_gpu_texture_renders_and_survives_resize() {
        let mut context = RenderContext::new();
        let Some(index) = pollster::block_on(context.device(None)) else {
            eprintln!("skipping GPU test: no compatible device");
            return;
        };
        let device = context.devices[index].device.clone();
        let queue = context.devices[index].queue.clone();
        let adapter = context.devices[index].adapter().clone();
        let renderer = Renderer::new(&device, TextureFormat::Rgba8Unorm, None, 1, false);
        let state = RenderState {
            adapter,
            available_adapters: Vec::new(),
            device: device.clone(),
            queue: queue.clone(),
            target_format: TextureFormat::Rgba8Unorm,
            renderer: Arc::new(RwLock::new(renderer)),
        };
        let mut viewer = Viewer::new(Canvas::new(), state, false, None).expect("initialize Vello");
        viewer.canvas.set_show_grid(false);
        viewer.canvas.set_view_size(64.0, 64.0);
        let id = viewer.draw(64, 64, 1.0, None).expect("draw first frame");
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("cs-egui-test-readback"),
            size: u64::from(readback_stride(64)) * 64,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let image =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read test texture");
        let color = viewer.palette.canvas;
        assert_eq!(
            image.pixel(0, 0),
            Some([color.r, color.g, color.b, color.a])
        );

        let circuit_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("divider.sim1");
        viewer.open_file(&circuit_path);
        assert!(viewer.open_error.is_none());
        assert_eq!(viewer.canvas.file_path(), circuit_path.to_str());
        assert!(viewer.fit_on_first_frame);
        let opened = viewer.canvas.to_circ1();
        viewer.show_properties = true;
        viewer.open_file(&circuit_path.join("missing"));
        assert!(viewer.open_error.is_some());
        assert!(viewer.show_properties);
        assert_eq!(viewer.canvas.to_circ1(), opened);
        assert_eq!(viewer.canvas.file_path(), circuit_path.to_str());
        viewer
            .canvas
            .try_set_prop_text_for("Resistor-2", "Resistance".into(), "2 kΩ".into())
            .unwrap();
        viewer.document_modified = viewer.canvas.is_modified();
        viewer.request_open(circuit_path.join("another"));
        assert!(matches!(
            viewer.pending_action,
            Some(PendingAction::Open(_))
        ));
        assert!(viewer.canvas.is_modified());
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let output = ctx.run(input, |ctx| viewer.guard_window_close(ctx));
        assert!(matches!(viewer.pending_action, Some(PendingAction::Close)));
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::CancelClose))
        );
        viewer.pending_action = None;
        viewer.canvas.undo();
        viewer.document_modified = viewer.canvas.is_modified();
        assert!(!viewer.document_modified);
        viewer.canvas.zoom_to_fit();
        assert_eq!(viewer.draw(64, 64, 1.0, None).expect("draw circuit"), id);
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let circuit_image =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read circuit texture");
        let changed_pixels = (0..64)
            .flat_map(|y| (0..64).map(move |x| (x, y)))
            .filter(|&(x, y)| circuit_image.pixel(x, y) != image.pixel(x, y))
            .count();
        assert!(changed_pixels > 20, "circuit was not visible");

        viewer.start_simulation(&ctx);
        assert!(!viewer.show_properties);
        let live_view = View {
            width: 64,
            height: 64,
            dpr: 1.0,
            logical_width: 64.0,
            logical_height: 64.0,
            center: viewer.canvas.viewport().center(),
            zoom: viewer.canvas.viewport().zoom(),
        };
        viewer
            .simulation
            .as_ref()
            .unwrap()
            .set_view(live_view)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            viewer.poll_simulation(&ctx);
            assert!(
                viewer.simulation_error.is_none(),
                "{:?}",
                viewer.simulation_error
            );
            if viewer
                .simulation_frame
                .as_ref()
                .is_some_and(|frame| frame.view == live_view && frame.simulated_ps > 0)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for live frame"
            );
            thread::sleep(Duration::from_millis(5));
        }
        viewer.collect_simulation_log();
        assert!(
            viewer
                .simulation_log
                .iter()
                .any(|entry| entry.text.starts_with("Simulation started:"))
        );
        assert_eq!(viewer.draw(64, 64, 1.0, Some(live_view)).unwrap(), id);
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let live_image =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read live texture");
        assert!(
            (0..64).any(|y| (0..64).any(|x| live_image.pixel(x, y) != image.pixel(x, y))),
            "live circuit was not visible"
        );
        viewer.open_file(&circuit_path.join("missing"));
        assert!(viewer.open_error.is_some());
        assert!(!viewer.simulation.as_ref().unwrap().is_stopping());
        viewer.request_open(circuit_path.clone());
        assert!(viewer.simulation_frame.is_none());
        assert!(viewer.simulation.as_ref().unwrap().is_stopping());
        let deadline = Instant::now() + Duration::from_secs(10);
        while viewer.simulation.is_some() {
            viewer.poll_simulation(&ctx);
            assert!(Instant::now() < deadline, "timed out stopping worker");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(viewer.simulation_error.is_none());

        let mcu_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("components")
            .join("AVR")
            .join("AVR")
            .join("register_test.sim1");
        let source = r#"<circuit version="1.0.0">
<item itemtype="Mcu" CircId="mega328-1" saveEepr="true" />
</circuit>"#;
        viewer
            .canvas
            .load_circ1(source, Some(mcu_path.to_string_lossy().into_owned()))
            .unwrap();
        viewer.source = Some(source.into());
        viewer.document_modified = false;
        viewer.start_simulation(&ctx);
        let (sender, receiver) = std::sync::mpsc::channel();
        viewer
            .simulation
            .as_ref()
            .unwrap()
            .inspect(move |canvas| {
                canvas.poke_mcu_eeprom(0, 42);
                sender.send(()).unwrap();
            })
            .unwrap();
        receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let output = ctx.run(input, |ctx| viewer.guard_window_close(ctx));
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::CancelClose))
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while viewer.simulation.is_some() {
            viewer.poll_simulation(&ctx);
            assert!(Instant::now() < deadline, "timed out stopping worker");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            viewer.simulation_error.is_none(),
            "{:?}",
            viewer.simulation_error
        );
        assert!(viewer.document_modified);
        assert!(matches!(viewer.pending_action, Some(PendingAction::Close)));
        assert!(!viewer.allow_close);

        assert_eq!(
            viewer.draw(32, 32, 1.0, None).expect("draw resized frame"),
            id
        );
        assert!(viewer.draw(0, 32, 1.0, None).is_err());
        assert!(viewer.render_state.renderer.read().texture(&id).is_some());
        let state = viewer.render_state.clone();
        drop(viewer);
        assert!(state.renderer.read().texture(&id).is_none());
    }
}
