use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::path::{self, Path, PathBuf};
use std::time::{Duration, Instant};

use cs_engine::canvas::events::{BUTTON_LEFT, KEY_ESCAPE, MOD_SHIFT};
use cs_engine::canvas::scene::{HitTarget, Part};
use cs_engine::canvas::vello_draw::{self, color_of};
use cs_engine::canvas::{Canvas, CursorKind, Item, Palette, Point, PropRow, VelloGpu};
use cs_engine::components::ShapeKind;
use cs_engine::i18n;
use cs_engine::logging::{self, LogEntry};
use cs_engine::memdata::{self, MEMORY_ROW_BYTES};
use cs_engine::settings;
use cs_engine::subcircuit;
use cs_engine::theme::{ColorId, ColorTheme};
use eframe::egui::{self, TextureId};
use eframe::egui_wgpu::RenderState;
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use vello::wgpu::{
    DownlevelFlags, Extent3d, FilterMode, Texture, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, TextureView, TextureViewDescriptor,
};
use vello::{AaConfig, RenderParams, Scene};

mod ac_sweep;
mod app_settings;
mod circuit_settings;
mod component_library;
mod dc_sweep;
mod instruments;
mod media;
mod memory;
mod package_files;
mod package_pins;
mod peripheral_monitor;
mod simulation;
mod simulation_info;
mod status_bar;

use ac_sweep::AcSweep;
use app_settings::AppSettingsPanel;
use circuit_settings::CircuitSettings;
use component_library::ComponentLibrary;
use dc_sweep::DcSweep;
use instruments::InstrumentWindows;
use package_pins::{Footprint, PinEditor, PinGenerator};
use peripheral_monitor::{MonitorPort, PeripheralMonitors};
use simulation::{
    Event as SimulationEvent, Frame as SimulationFrame, Key as SimulationKey, Pointer,
    RegisterSnapshot, RegisterValue, View, Worker,
};
use simulation_info::SimulationInfo;
use status_bar::StatusBar;

const MAX_SIMULATION_LOG_ENTRIES: usize = 1_000;
const REGISTER_REFRESH_INTERVAL: Duration = Duration::from_millis(250);

fn window_moved_without_input(
    previous: Option<egui::Rect>,
    current: Option<egui::Rect>,
    no_input: bool,
) -> bool {
    no_input
        && previous
            .zip(current)
            .is_some_and(|(old, new)| old.min != new.min && old.size() == new.size())
}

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
    drafts: HashMap<String, String>,
    label_draft: Option<String>,
    error: Option<String>,
}

#[derive(Default)]
struct ImportDialog {
    path: PathBuf,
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
    Label,
    Wire,
    Band,
    Draft,
    ExposedSelection,
    ExposedCancel,
    BoardLayout,
}

#[derive(Clone, Copy)]
enum McuFileAction {
    LoadFirmware,
    ReloadFirmware,
    LoadEeprom,
    SaveEeprom,
}

#[derive(Clone, Copy)]
enum MemoryAction {
    Open,
    Load,
    Save,
}

#[derive(Clone, Copy)]
enum SdCardAction {
    Load,
    Eject,
}

#[derive(Clone, Copy)]
enum MediaAction {
    LoadAudio,
    LoadImage,
    SaveImage,
}

#[derive(Clone, Copy)]
enum PackageFileAction {
    Load,
    Save,
}

impl McuFileAction {
    fn title(self) -> &'static str {
        match self {
            Self::LoadFirmware => "Load Firmware",
            Self::ReloadFirmware => "Reload Firmware",
            Self::LoadEeprom => "Load EEPROM data from file",
            Self::SaveEeprom => "Save EEPROM data to file",
        }
    }
}

struct McuFileDialog {
    uid: String,
    action: McuFileAction,
    path: PathBuf,
    error: Option<String>,
}

fn main_mcu_uid(canvas: &Canvas) -> Option<&str> {
    canvas
        .active_device_id()
        .filter(|uid| {
            canvas
                .scene()
                .item_by_id(uid)
                .is_some_and(|item| matches!(item.kind, Part::Mcu(_)))
        })
        .or_else(|| {
            canvas
                .scene()
                .items()
                .iter()
                .find(|item| matches!(item.kind, Part::Mcu(_)))
                .map(|item| item.id.as_str())
        })
}

enum PendingAction {
    New,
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
    memory_grid_selectable(ui, data, id, None);
}

