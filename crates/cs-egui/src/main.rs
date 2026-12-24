use std::collections::VecDeque;
use std::env;
use std::error::Error;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use cs_engine::canvas::scene::Part;
use cs_engine::canvas::{Canvas, Palette, Point, VelloGpu};
use cs_engine::i18n;
use cs_engine::logging::{self, LogEntry};
use cs_engine::settings;
use eframe::egui::{self, TextureId};
use eframe::egui_wgpu::RenderState;
use vello::Scene;
use vello::wgpu::{DownlevelFlags, Texture, TextureView};

mod ac_sweep;
mod app_devices;
mod app_document;
mod app_settings;
mod app_simulation;
mod app_state;
mod app_update;
mod canvas_input;
mod canvas_render;
mod canvas_view;
mod circuit_settings;
mod component_library;
mod dc_sweep;
mod editor_menu;
mod file_actions;
mod instruments;
mod main_menu;
mod media;
mod memory;
mod monitor;
mod package_files;
mod package_pins;
mod peripheral_monitor;
mod properties;
mod simulation;
mod simulation_info;
mod status_bar;

use ac_sweep::AcSweep;
use app_settings::AppSettingsPanel;
use app_state::AppState;
#[cfg(test)]
use canvas_input::EditorTarget;
use canvas_input::{EditorPointer, KeyboardInput};
use circuit_settings::CircuitSettings;
use component_library::ComponentLibrary;
use dc_sweep::DcSweep;
#[cfg(test)]
use editor_menu::{EditorCommand, EditorCommandResult};
use instruments::InstrumentWindows;
use main_menu::{FileAction, MainMenuAction, MainMenuState};
use monitor::{MonitorTab, WatchedRegister};
use package_pins::{PinEditor, PinGenerator};
use peripheral_monitor::PeripheralMonitors;
use properties::PropertyEditor;
use simulation::{Frame as SimulationFrame, RegisterSnapshot, View, Worker};
use simulation_info::SimulationInfo;
use status_bar::StatusBar;

const MAX_SIMULATION_LOG_ENTRIES: usize = 1_000;
const REGISTER_REFRESH_INTERVAL: Duration = Duration::from_millis(250);

// Doku ve görünümü birlikte tutmak, egui'nin kullandığı GPU kaynağının ömrünü korur.
struct Target {
    _texture: Texture,
    storage_view: TextureView,
    id: TextureId,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct ImportDialog {
    path: PathBuf,
    error: Option<String>,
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

// Kaydedilmemiş değişiklikler veya çalışan işçi varken belge geçişi ertelenir.
enum PendingAction {
    New,
    Open(PathBuf),
    Close,
}

fn theme_color(rgb: u32) -> egui::Color32 {
    egui::Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Düzenlenebilir belgeyi ve pencerelerin ortak durumunu UI iş parçacığında tutar.
/// Canlı simülasyon kendi Canvas örneğine sahiptir; yalnızca mesajlar ve kareler paylaşılır.
struct Viewer {
    canvas: Canvas,
    app_state: AppState,
    palette: Palette,
    gpu: VelloGpu,
    render_state: RenderState,
    scene: Scene,
    target: Option<Target>,
    cached_canvas: Option<(View, Option<u64>)>,
    last_window_rect: Option<egui::Rect>,
    fit_on_first_frame: bool,
    open_error: Option<String>,
    // Son yüklenen/kaydedilen metin, dışarıdan yapılan dosya değişikliklerini saptar.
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
        app_state: AppState,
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
            app_state,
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
        file_actions::load_circuit(&mut canvas, path)?
    } else {
        canvas.to_circ1()
    });
    let app_state = AppState::load().unwrap_or_else(|error| {
        eprintln!("{error}");
        AppState::default()
    });
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        persist_window: false,
        viewport: app_state.apply_window(egui::ViewportBuilder::default().with_drag_and_drop(true)),
        ..Default::default()
    };
    eframe::run_native(
        "Circuit Simulator - experimental viewer",
        options,
        Box::new(move |cc| {
            let state = cc.wgpu_render_state.clone().ok_or_else(|| {
                io::Error::other("The experimental viewer requires the wgpu renderer")
            })?;
            let viewer = Viewer::new(canvas, state, path.is_some(), source, app_state)
                .map_err(io::Error::other)?;
            Ok(Box::new(viewer))
        }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