fn memory_grid_selectable(
    ui: &mut egui::Ui,
    data: &[u8],
    id: &str,
    mut selected: Option<&mut usize>,
) {
    if data.is_empty() {
        ui.label("Memory is not available for this device.");
        return;
    }
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
    let rows = data.len().div_ceil(MEMORY_ROW_BYTES);
    let address_width = if selected.is_some() { 76.0 } else { 60.0 };
    egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, false])
        .show_rows(ui, row_height, rows + 1, |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if row == 0 {
                        ui.add_sized([address_width, row_height], egui::Label::new(""));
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
                        if selected.is_some() {
                            ui.label("ASCII");
                        }
                    } else {
                        let memory = memdata::memory_row(data, row - 1);
                        ui.add_sized(
                            [address_width, row_height],
                            egui::Label::new(
                                egui::RichText::new(format!("0x{:04X}", memory.address))
                                    .monospace()
                                    .strong(),
                            ),
                        );
                        for (col, byte) in memory.bytes.iter().copied().enumerate() {
                            let text = byte.map(|value| format!("{value:02X}")).unwrap_or_default();
                            if let Some(selected) = selected.as_deref_mut() {
                                let address = memory.address + col;
                                let response = ui
                                    .add_enabled_ui(byte.is_some(), |ui| {
                                        ui.add_sized(
                                            [24.0, row_height],
                                            egui::Button::new(
                                                egui::RichText::new(text).monospace(),
                                            )
                                            .frame(false)
                                            .selected(*selected == address),
                                        )
                                    })
                                    .inner;
                                if response.clicked() {
                                    *selected = address;
                                }
                            } else {
                                ui.add_sized(
                                    [24.0, row_height],
                                    egui::Label::new(egui::RichText::new(text).monospace()),
                                );
                            }
                        }
                        if selected.is_some() {
                            let ascii: String = memory
                                .bytes
                                .iter()
                                .flatten()
                                .map(|byte| {
                                    if byte.is_ascii_graphic() || *byte == b' ' {
                                        *byte as char
                                    } else {
                                        '.'
                                    }
                                })
                                .collect();
                            ui.monospace(ascii);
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
    cached_canvas: Option<(View, Option<u64>)>,
    last_window_rect: Option<egui::Rect>,
    fit_on_first_frame: bool,
    open_error: Option<String>,
    source: Option<String>,
    simulation: Option<Worker>,
    simulation_info: SimulationInfo,
    simulation_frame: Option<SimulationFrame>,
    simulation_frame_revision: u64,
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
    show_circuit_settings: bool,
    circuit_settings: CircuitSettings,
    app_settings: AppSettingsPanel,
    ac_sweep: AcSweep,
    dc_sweep: DcSweep,
    instruments: InstrumentWindows,
    memory: memory::MemoryWindow,
    status_bar: StatusBar,
    canvas_cursor: Option<Point>,
    clipboard_text: Option<String>,
    editor_error: Option<String>,
    mcu_file_dialog: Option<McuFileDialog>,
    pin_generator: Option<PinGenerator>,
    pin_editor: Option<PinEditor>,
    import_dialog: Option<ImportDialog>,
    component_library: ComponentLibrary,
    peripheral_monitors: PeripheralMonitors,
    document_modified: bool,
    pending_action: Option<PendingAction>,
    allow_close: bool,
    save_error: Option<String>,
    image_export_error: Option<String>,
    register_snapshot: Option<RegisterSnapshot>,
    monitor_uid: Option<String>,
    registers_received: bool,
    register_request_pending: bool,
    last_register_request: Option<Instant>,
    register_filter: String,
    watched_registers: Vec<WatchedRegister>,
    watched_mcu_uid: Option<String>,
    monitor_tab: MonitorTab,
    monitor_byte_pc: bool,
    monitor_follow_pc: bool,
}

impl Viewer {
    fn new(
        mut canvas: Canvas,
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
        let preferences = settings::get();
        canvas.set_show_grid(preferences.draw_grid);
        canvas.set_show_component_rect(preferences.show_component_rects);
        let document_modified = canvas.is_modified();
        if let Some(path) = canvas.file_path() {
            logging::log_sim(format!("Circuit loaded: {path}"));
        }
        let mut peripheral_monitors = PeripheralMonitors::default();
        peripheral_monitors.prepare_run(&canvas);
        let mut component_library = ComponentLibrary::default();
        component_library.sync(&canvas);
        Ok(Self {
            canvas,
            palette: Palette::light(),
            gpu,
            render_state,
            scene: Scene::new(),
            target: None,
            cached_canvas: None,
            last_window_rect: None,
            fit_on_first_frame: fit,
            open_error: None,
            source,
            simulation: None,
            simulation_info: SimulationInfo::default(),
            simulation_frame: None,
            simulation_frame_revision: 0,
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
            show_circuit_settings: false,
            circuit_settings: CircuitSettings::default(),
            app_settings: AppSettingsPanel::default(),
            ac_sweep: AcSweep::default(),
            dc_sweep: DcSweep::default(),
            instruments: InstrumentWindows::default(),
            memory: memory::MemoryWindow::default(),
            status_bar: StatusBar::default(),
            canvas_cursor: None,
            clipboard_text: None,
            editor_error: None,
            mcu_file_dialog: None,
            pin_generator: None,
            pin_editor: None,
            import_dialog: None,
            component_library,
            peripheral_monitors,
            document_modified,
            pending_action: None,
            allow_close: false,
            save_error: None,
            image_export_error: None,
            register_snapshot: None,
            monitor_uid: None,
            registers_received: false,
            register_request_pending: false,
            last_register_request: None,
            register_filter: String::new(),
            watched_registers: Vec::new(),
            watched_mcu_uid: None,
            monitor_tab: MonitorTab::default(),
            monitor_byte_pc: false,
            monitor_follow_pc: false,
        })
    }

    fn open_file(&mut self, path: &Path) {
        match load_circuit(&mut self.canvas, path) {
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

    fn request_new(&mut self) {
        self.request_replacement(PendingAction::New);
    }

    fn request_open(&mut self, path: PathBuf) {
        self.request_replacement(PendingAction::Open(path));
    }

    fn request_replacement(&mut self, action: PendingAction) {
        if self.import_dialog.is_some() {
            return;
        }
        self.component_library.cancel();
        self.circuit_settings.finish(&mut self.canvas);
        self.mcu_file_dialog = None;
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

    fn choose_circuit(&mut self) {
        if let Some(path) = FileDialog::new()
            .add_filter("Circuit", &["circ1", "sim1", "sim2"])
            .pick_file()
        {
            self.request_open(path);
        }
    }

    fn file_action(&mut self, action: FileAction, ctx: &egui::Context) {
        match action {
            FileAction::New => self.request_new(),
            FileAction::Open => self.choose_circuit(),
            FileAction::Save => self.save_or_save_as(ctx),
            FileAction::SaveAs => self.begin_save_as(ctx),
        }
    }

    fn save_or_save_as(&mut self, ctx: &egui::Context) {
        if self.canvas.file_path().is_none() {
            self.begin_save_as(ctx);
        } else {
            self.save_error = self.save_circuit().err();
        }
    }

    fn choose_image_export(&mut self) {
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
                export_circuit_image(&self.canvas, &self.palette, &path).err();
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
        let current = self.canvas.file_path().map(PathBuf::from);
        let source = self.source.as_mut().ok_or("No circuit source is open")?;
        save_circuit_as(&mut self.canvas, source, current.as_deref(), path)?;
        self.document_modified = false;
        if let Err(error) = self.component_library.refresh(&mut self.canvas) {
            self.component_library.error = Some(error);
        }
        Ok(())
    }

    fn begin_save_as(&mut self, ctx: &egui::Context) {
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

    fn finish_save_as(&mut self, ctx: &egui::Context, path: Option<PathBuf>) {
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

    fn finish_pending_action(&mut self, ctx: &egui::Context) {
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

    fn guard_window_close(&mut self, ctx: &egui::Context) {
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

    fn finish_editor_pointer(&mut self) {
        if finish_editor_pointer(&mut self.canvas, &mut self.editor_pointer) {
            self.document_modified = self.canvas.is_modified();
        }
    }

    fn clear_monitor_data(&mut self) {
        self.register_snapshot = None;
        self.registers_received = false;
        self.last_register_request = None;
        self.watched_registers.clear();
        self.watched_mcu_uid = None;
        self.register_filter.clear();
    }

    fn open_mcu_monitor(&mut self, uid: Option<String>) {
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

    fn set_animations(&mut self, logic: bool, current: bool) {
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

    fn start_simulation(&mut self, ctx: &egui::Context) {
        self.instruments.clear_capture();
        self.circuit_settings.finish(&mut self.canvas);
        self.component_library.cancel();
        self.mcu_file_dialog = None;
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

    fn stop_simulation(&mut self) {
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

    fn toggle_simulation_pause(&mut self) {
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

    fn show_mcu_file_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.mcu_file_dialog.take() else {
            return;
        };
        if self.simulation.is_some() {
            return;
        }
        let mut apply = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("mcu_file")).show(ctx, |ui| {
            ui.heading(dialog.action.title());
            ui.label(&dialog.uid);
            ui.label(match dialog.action {
                McuFileAction::LoadFirmware | McuFileAction::ReloadFirmware => {
                    "Choose a firmware file."
                }
                McuFileAction::LoadEeprom => "Choose a .data, Intel HEX or binary file.",
                McuFileAction::SaveEeprom => {
                    "Choose a new .data or .bin file. Existing files are not overwritten."
                }
            });
            ui.label(dialog.path.display().to_string());
            if ui.button("Choose file...").clicked() {
                let picker = FileDialog::new().set_title(dialog.action.title());
                let selected = match dialog.action {
                    McuFileAction::LoadFirmware | McuFileAction::ReloadFirmware => picker
                        .add_filter("Firmware", &["hex", "elf", "bin"])
                        .pick_file(),
                    McuFileAction::LoadEeprom => picker
                        .add_filter("EEPROM", &["data", "hex", "bin"])
                        .pick_file(),
                    McuFileAction::SaveEeprom => {
                        picker.add_filter("EEPROM", &["data", "bin"]).save_file()
                    }
                };
                if let Some(path) = selected {
                    dialog.path = path;
                    dialog.error = None;
                }
            }
            if let Some(error) = &dialog.error {
                ui.label(format!("Error: {error}"));
            }
            ui.horizontal(|ui| {
                apply = ui.button("Apply").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if cancel {
            return;
        }
        if apply {
            match apply_mcu_file_action(&mut self.canvas, &dialog.uid, dialog.action, &dialog.path)
            {
                Ok(changed) => {
                    if changed {
                        self.document_modified = self.canvas.is_modified();
                        self.property_editor = PropertyEditor::default();
                    }
                    return;
                }
                Err(error) => dialog.error = Some(error),
            }
        }
        self.mcu_file_dialog = Some(dialog);
    }

    fn memory_action(&mut self, uid: String, action: MemoryAction) {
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

    fn sd_card_action(&mut self, uid: &str, action: SdCardAction) {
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
        match apply_sd_card_action(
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

    fn media_action(&mut self, uid: &str, action: MediaAction) {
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

    fn package_file_action(&mut self, uid: &str, action: PackageFileAction) {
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

    fn apply_footprint(&mut self, uid: &str, footprint: Footprint) {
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

    fn show_pin_generator(&mut self, ctx: &egui::Context) {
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

    fn show_pin_editor(&mut self, ctx: &egui::Context) {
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

    fn show_import_dialog(&mut self, ctx: &egui::Context) {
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

    fn show_save_dialogs(&mut self, ctx: &egui::Context) {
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

    fn draw(
        &mut self,
        width: u32,
        height: u32,
        dpr: f64,
        simulation_view: Option<View>,
        preview: Option<&Item>,
        window_move_only: bool,
    ) -> Result<TextureId, String> {
        let max_dim = self.gpu.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(format!(
                "Unsupported canvas texture size: {width} x {height}"
            ));
        }
        let cache_key = simulation_view.and_then(|view| {
            if preview.is_some() {
                None
            } else if self.simulation.is_none() {
                Some((view, None))
            } else {
                self.simulation_frame
                    .as_ref()
                    .filter(|frame| frame.view == view)
                    .map(|_| (view, Some(self.simulation_frame_revision)))
            }
        });
        if window_move_only
            && self.editor_pointer.is_none()
            && !self.canvas.scene().drawing()
            && (self.simulation.is_some() || self.canvas.peek_dirty().is_empty())
            && cache_key.is_some()
            && self.cached_canvas == cache_key
        {
            if let Some(target) = &self.target {
                if target.width == width && target.height == height {
                    return Ok(target.id);
                }
            }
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
            if let Some(item) = preview {
                vello_draw::append_placement_preview(
                    &mut self.scene,
                    &self.canvas,
                    &self.palette,
                    item,
                    width,
                    height,
                    dpr,
                );
            }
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
        self.cached_canvas = cache_key;
        if self.simulation.is_none() {
            self.canvas.take_dirty();
        }
        Ok(target.id)
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.instruments.free(&self.render_state);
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
    let catalog = component_library::circuit_catalog(Some(path_text), canvas.project_dir())?;
    let mut loaded = canvas.clone();
    loaded.set_catalog(catalog);
    loaded
        .load_circ1(&src, Some(path_text.to_owned()))
        .map_err(|error| format!("Cannot load {}: {error}", path.display()))?;
    *canvas = loaded;
    Ok(src)
}

fn export_circuit_image(canvas: &Canvas, palette: &Palette, path: &Path) -> Result<(), String> {
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !["png", "jpg", "jpeg", "bmp", "svg"]
        .iter()
        .any(|supported| extension.eq_ignore_ascii_case(supported))
    {
        return Err("Use a .png, .jpg, .jpeg, .bmp or .svg file name".into());
    }
    canvas
        .save_image(path, palette)
        .map_err(|error| format!("Cannot export {}: {error}", path.display()))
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
    current: Option<&Path>,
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
    if let Some(current) = current {
        let old_dir = fs::canonicalize(parent(current))
            .map_err(|error| format!("Cannot access the original circuit folder: {error}"))?;
        let new_dir = fs::canonicalize(parent(path))
            .map_err(|error| format!("Cannot access the destination folder: {error}"))?;
        if old_dir != new_dir {
            return Err("Save the copy in the same folder to preserve relative file paths".into());
        }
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

fn apply_sd_card_action(
    canvas: &mut Canvas,
    uid: &str,
    image: Option<&Path>,
    simulation_active: bool,
) -> Result<bool, String> {
    if simulation_active || canvas.sim_running() {
        return Err("Stop the simulation before changing the SD card.".into());
    }
    let item = canvas
        .scene()
        .item_by_id(uid)
        .ok_or_else(|| format!("SD card reader '{uid}' no longer exists"))?;
    let Part::SdCard(card) = &item.kind else {
        return Err(format!("Component '{uid}' is not an SD card reader"));
    };
    let current = &card.file;
    let change = if let Some(image) = image {
        let absolute = path::absolute(image)
            .map_err(|error| format!("Cannot resolve SD image {}: {error}", image.display()))?;
        let file = fs::File::open(&absolute)
            .map_err(|error| format!("Cannot read SD image {}: {error}", absolute.display()))?;
        if !file
            .metadata()
            .map_err(|error| format!("Cannot inspect SD image {}: {error}", absolute.display()))?
            .is_file()
        {
            return Err(format!("SD image is not a file: {}", absolute.display()));
        }
        let image = absolute
            .to_str()
            .ok_or("SD image path is not valid Unicode")?;
        if current == image {
            return Ok(false);
        }
        canvas.load_sd_image(uid, image)
    } else {
        if current.is_empty() {
            return Ok(false);
        }
        canvas.eject_sd_card(uid)
    };
    if !change.history {
        return Err(format!("Cannot update SD card reader '{uid}'"));
    }
    Ok(true)
}

fn apply_mcu_file_action(
    canvas: &mut Canvas,
    uid: &str,
    action: McuFileAction,
    path: &Path,
) -> Result<bool, String> {
    let item = canvas
        .scene()
        .item_by_id(uid)
        .ok_or_else(|| format!("MCU '{uid}' no longer exists"))?;
    let Part::Mcu(mcu) = &item.kind else {
        return Err(format!("Component '{uid}' is not an MCU"));
    };
    if path.as_os_str().is_empty() {
        return Err("Choose a file".into());
    }
    let path_buf = if path.is_absolute() {
        path.to_path_buf()
    } else {
        canvas
            .file_path()
            .and_then(|path| Path::new(path).parent())
            .unwrap_or_else(|| Path::new("."))
            .join(path)
    };
    match action {
        McuFileAction::LoadFirmware | McuFileAction::ReloadFirmware => {
            if !path_buf.is_file() {
                return Err(format!("Firmware file not found: {}", path_buf.display()));
            }
            let path_text = path_buf
                .to_str()
                .ok_or("Firmware path is not valid Unicode")?;
            if !canvas.load_firmware_path(uid, path_text).items {
                return Err(format!(
                    "Cannot load firmware into '{uid}': {}. See Console for details.",
                    path_buf.display()
                ));
            }
            Ok(true)
        }
        McuFileAction::LoadEeprom => {
            if mcu.mcu.device.eeprom().is_empty() {
                return Err(format!("MCU '{uid}' has no EEPROM"));
            }
            let path_text = path_buf
                .to_str()
                .ok_or("EEPROM path is not valid Unicode")?;
            if !canvas.load_eeprom_file(uid, path_text).history {
                return Err(format!(
                    "Cannot load EEPROM for '{uid}': {}. See Console for details.",
                    path_buf.display()
                ));
            }
            Ok(true)
        }
        McuFileAction::SaveEeprom => {
            let data = mcu.mcu.device.eeprom();
            if data.is_empty() {
                return Err(format!("MCU '{uid}' has no EEPROM"));
            }
            let extension = path_buf
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("");
            if !extension.eq_ignore_ascii_case("data") && !extension.eq_ignore_ascii_case("bin") {
                return Err("Use a .data or .bin file name for EEPROM export".into());
            }
            memdata::save_bytes_new(&path_buf, data)?;
            Ok(false)
        }
    }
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

fn serial_monitor_on_click(
    canvas: &Canvas,
    response: &egui::Response,
    enabled: bool,
) -> Option<MonitorPort> {
    if !enabled || !response.clicked_by(egui::PointerButton::Primary) {
        return None;
    }
    let local = response.interact_pointer_pos()? - response.rect.min;
    let scene = canvas
        .viewport()
        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
    let HitTarget::Body { index } = canvas.scene().hit_top(scene)? else {
        return None;
    };
    let item = &canvas.scene().items()[index];
    if matches!(item.kind, Part::SerialTerm(_) | Part::SerialPort(_))
        && item.kind.hit_interactive(item.map_scene(scene))
    {
        peripheral_monitor::ports_for(canvas, &item.id)
            .into_iter()
            .next()
    } else {
        None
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
    if pointer.moving || matches!(pointer.target, EditorTarget::BoardLayout) {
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
        EditorTarget::Label => canvas.begin_label_move(pointer.scene),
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
        EditorTarget::Draft
        | EditorTarget::ExposedSelection
        | EditorTarget::ExposedCancel
        | EditorTarget::BoardLayout => false,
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
    let canvas_has_focus = response.has_focus() || !ui.ctx().wants_keyboard_input();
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
                    if canvas.is_linking_exposed() {
                        changed |= canvas
                            .mouse_press(BUTTON_LEFT, item.x, item.y, mods)
                            .history;
                        *pointer = Some(EditorPointer {
                            origin: *pos,
                            scene,
                            last: item,
                            target: EditorTarget::ExposedSelection,
                            moving: false,
                        });
                        request_focus = true;
                        consumed = true;
                        continue;
                    }
                    if canvas.is_board_layout() {
                        canvas.mouse_press(BUTTON_LEFT, item.x, item.y, mods);
                        *pointer = Some(EditorPointer {
                            origin: *pos,
                            scene,
                            last: item,
                            target: EditorTarget::BoardLayout,
                            moving: false,
                        });
                        request_focus = true;
                        consumed = true;
                        continue;
                    }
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
                            Some(HitTarget::Label { .. }) => Some(EditorTarget::Label),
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
                    if matches!(state.target, EditorTarget::BoardLayout) {
                        canvas.mouse_move(state.last.x, state.last.y, BUTTON_LEFT, 0);
                        state.moving |= *pos != state.origin;
                        consumed = true;
                        continue;
                    }
                    if matches!(
                        state.target,
                        EditorTarget::ExposedSelection | EditorTarget::ExposedCancel
                    ) {
                        consumed = true;
                        continue;
                    }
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
                        if matches!(state.target, EditorTarget::Band | EditorTarget::Label) {
                            consumed = true;
                        }
                        if !matches!(state.target, EditorTarget::Band) {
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
                } if pointer
                    .as_ref()
                    .is_some_and(|state| !matches!(state.target, EditorTarget::ExposedCancel)) =>
                {
                    let mut state = pointer.take().expect("pointer is captured");
                    if matches!(state.target, EditorTarget::BoardLayout) {
                        let local = *pos - response.rect.min;
                        let x = f64::from(local.x);
                        let y = f64::from(local.y);
                        canvas.mouse_move(x, y, BUTTON_LEFT, 0);
                        changed |= canvas.mouse_release(BUTTON_LEFT, x, y, 0).history;
                        consumed = true;
                        continue;
                    }
                    if matches!(state.target, EditorTarget::ExposedSelection) {
                        consumed = true;
                        continue;
                    }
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
                        if matches!(state.target, EditorTarget::Band | EditorTarget::Label) {
                            consumed = true;
                        }
                        if !matches!(state.target, EditorTarget::Band) {
                            changed = true;
                        }
                    }
                }
                egui::Event::PointerGone | egui::Event::WindowFocused(false) => {
                    changed |= finish_editor_pointer(canvas, pointer);
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    ..
                } if canvas.is_linking_exposed()
                    && pointer.is_none()
                    && response.hovered()
                    && response.rect.contains(*pos) =>
                {
                    canvas.stop_linking();
                    let local = *pos - response.rect.min;
                    let item = Point::new(f64::from(local.x), f64::from(local.y));
                    *pointer = Some(EditorPointer {
                        origin: *pos,
                        scene: canvas.viewport().map_to_circuit(item),
                        last: item,
                        target: EditorTarget::ExposedCancel,
                        moving: false,
                    });
                    consumed = true;
                }
                egui::Event::PointerButton {
                    button: egui::PointerButton::Secondary,
                    pressed: false,
                    ..
                } if pointer
                    .as_ref()
                    .is_some_and(|state| matches!(state.target, EditorTarget::ExposedCancel)) =>
                {
                    *pointer = None;
                    consumed = true;
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } if canvas.is_board_layout() && canvas_has_focus => {
                    let captured = pointer
                        .as_ref()
                        .map(|state| (state.origin, state.scene, state.last));
                    changed |= finish_editor_pointer(canvas, pointer);
                    changed |= canvas.key_press(KEY_ESCAPE, 0).history;
                    if let Some((origin, scene, last)) = captured {
                        *pointer = Some(EditorPointer {
                            origin,
                            scene,
                            last,
                            target: EditorTarget::ExposedSelection,
                            moving: false,
                        });
                    }
                    consumed = true;
                }
                egui::Event::Key {
                    key: egui::Key::R,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if canvas.is_board_layout()
                    && canvas_has_focus
                    && pointer.is_none()
                    && !modifiers.command
                    && !modifiers.ctrl
                    && !modifiers.alt =>
                {
                    changed |= canvas.rotate_cw().history;
                    consumed = true;
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } if canvas.is_linking_exposed() && canvas_has_focus => {
                    canvas.stop_linking();
                    *pointer = None;
                    consumed = true;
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
    if (canvas.scene().drawing() || canvas.is_linking_exposed()) && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if pointer
        .as_ref()
        .is_some_and(|state| state.moving && matches!(state.target, EditorTarget::Label))
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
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
                Some(HitTarget::Label { .. }) => Some(egui::CursorIcon::Grab),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorCommand {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileAction {
    New,
    Open,
    Save,
    SaveAs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainMenuAction {
    File(FileAction),
    Import,
    ExportImage,
    AppSettings,
    Quit,
    Edit(EditorCommand),
    SelectAll,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ToggleGrid,
    ToggleConsole,
    ToggleMonitor,
    CircuitSettings,
    AcSweep,
    DcSweep,
    ToggleAnimateLogic,
    ToggleAnimateCurrent,
    Start,
    PauseResume,
    Stop,
}

#[derive(Default)]
struct MainMenuState {
    can_open: bool,
    can_edit: bool,
    can_save: bool,
    has_document: bool,
    has_selection: bool,
    has_item: bool,
    can_undo: bool,
    can_redo: bool,
    show_grid: bool,
    show_console: bool,
    show_monitor: bool,
    running: bool,
    started: bool,
    paused: bool,
    stopping: bool,
    animate_logic: bool,
    animate_current: bool,
}

fn file_shortcut(
    ctx: &egui::Context,
    canvas_focused: bool,
    state: &MainMenuState,
) -> Option<FileAction> {
    if (ctx.wants_keyboard_input() && !canvas_focused) || ctx.is_context_menu_open() {
        return None;
    }
    ctx.input(|input| {
        if !input.focused {
            return None;
        }
        input.events.iter().find_map(|event| match event {
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if modifiers.command && !modifiers.alt => match (key, modifiers.shift) {
                (egui::Key::N, false) if state.can_open => Some(FileAction::New),
                (egui::Key::O, false) if state.can_open => Some(FileAction::Open),
                (egui::Key::S, false) if state.can_save => Some(FileAction::Save),
                (egui::Key::S, true) if state.can_edit && state.has_document => {
                    Some(FileAction::SaveAs)
                }
                _ => None,
            },
            _ => None,
        })
    })
}

fn main_menu(ui: &mut egui::Ui, state: &MainMenuState) -> Option<MainMenuAction> {
    fn item(
        ui: &mut egui::Ui,
        label: &str,
        shortcut: &str,
        enabled: bool,
        action: MainMenuAction,
        selected: &mut Option<MainMenuAction>,
    ) {
        if ui
            .add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcut))
            .clicked()
        {
            *selected = Some(action);
            ui.close_menu();
        }
    }

    let mut selected = None;
    egui::menu::bar(ui, |ui| {
        ui.menu_button("File", |ui| {
            item(
                ui,
                "New Circuit",
                "Ctrl+N",
                state.can_open,
                MainMenuAction::File(FileAction::New),
                &mut selected,
            );
            item(
                ui,
                "Open...",
                "Ctrl+O",
                state.can_open,
                MainMenuAction::File(FileAction::Open),
                &mut selected,
            );
            item(
                ui,
                "Save",
                "Ctrl+S",
                state.can_save,
                MainMenuAction::File(FileAction::Save),
                &mut selected,
            );
            item(
                ui,
                "Save As...",
                "Ctrl+Shift+S",
                state.can_edit && state.has_document,
                MainMenuAction::File(FileAction::SaveAs),
                &mut selected,
            );
            item(
                ui,
                "Import Circuit...",
                "",
                state.can_edit && state.has_document,
                MainMenuAction::Import,
                &mut selected,
            );
            item(
                ui,
                "Save Circuit as Image...",
                "",
                state.can_edit && state.has_document,
                MainMenuAction::ExportImage,
                &mut selected,
            );
            ui.separator();
            item(
                ui,
                "Settings...",
                "",
                state.can_open,
                MainMenuAction::AppSettings,
                &mut selected,
            );
            item(ui, "Quit", "", true, MainMenuAction::Quit, &mut selected);
        });
        ui.menu_button("Edit", |ui| {
            for (label, shortcut, command, enabled) in [
                ("Undo", "Ctrl+Z", EditorCommand::Undo, state.can_undo),
                ("Redo", "Ctrl+Y", EditorCommand::Redo, state.can_redo),
                ("Cut", "Ctrl+X", EditorCommand::Cut, state.has_item),
                ("Copy", "Ctrl+C", EditorCommand::Copy, state.has_item),
                ("Paste", "Ctrl+V", EditorCommand::RequestPaste, true),
                ("Delete", "Del", EditorCommand::Remove, state.has_selection),
                (
                    "Rotate CW",
                    "Ctrl+R",
                    EditorCommand::RotateCw,
                    state.has_item,
                ),
                (
                    "Rotate CCW",
                    "Ctrl+Shift+R",
                    EditorCommand::RotateCcw,
                    state.has_item,
                ),
                ("Rotate 180", "", EditorCommand::Rotate180, state.has_item),
                (
                    "Vertical Mirror",
                    "Ctrl+L",
                    EditorCommand::MirrorVertical,
                    state.has_item,
                ),
                (
                    "Horizontal Mirror",
                    "Ctrl+Shift+L",
                    EditorCommand::MirrorHorizontal,
                    state.has_item,
                ),
                (
                    "Properties...",
                    "Ctrl+E",
                    EditorCommand::Properties,
                    state.has_item,
                ),
            ] {
                item(
                    ui,
                    label,
                    shortcut,
                    state.can_edit && enabled,
                    MainMenuAction::Edit(command),
                    &mut selected,
                );
            }
            item(
                ui,
                "Select All",
                "",
                state.can_edit && state.has_document,
                MainMenuAction::SelectAll,
                &mut selected,
            );
        });
        ui.menu_button("View", |ui| {
            for (label, action) in [
                ("Zoom In", MainMenuAction::ZoomIn),
                ("Zoom Out", MainMenuAction::ZoomOut),
                ("Zoom to Fit", MainMenuAction::ZoomFit),
            ] {
                item(ui, label, "", state.has_document, action, &mut selected);
            }
            ui.separator();
            for (label, checked, action) in [
                ("Show Grid", state.show_grid, MainMenuAction::ToggleGrid),
                ("Console", state.show_console, MainMenuAction::ToggleConsole),
                (
                    "MCU monitor",
                    state.show_monitor,
                    MainMenuAction::ToggleMonitor,
                ),
            ] {
                if ui.selectable_label(checked, label).clicked() {
                    selected = Some(action);
                    ui.close_menu();
                }
            }
        });
        ui.menu_button("Simulation", |ui| {
            item(
                ui,
                "Circuit Settings...",
                "",
                state.can_edit && state.has_document,
                MainMenuAction::CircuitSettings,
                &mut selected,
            );
            item(
                ui,
                &i18n::tr("AC Sweep..."),
                "",
                state.can_open && state.has_document,
                MainMenuAction::AcSweep,
                &mut selected,
            );
            item(
                ui,
                &i18n::tr("DC Parameter Sweep..."),
                "",
                state.can_open && state.has_document,
                MainMenuAction::DcSweep,
                &mut selected,
            );
            ui.separator();
            item(
                ui,
                "Run",
                "",
                !state.running && state.can_edit && state.has_document,
                MainMenuAction::Start,
                &mut selected,
            );
            item(
                ui,
                if state.paused { "Resume" } else { "Pause" },
                "",
                state.running && state.started && !state.stopping,
                MainMenuAction::PauseResume,
                &mut selected,
            );
            item(
                ui,
                "Stop",
                "",
                state.running && !state.stopping,
                MainMenuAction::Stop,
                &mut selected,
            );
            ui.separator();
            for (label, checked, action) in [
                (
                    "Animate Logic",
                    state.animate_logic,
                    MainMenuAction::ToggleAnimateLogic,
                ),
                (
                    "Animate Current Flow",
                    state.animate_current,
                    MainMenuAction::ToggleAnimateCurrent,
                ),
            ] {
                let mut value = checked;
                if ui
                    .add_enabled(
                        state.can_open && state.has_document && !state.stopping,
                        egui::Checkbox::new(&mut value, i18n::tr(label)),
                    )
                    .clicked()
                {
                    selected = Some(action);
                    ui.close_menu();
                }
            }
        });
    });
    selected
}

#[derive(Default)]
struct EditorCommandResult {
    changed: bool,
    removed: bool,
    properties: bool,
    import: bool,
    export_image: bool,
    attempted: bool,
    error: Option<String>,
    mcu_file: Option<(String, McuFileAction)>,
    main_mcu: Option<String>,
    mcu_monitor: Option<String>,
    peripheral_monitor: Option<MonitorPort>,
    instrument: Option<String>,
    memory: Option<(String, MemoryAction)>,
    sd_card: Option<(String, SdCardAction)>,
    media: Option<(String, MediaAction)>,
    generate_pins: Option<String>,
    edit_package_pin: Option<(String, String)>,
    select_exposed: Option<String>,
    board_layout: Option<String>,
    package_file: Option<(String, PackageFileAction)>,
    footprint: Option<(String, Footprint)>,
}

fn editor_commands(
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

struct InspectorRow {
    definition: PropRow,
    name: String,
    value: Option<String>,
    editable: bool,
    can_show: bool,
}

struct InspectorGroup {
    name: String,
    rows: Vec<InspectorRow>,
}

fn inspector_groups(item: &Item) -> Vec<InspectorGroup> {
    let mut groups: Vec<_> = item
        .prop_groups()
        .into_iter()
        .map(|group| InspectorGroup {
            name: i18n::tr(group.name),
            rows: group
                .rows
                .into_iter()
                .filter(|row| row.visible)
                .map(|row| InspectorRow {
                    name: row.name.to_string(),
                    value: item.prop_text(row.name),
                    editable: item.kind.is_prop_persisted_or_updating(row.name),
                    can_show: !matches!(&item.kind, Part::Tunnel(_)) || row.name != "Name",
                    definition: row,
                })
                .collect(),
        })
        .collect();
    if let Part::Subcircuit(subc) = &item.kind {
        for exposed in subcircuit::exposed_items(&subc.nested_src) {
            let rows = exposed
                .part
                .prop_groups()
                .into_iter()
                .flat_map(|group| group.rows)
                .filter(|row| row.visible && exposed.part.is_prop_persisted_or_updating(row.name))
                .map(|row| InspectorRow {
                    name: format!("exposed:{}:{}", exposed.circ_id, row.name),
                    value: exposed.part.get_prop_text(row.name),
                    editable: true,
                    can_show: false,
                    definition: row,
                })
                .collect();
            groups.push(InspectorGroup {
                name: exposed.label,
                rows,
            });
        }
    }
    groups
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
        editor.label_draft = None;
        editor.error = None;
    }
    let uid = item.id.clone();
    ui.strong(&uid);
    ui.label(i18n::tr(item.type_name()));
    let label = item.label.clone();
    let mut show_id = item.show_id;
    let show_val = item.show_val;
    let show_prop = item.show_prop.clone();
    let groups = inspector_groups(item);
    let mut edit = None;
    let mut label_edit = None;
    let mut show_id_edit = None;
    let mut show_val_edit = None;
    if let Some(error) = &editor.error {
        ui.label(format!("Error: {error}"));
    }
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("Label");
            let mut draft = editor.label_draft.take().unwrap_or_else(|| label.clone());
            let response = ui.add(egui::TextEdit::singleline(&mut draft).desired_width(140.0));
            let enter =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if (ui.button("Apply").clicked() || enter) && draft != label {
                label_edit = Some(draft.clone());
            } else if draft != label {
                editor.label_draft = Some(draft);
            }
            if ui
                .checkbox(&mut show_id, "Show")
                .on_hover_text("Show label on canvas")
                .changed()
            {
                show_id_edit = Some(show_id);
            }
        });
        for (group_index, group) in groups.into_iter().enumerate() {
            if group.rows.is_empty() {
                continue;
            }
            ui.separator();
            ui.strong(group.name);
            egui::Grid::new(("inspector", &uid, group_index))
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for inspector_row in group.rows {
                        let row = inspector_row.definition;
                        let name = inspector_row.name;
                        ui.label(i18n::tr(row.caption));
                        let Some(value) = inspector_row.value else {
                            ui.label("Unavailable");
                            ui.end_row();
                            continue;
                        };
                        ui.horizontal(|ui| {
                            if !row.enabled || !inspector_row.editable {
                                ui.label(&value);
                                if row.enabled && !inspector_row.editable {
                                    ui.label("(runtime only)");
                                }
                            } else if row.kind == "bool" {
                                match value.as_str() {
                                    "true" | "1" | "false" | "0" => {
                                        let mut checked = value == "true" || value == "1";
                                        if ui.checkbox(&mut checked, "").changed() {
                                            edit = Some((name.clone(), checked.to_string()));
                                        }
                                    }
                                    _ => {
                                        ui.label("Unavailable");
                                    }
                                }
                            } else if row.kind == "enum" && !row.options.is_empty() {
                                let mut selected = value.clone();
                                egui::ComboBox::from_id_salt((&uid, &name))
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
                                if selected != value {
                                    edit = Some((name.clone(), selected));
                                }
                            } else {
                                let mut draft =
                                    editor.drafts.remove(&name).unwrap_or_else(|| value.clone());
                                let response = ui.add(
                                    egui::TextEdit::singleline(&mut draft).desired_width(140.0),
                                );
                                let enter = response.lost_focus()
                                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                                if (ui.button("Apply").clicked() || enter) && draft != value {
                                    edit = Some((name.clone(), draft.clone()));
                                }
                                if draft != value {
                                    editor.drafts.insert(name.clone(), draft);
                                }
                            }
                            if inspector_row.can_show
                                && !row.name.is_empty()
                                && row.kind != "path"
                                && row.kind != "bool"
                            {
                                let mut checked = show_val && show_prop == name;
                                if ui
                                    .checkbox(&mut checked, "Show")
                                    .on_hover_text("Show value on canvas")
                                    .changed()
                                {
                                    show_val_edit = Some((name.clone(), checked));
                                }
                            }
                        });
                        ui.end_row();
                    }
                });
        }
    });
    if let Some(label) = label_edit {
        editor.error = None;
        return canvas.set_prop_label_for(&uid, label).history;
    }
    if let Some(show) = show_id_edit {
        return canvas.set_prop_show_id_for(&uid, show).history;
    }
    if let Some((name, show)) = show_val_edit {
        return canvas.set_show_prop_for(&uid, name, show).history;
    }
    if let Some((name, value)) = edit {
        match canvas.try_set_prop_text_for(&uid, name.clone(), value) {
            Ok(_) => {
                editor.drafts.remove(&name);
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

fn paint_canvas_origin(ui: &egui::Ui, canvas: &Canvas, rect: egui::Rect, palette: &Palette) {
    let origin = canvas.viewport().map_from_circuit(Point::zero());
    let center = rect.min + egui::vec2(origin.x as f32, origin.y as f32);
    if !rect.expand(4.0).contains(center) {
        return;
    }
    let color = palette.border;
    let stroke = egui::Stroke::new(
        1.0_f32,
        egui::Color32::from_rgba_unmultiplied(color.r, color.g, color.b, color.a),
    );
    let painter = ui.painter_at(rect);
    painter.line_segment(
        [center - egui::vec2(4.0, 0.0), center + egui::vec2(4.0, 0.0)],
        stroke,
    );
    painter.line_segment(
        [center - egui::vec2(0.0, 4.0), center + egui::vec2(0.0, 4.0)],
        stroke,
    );
}

fn canvas_coordinates(canvas: &Canvas, rect: egui::Rect, pos: egui::Pos2) -> Point {
    let local = pos - rect.min;
    canvas
        .viewport()
        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)))
}

impl eframe::App for Viewer {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let update_start = Instant::now();
        let (window_rect, no_input) =
            ctx.input(|input| (input.viewport().outer_rect, input.raw.events.is_empty()));
        let window_move_only =
            window_moved_without_input(self.last_window_rect, window_rect, no_input);
        self.last_window_rect = window_rect;
        self.guard_window_close(ctx);
        self.poll_simulation(ctx);
        self.collect_simulation_log();
        if self.show_simulation_log {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let dropped_files = ctx.input(|input| input.raw.dropped_files.clone());
        match dropped_path(&dropped_files) {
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
            || self.mcu_file_dialog.is_some()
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
            .show(ctx, |ui| main_menu(ui, &menu_state))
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
                        ui.label("The selected MCU is not available in the running circuit.");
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
                .default_width(380.0)
                .show(ctx, |ui| {
                    changed = properties_contents(ui, &mut self.canvas, &mut self.property_editor);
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
        let placement_enabled = self.source.is_some()
            && self.simulation.is_none()
            && self.pending_action.is_none()
            && self.mcu_file_dialog.is_none()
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
                shortcut_action = file_shortcut(ctx, response.has_focus(), &menu_state);
            }
            let active_worker = self.simulation.as_ref().filter(|worker| {
                self.simulation_started && !worker.is_stopping() && !self.simulation_stopped
            });
            if let Err(error) = canvas_input(&mut self.canvas, ui, &response, active_worker) {
                self.simulation_error = Some(error);
            }
            let cursor = response
                .hover_pos()
                .map(|pos| canvas_coordinates(&self.canvas, rect, pos));
            if self.canvas_cursor != cursor {
                self.canvas_cursor = cursor;
                ctx.request_repaint();
            }
            let editing_enabled = self.simulation.is_none()
                && self.pending_action.is_none()
                && self.mcu_file_dialog.is_none();
            let editing_enabled = editing_enabled && self.pin_generator.is_none();
            let editing_enabled = editing_enabled && self.pin_editor.is_none();
            let editing_enabled = editing_enabled && self.import_dialog.is_none();
            let monitoring_enabled = self.pending_action.is_none()
                && self.mcu_file_dialog.is_none()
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
            let (changed, consumed) = editor_pointer_input(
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
            select_on_click(&mut self.canvas, &response, normal_editing);
            let commands = editor_commands(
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
                && self.mcu_file_dialog.is_none()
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
                serial_monitor_on_click(&self.canvas, &response, serial_click_enabled)
            {
                self.peripheral_monitors.open(port);
            }
            if let Some((uid, action)) = commands.mcu_file {
                let initial_path = match action {
                    McuFileAction::LoadFirmware | McuFileAction::ReloadFirmware => self
                        .canvas
                        .firmware_path_for(&uid)
                        .map(path::absolute)
                        .transpose(),
                    McuFileAction::LoadEeprom | McuFileAction::SaveEeprom => Ok(None),
                };
                let (path, mut error) = match initial_path {
                    Ok(path) => (path.unwrap_or_default(), None),
                    Err(error) => (
                        PathBuf::new(),
                        Some(format!("Cannot resolve firmware path: {error}")),
                    ),
                };
                if matches!(action, McuFileAction::ReloadFirmware) && error.is_none() {
                    error = match apply_mcu_file_action(&mut self.canvas, &uid, action, &path) {
                        Ok(_) => {
                            self.document_modified = self.canvas.is_modified();
                            self.property_editor = PropertyEditor::default();
                            None
                        }
                        Err(error) => Some(error),
                    };
                }
                if !matches!(action, McuFileAction::ReloadFirmware) || error.is_some() {
                    self.mcu_file_dialog = Some(McuFileDialog {
                        uid,
                        action,
                        path,
                        error,
                    });
                }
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
                    paint_canvas_origin(ui, &self.canvas, rect, &self.palette);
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
        if let Some(action) = shortcut_action {
            self.file_action(action, ctx);
        }
        self.show_save_dialogs(ctx);
        self.show_mcu_file_dialog(ctx);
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
            && self.pending_action.is_none()
            && self.mcu_file_dialog.is_none();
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
}

fn new_empty_canvas() -> Canvas {
    canvas_with_defaults(&settings::get())
}

fn canvas_with_defaults(preferences: &settings::AppSettings) -> Canvas {
    let mut canvas = Canvas::empty();
    canvas.set_circ_settings(preferences.to_circ());
    canvas.set_show_grid(preferences.draw_grid);
    canvas.set_show_component_rect(preferences.show_component_rects);
    canvas.mark_saved();
    canvas
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = args.next().map(PathBuf::from);
    if args.next().is_some() {
        return Err("Usage: cs-egui [circuit file]".into());
    }
    i18n::set_locale(&settings::get().language);
    let mut canvas = new_empty_canvas();
    let source = Some(if let Some(path) = path.as_ref() {
        load_circuit(&mut canvas, path)?
    } else {
        canvas.to_circ1()
    });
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
    use std::process;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    use cs_engine::canvas::{ImageBuf, read_texture, readback_stride};
    use cs_engine::elements::Kind;
    use eframe::egui::mutex::RwLock;
    use eframe::egui_wgpu::Renderer;
    use vello::util::RenderContext;
    use vello::wgpu::{BufferDescriptor, BufferUsages};

    use super::*;

    #[test]
    fn canvas_origin_has_fixed_screen_size_and_cursor_uses_scene_coordinates() {
        let ctx = egui::Context::default();
        let mut canvas = Canvas::empty();
        canvas.set_view_size(400.0, 300.0);
        canvas.set_center(40.0, -25.0);
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 70.0), egui::vec2(400.0, 300.0));
        let render = |canvas: &Canvas| {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        paint_canvas_origin(ui, canvas, rect, &Palette::light());
                    });
                },
            );
            output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::LineSegment { points, .. } if shape.clip_rect == rect => {
                        Some(points)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let first = render(&canvas);
        assert_eq!(first.len(), 2);
        assert_eq!(first[0][0], egui::pos2(256.0, 245.0));
        assert_eq!(first[0][0].distance(first[0][1]), 8.0);
        canvas.set_zoom(3.0);
        let zoomed = render(&canvas);
        assert_eq!(zoomed.len(), 2);
        assert_eq!(zoomed[0][0], egui::pos2(176.0, 295.0));
        assert_eq!(zoomed[0][0].distance(zoomed[0][1]), 8.0);
        let target = Point::new(30.0, -10.0);
        let mapped = canvas.viewport().map_from_circuit(target);
        let pos = rect.min + egui::vec2(mapped.x as f32, mapped.y as f32);
        assert_eq!(canvas_coordinates(&canvas, rect, pos), target);
        canvas.set_center(1000.0, 0.0);
        assert!(render(&canvas).is_empty());
    }

    #[test]
    fn only_a_move_without_input_can_reuse_the_canvas() {
        let old = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(800.0, 600.0));
        let moved = old.translate(egui::vec2(30.0, 40.0));
        let resized = egui::Rect::from_min_size(moved.min, egui::vec2(900.0, 600.0));
        assert!(window_moved_without_input(Some(old), Some(moved), true));
        assert!(!window_moved_without_input(Some(old), Some(moved), false));
        assert!(!window_moved_without_input(Some(old), Some(old), true));
        assert!(!window_moved_without_input(Some(old), Some(resized), true));
        assert!(!window_moved_without_input(None, Some(moved), true));
    }

    pub(crate) fn painted_text(output: &egui::FullOutput) -> Vec<String> {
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

    pub(crate) fn text_position(output: &egui::FullOutput, text: &str) -> egui::Pos2 {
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
    fn image_export_preserves_history_and_rejects_bad_paths() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "cs-egui-image-export-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let mut canvas = Canvas::empty();
        canvas.set_view_size(160.0, 120.0);
        canvas.add_component_at("Resistor", Point::zero());
        canvas.add_component_at("Battery", Point::new(80.0, 0.0));
        canvas.undo();
        let before = canvas.to_circ1();
        assert!(canvas.can_redo());
        let svg = dir.join("circuit.svg");
        export_circuit_image(&canvas, &Palette::light(), &svg).unwrap();
        let content = fs::read_to_string(&svg).unwrap();
        assert!(content.contains("<svg"));
        assert!(content.contains("viewBox"));
        let invalid = dir.join("existing.circ1");
        fs::write(&invalid, "do not overwrite").unwrap();
        assert!(export_circuit_image(&canvas, &Palette::light(), &invalid).is_err());
        assert_eq!(fs::read_to_string(&invalid).unwrap(), "do not overwrite");
        assert!(
            export_circuit_image(&canvas, &Palette::light(), &dir.join("no-extension")).is_err()
        );
        assert!(
            export_circuit_image(
                &canvas,
                &Palette::light(),
                &dir.join("missing").join("circuit.svg")
            )
            .is_err()
        );
        assert_eq!(canvas.to_circ1(), before);
        assert!(canvas.can_redo());
        fs::remove_file(svg).unwrap();
        fs::remove_file(invalid).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn main_menu_dispatches_available_actions_and_blocks_editing_while_running() {
        fn frame(
            ctx: &egui::Context,
            state: &MainMenuState,
            events: Vec<egui::Event>,
        ) -> (egui::FullOutput, Option<MainMenuAction>) {
            let mut action = None;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 480.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::TopBottomPanel::top("test_menu").show(ctx, |ui| {
                        action = main_menu(ui, state);
                    });
                },
            );
            (output, action)
        }
        fn click(
            ctx: &egui::Context,
            state: &MainMenuState,
            label: &str,
        ) -> Option<MainMenuAction> {
            let (output, _) = frame(ctx, state, vec![]);
            let pos = text_position(&output, label);
            let pointer = |pressed| {
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            };
            frame(ctx, state, pointer(true));
            frame(ctx, state, pointer(false)).1
        }

        let ctx = egui::Context::default();
        let mut state = MainMenuState {
            can_open: true,
            can_edit: true,
            can_save: true,
            has_document: true,
            has_item: true,
            has_selection: true,
            can_undo: true,
            ..Default::default()
        };
        assert_eq!(click(&ctx, &state, "File"), None);
        assert_eq!(
            click(&ctx, &state, "New Circuit"),
            Some(MainMenuAction::File(FileAction::New))
        );
        assert_eq!(click(&ctx, &state, "File"), None);
        assert_eq!(
            click(&ctx, &state, "Save As..."),
            Some(MainMenuAction::File(FileAction::SaveAs))
        );
        assert_eq!(click(&ctx, &state, "File"), None);
        assert_eq!(
            click(&ctx, &state, "Save Circuit as Image..."),
            Some(MainMenuAction::ExportImage)
        );
        assert_eq!(click(&ctx, &state, "File"), None);
        assert_eq!(
            click(&ctx, &state, "Settings..."),
            Some(MainMenuAction::AppSettings)
        );
        assert_eq!(click(&ctx, &state, "Edit"), None);
        assert_eq!(
            click(&ctx, &state, "Copy"),
            Some(MainMenuAction::Edit(EditorCommand::Copy))
        );
        assert_eq!(click(&ctx, &state, "Simulation"), None);
        assert_eq!(
            click(&ctx, &state, "Circuit Settings..."),
            Some(MainMenuAction::CircuitSettings)
        );
        assert_eq!(click(&ctx, &state, "Simulation"), None);
        assert_eq!(
            click(&ctx, &state, "AC Sweep..."),
            Some(MainMenuAction::AcSweep)
        );
        assert_eq!(click(&ctx, &state, "Simulation"), None);
        assert_eq!(
            click(&ctx, &state, "DC Parameter Sweep..."),
            Some(MainMenuAction::DcSweep)
        );
        assert_eq!(click(&ctx, &state, "Simulation"), None);
        assert_eq!(
            click(&ctx, &state, &i18n::tr("Animate Logic")),
            Some(MainMenuAction::ToggleAnimateLogic)
        );
        state.running = true;
        state.started = true;
        state.can_edit = false;
        assert_eq!(click(&ctx, &state, "File"), None);
        assert_eq!(
            click(&ctx, &state, "New Circuit"),
            Some(MainMenuAction::File(FileAction::New))
        );
        state.can_open = false;
        assert_eq!(click(&ctx, &state, "File"), None);
        assert_eq!(click(&ctx, &state, "New Circuit"), None);
        state.can_open = true;
        assert_eq!(click(&ctx, &state, "Save Circuit as Image..."), None);
        assert_eq!(click(&ctx, &state, "Edit"), None);
        assert_eq!(click(&ctx, &state, "Paste"), None);
        assert_eq!(click(&ctx, &state, "Simulation"), None);
        assert_eq!(click(&ctx, &state, "Circuit Settings..."), None);
        assert_eq!(
            click(&ctx, &state, "AC Sweep..."),
            Some(MainMenuAction::AcSweep)
        );
        assert_eq!(click(&ctx, &state, "Simulation"), None);
        assert_eq!(
            click(&ctx, &state, &i18n::tr("Animate Current Flow")),
            Some(MainMenuAction::ToggleAnimateCurrent)
        );
        assert_eq!(click(&ctx, &state, "Simulation"), None);
        assert_eq!(
            click(&ctx, &state, "Pause"),
            Some(MainMenuAction::PauseResume)
        );
        state.stopping = true;
        assert_eq!(click(&ctx, &state, "Simulation"), None);
        assert_eq!(click(&ctx, &state, "Stop"), None);
        state.running = false;
        state.stopping = false;
        state.can_edit = true;
        assert_eq!(click(&ctx, &state, "Run"), Some(MainMenuAction::Start));
        assert_eq!(click(&ctx, &state, "View"), None);
        assert_eq!(
            click(&ctx, &state, "Show Grid"),
            Some(MainMenuAction::ToggleGrid)
        );
    }

    #[test]
    fn file_shortcuts_respect_focus_modifiers_and_menu_state() {
        fn shortcut(
            state: &MainMenuState,
            key: egui::Key,
            modifiers: egui::Modifiers,
            repeat: bool,
            focus: Option<bool>,
        ) -> Option<FileAction> {
            let ctx = egui::Context::default();
            let mut action = None;
            let mut text = String::new();
            if repeat {
                let _ = ctx.run(
                    egui::RawInput {
                        events: vec![egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers,
                        }],
                        ..Default::default()
                    },
                    |_| {},
                );
            }
            let _ = ctx.run(
                egui::RawInput {
                    events: vec![egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let text_response = ui.text_edit_singleline(&mut text);
                        let canvas =
                            ui.allocate_response(egui::vec2(100.0, 100.0), egui::Sense::click());
                        match focus {
                            Some(true) => canvas.request_focus(),
                            Some(false) => text_response.request_focus(),
                            None => {}
                        }
                        action = file_shortcut(ctx, canvas.has_focus(), state);
                    });
                },
            );
            action
        }

        let mut state = MainMenuState {
            can_open: true,
            can_edit: true,
            can_save: true,
            has_document: true,
            ..Default::default()
        };
        let command = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        let shift = egui::Modifiers {
            shift: true,
            ..command
        };
        assert_eq!(
            shortcut(&state, egui::Key::N, command, false, Some(true)),
            Some(FileAction::New)
        );
        assert_eq!(
            shortcut(&state, egui::Key::O, command, false, None),
            Some(FileAction::Open)
        );
        assert_eq!(
            shortcut(&state, egui::Key::S, command, false, None),
            Some(FileAction::Save)
        );
        assert_eq!(
            shortcut(&state, egui::Key::S, shift, false, None),
            Some(FileAction::SaveAs)
        );
        assert_eq!(
            shortcut(&state, egui::Key::S, command, false, Some(false)),
            None
        );
        assert_eq!(shortcut(&state, egui::Key::S, command, true, None), None);
        assert_eq!(shortcut(&state, egui::Key::N, shift, false, None), None);
        assert_eq!(
            shortcut(
                &state,
                egui::Key::S,
                egui::Modifiers {
                    alt: true,
                    ..command
                },
                false,
                None
            ),
            None
        );
        state.can_edit = false;
        state.can_save = false;
        assert_eq!(
            shortcut(&state, egui::Key::N, command, false, None),
            Some(FileAction::New)
        );
        assert_eq!(shortcut(&state, egui::Key::S, command, false, None), None);
        assert_eq!(shortcut(&state, egui::Key::S, shift, false, None), None);
        state.can_open = false;
        assert_eq!(shortcut(&state, egui::Key::N, command, false, None), None);
        assert_eq!(shortcut(&state, egui::Key::O, command, false, None), None);
    }

    #[test]
    fn main_menu_clipboard_uses_canvas_command_and_last_position() {
        fn frame(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            clipboard: &mut Option<String>,
            enabled: bool,
            command: Option<EditorCommand>,
            events: Vec<egui::Event>,
        ) -> (egui::FullOutput, EditorCommandResult) {
            let mut result = EditorCommandResult::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 480.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        result = editor_commands(
                            canvas, ui, &response, enabled, enabled, clipboard, command,
                        );
                    });
                },
            );
            (output, result)
        }

        let ctx = egui::Context::default();
        let mut canvas = Canvas::empty();
        canvas.scene_mut().add_default_resistor(80.0, 0.0);
        canvas.scene_mut().select_only(0);
        let mut clipboard = None;
        let (_, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            false,
            Some(EditorCommand::Copy),
            vec![],
        );
        assert!(!result.attempted);
        assert!(clipboard.is_none());
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            Some(EditorCommand::Copy),
            vec![],
        );
        let copied = clipboard.clone().unwrap();
        let (output, _) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            Some(EditorCommand::RequestPaste),
            vec![],
        );
        assert!(output.viewport_output.values().any(|viewport| {
            viewport
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::RequestPaste))
        }));
        let (_, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            None,
            vec![egui::Event::Paste(copied)],
        );
        assert!(result.changed);
        assert_eq!(canvas.scene().items().len(), 2);
        let pasted = canvas
            .scene()
            .items()
            .iter()
            .find(|item| item.selected)
            .unwrap();
        assert_eq!(pasted.position(), Point::zero());
        canvas.undo();
        assert_eq!(canvas.scene().items().len(), 1);
    }

    fn row_text_position(output: &egui::FullOutput, text: &str, y: f32) -> egui::Pos2 {
        fn find(shape: &egui::Shape, text: &str, y: f32) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(shape) if shape.galley.job.text == text => {
                    let pos = shape.pos + shape.galley.size() * 0.5;
                    ((pos.y - y).abs() < 5.0).then_some(pos)
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text, y)),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|shape| find(&shape.shape, text, y))
            .unwrap()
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
        let mut worker = Worker::start(
            source,
            "edited.circ1".into(),
            egui::Context::default(),
            None,
        )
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
                        egui::vec2(640.0, 1200.0),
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
        editor
            .drafts
            .insert("Resistance".into(), "not a value".into());
        let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
        let label = text_position(&output, &i18n::tr("Resistance"));
        let pos = row_text_position(&output, "Apply", label.y);
        frame(&ctx, &mut canvas, &mut editor, click(pos, true));
        let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(pos, false));
        assert!(!changed);
        assert!(editor.error.is_some());
        assert_eq!(canvas.to_circ1(), original);

        editor.drafts.insert("Resistance".into(), "2 kΩ".into());
        let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
        let label = text_position(&output, &i18n::tr("Resistance"));
        let pos = row_text_position(&output, "Apply", label.y);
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
        let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
        let label = text_position(&output, &i18n::tr("Resistance"));
        let show = row_text_position(&output, "Show", label.y);
        frame(&ctx, &mut canvas, &mut editor, click(show, true));
        let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(show, false));
        assert!(changed);
        assert!(!canvas.scene().item_by_id("Resistor-1").unwrap().show_val);
        canvas.undo();
        assert!(canvas.scene().item_by_id("Resistor-1").unwrap().show_val);
        let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
        let label = text_position(&output, "Label");
        let show = row_text_position(&output, "Show", label.y);
        frame(&ctx, &mut canvas, &mut editor, click(show, true));
        let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(show, false));
        assert!(changed);
        assert!(canvas.scene().item_by_id("Resistor-1").unwrap().show_id);
        canvas.undo();
        assert!(!canvas.scene().item_by_id("Resistor-1").unwrap().show_id);

        let nested = r#"<circuit version="1.0.0">
<item itemtype="Resistor" CircId="R-1" label="First resistor" mainComp="true" Resistance="1 kΩ" />
<item itemtype="Resistor" CircId="R-2" label="Second resistor" mainComp="true" Resistance="2 kΩ" />
<item itemtype="Resistor" CircId="R-3" label="Hidden resistor" Resistance="3 kΩ" />
</circuit>"#;
        let ctx = egui::Context::default();
        let mut canvas = Canvas::empty();
        canvas.scene_mut().add_saved_item(Item::subcircuit(
            "Sub-1",
            0.0,
            0.0,
            "Sub",
            Default::default(),
            nested,
            None,
            false,
        ));
        canvas.scene_mut().select_only(0);
        let mut editor = PropertyEditor::default();
        let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
        text_position(&output, "First resistor");
        text_position(&output, "Second resistor");
        let groups = inspector_groups(canvas.scene().item_by_id("Sub-1").unwrap());
        assert!(!groups.iter().any(|group| group.name == "Hidden resistor"));
        assert!(
            groups
                .iter()
                .flat_map(|group| &group.rows)
                .any(|row| { row.name == "exposed:R-2:Resistance" && !row.can_show })
        );
        let original = canvas.to_circ1();
        editor
            .drafts
            .insert("exposed:R-1:Resistance".into(), "invalid".into());
        editor
            .drafts
            .insert("exposed:R-2:Resistance".into(), "4 kΩ".into());
        let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
        let label = text_position(&output, &i18n::tr("Resistance"));
        let apply = row_text_position(&output, "Apply", label.y);
        frame(&ctx, &mut canvas, &mut editor, click(apply, true));
        let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(apply, false));
        assert!(!changed);
        assert!(editor.error.is_some());
        assert_eq!(canvas.to_circ1(), original);

        editor
            .drafts
            .insert("exposed:R-1:Resistance".into(), "5 kΩ".into());
        let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
        let label = text_position(&output, &i18n::tr("Resistance"));
        let apply = row_text_position(&output, "Apply", label.y);
        frame(&ctx, &mut canvas, &mut editor, click(apply, true));
        let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(apply, false));
        assert!(changed);
        assert!(editor.error.is_none());
        assert_eq!(
            editor
                .drafts
                .get("exposed:R-2:Resistance")
                .map(String::as_str),
            Some("4 kΩ")
        );
        let Part::Subcircuit(subc) = &canvas.scene().item_by_id("Sub-1").unwrap().kind else {
            panic!("expected subcircuit");
        };
        let exposed = subcircuit::exposed_items(&subc.nested_src);
        assert_eq!(
            exposed[0].part.get_prop_text("Resistance").as_deref(),
            Some("5 kΩ")
        );
        assert_eq!(
            exposed[1].part.get_prop_text("Resistance").as_deref(),
            Some("2 kΩ")
        );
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
    fn terminal_open_button_works_after_stopped_editor_pointer_release() {
        fn frame(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            pointer: &mut Option<EditorPointer>,
            events: Vec<egui::Event>,
        ) -> (egui::Rect, Option<MonitorPort>) {
            let mut rect = egui::Rect::NOTHING;
            let mut result = None;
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
                        editor_pointer_input(canvas, ui, &response, pointer, true);
                        result = serial_monitor_on_click(canvas, &response, pointer.is_none());
                    });
                },
            );
            (rect, result)
        }
        let ctx = egui::Context::default();
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_serial_term(0.0, 0.0);
        let expected = peripheral_monitor::ports_for(&canvas, &uid).remove(0);
        let mut pointer = None;
        let (rect, _) = frame(&ctx, &mut canvas, &mut pointer, vec![]);
        let point = canvas.viewport().map_from_circuit(Point::new(30.0, 0.0));
        let pos = rect.min + egui::vec2(point.x as f32, point.y as f32);
        let mut result = None;
        for pressed in [true, false] {
            result = frame(
                &ctx,
                &mut canvas,
                &mut pointer,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            )
            .1;
        }
        assert_eq!(result, Some(expected));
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
                        result = editor_commands(
                            canvas, ui, &response, enabled, enabled, clipboard, None,
                        );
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
        let external_clipboard = clipboard.take().unwrap();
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
        let (output, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            2.8,
            click(paste, egui::PointerButton::Primary, false),
        );
        assert!(!result.changed);
        assert!(output.viewport_output.values().any(|viewport| {
            viewport
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::RequestPaste))
        }));
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            2.85,
            vec![egui::Event::Paste(external_clipboard.clone())],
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
        let other_empty = rect.min + egui::vec2(180.0, 60.0);
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.2,
            click(other_empty, egui::PointerButton::Secondary, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.3,
            click(other_empty, egui::PointerButton::Secondary, false),
        );
        let (output, _, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 3.4, vec![]);
        let import = text_position(&output, "Import Circuit");
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.5,
            click(import, egui::PointerButton::Primary, true),
        );
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.6,
            click(import, egui::PointerButton::Primary, false),
        );
        assert!(result.import);

        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.7,
            click(other_empty, egui::PointerButton::Secondary, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.8,
            click(other_empty, egui::PointerButton::Secondary, false),
        );
        let (output, _, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 3.9, vec![]);
        let export = text_position(&output, "Save Circuit as Image...");
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.91,
            click(export, egui::PointerButton::Primary, true),
        );
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.92,
            click(export, egui::PointerButton::Primary, false),
        );
        assert!(result.export_image);
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.93,
            click(other_empty, egui::PointerButton::Secondary, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            3.94,
            click(other_empty, egui::PointerButton::Secondary, false),
        );
        let (output, _, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 3.95, vec![]);
        let paste = text_position(&output, "Paste");
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            4.0,
            click(paste, egui::PointerButton::Primary, true),
        );
        frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            4.1,
            click(paste, egui::PointerButton::Primary, false),
        );
        frame(&ctx, &mut canvas, &mut clipboard, true, 4.2, vec![]);
        let later_pos = rect.min + egui::vec2(400.0, 150.0);
        let expected = canvas.viewport().map_to_circuit(Point::new(400.0, 150.0));
        let (_, _, result) = frame(
            &ctx,
            &mut canvas,
            &mut clipboard,
            true,
            4.3,
            vec![
                egui::Event::PointerMoved(later_pos),
                egui::Event::Paste(external_clipboard),
            ],
        );
        assert!(result.changed);
        let pasted = canvas
            .scene()
            .items()
            .iter()
            .find(|item| item.selected)
            .unwrap();
        assert!((pasted.x - expected.x).abs() <= 4.0);
        assert!((pasted.y - expected.y).abs() <= 4.0);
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
    fn label_drag_moves_only_the_selected_text_and_supports_undo() {
        fn frame(
            ctx: &egui::Context,
            canvas: &mut Canvas,
            pointer: &mut Option<EditorPointer>,
            enabled: bool,
            events: Vec<egui::Event>,
        ) -> (egui::Rect, egui::CursorIcon) {
            let mut rect = egui::Rect::NOTHING;
            let output = ctx.run(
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
                        let (_, consumed) =
                            editor_pointer_input(canvas, ui, &response, pointer, enabled);
                        select_on_click(canvas, &response, enabled && !consumed);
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
        for rotation in [0.0, 90.0] {
            for is_val in [false, true] {
                let ctx = egui::Context::default();
                let mut canvas = Canvas::empty();
                canvas.scene_mut().add_default_resistor(0.0, 0.0);
                canvas.scene_mut().add_default_resistor(100.0, 0.0);
                canvas.scene_mut().items_mut()[0].show_id = true;
                canvas.scene_mut().items_mut()[0].rotation = rotation;
                let start_pin = canvas.scene().pin_scene("Resistor-1-rPin").unwrap();
                let end_pin = canvas.scene().pin_scene("Resistor-2-lPin").unwrap();
                canvas.scene_mut().connect_pins(
                    "Resistor-1-rPin",
                    start_pin,
                    "Resistor-2-lPin",
                    end_pin,
                );
                canvas.set_zoom(1.5);
                canvas.mark_saved();
                let original = canvas.to_circ1();
                let wire = canvas.scene().wires()[0].points.clone();
                let item = &canvas.scene().items()[0];
                let label_pos = item.label_pos();
                let val_pos = item.val_pos();
                let (x, y) = if is_val { val_pos } else { label_pos };
                let scene = item.map_local(Point::new(x + 4.0, y + 4.0));
                assert!(matches!(
                    canvas.scene().hit_top(scene),
                    Some(HitTarget::Label { index: 0, is_val: value }) if value == is_val
                ));
                let mut pointer = None;
                let (rect, _) = frame(&ctx, &mut canvas, &mut pointer, true, vec![]);
                let pos = canvas.viewport().map_from_circuit(scene);
                let from = rect.min + egui::vec2(pos.x as f32, pos.y as f32);
                let to = from + egui::vec2(48.0, 36.0);

                let (_, cursor) = frame(
                    &ctx,
                    &mut canvas,
                    &mut pointer,
                    true,
                    vec![egui::Event::PointerMoved(from)],
                );
                assert_eq!(cursor, egui::CursorIcon::Grab);
                frame(&ctx, &mut canvas, &mut pointer, true, button(from, true));
                frame(&ctx, &mut canvas, &mut pointer, true, button(from, false));
                assert!(canvas.scene().items()[0].selected);
                assert!(!canvas.can_undo());
                canvas.scene_mut().items_mut()[1].selected = true;

                frame(&ctx, &mut canvas, &mut pointer, false, button(from, true));
                frame(&ctx, &mut canvas, &mut pointer, false, button(to, false));
                assert_eq!(canvas.to_circ1(), original);

                frame(&ctx, &mut canvas, &mut pointer, true, button(from, true));
                let (_, cursor) = frame(
                    &ctx,
                    &mut canvas,
                    &mut pointer,
                    true,
                    vec![egui::Event::PointerMoved(to)],
                );
                assert_eq!(cursor, egui::CursorIcon::Grabbing);
                frame(&ctx, &mut canvas, &mut pointer, true, button(to, false));
                let item = &canvas.scene().items()[0];
                assert_eq!(item.position(), Point::zero());
                assert_eq!(canvas.scene().items()[1].position(), Point::new(100.0, 0.0));
                assert_eq!(canvas.scene().wires()[0].points, wire);
                if is_val {
                    assert!(item.custom_val_pos);
                    assert_ne!(item.val_pos(), val_pos);
                    assert_eq!(item.label_pos(), label_pos);
                } else {
                    assert!(item.custom_label_pos);
                    assert_ne!(item.label_pos(), label_pos);
                    assert_eq!(item.val_pos(), val_pos);
                }
                assert!(canvas.is_modified());
                let moved = canvas.to_circ1();
                canvas.undo();
                assert_eq!(canvas.to_circ1(), original);
                canvas.redo();
                assert_eq!(canvas.to_circ1(), moved);
                let mut loaded = Canvas::empty();
                loaded.load_circ1(&moved, None).unwrap();
                let restored = &loaded.scene().items()[0];
                assert_eq!(restored.label_pos(), canvas.scene().items()[0].label_pos());
                assert_eq!(restored.val_pos(), canvas.scene().items()[0].val_pos());
            }
        }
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
    fn mcu_context_menu_targets_files_main_device_and_runtime_monitor() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("components")
            .join("AVR")
            .join("AVR")
            .join("register_test.sim1");
        let mut canvas = Canvas::new();
        canvas
            .load_circ1(
                r#"<circuit version="1.0.0">
<item itemtype="Mcu" CircId="mega328-1" Pos="-120,0" />
<item itemtype="Mcu" CircId="mega328-2" Pos="120,0" />
</circuit>"#,
                Some(fixture.to_string_lossy().into_owned()),
            )
            .unwrap();
        let ctx = egui::Context::default();
        let mut clipboard = None;
        let mut frame = |canvas: &mut Canvas, enabled, events| {
            let mut action = EditorCommandResult::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        action = editor_commands(
                            canvas,
                            ui,
                            &response,
                            enabled,
                            true,
                            &mut clipboard,
                            None,
                        );
                    });
                },
            );
            (output, action)
        };
        frame(&mut canvas, true, vec![]);
        canvas.zoom_to_fit();
        let body = canvas
            .scene()
            .item_by_id("mega328-2")
            .unwrap()
            .hit_rect()
            .center();
        let mapped = canvas.viewport().map_from_circuit(body);
        let pos = egui::pos2(8.0 + mapped.x as f32, 8.0 + mapped.y as f32);
        let click = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, false),
        );
        assert_eq!(
            canvas.single_selected_item_uid(),
            Some("mega328-2"),
            "hit: {:?}, pos: {:?}",
            canvas.scene().hit_top(body),
            pos
        );
        let (output, _) = frame(&mut canvas, true, vec![]);
        let load = text_position(&output, "Load Firmware");
        text_position(&output, "Reload Firmware");
        text_position(&output, "Load EEPROM data from file");
        text_position(&output, "Save EEPROM data to file");
        frame(
            &mut canvas,
            true,
            click(load, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(load, egui::PointerButton::Primary, false),
        );
        let (uid, action) = action.mcu_file.expect("MCU action");
        assert_eq!(uid, "mega328-2");
        assert!(matches!(action, McuFileAction::LoadFirmware));
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, false),
        );
        frame(&mut canvas, true, vec![]);
        frame(
            &mut canvas,
            false,
            click(load, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(load, egui::PointerButton::Primary, false),
        );
        assert!(action.mcu_file.is_none());
        assert!(action.main_mcu.is_none());
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, false, vec![]);
        let submenu = text_position(&output, "Open Monitor");
        frame(
            &mut canvas,
            false,
            click(submenu, egui::PointerButton::Primary, true),
        );
        frame(
            &mut canvas,
            false,
            click(submenu, egui::PointerButton::Primary, false),
        );
        let (output, _) = frame(&mut canvas, false, vec![]);
        text_position(&output, "USART0");
        text_position(&output, "TWI");
        let spi = text_position(&output, "SPI");
        frame(
            &mut canvas,
            false,
            click(spi, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(spi, egui::PointerButton::Primary, false),
        );
        let expected = peripheral_monitor::ports_for(&canvas, "mega328-2")
            .into_iter()
            .find(|port| port.name == "SPI");
        assert_eq!(action.peripheral_monitor, expected);
        assert!(!action.changed);
        frame(&mut canvas, false, vec![]);
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, false, vec![]);
        let monitor = text_position(&output, "Open MCU monitor");
        let main = text_position(&output, "Main MCU");
        frame(
            &mut canvas,
            false,
            click(main, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(main, egui::PointerButton::Primary, false),
        );
        assert!(action.main_mcu.is_none());
        frame(
            &mut canvas,
            false,
            click(monitor, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(monitor, egui::PointerButton::Primary, false),
        );
        assert_eq!(action.mcu_monitor.as_deref(), Some("mega328-2"));
        assert!(!action.changed);
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, true, vec![]);
        let main = text_position(&output, "Main MCU");
        frame(
            &mut canvas,
            true,
            click(main, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(main, egui::PointerButton::Primary, false),
        );
        assert_eq!(main_mcu_uid(&canvas), Some("mega328-1"));
        canvas.set_active_device_id(action.main_mcu);
        assert_eq!(main_mcu_uid(&canvas), Some("mega328-2"));
        canvas.scene_mut().items_mut()[0].selected = true;
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, true, vec![]);
        let text = painted_text(&output);
        assert!(
            !text
                .iter()
                .any(|text| text == "Main MCU" || text == "Open MCU monitor")
        );
    }

    #[test]
    fn mcu_file_actions_target_one_device_and_preserve_existing_exports() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("components")
            .join("AVR")
            .join("AVR")
            .join("register_test.sim1");
        let mut canvas = Canvas::new();
        canvas
            .load_circ1(
                r#"<circuit version="1.0.0">
<item itemtype="Mcu" CircId="mega328-1" saveEepr="true" eeprom="1,2," />
<item itemtype="Mcu" CircId="mega328-2" saveEepr="true" eeprom="3,4," />
</circuit>"#,
                Some(fixture.to_string_lossy().into_owned()),
            )
            .unwrap();
        let original = canvas.to_circ1();
        let directory = env::temp_dir().join(format!(
            "cs-egui-mcu-files-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        fs::create_dir(&directory).unwrap();
        let firmware = directory.join("firmware.hex");
        let data = directory.join("input.data");
        let export = directory.join("output.data");
        let binary = directory.join("output.bin");
        let invalid = directory.join("invalid.hex");
        fs::write(&firmware, ":020000000000FE\n:00000001FF\n").unwrap();
        fs::write(&data, "25,255,42,").unwrap();
        fs::write(&invalid, "not firmware").unwrap();
        let action = |canvas: &mut Canvas, uid, action, path: &Path| {
            apply_mcu_file_action(canvas, uid, action, path)
        };
        assert!(
            action(
                &mut canvas,
                "missing",
                McuFileAction::LoadFirmware,
                &firmware
            )
            .is_err()
        );
        assert!(
            action(
                &mut canvas,
                "mega328-2",
                McuFileAction::LoadFirmware,
                &directory.join("missing.hex")
            )
            .is_err()
        );
        assert!(
            action(
                &mut canvas,
                "mega328-2",
                McuFileAction::LoadFirmware,
                &invalid
            )
            .is_err()
        );
        assert_eq!(canvas.to_circ1(), original);
        assert!(!canvas.can_undo());
        assert!(
            action(
                &mut canvas,
                "mega328-2",
                McuFileAction::LoadFirmware,
                &firmware
            )
            .unwrap()
        );
        assert_eq!(canvas.firmware_path_for("mega328-2").unwrap(), firmware);
        assert!(canvas.firmware_path_for("mega328-1").is_none());
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);
        canvas.redo();
        fs::write(&firmware, ":020000000100FD\n:00000001FF\n").unwrap();
        assert!(
            action(
                &mut canvas,
                "mega328-2",
                McuFileAction::ReloadFirmware,
                &firmware
            )
            .unwrap()
        );
        let Part::Mcu(mcu) = &canvas.scene().item_by_id("mega328-2").unwrap().kind else {
            panic!("MCU")
        };
        assert_eq!(mcu.mcu.device.flash_word(0), Some(1));

        assert!(action(&mut canvas, "mega328-2", McuFileAction::LoadEeprom, &data).unwrap());
        let Part::Mcu(mcu) = &canvas.scene().item_by_id("mega328-2").unwrap().kind else {
            panic!("MCU")
        };
        assert_eq!(&mcu.mcu.device.eeprom()[..3], &[25, 255, 42]);
        let Part::Mcu(other) = &canvas.scene().item_by_id("mega328-1").unwrap().kind else {
            panic!("MCU")
        };
        assert_eq!(&other.mcu.device.eeprom()[..2], &[1, 2]);
        assert!(!action(&mut canvas, "mega328-2", McuFileAction::SaveEeprom, &export).unwrap());
        let exported = fs::read(&export).unwrap();
        assert!(action(&mut canvas, "mega328-2", McuFileAction::SaveEeprom, &export).is_err());
        assert_eq!(fs::read(&export).unwrap(), exported);
        assert!(!action(&mut canvas, "mega328-2", McuFileAction::SaveEeprom, &binary).unwrap());
        assert_eq!(&fs::read(&binary).unwrap()[..3], &[25, 255, 42]);
        canvas.undo();
        let Part::Mcu(mcu) = &canvas.scene().item_by_id("mega328-2").unwrap().kind else {
            panic!("MCU")
        };
        assert_eq!(&mcu.mcu.device.eeprom()[..2], &[3, 4]);
        canvas.redo();
        let mut reloaded = vec![0; 1024];
        memdata::load_bytes(&export, &mut reloaded).unwrap();
        assert_eq!(&reloaded[..3], &[25, 255, 42]);
        for path in [&firmware, &data, &export, &binary, &invalid] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(&directory).unwrap();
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
            None,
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
            None,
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
    fn untitled_circuit_can_simulate_and_save_without_overwriting() {
        let directory = env::temp_dir().join(format!(
            "cs-egui-untitled-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("new.circ1");
        let mut canvas = Canvas::empty();
        let mut source = canvas.to_circ1();
        assert!(canvas.scene().is_empty());
        assert!(!canvas.is_modified());
        assert!(canvas.add_component_at("Resistor", Point::zero()).items);
        let mut worker = Worker::start(
            simulation_source(&canvas, &source),
            String::new(),
            egui::Context::default(),
            None,
        )
        .unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        worker
            .inspect(move |canvas| {
                sender
                    .send((
                        canvas.file_path().map(str::to_owned),
                        canvas.scene().items().len(),
                    ))
                    .unwrap();
            })
            .unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
            (None, 1)
        );
        worker.stop().unwrap();
        worker.join().unwrap();

        fs::write(&path, "existing file").unwrap();
        assert!(save_circuit_as(&mut canvas, &mut source, None, &path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "existing file");
        assert!(canvas.is_modified());
        fs::remove_file(&path).unwrap();
        save_circuit_as(&mut canvas, &mut source, None, &path).unwrap();
        assert_eq!(canvas.file_path(), path.to_str());
        assert!(!canvas.is_modified());
        let mut loaded = Canvas::empty();
        load_circuit(&mut loaded, &path).unwrap();
        assert_eq!(loaded.scene().items().len(), 1);
        fs::remove_file(path).unwrap();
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

        save_circuit_as(&mut canvas, &mut source, Some(&path), &copy).unwrap();
        assert!(!canvas.is_modified());
        assert_eq!(canvas.file_path(), copy.to_str());
        assert!(save_circuit_as(&mut canvas, &mut source, Some(&path), &copy).is_err());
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
    fn component_memory_context_menu_allows_live_view_but_not_loading() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_memory(0.0, 0.0);
        let ctx = egui::Context::default();
        let mut clipboard = None;
        let mut frame = |canvas: &mut Canvas, enabled, events| {
            let mut action = EditorCommandResult::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        action = editor_commands(
                            canvas,
                            ui,
                            &response,
                            enabled,
                            true,
                            &mut clipboard,
                            None,
                        );
                    });
                },
            );
            (output, action)
        };
        frame(&mut canvas, false, vec![]);
        let body = canvas.scene().item_by_id(&uid).unwrap().hit_rect().center();
        let mapped = canvas.viewport().map_from_circuit(body);
        let pos = egui::pos2(8.0 + mapped.x as f32, 8.0 + mapped.y as f32);
        let click = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, false, vec![]);
        let load = text_position(&output, "Load data...");
        let open = text_position(&output, "Show Memory Table");
        text_position(&output, "Save data...");
        frame(
            &mut canvas,
            false,
            click(load, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(load, egui::PointerButton::Primary, false),
        );
        assert!(action.memory.is_none());
        frame(
            &mut canvas,
            false,
            click(open, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(open, egui::PointerButton::Primary, false),
        );
        assert!(matches!(action.memory, Some((target, MemoryAction::Open)) if target == uid));
    }

    #[test]
    fn image_context_menu_allows_export_but_not_loading_during_simulation() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_shape("Image", 0.0, 0.0);
        if let Part::Shape(shape) = &mut canvas.scene_mut().item_by_id_mut(&uid).unwrap().kind {
            shape.image_pixmap = Some(Arc::new(ImageBuf::filled(1, 1, [1, 2, 3, 255]).unwrap()));
        }
        let ctx = egui::Context::default();
        let mut clipboard = None;
        let mut frame = |canvas: &mut Canvas, events| {
            let mut action = EditorCommandResult::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        action = editor_commands(
                            canvas,
                            ui,
                            &response,
                            false,
                            true,
                            &mut clipboard,
                            None,
                        );
                    });
                },
            );
            (output, action)
        };
        frame(&mut canvas, vec![]);
        let center = canvas.scene().item_by_id(&uid).unwrap().hit_rect().center();
        let point = canvas.viewport().map_from_circuit(center);
        let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
        let click = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(
            &mut canvas,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, vec![]);
        let load = text_position(&output, "Load Image...");
        let save = text_position(&output, "Save Image...");
        frame(&mut canvas, click(load, egui::PointerButton::Primary, true));
        let (_, action) = frame(
            &mut canvas,
            click(load, egui::PointerButton::Primary, false),
        );
        assert!(action.media.is_none());
        frame(&mut canvas, click(save, egui::PointerButton::Primary, true));
        let (_, action) = frame(
            &mut canvas,
            click(save, egui::PointerButton::Primary, false),
        );
        assert!(matches!(action.media, Some((target, MediaAction::SaveImage)) if target == uid));
    }

    #[test]
    fn inversion_menu_targets_clicked_pin_and_respects_editing_lock() {
        let mut canvas = Canvas::empty();
        canvas.add_component_at("AndGate", Point::zero());
        let pin = format!("{}-in0", canvas.scene().items()[0].id);
        let ctx = egui::Context::default();
        let mut clipboard = None;
        let mut frame = |canvas: &mut Canvas, enabled, events| {
            let mut action = EditorCommandResult::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        action = editor_commands(
                            canvas,
                            ui,
                            &response,
                            enabled,
                            true,
                            &mut clipboard,
                            None,
                        );
                    });
                },
            );
            (output, action)
        };
        frame(&mut canvas, false, vec![]);
        let point = canvas.scene().pin_scene(&pin).unwrap();
        let point = canvas.viewport().map_from_circuit(point);
        let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
        let click = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, false, vec![]);
        let menu = text_position(&output, "Invert Pin");
        frame(
            &mut canvas,
            false,
            click(menu, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(menu, egui::PointerButton::Primary, false),
        );
        assert!(!action.changed);
        assert!(!canvas.is_pin_inverted(&pin));
        let (output, _) = frame(&mut canvas, true, vec![]);
        let menu = text_position(&output, "Invert Pin");
        frame(
            &mut canvas,
            true,
            click(menu, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(menu, egui::PointerButton::Primary, false),
        );
        assert!(action.changed);
        assert!(canvas.is_pin_inverted(&pin));
        assert!(!canvas.is_pin_inverted(&pin.replace("in0", "in1")));
    }

    #[test]
    fn package_pin_menu_targets_clicked_pin_and_disables_editing_when_running() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        canvas.generate_package_pins(&uid, 4, 4, 0, 0, "pin-", 1, true);
        let ctx = egui::Context::default();
        let mut clipboard = None;
        let mut frame = |canvas: &mut Canvas, enabled, events| {
            let mut action = EditorCommandResult::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        action = editor_commands(
                            canvas,
                            ui,
                            &response,
                            enabled,
                            true,
                            &mut clipboard,
                            None,
                        );
                    });
                },
            );
            (output, action)
        };
        frame(&mut canvas, false, vec![]);
        let point = canvas.scene().pin_scene(&format!("{uid}-pin-1")).unwrap();
        let point = canvas.viewport().map_from_circuit(point);
        let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
        let click = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, false, vec![]);
        let edit = text_position(&output, "Edit Pin...");
        frame(
            &mut canvas,
            false,
            click(edit, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(edit, egui::PointerButton::Primary, false),
        );
        assert!(action.edit_package_pin.is_none());
        let (output, _) = frame(&mut canvas, true, vec![]);
        let edit = text_position(&output, "Edit Pin...");
        frame(
            &mut canvas,
            true,
            click(edit, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(edit, egui::PointerButton::Primary, false),
        );
        assert_eq!(action.edit_package_pin, Some((uid, "pin-1".into())));
    }

    #[test]
    fn exposed_selection_clicks_toggle_components_without_editing_canvas() {
        let mut canvas = Canvas::empty();
        let package = canvas.scene_mut().add_subpackage(-120.0, 0.0);
        let other_package = canvas.scene_mut().add_subpackage(-120.0, 120.0);
        let resistor = canvas.scene_mut().add_default_resistor(40.0, 0.0);
        let ctx = egui::Context::default();
        let mut pointer = None;
        let mut frame = |canvas: &mut Canvas, events| {
            let mut outcome = (false, false);
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        outcome = editor_pointer_input(canvas, ui, &response, &mut pointer, true);
                        select_on_click(
                            canvas,
                            &response,
                            !outcome.1 && !canvas.is_linking_exposed(),
                        );
                    });
                },
            );
            outcome
        };
        frame(&mut canvas, vec![]);
        canvas.start_linking(&package);
        let other_center = canvas
            .scene()
            .item_by_id(&other_package)
            .unwrap()
            .hit_rect()
            .center();
        let other_point = canvas.viewport().map_from_circuit(other_center);
        let other_pos = egui::pos2(8.0 + other_point.x as f32, 8.0 + other_point.y as f32);
        let point = canvas.viewport().map_from_circuit(Point::new(40.0, 0.0));
        let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
        let click = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(
            &mut canvas,
            click(other_pos, egui::PointerButton::Primary, true),
        );
        frame(
            &mut canvas,
            click(other_pos, egui::PointerButton::Primary, false),
        );
        assert!(canvas.is_linking_exposed());
        assert!(!canvas.scene().item_by_id(&other_package).unwrap().main_comp);
        let press = frame(&mut canvas, click(pos, egui::PointerButton::Primary, true));
        let release = frame(&mut canvas, click(pos, egui::PointerButton::Primary, false));
        assert_eq!(press, (true, true));
        assert!(release.1);
        assert!(canvas.scene().item_by_id(&resistor).unwrap().main_comp);
        assert!(!canvas.scene().drawing());
        assert_eq!(
            subcircuit::exposed_items(&canvas.to_circ1())[0].circ_id,
            resistor
        );
        canvas.undo();
        assert!(!canvas.scene().item_by_id(&resistor).unwrap().main_comp);
        canvas.redo();
        assert!(canvas.scene().item_by_id(&resistor).unwrap().main_comp);
        let pin = canvas
            .scene()
            .pin_scene(&format!("{resistor}-lPin"))
            .unwrap();
        let point = canvas.viewport().map_from_circuit(pin);
        let pin_pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
        frame(
            &mut canvas,
            click(pin_pos, egui::PointerButton::Primary, true),
        );
        frame(
            &mut canvas,
            click(pin_pos, egui::PointerButton::Primary, false),
        );
        assert!(!canvas.scene().item_by_id(&resistor).unwrap().main_comp);
        assert!(!canvas.scene().drawing());
        frame(
            &mut canvas,
            click(pos, egui::PointerButton::Secondary, true),
        );
        assert!(!canvas.is_linking_exposed());
        assert!(
            frame(
                &mut canvas,
                click(pos, egui::PointerButton::Secondary, false)
            )
            .1
        );
        canvas.start_linking(&package);
        let empty = egui::pos2(30.0, 30.0);
        frame(
            &mut canvas,
            click(empty, egui::PointerButton::Primary, true),
        );
        frame(
            &mut canvas,
            click(empty, egui::PointerButton::Primary, false),
        );
        assert!(!canvas.is_linking_exposed());
        canvas.start_linking(&package);
        frame(&mut canvas, click(pos, egui::PointerButton::Primary, true));
        frame(&mut canvas, click(pos, egui::PointerButton::Primary, false));
        assert!(canvas.is_linking_exposed());
        frame(
            &mut canvas,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(!canvas.is_linking_exposed());
    }

    #[test]
    fn board_layout_pointer_moves_rotates_and_finishes_on_focus_loss() {
        let mut canvas = Canvas::empty();
        let package = canvas.scene_mut().add_subpackage(-120.0, -80.0);
        let led = canvas.scene_mut().add_led(216.0, 40.0);
        let schematic_position = canvas.scene().item_by_id(&led).unwrap().position();
        let ctx = egui::Context::default();
        let mut pointer = None;
        let mut frame = |canvas: &mut Canvas, events| {
            let mut outcome = (false, false);
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        outcome = editor_pointer_input(canvas, ui, &response, &mut pointer, true);
                        select_on_click(canvas, &response, !outcome.1 && !canvas.is_board_layout());
                    });
                },
            );
            outcome
        };
        frame(&mut canvas, vec![]);
        canvas.enter_board_layout(&package);
        let screen = |canvas: &Canvas, point| {
            let point = canvas.viewport().map_from_circuit(point);
            egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32)
        };
        let start = screen(&canvas, canvas.scene().item_by_id(&led).unwrap().position());
        let end = screen(&canvas, Point::new(16.0, 16.0));
        frame(
            &mut canvas,
            vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        frame(&mut canvas, vec![egui::Event::PointerMoved(end)]);
        assert!(frame(&mut canvas, vec![egui::Event::WindowFocused(false)]).0);
        assert!(canvas.to_circ1().contains("boardPos="));
        frame(
            &mut canvas,
            vec![egui::Event::Key {
                key: egui::Key::R,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let rotation = canvas.scene().item_by_id(&led).unwrap().rotation;
        assert_ne!(rotation, 0.0);
        canvas.undo();
        assert_ne!(canvas.scene().item_by_id(&led).unwrap().rotation, rotation);
        canvas.redo();
        assert_eq!(canvas.scene().item_by_id(&led).unwrap().rotation, rotation);
        frame(
            &mut canvas,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(!canvas.is_board_layout());
        assert_eq!(
            canvas.scene().item_by_id(&led).unwrap().position(),
            schematic_position
        );
        assert!(canvas.scene().item_by_id(&led).unwrap().board.is_some());
        assert!(!canvas.scene().drawing());
    }

    #[test]
    fn package_pin_generation_menu_targets_package_and_is_disabled_when_running() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        let ctx = egui::Context::default();
        let mut clipboard = None;
        let mut frame = |canvas: &mut Canvas, enabled, events| {
            let mut action = EditorCommandResult::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        action = editor_commands(
                            canvas,
                            ui,
                            &response,
                            enabled,
                            true,
                            &mut clipboard,
                            None,
                        );
                    });
                },
            );
            (output, action)
        };
        frame(&mut canvas, false, vec![]);
        let center = canvas.scene().item_by_id(&uid).unwrap().hit_rect().center();
        let point = canvas.viewport().map_from_circuit(center);
        let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
        let click = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, false, vec![]);
        let generate = text_position(&output, "Generate Pins...");
        frame(
            &mut canvas,
            false,
            click(generate, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(generate, egui::PointerButton::Primary, false),
        );
        assert!(action.generate_pins.is_none());
        let (output, _) = frame(&mut canvas, false, vec![]);
        let expose = text_position(&output, "Select Exposed Components");
        frame(
            &mut canvas,
            false,
            click(expose, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(expose, egui::PointerButton::Primary, false),
        );
        assert!(action.select_exposed.is_none());
        let (output, _) = frame(&mut canvas, false, vec![]);
        let board = text_position(&output, "Edit Board Layout");
        frame(
            &mut canvas,
            false,
            click(board, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(board, egui::PointerButton::Primary, false),
        );
        assert!(action.board_layout.is_none());
        let (output, _) = frame(&mut canvas, false, vec![]);
        let load = text_position(&output, "Load Package...");
        let save = text_position(&output, "Save Package...");
        let footprints = text_position(&output, "Footprints");
        frame(
            &mut canvas,
            false,
            click(footprints, egui::PointerButton::Primary, true),
        );
        let (output, action) = frame(
            &mut canvas,
            false,
            click(footprints, egui::PointerButton::Primary, false),
        );
        assert!(action.footprint.is_none());
        assert!(!painted_text(&output).iter().any(|text| text == "DIP-8"));
        frame(
            &mut canvas,
            false,
            click(load, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(load, egui::PointerButton::Primary, false),
        );
        assert!(action.package_file.is_none());
        frame(
            &mut canvas,
            false,
            click(save, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(save, egui::PointerButton::Primary, false),
        );
        assert!(
            matches!(action.package_file, Some((target, PackageFileAction::Save)) if target == uid)
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, true, vec![]);
        let load = text_position(&output, "Load Package...");
        frame(
            &mut canvas,
            true,
            click(load, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(load, egui::PointerButton::Primary, false),
        );
        assert!(
            matches!(action.package_file, Some((target, PackageFileAction::Load)) if target == uid)
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, true, vec![]);
        let footprints = text_position(&output, "Footprints");
        frame(
            &mut canvas,
            true,
            click(footprints, egui::PointerButton::Primary, true),
        );
        frame(
            &mut canvas,
            true,
            click(footprints, egui::PointerButton::Primary, false),
        );
        let (output, _) = frame(&mut canvas, true, vec![]);
        let dip = text_position(&output, "DIP-24");
        frame(
            &mut canvas,
            true,
            click(dip, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(dip, egui::PointerButton::Primary, false),
        );
        assert!(matches!(action.footprint, Some((target, Footprint::Dip24)) if target == uid));
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, true, vec![]);
        let generate = text_position(&output, "Generate Pins...");
        frame(
            &mut canvas,
            true,
            click(generate, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(generate, egui::PointerButton::Primary, false),
        );
        assert_eq!(action.generate_pins.as_deref(), Some(uid.as_str()));
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, true, vec![]);
        let expose = text_position(&output, "Select Exposed Components");
        frame(
            &mut canvas,
            true,
            click(expose, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(expose, egui::PointerButton::Primary, false),
        );
        assert_eq!(action.select_exposed.as_deref(), Some(uid.as_str()));
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            true,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, true, vec![]);
        let board = text_position(&output, "Edit Board Layout");
        frame(
            &mut canvas,
            true,
            click(board, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(board, egui::PointerButton::Primary, false),
        );
        assert_eq!(action.board_layout.as_deref(), Some(uid.as_str()));
    }

    #[test]
    fn wave_generator_context_menu_only_loads_audio_when_stopped() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_wave_gen(0.0, 0.0);
        let ctx = egui::Context::default();
        let mut clipboard = None;
        let mut frame = |canvas: &mut Canvas, enabled, events| {
            let mut action = EditorCommandResult::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        action = editor_commands(
                            canvas,
                            ui,
                            &response,
                            enabled,
                            true,
                            &mut clipboard,
                            None,
                        );
                    });
                },
            );
            (output, action)
        };
        frame(&mut canvas, false, vec![]);
        let center = canvas.scene().item_by_id(&uid).unwrap().hit_rect().center();
        let point = canvas.viewport().map_from_circuit(center);
        let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
        let click = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, false, vec![]);
        let load = text_position(&output, "Load Audio File...");
        frame(
            &mut canvas,
            false,
            click(load, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(load, egui::PointerButton::Primary, false),
        );
        assert!(action.media.is_none());
        let (output, _) = frame(&mut canvas, true, vec![]);
        let load = text_position(&output, "Load Audio File...");
        frame(
            &mut canvas,
            true,
            click(load, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(load, egui::PointerButton::Primary, false),
        );
        assert!(matches!(action.media, Some((target, MediaAction::LoadAudio)) if target == uid));
    }

    #[test]
    fn sd_card_context_menu_disables_changes_during_simulation() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_sdcard(0.0, 0.0);
        let ctx = egui::Context::default();
        let mut clipboard = None;
        let mut frame = |canvas: &mut Canvas, enabled, events| {
            let mut action = EditorCommandResult::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (_, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        action = editor_commands(
                            canvas,
                            ui,
                            &response,
                            enabled,
                            true,
                            &mut clipboard,
                            None,
                        );
                    });
                },
            );
            (output, action)
        };
        frame(&mut canvas, false, vec![]);
        let center = canvas.scene().item_by_id(&uid).unwrap().hit_rect().center();
        let point = canvas.viewport().map_from_circuit(center);
        let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
        let click = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, true),
        );
        frame(
            &mut canvas,
            false,
            click(pos, egui::PointerButton::Secondary, false),
        );
        let (output, _) = frame(&mut canvas, false, vec![]);
        let load = text_position(&output, "Load .img File...");
        text_position(&output, "Eject SD card");
        frame(
            &mut canvas,
            false,
            click(load, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            false,
            click(load, egui::PointerButton::Primary, false),
        );
        assert!(action.sd_card.is_none());
        let (output, _) = frame(&mut canvas, true, vec![]);
        let load = text_position(&output, "Load .img File...");
        frame(
            &mut canvas,
            true,
            click(load, egui::PointerButton::Primary, true),
        );
        let (_, action) = frame(
            &mut canvas,
            true,
            click(load, egui::PointerButton::Primary, false),
        );
        assert!(matches!(action.sd_card, Some((target, SdCardAction::Load)) if target == uid));
    }

    #[test]
    fn sd_card_actions_preserve_history_and_reject_invalid_or_running_edits() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = env::temp_dir().join(format!("cs-egui-sd-{}-{unique}", process::id()));
        fs::create_dir(&directory).unwrap();
        let image = directory.join("card.img");
        fs::write(&image, [0xA5; 512]).unwrap();
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_sdcard(0.0, 0.0);
        canvas.mark_saved();
        assert!(apply_sd_card_action(&mut canvas, &uid, Some(&image), true).is_err());
        assert!(apply_sd_card_action(&mut canvas, &uid, Some(&directory), false).is_err());
        assert!(
            apply_sd_card_action(
                &mut canvas,
                &uid,
                Some(&directory.join("missing.img")),
                false
            )
            .is_err()
        );
        assert!(!canvas.is_modified());
        assert!(apply_sd_card_action(&mut canvas, &uid, Some(&image), false).unwrap());
        assert!(canvas.is_modified());
        assert!(!apply_sd_card_action(&mut canvas, &uid, Some(&image), false).unwrap());
        let source = canvas.to_circ1();
        let mut reloaded = Canvas::empty();
        reloaded.load_circ1(&source, None).unwrap();
        let circuit = reloaded.scene().to_circuit();
        let Kind::SdCard { spi, .. } = &circuit.comp(&uid).unwrap().kind else {
            panic!("expected SD card");
        };
        assert!(spi.card_inserted);
        assert_eq!(spi.memory[0], 0xA5);
        assert!(apply_sd_card_action(&mut canvas, &uid, None, false).unwrap());
        let circuit = canvas.scene().to_circuit();
        let Kind::SdCard { spi, .. } = &circuit.comp(&uid).unwrap().kind else {
            panic!("expected SD card");
        };
        assert!(!spi.card_inserted);
        canvas.undo();
        assert_eq!(canvas.to_circ1(), source);
        canvas.redo();
        assert!(!apply_sd_card_action(&mut canvas, &uid, None, false).unwrap());
        assert!(apply_sd_card_action(&mut canvas, "missing", None, false).is_err());
        fs::remove_file(image).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn component_memory_grid_virtualizes_large_images() {
        let ctx = egui::Context::default();
        let data = vec![0u8; 1 << 24];
        let mut selected = 0;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 180.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    memory_grid_selectable(ui, &data, "large_memory", Some(&mut selected));
                });
            },
        );
        assert!(output.shapes.len() < 5_000);
        assert!(painted_text(&output).iter().any(|text| text == "ASCII"));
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
            None,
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
        let mut worker =
            Worker::start(source.into(), "joystick.sim1".into(), ctx.clone(), None).unwrap();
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
        let mut worker =
            Worker::start(source.into(), "keys.sim1".into(), ctx.clone(), None).unwrap();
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
        let mut worker =
            Worker::start(source.into(), "source.sim1".into(), ctx.clone(), None).unwrap();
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
        let id = viewer
            .draw(64, 64, 1.0, None, None, false)
            .expect("draw first frame");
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
        let view = View {
            width: 64,
            height: 64,
            dpr: 1.0,
            logical_width: 64.0,
            logical_height: 64.0,
            center: viewer.canvas.viewport().center(),
            zoom: viewer.canvas.viewport().zoom(),
            show_grid: viewer.canvas.show_grid(),
            show_component_rect: viewer.canvas.show_component_rect(),
        };
        viewer.draw(64, 64, 1.0, Some(view), None, false).unwrap();
        viewer.canvas.scene_mut().add_default_resistor(0.0, 0.0);
        viewer.draw(64, 64, 1.0, Some(view), None, true).unwrap();
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let cached =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read cached texture");
        assert!((0..64).all(|y| (0..64).all(|x| cached.pixel(x, y) == image.pixel(x, y))));
        viewer.canvas.mark_full_dirty();
        viewer.draw(64, 64, 1.0, Some(view), None, true).unwrap();
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let updated =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read updated texture");
        assert!((0..64).any(|y| (0..64).any(|x| updated.pixel(x, y) != image.pixel(x, y))));
        viewer.canvas = Canvas::new();
        viewer.canvas.set_show_grid(false);
        viewer.canvas.set_view_size(64.0, 64.0);
        let preview = viewer.canvas.placement_preview("Resistor").unwrap();
        viewer
            .draw(64, 64, 1.0, None, Some(&preview), false)
            .unwrap();
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let preview_image =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read preview texture");
        let preview_pixels = (0..64)
            .flat_map(|y| (0..64).map(move |x| (x, y)))
            .filter(|&(x, y)| preview_image.pixel(x, y) != image.pixel(x, y))
            .count();
        assert!(preview_pixels > 20, "placement preview was not visible");

        let circuit_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("divider.sim1");
        viewer.canvas = Canvas::empty();
        viewer.source = Some(viewer.canvas.to_circ1());
        assert!(
            viewer
                .canvas
                .add_component_at("Resistor", Point::zero())
                .items
        );
        viewer.request_open(circuit_path.clone());
        assert!(matches!(
            viewer.pending_action,
            Some(PendingAction::Open(_))
        ));
        let dialog_ctx = egui::Context::default();
        let dialog_frame = |viewer: &mut Viewer, events| {
            dialog_ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 480.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| viewer.show_save_dialogs(ctx),
            )
        };
        let click = |pos, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        dialog_frame(&mut viewer, vec![]);
        let output = dialog_frame(&mut viewer, vec![]);
        text_position(&output, "Save");
        let unsaved = viewer.canvas.to_circ1();
        viewer.finish_save_as(&dialog_ctx, None);
        assert!(viewer.pending_action.is_some());
        assert_eq!(viewer.canvas.to_circ1(), unsaved);
        assert!(viewer.canvas.is_modified());
        let saved_path = env::temp_dir().join(format!(
            "cs-egui-first-save-{}-{}.circ1",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        viewer.finish_save_as(&dialog_ctx, Some(saved_path.with_extension("invalid")));
        assert!(viewer.save_error.is_some());
        assert!(viewer.pending_action.is_some());
        assert_eq!(viewer.canvas.to_circ1(), unsaved);
        viewer.finish_save_as(&dialog_ctx, Some(saved_path.clone()));
        assert!(saved_path.is_file(), "{:?}", viewer.save_error);
        assert!(viewer.pending_action.is_none());
        assert_eq!(viewer.canvas.file_path(), circuit_path.to_str());
        fs::remove_file(saved_path).unwrap();
        viewer.canvas.set_show_grid(false);
        viewer.canvas.set_project_dir(Some("old-project".into()));
        viewer.request_new();
        assert!(viewer.pending_action.is_none());
        assert!(viewer.canvas.file_path().is_none());
        assert!(viewer.canvas.project_dir().is_none());
        assert!(viewer.canvas.scene().is_empty());
        assert!(!viewer.canvas.show_grid());
        assert!(!viewer.canvas.can_undo());
        assert!(!viewer.canvas.is_modified());
        assert_eq!(
            viewer.source.as_deref(),
            Some(viewer.canvas.to_circ1().as_str())
        );
        viewer.canvas.add_component_at("Resistor", Point::zero());
        let unsaved_new = viewer.canvas.to_circ1();
        viewer.request_new();
        assert!(matches!(viewer.pending_action, Some(PendingAction::New)));
        dialog_frame(&mut viewer, vec![]);
        let output = dialog_frame(&mut viewer, vec![]);
        let cancel_button = text_position(&output, "Cancel");
        dialog_frame(&mut viewer, click(cancel_button, true));
        dialog_frame(&mut viewer, click(cancel_button, false));
        assert!(viewer.pending_action.is_none());
        assert_eq!(viewer.canvas.to_circ1(), unsaved_new);
        viewer.request_new();
        let saved_path = env::temp_dir().join(format!(
            "cs-egui-new-before-reset-{}-{}.circ1",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        viewer.finish_save_as(&dialog_ctx, Some(saved_path.clone()));
        assert!(saved_path.is_file(), "{:?}", viewer.save_error);
        assert!(viewer.pending_action.is_none());
        assert!(viewer.canvas.scene().is_empty());
        assert!(viewer.canvas.file_path().is_none());
        let mut saved = Canvas::empty();
        load_circuit(&mut saved, &saved_path).unwrap();
        assert_eq!(saved.scene().items().len(), 1);
        fs::remove_file(saved_path).unwrap();
        viewer.canvas.add_component_at("Resistor", Point::zero());
        viewer.request_new();
        dialog_frame(&mut viewer, vec![]);
        let output = dialog_frame(&mut viewer, vec![]);
        let discard_button = text_position(&output, "Discard");
        dialog_frame(&mut viewer, click(discard_button, true));
        dialog_frame(&mut viewer, click(discard_button, false));
        assert!(viewer.pending_action.is_none());
        assert!(viewer.canvas.scene().is_empty());
        assert!(!viewer.canvas.is_modified());
        viewer.canvas.add_component_at("Resistor", Point::zero());
        let shortcut_path = env::temp_dir().join(format!(
            "cs-egui-shortcut-{}-{}.circ1",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        viewer.save_circuit_as(&shortcut_path).unwrap();
        viewer
            .canvas
            .try_set_prop_text_for("Resistor-1", "Resistance".into(), "2 kΩ".into())
            .unwrap();
        viewer.document_modified = viewer.canvas.is_modified();
        let shortcut_ctx = egui::Context::default();
        let mut egui_frame = eframe::Frame::_new_kittest();
        let shortcut_input = |key| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 480.0),
            )),
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers {
                    ctrl: true,
                    command: true,
                    ..Default::default()
                },
            }],
            ..Default::default()
        };
        let _ = shortcut_ctx.run(shortcut_input(egui::Key::S), |ctx| {
            eframe::App::update(&mut viewer, ctx, &mut egui_frame);
        });
        assert!(!viewer.canvas.is_modified());
        let mut saved = Canvas::empty();
        load_circuit(&mut saved, &shortcut_path).unwrap();
        assert_eq!(
            saved.scene().items()[0]
                .kind
                .get_prop_text("Resistance")
                .as_deref(),
            Some("2 kΩ")
        );
        viewer
            .canvas
            .try_set_prop_text_for("Resistor-1", "Resistance".into(), "3 kΩ".into())
            .unwrap();
        viewer.document_modified = viewer.canvas.is_modified();
        let _ = shortcut_ctx.run(shortcut_input(egui::Key::N), |ctx| {
            eframe::App::update(&mut viewer, ctx, &mut egui_frame);
        });
        assert!(matches!(viewer.pending_action, Some(PendingAction::New)));
        assert_eq!(viewer.canvas.file_path(), shortcut_path.to_str());
        viewer.pending_action = None;
        fs::remove_file(shortcut_path).unwrap();
        viewer.open_file(&circuit_path);
        assert!(viewer.open_error.is_none());
        assert_eq!(viewer.canvas.file_path(), circuit_path.to_str());
        assert!(viewer.fit_on_first_frame);
        let opened = viewer.canvas.to_circ1();
        viewer.import_dialog = Some(ImportDialog {
            path: circuit_path.join("missing"),
            error: None,
        });
        let import_frame = |viewer: &mut Viewer, events| {
            dialog_ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 480.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| viewer.show_import_dialog(ctx),
            )
        };
        import_frame(&mut viewer, vec![]);
        let output = import_frame(&mut viewer, vec![]);
        let import_button = text_position(&output, "Import");
        import_frame(&mut viewer, click(import_button, true));
        import_frame(&mut viewer, click(import_button, false));
        assert!(viewer.import_dialog.as_ref().unwrap().error.is_some());
        assert_eq!(viewer.canvas.to_circ1(), opened);
        viewer.import_dialog.as_mut().unwrap().path = circuit_path.clone();
        let output = import_frame(&mut viewer, vec![]);
        let import_button = text_position(&output, "Import");
        import_frame(&mut viewer, click(import_button, true));
        import_frame(&mut viewer, click(import_button, false));
        assert!(viewer.import_dialog.is_none());
        assert!(viewer.document_modified);
        assert_eq!(viewer.canvas.scene().items().len(), 10);
        viewer.canvas.undo();
        viewer.document_modified = viewer.canvas.is_modified();
        assert_eq!(viewer.canvas.to_circ1(), opened);
        assert!(!viewer.document_modified);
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
        assert_eq!(
            viewer
                .draw(64, 64, 1.0, None, None, false)
                .expect("draw circuit"),
            id
        );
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
            show_grid: viewer.canvas.show_grid(),
            show_component_rect: viewer.canvas.show_component_rect(),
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
        assert_eq!(
            viewer
                .draw(64, 64, 1.0, Some(live_view), None, false)
                .unwrap(),
            id
        );
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let live_image =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read live texture");
        assert!(
            (0..64).any(|y| (0..64).any(|x| live_image.pixel(x, y) != image.pixel(x, y))),
            "live circuit was not visible"
        );
        viewer.simulation_frame.as_mut().unwrap().scene = Scene::new();
        viewer
            .draw(64, 64, 1.0, Some(live_view), None, true)
            .unwrap();
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let cached_live =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read cached frame");
        assert!(
            (0..64).all(|y| (0..64).all(|x| cached_live.pixel(x, y) == live_image.pixel(x, y)))
        );
        viewer.simulation_frame_revision += 1;
        viewer
            .draw(64, 64, 1.0, Some(live_view), None, true)
            .unwrap();
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let next_live =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read next frame");
        assert!((0..64).any(|y| (0..64).any(|x| next_live.pixel(x, y) != live_image.pixel(x, y))));
        let info_ctx = egui::Context::default();
        let mut info_frame = eframe::Frame::_new_kittest();
        let mut draw_info = |viewer: &mut Viewer, events| {
            info_ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| eframe::App::update(viewer, ctx, &mut info_frame),
            )
        };
        let _ = draw_info(&mut viewer, vec![]);
        let output = draw_info(&mut viewer, vec![]);
        assert!(painted_text(&output).contains(&i18n::tr("Current Flow Animation Speed")));
        let button = text_position(&output, &i18n::tr("Simulation Info"));
        let _ = draw_info(&mut viewer, click(button, true));
        let output = draw_info(&mut viewer, click(button, false));
        assert!(!painted_text(&output).contains(&i18n::tr("Current Flow Animation Speed")));
        let _ = draw_info(&mut viewer, click(button, true));
        let _ = draw_info(&mut viewer, click(button, false));
        let output = draw_info(&mut viewer, vec![]);
        assert!(painted_text(&output).contains(&i18n::tr("Current Flow Animation Speed")));
        let canvas_rect = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id == id => Some(mesh.calc_bounds()),
                _ => None,
            })
            .expect("canvas image");
        let pointer = canvas_rect.left_bottom() + egui::vec2(30.0, -30.0);
        let _ = draw_info(&mut viewer, vec![egui::Event::PointerMoved(pointer)]);
        let output = draw_info(&mut viewer, vec![]);
        let position = canvas_coordinates(&viewer.canvas, canvas_rect, pointer);
        assert_eq!(viewer.canvas_cursor, Some(position));
        assert!(
            painted_text(&output).contains(&format!("X {:.0}  Y {:.0}", position.x, position.y))
        );
        let _ = draw_info(&mut viewer, vec![egui::Event::PointerGone]);
        let output = draw_info(&mut viewer, vec![]);
        assert!(painted_text(&output).contains(&"X —  Y —".to_owned()));
        thread::sleep(Duration::from_millis(1050));
        let _ = draw_info(&mut viewer, vec![]);
        let output = draw_info(&mut viewer, vec![]);
        let text = painted_text(&output);
        let gui_load = text
            .iter()
            .position(|label| *label == i18n::tr("GUI Load:"))
            .unwrap();
        assert_ne!(text[gui_load + 1], "—");
        viewer.ac_sweep.open = true;
        let _ = draw_info(&mut viewer, vec![]);
        let output = draw_info(&mut viewer, vec![]);
        assert!(painted_text(&output).contains(&i18n::tr("Run Sweep")));
        assert!(painted_text(&output).contains(&i18n::tr(
            "The sweep uses the editor circuit, not live simulation state."
        )));
        viewer.ac_sweep.open = false;
        viewer.dc_sweep.open = true;
        let _ = draw_info(&mut viewer, vec![]);
        let output = draw_info(&mut viewer, vec![]);
        assert!(painted_text(&output).contains(&i18n::tr("Primary Source:")));
        assert!(painted_text(&output).contains(&i18n::tr(
            "The sweep uses the editor circuit, not live simulation state."
        )));
        viewer.dc_sweep.open = false;
        let original_logic = viewer.canvas.circ_settings().animate_logic;
        let original_current = viewer.canvas.circ_settings().animate_curr;
        viewer.set_animations(!original_logic, original_current);
        assert_eq!(viewer.canvas.circ_settings().animate_logic, !original_logic);
        assert!(viewer.document_modified);
        let (sender, receiver) = std::sync::mpsc::channel();
        viewer
            .simulation
            .as_ref()
            .unwrap()
            .inspect(move |canvas| {
                sender
                    .send((
                        canvas.circ_settings().animate_logic,
                        canvas.circ_settings().animate_curr,
                    ))
                    .unwrap();
            })
            .unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
            (!original_logic, original_current)
        );
        viewer.set_animations(original_logic, original_current);
        viewer.canvas.undo();
        viewer.canvas.undo();
        viewer.document_modified = viewer.canvas.is_modified();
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

        viewer.start_simulation(&ctx);
        assert!(viewer.simulation.is_some());
        viewer.request_new();
        assert!(matches!(viewer.pending_action, Some(PendingAction::New)));
        let deadline = Instant::now() + Duration::from_secs(10);
        while viewer.simulation.is_some() {
            viewer.poll_simulation(&ctx);
            assert!(Instant::now() < deadline, "timed out stopping worker");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(viewer.pending_action.is_none());
        assert!(viewer.canvas.scene().is_empty());
        assert!(viewer.canvas.file_path().is_none());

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
        viewer.request_new();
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
        assert!(matches!(viewer.pending_action, Some(PendingAction::New)));
        assert_eq!(viewer.canvas.scene().items().len(), 1);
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
        assert!(matches!(viewer.pending_action, Some(PendingAction::Close)));
        assert!(!viewer.allow_close);

        assert_eq!(
            viewer
                .draw(32, 32, 1.0, None, None, false)
                .expect("draw resized frame"),
            id
        );
        assert!(viewer.draw(0, 32, 1.0, None, None, false).is_err());
        assert!(viewer.render_state.renderer.read().texture(&id).is_some());
        let state = viewer.render_state.clone();
        drop(viewer);
        assert!(state.renderer.read().texture(&id).is_none());
    }
}
