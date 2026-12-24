use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cs_engine::canvas::events::BUTTON_LEFT;
use cs_engine::canvas::scene::Part;
use cs_engine::canvas::vello_draw;
use cs_engine::canvas::{Canvas, Palette, Point};
use cs_engine::mcu::McuSnap;
use cs_engine::settings;
use cs_engine::subcircuit::SubcSearch;
use eframe::egui;
use vello::Scene;

use crate::instruments::{self, Request as InstrumentRequest, Snapshot as InstrumentSnapshot};
use crate::peripheral_monitor::SerialOperation;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub width: u32,
    pub height: u32,
    pub dpr: f64,
    pub logical_width: f64,
    pub logical_height: f64,
    pub center: Point,
    pub zoom: f64,
    pub show_grid: bool,
    pub show_component_rect: bool,
}

pub struct Frame {
    pub scene: Scene,
    pub view: View,
    pub simulated_ps: u64,
    pub average_speed_percent: Option<f64>,
    pub target_speed_percent: f64,
    pub real_speed_percent: Option<f64>,
    pub sim_load_percent: Option<f64>,
    pub fps: Option<f64>,
    pub warning: Option<String>,
}

struct Telemetry {
    reference: Instant,
    reference_ps: u64,
    ticks: u64,
    real_speed_percent: Option<f64>,
    sim_load_percent: Option<f64>,
    fps: Option<f64>,
}

impl Telemetry {
    fn new(now: Instant, simulated_ps: u64) -> Self {
        Self {
            reference: now,
            reference_ps: simulated_ps,
            ticks: 0,
            real_speed_percent: None,
            sim_load_percent: None,
            fps: None,
        }
    }

    fn reset_interval(&mut self, now: Instant, simulated_ps: u64) {
        self.reference = now;
        self.reference_ps = simulated_ps;
        self.ticks = 0;
    }

    fn tick(&mut self, now: Instant, simulated_ps: u64, duration: Duration, interval: Duration) {
        let load = duration.as_secs_f64() / interval.as_secs_f64() * 100.0;
        self.sim_load_percent = Some(self.sim_load_percent.map_or(load, |old| (old + load) * 0.5));
        self.ticks += 1;
        let elapsed = now.duration_since(self.reference).as_secs_f64();
        if elapsed >= 1.0 {
            self.real_speed_percent = Some(
                simulated_ps.saturating_sub(self.reference_ps) as f64 / 1e12 / elapsed * 100.0,
            );
            self.fps = Some(self.ticks as f64 / elapsed);
            self.reset_interval(now, simulated_ps);
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct RegisterValue {
    pub name: String,
    pub address: u16,
    pub value: Option<u8>,
}

#[derive(Debug, PartialEq)]
pub struct RegisterSnapshot {
    pub id: String,
    pub pc: Option<u32>,
    pub status: Option<u8>,
    pub status_bits: Vec<String>,
    pub word_size: u8,
    pub ram: Vec<u8>,
    pub flash: Vec<u16>,
    pub eeprom: Vec<u8>,
    pub registers: Vec<RegisterValue>,
}

impl RegisterSnapshot {
    fn from_mcu(snap: McuSnap) -> Option<Self> {
        if snap.id.is_empty() {
            return None;
        }
        let pc = (!snap.ram.is_empty()).then_some(snap.pc);
        let status = snap.has_status.then_some(snap.status);
        let registers = snap
            .registers
            .into_iter()
            .map(|(name, address)| RegisterValue {
                name,
                address,
                value: snap.ram.get(usize::from(address)).copied(),
            })
            .collect();
        Some(Self {
            id: snap.id,
            pc,
            status,
            status_bits: snap.status_bits,
            word_size: snap.word_size,
            ram: snap.ram,
            flash: snap.flash,
            eeprom: snap.eeprom,
            registers,
        })
    }
}

enum Command {
    View,
    Pointer(Pointer),
    PointerMove(Arc<Mutex<Option<Point>>>),
    Wheel {
        scene: Point,
        delta: f64,
    },
    Key(Key),
    ReleaseKeys,
    CurrentSpeed(i32),
    Animations {
        logic: bool,
        current: bool,
    },
    Registers(Option<String>),
    Memory(String),
    ExportMemory {
        uid: String,
        path: PathBuf,
    },
    Instruments(InstrumentRequest),
    ExportVcd {
        uid: String,
        path: PathBuf,
    },
    SerialPort {
        uid: String,
        operation: SerialOperation,
    },
    Pause,
    Resume,
    Stop,
    #[cfg(test)]
    Inspect(Box<dyn FnOnce(&mut Canvas) + Send>),
}

#[derive(Clone, Copy, Debug)]
pub enum Pointer {
    Press(Point),
    Move(Point),
    Release(Point),
    Cancel,
}

#[derive(Clone, Copy, Debug)]
pub enum Key {
    Press { code: i32, ch: char },
    Release { code: i32 },
}

pub enum Event {
    Started,
    Paused,
    Registers {
        uid: Option<String>,
        snapshot: Option<RegisterSnapshot>,
    },
    Memory {
        uid: String,
        data: Option<Vec<u8>>,
    },
    ExportMemory(Result<PathBuf, String>),
    Instruments(InstrumentSnapshot),
    ExportVcd(Result<PathBuf, String>),
    SerialPort {
        uid: String,
        open: bool,
        operation: SerialOperation,
        error: Option<String>,
    },
    Eeprom(Vec<(String, Vec<u8>)>),
    Failed(String),
    Stopped,
}

/// Düzenleme Canvas'ını taşımadan ayrı iş parçacığıyla komut ve sonuç alışverişi yapar.
/// Kare yuvası yalnızca son görüntüyü tutar; yavaş UI sınırsız kare biriktirmez.
pub struct Worker {
    commands: Sender<Command>,
    events: Receiver<Event>,
    frame: Arc<Mutex<Option<Frame>>>,
    view: Arc<Mutex<Option<View>>>,
    pointer_move: Mutex<Option<Arc<Mutex<Option<Point>>>>>,
    thread: Option<JoinHandle<()>>,
    stopping: bool,
}

impl Worker {
    #[cfg(test)]
    pub fn start(
        source: String,
        path: String,
        ctx: egui::Context,
        main_mcu: Option<String>,
    ) -> io::Result<Self> {
        Self::start_with_search(
            source,
            path,
            ctx,
            main_mcu,
            SubcSearch::default().with_standard_catalog(),
        )
    }

    pub fn start_with_search(
        source: String,
        path: String,
        ctx: egui::Context,
        main_mcu: Option<String>,
        search: SubcSearch,
    ) -> io::Result<Self> {
        let (commands, receiver) = mpsc::channel();
        let (sender, events) = mpsc::channel();
        let frame = Arc::new(Mutex::new(None));
        let worker_frame = Arc::clone(&frame);
        let view = Arc::new(Mutex::new(None));
        let worker_view = Arc::clone(&view);
        let thread = thread::Builder::new()
            .name("cs-egui-simulation".into())
            .spawn(move || {
                run(
                    source,
                    path,
                    main_mcu,
                    search,
                    &ctx,
                    receiver,
                    &sender,
                    &worker_frame,
                    &worker_view,
                );
            })?;
        Ok(Self {
            commands,
            events,
            frame,
            view,
            pointer_move: Mutex::new(None),
            thread: Some(thread),
            stopping: false,
        })
    }

    /// Hızlı görünüm değişikliklerini birleştirerek işçinin eski konumlarla dolmasını önler.
    pub fn set_view(&self, view: View) -> Result<(), String> {
        let mut pending = self
            .view
            .lock()
            .map_err(|_| "Simulation view lock was poisoned".to_string())?;
        let needs_wakeup = pending.replace(view).is_none();
        if needs_wakeup {
            if let Err(error) = self.commands.send(Command::View) {
                *pending = None;
                return Err(format!("Simulation worker disconnected: {error}"));
            }
        }
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), String> {
        if !self.stopping {
            self.stopping = true;
            if self.commands.send(Command::Stop).is_err() && !self.is_finished() {
                return Err("Simulation worker disconnected before stopping".into());
            }
        }
        Ok(())
    }

    pub fn pause(&self) -> Result<(), String> {
        self.commands
            .send(Command::Pause)
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn set_current_speed(&self, slider: i32) -> Result<(), String> {
        self.commands
            .send(Command::CurrentSpeed(slider))
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn set_animations(&self, logic: bool, current: bool) -> Result<(), String> {
        self.commands
            .send(Command::Animations { logic, current })
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn serial_port(&self, uid: String, operation: SerialOperation) -> Result<(), String> {
        self.commands
            .send(Command::SerialPort { uid, operation })
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn pointer(&self, pointer: Pointer) -> Result<(), String> {
        let mut current = self
            .pointer_move
            .lock()
            .map_err(|_| "Simulation pointer lock was poisoned".to_string())?;
        if let Pointer::Move(point) = pointer {
            let slot = current
                .get_or_insert_with(|| Arc::new(Mutex::new(None)))
                .clone();
            let mut pending = slot
                .lock()
                .map_err(|_| "Simulation pointer move lock was poisoned".to_string())?;
            if pending.replace(point).is_none() {
                if let Err(error) = self.commands.send(Command::PointerMove(Arc::clone(&slot))) {
                    *pending = None;
                    return Err(format!("Simulation worker disconnected: {error}"));
                }
            }
        } else {
            *current = None;
            self.commands
                .send(Command::Pointer(pointer))
                .map_err(|error| format!("Simulation worker disconnected: {error}"))?;
        }
        Ok(())
    }

    pub fn resume(&self) -> Result<(), String> {
        self.commands
            .send(Command::Resume)
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn wheel(&self, scene: Point, delta: f64) -> Result<(), String> {
        self.commands
            .send(Command::Wheel { scene, delta })
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn key(&self, key: Key) -> Result<(), String> {
        self.commands
            .send(Command::Key(key))
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn release_keys(&self) -> Result<(), String> {
        self.commands
            .send(Command::ReleaseKeys)
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn request_registers(&self, uid: Option<&str>) -> Result<(), String> {
        self.commands
            .send(Command::Registers(uid.map(str::to_owned)))
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn request_memory(&self, uid: &str) -> Result<(), String> {
        self.commands
            .send(Command::Memory(uid.to_owned()))
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn export_memory(&self, uid: String, path: PathBuf) -> Result<(), String> {
        self.commands
            .send(Command::ExportMemory { uid, path })
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn request_instruments(&self, request: InstrumentRequest) -> Result<(), String> {
        self.commands
            .send(Command::Instruments(request))
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn export_vcd(&self, uid: String, path: PathBuf) -> Result<(), String> {
        self.commands
            .send(Command::ExportVcd { uid, path })
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn is_stopping(&self) -> bool {
        self.stopping
    }

    pub fn next_event(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    #[cfg(test)]
    pub fn inspect(
        &self,
        inspect: impl FnOnce(&mut Canvas) + Send + 'static,
    ) -> Result<(), String> {
        self.commands
            .send(Command::Inspect(Box::new(inspect)))
            .map_err(|error| format!("Simulation worker disconnected: {error}"))
    }

    pub fn take_frame(&self) -> Result<Option<Frame>, String> {
        self.frame
            .lock()
            .map(|mut frame| frame.take())
            .map_err(|_| "Simulation frame lock was poisoned".into())
    }

    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn join(&mut self) -> Result<(), String> {
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| "Simulation worker panicked".to_string())?;
        }
        Ok(())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Err(error) = self.join() {
            eprintln!("{error}");
        }
    }
}

fn notify(sender: &Sender<Event>, ctx: &egui::Context, event: Event) {
    if sender.send(event).is_ok() {
        ctx.request_repaint();
    }
}

fn publish_frame(
    canvas: &Canvas,
    view: View,
    slot: &Mutex<Option<Frame>>,
    ctx: &egui::Context,
    telemetry: &Telemetry,
) -> Result<(), String> {
    let mut scene = Scene::new();
    vello_draw::record(
        &mut scene,
        canvas,
        &Palette::light(),
        view.width,
        view.height,
        view.dpr,
    );
    let frame = Frame {
        scene,
        view,
        simulated_ps: canvas.circ_time(),
        average_speed_percent: canvas.simulation_average_speed_percent(),
        target_speed_percent: canvas.circ_settings().speed_percent(),
        real_speed_percent: telemetry.real_speed_percent,
        sim_load_percent: telemetry.sim_load_percent,
        fps: telemetry.fps,
        warning: canvas.sim_warning().map(str::to_owned),
    };
    *slot
        .lock()
        .map_err(|_| "Simulation frame lock was poisoned".to_string())? = Some(frame);
    ctx.request_repaint();
    Ok(())
}

/// İşçinin Canvas'ı burada oluşturulur; UI'daki düzenleme belgesi iş parçacıkları arasında taşınmaz.
fn run(
    source: String,
    path: String,
    main_mcu: Option<String>,
    search: SubcSearch,
    ctx: &egui::Context,
    commands: Receiver<Command>,
    events: &Sender<Event>,
    frame: &Mutex<Option<Frame>>,
    pending_view: &Mutex<Option<View>>,
) {
    let mut canvas = Canvas::new();
    canvas.set_catalog(search.catalog);
    if let Some(dir) = search.data_dirs.first() {
        let Some(dir) = dir.to_str() else {
            notify(
                events,
                ctx,
                Event::Failed(format!(
                    "Project path is not valid Unicode: {}",
                    dir.display()
                )),
            );
            notify(events, ctx, Event::Stopped);
            return;
        };
        canvas.set_project_dir(Some(dir.to_owned()));
    }
    let path = (!path.is_empty()).then_some(path);
    if let Err(error) = canvas.load_circ1(&source, path) {
        notify(
            events,
            ctx,
            Event::Failed(format!("Cannot load circuit: {error}")),
        );
        notify(events, ctx, Event::Stopped);
        return;
    }
    canvas.set_active_device_id(main_mcu);
    canvas.power_on();
    if let Some(error) = canvas.sim_error() {
        notify(
            events,
            ctx,
            Event::Failed(format!("Simulation error: {error}")),
        );
        canvas.power_off();
        notify(events, ctx, Event::Stopped);
        return;
    }
    notify(events, ctx, Event::Started);
    let fps = settings::get().fps.clamp(1, 100);
    let interval = Duration::from_secs_f64(1.0 / fps as f64);
    let mut deadline = Instant::now() + interval;
    let mut telemetry = Telemetry::new(Instant::now(), canvas.circ_time());
    let mut view = None;
    let mut paused = false;
    let mut pointer_queue = VecDeque::new();
    let mut key_queue = VecDeque::new();
    let mut held_keys = HashSet::new();
    let mut keys_needing_tick = HashSet::new();
    let mut interacting = false;
    let mut needs_tick = false;
    let mut pending_release = None;
    let mut instrument_request = InstrumentRequest::default();
    'worker: loop {
        while let Some(key) = key_queue.front().copied() {
            if let Key::Release { code } = key {
                if !paused && keys_needing_tick.contains(&code) {
                    break;
                }
            }
            key_queue.pop_front();
            match key {
                Key::Press { code, ch } => {
                    canvas.component_key_press(code, ch);
                    held_keys.insert(code);
                    if !paused {
                        keys_needing_tick.insert(code);
                    }
                }
                Key::Release { code } => {
                    canvas.key_release(code, 0, "", false);
                    held_keys.remove(&code);
                    keys_needing_tick.remove(&code);
                }
            }
            if let Some(error) = canvas.sim_error() {
                notify(
                    events,
                    ctx,
                    Event::Failed(format!("Simulation error: {error}")),
                );
                break 'worker;
            }
            if let Some(view) = view {
                if let Err(error) = publish_frame(&canvas, view, frame, ctx, &telemetry) {
                    notify(events, ctx, Event::Failed(error));
                    break 'worker;
                }
            }
        }
        while pending_release.is_none() {
            let Some(pointer) = pointer_queue.pop_front() else {
                break;
            };
            match pointer {
                Pointer::Press(scene) => {
                    if interacting {
                        canvas.mouse_cancel();
                    }
                    interacting = canvas.mouse_press_interactive(scene);
                    needs_tick = interacting && !paused;
                }
                Pointer::Release(scene) if interacting && needs_tick => {
                    // Keep even a quick click active for one simulation tick.
                    pending_release = Some(scene);
                    continue;
                }
                Pointer::Release(scene) if interacting => {
                    let point = canvas.viewport().map_from_circuit(scene);
                    canvas.mouse_release(BUTTON_LEFT, point.x, point.y, 0);
                    interacting = false;
                }
                Pointer::Move(scene) if interacting => {
                    let point = canvas.viewport().map_from_circuit(scene);
                    canvas.mouse_move_interactive(point.x, point.y);
                }
                Pointer::Move(_) => {}
                Pointer::Release(_) | Pointer::Cancel => {}
            }
            if let Some(error) = canvas.sim_error() {
                notify(
                    events,
                    ctx,
                    Event::Failed(format!("Simulation error: {error}")),
                );
                break 'worker;
            }
            if let Some(view) = view {
                if let Err(error) = publish_frame(&canvas, view, frame, ctx, &telemetry) {
                    notify(events, ctx, Event::Failed(error));
                    break 'worker;
                }
            }
        }
        let command = if !paused && Instant::now() >= deadline {
            Err(RecvTimeoutError::Timeout)
        } else if paused {
            commands.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            commands.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        };
        match command {
            Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Command::Pause) => {
                if !paused {
                    canvas.pause_sim_deferred();
                    paused = true;
                    needs_tick = false;
                    keys_needing_tick.clear();
                    if let Some(scene) = pending_release.take() {
                        pointer_queue.push_front(Pointer::Release(scene));
                    }
                    if let Some(view) = view {
                        if let Err(error) = publish_frame(&canvas, view, frame, ctx, &telemetry) {
                            notify(events, ctx, Event::Failed(error));
                            break;
                        }
                    }
                    notify(events, ctx, Event::Paused);
                }
            }
            Ok(Command::Resume) => {
                if paused {
                    canvas.resume_sim();
                    if let Some(error) = canvas.sim_error() {
                        notify(
                            events,
                            ctx,
                            Event::Failed(format!("Simulation error: {error}")),
                        );
                        break;
                    }
                    paused = false;
                    telemetry.reset_interval(Instant::now(), canvas.circ_time());
                    needs_tick = interacting;
                    keys_needing_tick.clone_from(&held_keys);
                    deadline = Instant::now() + interval;
                    if let Some(view) = view {
                        if let Err(error) = publish_frame(&canvas, view, frame, ctx, &telemetry) {
                            notify(events, ctx, Event::Failed(error));
                            break;
                        }
                    }
                    notify(events, ctx, Event::Started);
                }
            }
            Ok(Command::Pointer(Pointer::Cancel)) => {
                pointer_queue.clear();
                pending_release = None;
                needs_tick = false;
                if interacting {
                    canvas.mouse_cancel();
                    interacting = false;
                    if let Some(error) = canvas.sim_error() {
                        notify(
                            events,
                            ctx,
                            Event::Failed(format!("Simulation error: {error}")),
                        );
                        break;
                    }
                    if let Some(view) = view {
                        if let Err(error) = publish_frame(&canvas, view, frame, ctx, &telemetry) {
                            notify(events, ctx, Event::Failed(error));
                            break;
                        }
                    }
                }
            }
            Ok(Command::Pointer(pointer)) => pointer_queue.push_back(pointer),
            Ok(Command::ReleaseKeys) => {
                key_queue.clear();
                held_keys.clear();
                keys_needing_tick.clear();
                canvas.release_all_keys();
                if let Some(error) = canvas.sim_error() {
                    notify(
                        events,
                        ctx,
                        Event::Failed(format!("Simulation error: {error}")),
                    );
                    break;
                }
                if let Some(view) = view {
                    if let Err(error) = publish_frame(&canvas, view, frame, ctx, &telemetry) {
                        notify(events, ctx, Event::Failed(error));
                        break;
                    }
                }
            }
            Ok(Command::Key(key)) => key_queue.push_back(key),
            Ok(Command::CurrentSpeed(slider)) => canvas.set_curr_speed_slider(slider),
            Ok(Command::Animations { logic, current }) => {
                let mut settings = canvas.circ_settings().clone();
                settings.animate_logic = logic;
                settings.animate_curr = current;
                canvas.set_circ_settings(settings);
                if let Some(view) = view {
                    if let Err(error) = publish_frame(&canvas, view, frame, ctx, &telemetry) {
                        notify(events, ctx, Event::Failed(error));
                        break;
                    }
                }
            }
            Ok(Command::Registers(uid)) => {
                let snapshot = match uid.as_deref() {
                    Some(uid) => canvas.mcu_snap_for(uid),
                    None => Some(canvas.current_mcu_snap()),
                }
                .and_then(RegisterSnapshot::from_mcu);
                notify(events, ctx, Event::Registers { uid, snapshot });
            }
            Ok(Command::Memory(uid)) => {
                let data = canvas
                    .running_circuit()
                    .and_then(|c| c.component_memory_bytes(&uid));
                notify(events, ctx, Event::Memory { uid, data });
            }
            Ok(Command::ExportMemory { uid, path }) => {
                let result = canvas
                    .running_circuit()
                    .and_then(|c| c.component_memory_bytes(&uid))
                    .ok_or_else(|| format!("Live memory for '{uid}' is unavailable."))
                    .and_then(|data| crate::memory::save(&path, &data).map(|()| path));
                notify(events, ctx, Event::ExportMemory(result));
            }
            Ok(Command::Instruments(request)) => {
                let changed = instrument_request != request;
                let snapshot =
                    instruments::snapshot(&mut canvas, &request, &mut instrument_request);
                notify(events, ctx, Event::Instruments(snapshot));
                if changed {
                    if let Some(view) = view {
                        if let Err(error) = publish_frame(&canvas, view, frame, ctx, &telemetry) {
                            notify(events, ctx, Event::Failed(error));
                            break;
                        }
                    }
                }
            }
            Ok(Command::ExportVcd { uid, path }) => {
                let result = canvas.export_la_vcd_for(&uid).and_then(|vcd| {
                    fs::write(&path, vcd)
                        .map(|()| path.clone())
                        .map_err(|error| format!("{}: {error}", path.display()))
                });
                notify(events, ctx, Event::ExportVcd(result));
            }
            Ok(Command::SerialPort { uid, operation }) => {
                let (open, error) = if let Some(circuit) = canvas.running_circuit_mut() {
                    let result = match operation {
                        SerialOperation::Open => circuit.open_serial_port(&uid),
                        SerialOperation::Close => {
                            circuit.close_serial_port(&uid);
                            Ok(())
                        }
                        SerialOperation::Status => Ok(()),
                    };
                    (
                        circuit.serial_port_is_open(&uid),
                        result.err().map(|error| error.to_string()),
                    )
                } else {
                    (false, Some("Simulation is not running".into()))
                };
                notify(
                    events,
                    ctx,
                    Event::SerialPort {
                        uid,
                        open,
                        operation,
                        error,
                    },
                );
            }
            Ok(Command::PointerMove(slot)) => match slot.lock() {
                Ok(mut pending) => {
                    if let Some(point) = pending.take() {
                        pointer_queue.push_back(Pointer::Move(point));
                    }
                }
                Err(_) => {
                    notify(
                        events,
                        ctx,
                        Event::Failed("Simulation pointer move lock was poisoned".into()),
                    );
                    break;
                }
            },
            Ok(Command::Wheel { scene, delta }) => {
                if canvas.wheel_interactive(scene, delta).is_some() {
                    if let Some(error) = canvas.sim_error() {
                        notify(
                            events,
                            ctx,
                            Event::Failed(format!("Simulation error: {error}")),
                        );
                        break;
                    }
                    if let Some(view) = view {
                        if let Err(error) = publish_frame(&canvas, view, frame, ctx, &telemetry) {
                            notify(events, ctx, Event::Failed(error));
                            break;
                        }
                    }
                }
            }
            #[cfg(test)]
            Ok(Command::Inspect(inspect)) => inspect(&mut canvas),
            Ok(Command::View) => {
                let next = match pending_view.lock() {
                    Ok(mut pending) => pending.take(),
                    Err(_) => {
                        notify(
                            events,
                            ctx,
                            Event::Failed("Simulation view lock was poisoned".into()),
                        );
                        break;
                    }
                };
                let Some(next) = next else {
                    continue;
                };
                canvas.set_view_size(next.logical_width, next.logical_height);
                canvas.set_zoom(next.zoom);
                canvas.set_center(next.center.x, next.center.y);
                canvas.set_show_grid(next.show_grid);
                canvas.set_show_component_rect(next.show_component_rect);
                view = Some(next);
                if let Err(error) = publish_frame(&canvas, next, frame, ctx, &telemetry) {
                    notify(events, ctx, Event::Failed(error));
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                let tick_start = Instant::now();
                let change = canvas.tick();
                let now = Instant::now();
                telemetry.tick(
                    now,
                    canvas.circ_time(),
                    now.duration_since(tick_start),
                    interval,
                );
                needs_tick = false;
                keys_needing_tick.clear();
                if let Some(scene) = pending_release.take() {
                    pointer_queue.push_front(Pointer::Release(scene));
                }
                if let Some(error) = canvas.sim_error() {
                    notify(
                        events,
                        ctx,
                        Event::Failed(format!("Simulation error: {error}")),
                    );
                    break;
                }
                if !canvas.sim_running() {
                    notify(
                        events,
                        ctx,
                        Event::Failed("Simulation stopped unexpectedly".into()),
                    );
                    break;
                }
                if change.pause_sim || canvas.sim_paused() {
                    canvas.pause_sim_deferred();
                    paused = true;
                    notify(events, ctx, Event::Paused);
                }
                if let Some(view) = view {
                    if let Err(error) = publish_frame(&canvas, view, frame, ctx, &telemetry) {
                        notify(events, ctx, Event::Failed(error));
                        break;
                    }
                }
                let now = Instant::now();
                deadline += interval;
                if deadline <= now {
                    deadline = now + interval.min(Duration::from_millis(1));
                }
            }
        }
    }
    canvas.power_off();
    let eeprom = canvas
        .scene()
        .items()
        .iter()
        .filter_map(|item| match &item.kind {
            Part::Mcu(mcu) if mcu.save_eepr && !mcu.mcu.device.eeprom().is_empty() => {
                Some((item.id.clone(), mcu.mcu.device.eeprom().to_vec()))
            }
            _ => None,
        })
        .collect();
    notify(events, ctx, Event::Eeprom(eeprom));
    notify(events, ctx, Event::Stopped);
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process;
    use std::time::{SystemTime, UNIX_EPOCH};

    use cs_engine::canvas;
    use cs_engine::elements::Kind;

    use super::*;

    const INTERACTIVE_CIRCUIT: &str = r#"<circuit version="1.0.0">
<item itemtype="FixedVolt" CircId="V-1" Pos="-80,0" Voltage="5 V" />
<item itemtype="Push" CircId="Push-1" Pos="0,0" Key="f" />
<item itemtype="Push" CircId="Push-2" Pos="400,0" Key="g" />
<item itemtype="Switch" CircId="Switch-1" Pos="160,0" Checked="false" Key="s" />
<item itemtype="Resistor" CircId="R-1" Pos="80,0" Resistance="1000 Ω" />
<item itemtype="Ground" CircId="G-1" Pos="120,0" />
<item itemtype="KY023" CircId="Joy-1" Pos="240,0" />
<item itemtype="TouchPad" CircId="Touch-1" Pos="600,0" />
<item itemtype="Resistor" CircId="R-2" Pos="320,0" Resistance="1000000 Ω" />
<item itemtype="Ground" CircId="G-2" Pos="360,0" />
<item itemtype="Connector" CircId="c1" startpinid="V-1-outnod" endpinid="Push-1-lPin0" pointList="-80,0,-16,0" />
<item itemtype="Connector" CircId="c2" startpinid="Push-1-rPin0" endpinid="R-1-lPin" pointList="16,0,64,0" />
<item itemtype="Connector" CircId="c3" startpinid="R-1-rPin" endpinid="G-1-Gnd" pointList="96,0,120,0" />
<item itemtype="Connector" CircId="c4" startpinid="Joy-1-vrx" endpinid="R-2-lPin" pointList="228,36,304,0" />
<item itemtype="Connector" CircId="c5" startpinid="R-2-rPin" endpinid="G-2-Gnd" pointList="336,0,360,0" />
</circuit>"#;

    fn inspect(worker: &Worker) -> (bool, bool, f64, u64, Point, Point) {
        let (sender, receiver) = mpsc::channel();
        worker
            .commands
            .send(Command::Inspect(Box::new(move |canvas| {
                let push = canvas.scene().item_by_id("Push-1").unwrap();
                let switch = canvas.scene().item_by_id("Switch-1").unwrap();
                let resistor = canvas.scene().item_by_id("R-1").unwrap();
                sender
                    .send((
                        push.pressed(),
                        switch.closed(),
                        canvas.pin_voltage("R-1-lPin").unwrap_or(0.0),
                        canvas.circ_time(),
                        resistor.position(),
                        push.position(),
                    ))
                    .unwrap();
            })))
            .unwrap();
        receiver.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn wait_event(worker: &Worker, expected: fn(&Event) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let event = worker
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("timed out waiting for simulation event");
            if let Event::Failed(error) = &event {
                panic!("simulation failed: {error}");
            }
            if expected(&event) {
                return;
            }
        }
    }

    fn wait_frame(worker: &Worker, view: View, after_ps: u64) -> Frame {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(frame) = worker.take_frame().expect("get simulation frame") {
                if frame.view == view && frame.simulated_ps >= after_ps {
                    return frame;
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for frame");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn view(center_x: f64) -> View {
        View {
            width: 120,
            height: 80,
            dpr: 1.0,
            logical_width: 120.0,
            logical_height: 80.0,
            center: Point::new(center_x, 0.0),
            zoom: 1.0,
            show_grid: true,
            show_component_rect: false,
        }
    }

    #[test]
    fn worker_applies_canvas_display_preferences_while_running_and_paused() {
        let source = r#"<circuit version="1.0.0">
<item itemtype="Resistor" CircId="R-1" Resistance="1 kΩ" />
</circuit>"#;
        let mut worker =
            Worker::start(source.into(), String::new(), egui::Context::default(), None).unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        for paused in [false, true] {
            if paused {
                worker.pause().unwrap();
                wait_event(&worker, |event| matches!(event, Event::Paused));
            }
            let mut selected = view(0.0);
            selected.show_grid = paused;
            selected.show_component_rect = !paused;
            worker.set_view(selected).unwrap();
            let (sender, receiver) = mpsc::channel();
            worker
                .inspect(move |canvas| {
                    sender
                        .send((canvas.show_grid(), canvas.show_component_rect()))
                        .unwrap();
                })
                .unwrap();
            assert_eq!(
                receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
                (paused, !paused)
            );
        }
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn worker_opens_closes_and_reports_serial_ports() {
        let source = r#"<circuit version="1.0.0">
<item itemtype="SerialPort" CircId="Port-test" Port="loopback" />
<item itemtype="SerialPort" CircId="Port-empty" Port="" />
</circuit>"#;
        let mut worker =
            Worker::start(source.into(), String::new(), egui::Context::default(), None).unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        worker
            .serial_port("Port-test".into(), SerialOperation::Open)
            .unwrap();
        wait_event(
            &worker,
            |event| matches!(event, Event::SerialPort { uid, open: true, error: None, .. } if uid == "Port-test"),
        );
        worker
            .serial_port("Port-empty".into(), SerialOperation::Open)
            .unwrap();
        wait_event(
            &worker,
            |event| matches!(event, Event::SerialPort { uid, open: false, error: Some(_), .. } if uid == "Port-empty"),
        );
        worker
            .serial_port("Port-test".into(), SerialOperation::Close)
            .unwrap();
        wait_event(
            &worker,
            |event| matches!(event, Event::SerialPort { uid, open: false, error: None, .. } if uid == "Port-test"),
        );
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn register_snapshot_preserves_values_and_unavailable_addresses() {
        assert_eq!(RegisterSnapshot::from_mcu(McuSnap::default()), None);
        let snap = McuSnap {
            id: "MCU-1".into(),
            pc: 0x1234,
            has_status: true,
            status: 0x81,
            status_bits: vec!["C".into(), "Z".into()],
            word_size: 2,
            ram: vec![0x11, 0xA5],
            flash: vec![0x1234, 0x5678],
            eeprom: vec![0x99],
            registers: vec![("PORT".into(), 1), ("MISSING".into(), 4)],
            ..Default::default()
        };
        let registers = RegisterSnapshot::from_mcu(snap).unwrap();
        assert_eq!(registers.pc, Some(0x1234));
        assert_eq!(registers.status, Some(0x81));
        assert_eq!(registers.status_bits, ["C", "Z"]);
        assert_eq!(registers.word_size, 2);
        assert_eq!(registers.ram, [0x11, 0xA5]);
        assert_eq!(registers.flash, [0x1234, 0x5678]);
        assert_eq!(registers.eeprom, [0x99]);
        assert_eq!(registers.registers[0].value, Some(0xA5));
        assert_eq!(registers.registers[1].value, None);
        assert_eq!(
            RegisterSnapshot::from_mcu(McuSnap::from_qemu("QEMU-1", 0))
                .unwrap()
                .pc,
            None
        );
    }

    #[test]
    fn worker_reads_the_requested_mcu_without_falling_back_to_the_first() {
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
        let source = r#"<circuit version="1.0.0">
<item itemtype="Mcu" CircId="mega328-1" Frequency="1 MHz" savePGM="true" pgm="59909,47365,53247," />
<item itemtype="Mcu" CircId="mega328-2" Frequency="1 MHz" savePGM="true" pgm="58634,47365,53247," />
<item itemtype="Resistor" CircId="Resistor-1" />
</circuit>"#;
        let mut canvas = Canvas::new();
        canvas
            .load_circ1(source, Some(path.to_string_lossy().into_owned()))
            .unwrap();
        assert_eq!(canvas.mcu_snap_for("mega328-1").unwrap().flash[0], 0xEA05);
        assert_eq!(canvas.mcu_snap_for("mega328-2").unwrap().flash[0], 0xE50A);
        assert_eq!(canvas.current_mcu_snap().id, "mega328-1");
        assert!(canvas.mcu_snap_for("missing").is_none());
        assert!(canvas.mcu_snap_for("Resistor-1").is_none());

        let mut worker = Worker::start(
            source.into(),
            path.to_string_lossy().into_owned(),
            egui::Context::default(),
            Some("mega328-2".into()),
        )
        .unwrap();
        worker.set_view(view(0.0)).unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        wait_frame(&worker, view(0.0), 1_000_000_000);
        worker.request_registers(Some("mega328-2")).unwrap();
        let event = worker.events.recv_timeout(Duration::from_secs(10)).unwrap();
        let Event::Registers {
            uid,
            snapshot: Some(snapshot),
        } = event
        else {
            panic!("expected running MCU registers");
        };
        assert_eq!(uid.as_deref(), Some("mega328-2"));
        assert_eq!(snapshot.id, "mega328-2");
        assert_eq!(snapshot.flash[0], 0xE50A);
        worker.pause().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Paused));
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                sender
                    .send(canvas.active_device_id().map(str::to_owned))
                    .unwrap();
            })
            .unwrap();
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .as_deref(),
            Some("mega328-2")
        );
        for (uid, expected) in [
            ("mega328-2", Some(0x5A)),
            ("mega328-1", Some(0xA5)),
            ("missing", None),
            ("Resistor-1", None),
        ] {
            worker.request_registers(Some(uid)).unwrap();
            let event = worker.events.recv_timeout(Duration::from_secs(10)).unwrap();
            let Event::Registers {
                uid: target,
                snapshot,
            } = event
            else {
                panic!("expected MCU registers");
            };
            assert_eq!(target.as_deref(), Some(uid));
            if let Some(expected) = expected {
                let snapshot = snapshot.expect("target MCU");
                assert_eq!(snapshot.id, uid);
                assert_eq!(
                    snapshot
                        .registers
                        .iter()
                        .find(|r| r.name == "PORTB")
                        .unwrap()
                        .value,
                    Some(expected)
                );
            } else {
                assert!(snapshot.is_none());
            }
        }
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn worker_returns_live_registers_while_paused() {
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
        let source = r#"<circuit version="1.0.0">
<item itemtype="Mcu" CircId="mega328-1" Frequency="1 MHz" savePGM="true" pgm="59909,47365,53247," />
</circuit>"#;
        let mut worker = Worker::start(
            source.into(),
            path.to_string_lossy().into_owned(),
            egui::Context::default(),
            None,
        )
        .unwrap();
        worker.set_view(view(0.0)).unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        wait_frame(&worker, view(0.0), 1_000_000_000);
        worker.pause().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Paused));
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                let snap = canvas.current_mcu_snap();
                let address = snap
                    .registers
                    .iter()
                    .find(|(name, _)| name == "SREG")
                    .expect("SREG register")
                    .1;
                sender
                    .send((snap.id, snap.pc, address, snap.ram[usize::from(address)]))
                    .unwrap();
            })
            .unwrap();
        let (id, pc, address, value) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        worker.request_registers(None).unwrap();
        let event = worker.events.recv_timeout(Duration::from_secs(10)).unwrap();
        let Event::Registers {
            snapshot: Some(snap),
            ..
        } = event
        else {
            panic!("expected MCU registers");
        };
        assert_eq!(snap.id, id);
        assert_eq!(snap.pc, Some(pc));
        let sreg = snap.registers.iter().find(|r| r.name == "SREG").unwrap();
        assert_eq!((sreg.address, sreg.value), (address, Some(value)));
        let portb = snap.registers.iter().find(|r| r.name == "PORTB").unwrap();
        assert_eq!(portb.value, Some(0xA5));
        assert_eq!(snap.word_size, 2);
        assert_eq!(&snap.flash[..3], &[0xEA05, 0xB905, 0xCFFF]);
        assert_eq!(snap.ram[usize::from(portb.address)], 0xA5);
        assert!(!snap.eeprom.is_empty());
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn worker_reads_and_exports_live_memory_while_running_and_paused() {
        let source = r#"<circuit version="1.0.0">
<item itemtype="Memory" CircId="Memory-1" AddrBits="4" DataBits="8" Mem="11" />
</circuit>"#;
        let mut worker =
            Worker::start(source.into(), String::new(), egui::Context::default(), None).unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                let changed = canvas
                    .running_circuit_mut()
                    .unwrap()
                    .set_component_memory_byte("Memory-1", 0, 0xA5);
                sender.send(changed).unwrap();
            })
            .unwrap();
        assert!(receiver.recv_timeout(Duration::from_secs(10)).unwrap());
        for paused in [false, true] {
            if paused {
                worker.pause().unwrap();
                wait_event(&worker, |event| matches!(event, Event::Paused));
            }
            worker.request_memory("Memory-1").unwrap();
            let event = worker.events.recv_timeout(Duration::from_secs(10)).unwrap();
            let Event::Memory {
                uid,
                data: Some(data),
            } = event
            else {
                panic!("expected live memory");
            };
            assert_eq!(uid, "Memory-1");
            assert_eq!(data[0], 0xA5);
        }
        worker.request_memory("missing").unwrap();
        assert!(matches!(
            worker.events.recv_timeout(Duration::from_secs(10)).unwrap(),
            Event::Memory { data: None, .. }
        ));
        let path = std::env::temp_dir().join(format!(
            "cs-egui-live-memory-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        worker
            .export_memory("Memory-1".into(), path.clone())
            .unwrap();
        let event = worker.events.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(event, Event::ExportMemory(Ok(_))));
        assert_eq!(fs::read(&path).unwrap()[0], 0xA5);
        fs::remove_file(path).unwrap();
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn worker_preserves_pin_inversion() {
        let mut canvas = Canvas::empty();
        canvas.add_component_at("AndGate", Point::zero());
        let uid = canvas.scene().items()[0].id.clone();
        canvas
            .edit_pin_inverted(&format!("{uid}-in0"), true)
            .unwrap();
        let mut worker = Worker::start(
            canvas.to_circ1(),
            String::new(),
            egui::Context::default(),
            None,
        )
        .unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                let component = canvas.running_circuit().unwrap().comp(&uid).unwrap();
                let Kind::Gate(gate) = &component.kind else {
                    panic!("expected gate")
                };
                sender
                    .send((gate.inputs[0].inverted, gate.inputs[1].inverted))
                    .unwrap();
            })
            .unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
            (true, false)
        );
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn worker_uses_the_selected_sd_image_and_ejects_it() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("cs-egui-sd-worker-{}-{unique}.img", process::id()));
        fs::write(&path, [0x12; 512]).unwrap();
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_sdcard(0.0, 0.0);
        crate::file_actions::apply_sd_card_action(&mut canvas, &uid, Some(&path), false).unwrap();
        let source = canvas.to_circ1();
        let mut worker =
            Worker::start(source, String::new(), egui::Context::default(), None).unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        let (sender, receiver) = mpsc::channel();
        let target = uid.clone();
        worker
            .inspect(move |canvas| {
                let component = canvas
                    .running_circuit_mut()
                    .unwrap()
                    .comp_mut(&target)
                    .unwrap();
                let Kind::SdCard { spi, .. } = &mut component.kind else {
                    panic!("expected SD card");
                };
                let previous = spi.memory[0];
                spi.try_write_sector(0, &[0xA5; 512]).unwrap();
                sender.send((spi.card_inserted, previous)).unwrap();
            })
            .unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
            (true, 0x12)
        );
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
        assert_eq!(fs::read(&path).unwrap()[0], 0xA5);

        crate::file_actions::apply_sd_card_action(&mut canvas, &uid, None, false).unwrap();
        let mut worker = Worker::start(
            canvas.to_circ1(),
            String::new(),
            egui::Context::default(),
            None,
        )
        .unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                let component = canvas.running_circuit().unwrap().comp(&uid).unwrap();
                let Kind::SdCard { spi, .. } = &component.kind else {
                    panic!("expected SD card");
                };
                sender.send(spi.card_inserted).unwrap();
            })
            .unwrap();
        assert!(!receiver.recv_timeout(Duration::from_secs(10)).unwrap());
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn worker_reports_when_no_mcu_is_present() {
        let mut worker = Worker::start(
            "<circuit version=\"1.0.0\"/>".into(),
            "empty.sim1".into(),
            egui::Context::default(),
            None,
        )
        .unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        worker.request_registers(None).unwrap();
        assert!(matches!(
            worker.events.recv_timeout(Duration::from_secs(10)).unwrap(),
            Event::Registers { snapshot: None, .. }
        ));
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn worker_runs_pauses_resumes_and_stops() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("divider.sim1");
        let source = fs::read_to_string(&path)
            .expect("read circuit")
            .replace("stepsPS=\"1000000\"", "stepsPS=\"500000\"");
        let mut worker = Worker::start(
            source,
            path.to_str().unwrap().into(),
            egui::Context::default(),
            None,
        )
        .expect("start worker");
        worker.set_view(view(0.0)).unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        worker.set_animations(true, false).unwrap();
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                let settings = canvas.circ_settings();
                sender
                    .send((settings.animate_logic, settings.animate_curr))
                    .unwrap();
            })
            .unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
            (true, false)
        );
        worker.set_current_speed(300).unwrap();
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| sender.send(canvas.curr_speed()).unwrap())
            .unwrap();
        assert!(
            (receiver.recv_timeout(Duration::from_secs(10)).unwrap()
                - canvas::curr_speed_from_slider(300))
            .abs()
                < 1e-10
        );
        let mut running = wait_frame(&worker, view(0.0), 1);
        while running.average_speed_percent.is_none() || running.real_speed_percent.is_none() {
            running = wait_frame(&worker, view(0.0), running.simulated_ps + 1);
        }
        assert_eq!(running.target_speed_percent, 50.0);
        assert!(running.average_speed_percent.unwrap().is_finite());
        assert!(running.real_speed_percent.unwrap().is_finite());
        assert!(running.sim_load_percent.unwrap().is_finite());
        assert!(running.fps.unwrap() > 0.0);
        worker.pause().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Paused));
        let _ = worker.take_frame().unwrap();
        worker.set_animations(false, true).unwrap();
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                let settings = canvas.circ_settings();
                sender
                    .send((
                        settings.animate_logic,
                        settings.animate_curr,
                        canvas.circ_time(),
                    ))
                    .unwrap();
            })
            .unwrap();
        let (logic, current, paused_time) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!((logic, current), (false, true));
        let changed_frame = worker
            .take_frame()
            .unwrap()
            .expect("animation change repaints while paused");
        assert_eq!(changed_frame.simulated_ps, paused_time);
        worker.set_current_speed(150).unwrap();
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| sender.send(canvas.curr_speed()).unwrap())
            .unwrap();
        assert_eq!(receiver.recv_timeout(Duration::from_secs(10)).unwrap(), 1.0);
        worker.set_view(view(1.0)).unwrap();
        let paused = wait_frame(&worker, view(1.0), running.simulated_ps);
        thread::sleep(Duration::from_millis(120));
        worker.set_view(view(2.0)).unwrap();
        let still_paused = wait_frame(&worker, view(2.0), paused.simulated_ps);
        assert_eq!(still_paused.simulated_ps, paused.simulated_ps);
        assert_eq!(
            still_paused.average_speed_percent,
            paused.average_speed_percent
        );

        worker.resume().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        for x in 3..1003 {
            worker.set_view(view(f64::from(x))).unwrap();
        }

        let resumed = wait_frame(&worker, view(1002.0), paused.simulated_ps + 1);
        assert!(resumed.average_speed_percent.unwrap().is_finite());
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn telemetry_measures_ticks_and_excludes_pause_time() {
        let start = Instant::now();
        let mut telemetry = Telemetry::new(start, 0);
        telemetry.tick(
            start + Duration::from_secs(1),
            500_000_000_000,
            Duration::from_millis(25),
            Duration::from_millis(20),
        );
        assert_eq!(telemetry.real_speed_percent, Some(50.0));
        assert_eq!(telemetry.sim_load_percent, Some(125.0));
        assert_eq!(telemetry.fps, Some(1.0));
        telemetry.reset_interval(start + Duration::from_secs(11), 500_000_000_000);
        telemetry.tick(
            start + Duration::from_secs(12),
            1_000_000_000_000,
            Duration::from_millis(15),
            Duration::from_millis(20),
        );
        assert_eq!(telemetry.real_speed_percent, Some(50.0));
        assert_eq!(telemetry.sim_load_percent, Some(100.0));
    }

    #[test]
    fn worker_reports_load_failure() {
        let mut worker = Worker::start(
            "not a circuit".into(),
            "invalid.sim1".into(),
            egui::Context::default(),
            None,
        )
        .expect("start worker");
        let event = worker.events.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(event, Event::Failed(message) if message.contains("Cannot load circuit")));
        assert!(matches!(
            worker.events.recv_timeout(Duration::from_secs(10)).unwrap(),
            Event::Stopped
        ));
        worker.join().unwrap();
        assert!(worker.set_view(view(0.0)).is_err());
        assert!(worker.set_view(view(1.0)).is_err());
    }

    #[test]
    fn worker_interacts_without_editing_and_preserves_short_pulses() {
        let mut worker = Worker::start(
            INTERACTIVE_CIRCUIT.into(),
            "interactive.sim1".into(),
            egui::Context::default(),
            None,
        )
        .unwrap();
        worker.set_view(view(0.0)).unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        worker.pause().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Paused));

        worker
            .pointer(Pointer::Press(Point::new(0.0, 0.0)))
            .unwrap();
        worker
            .pointer(Pointer::Move(Point::new(40.0, 40.0)))
            .unwrap();
        let (pressed, _, voltage, _, original_pos, push_pos) = inspect(&worker);
        assert!(pressed);
        assert_eq!(push_pos, Point::new(0.0, 0.0));
        assert!(voltage < 0.1, "paused circuit changed: {voltage}");
        worker.pointer(Pointer::Cancel).unwrap();
        let (pressed, _, voltage, _, _, _) = inspect(&worker);
        assert!(!pressed);
        assert!(
            voltage < 0.1,
            "cancel did not release the circuit: {voltage}"
        );

        for (id, x) in [("Push-1", 0.0), ("Push-1", 0.0), ("Push-2", 400.0)] {
            worker.pointer(Pointer::Press(Point::new(x, 0.0))).unwrap();
            let (sender, receiver) = mpsc::channel();
            worker
                .inspect(move |canvas| {
                    sender
                        .send(canvas.scene().item_by_id(id).unwrap().pressed())
                        .unwrap();
                })
                .unwrap();
            assert!(receiver.recv_timeout(Duration::from_secs(10)).unwrap());
            worker
                .pointer(Pointer::Release(Point::new(x, 0.0)))
                .unwrap();
            let (sender, receiver) = mpsc::channel();
            worker
                .inspect(move |canvas| {
                    sender
                        .send(canvas.scene().item_by_id(id).unwrap().pressed())
                        .unwrap();
                })
                .unwrap();
            assert!(!receiver.recv_timeout(Duration::from_secs(10)).unwrap());
        }

        worker
            .pointer(Pointer::Press(Point::new(160.0, 0.0)))
            .unwrap();
        worker
            .pointer(Pointer::Release(Point::new(160.0, 0.0)))
            .unwrap();
        assert!(inspect(&worker).1);

        worker
            .pointer(Pointer::Press(Point::new(80.0, 0.0)))
            .unwrap();
        worker
            .pointer(Pointer::Release(Point::new(200.0, 100.0)))
            .unwrap();
        assert_eq!(inspect(&worker).4, original_pos);

        worker.resume().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        assert!(inspect(&worker).2 < 0.1);
        worker
            .pointer(Pointer::Press(Point::new(0.0, 0.0)))
            .unwrap();
        let (pressed, _, _, before, _, _) = inspect(&worker);
        assert!(pressed);
        worker
            .pointer(Pointer::Release(Point::new(0.0, 0.0)))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (pressed, _, _, time, _, _) = inspect(&worker);
            if !pressed && time > before {
                break;
            }
            assert!(Instant::now() < deadline, "short press did not finish");
            thread::sleep(Duration::from_millis(5));
        }
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn worker_drags_controls_without_moving_components() {
        use cs_engine::components::Part;

        let mut worker = Worker::start(
            INTERACTIVE_CIRCUIT.into(),
            "interactive.sim1".into(),
            egui::Context::default(),
            None,
        )
        .unwrap();
        worker.set_view(view(0.0)).unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        worker.pause().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Paused));

        let inspect_joystick = |worker: &Worker| {
            let (sender, receiver) = mpsc::channel();
            worker
                .commands
                .send(Command::Inspect(Box::new(move |canvas| {
                    let item = canvas.scene().item_by_id("Joy-1").unwrap();
                    let Part::KY023(joy) = &item.kind else {
                        panic!("expected joystick");
                    };
                    sender
                        .send((
                            joy.stick_x,
                            joy.stick_y,
                            item.position(),
                            canvas.pin_voltage("Joy-1-vrx"),
                        ))
                        .unwrap();
                })))
                .unwrap();
            receiver.recv_timeout(Duration::from_secs(10)).unwrap()
        };

        worker
            .pointer(Pointer::Press(Point::new(240.0, -8.0)))
            .unwrap();
        for i in 0..1000 {
            worker
                .pointer(Pointer::Move(Point::new(240.0 + f64::from(i % 14), -8.0)))
                .unwrap();
        }
        worker
            .pointer(Pointer::Move(Point::new(253.0, -8.0)))
            .unwrap();
        let (x, y, pos, voltage) = inspect_joystick(&worker);
        assert!((x - 25.0).abs() < 0.01);
        assert!(y.abs() < 0.01);
        assert_eq!(pos, Point::new(240.0, 0.0));
        assert!((voltage.unwrap() - 2.5).abs() < 0.1);

        worker
            .pointer(Pointer::Release(Point::new(253.0, -8.0)))
            .unwrap();
        worker
            .pointer(Pointer::Press(Point::new(240.0, -8.0)))
            .unwrap();
        worker
            .pointer(Pointer::Move(Point::new(227.0, -8.0)))
            .unwrap();
        let (x, _, pos, voltage) = inspect_joystick(&worker);
        assert!((x + 25.0).abs() < 0.01);
        assert_eq!(pos, Point::new(240.0, 0.0));
        assert!((voltage.unwrap() - 2.5).abs() < 0.1);
        worker.pointer(Pointer::Cancel).unwrap();
        let (x, y, _, voltage) = inspect_joystick(&worker);
        assert_eq!((x, y), (0.0, 0.0));
        assert!((voltage.unwrap() - 2.5).abs() < 0.1);

        worker
            .pointer(Pointer::Press(Point::new(600.0, -160.0)))
            .unwrap();
        worker
            .pointer(Pointer::Move(Point::new(650.0, -100.0)))
            .unwrap();
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                let item = canvas.scene().item_by_id("Touch-1").unwrap();
                let Part::TouchPad(touch) = &item.kind else {
                    panic!("expected touchpad");
                };
                sender
                    .send((touch.x_pos, touch.y_pos, item.position()))
                    .unwrap();
            })
            .unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
            (170, 220, Point::new(600.0, 0.0))
        );
        worker.pointer(Pointer::Cancel).unwrap();

        worker.resume().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        worker
            .pointer(Pointer::Press(Point::new(240.0, -8.0)))
            .unwrap();
        worker
            .pointer(Pointer::Move(Point::new(253.0, -8.0)))
            .unwrap();
        let (x, _, _, voltage) = inspect_joystick(&worker);
        assert!((x - 25.0).abs() < 0.01);
        assert!(voltage.unwrap() > 4.9);
        worker
            .pointer(Pointer::Release(Point::new(253.0, -8.0)))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while inspect_joystick(&worker).0 != 0.0 {
            assert!(
                Instant::now() < deadline,
                "joystick did not return to center"
            );
            thread::sleep(Duration::from_millis(5));
        }

        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn worker_keyboard_preserves_short_pulses_and_releases_on_focus_loss() {
        const F_KEY: i32 = 0x0200_0001;
        const S_KEY: i32 = 0x0200_0002;
        let mut worker = Worker::start(
            INTERACTIVE_CIRCUIT.into(),
            "interactive.sim1".into(),
            egui::Context::default(),
            None,
        )
        .unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        worker.pause().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Paused));

        worker
            .key(Key::Press {
                code: F_KEY,
                ch: 'f',
            })
            .unwrap();
        let (pressed, _, voltage, _, _, _) = inspect(&worker);
        assert!(pressed);
        assert!(voltage < 0.1);
        worker.key(Key::Release { code: F_KEY }).unwrap();
        assert!(!inspect(&worker).0);

        worker
            .key(Key::Press {
                code: S_KEY,
                ch: 's',
            })
            .unwrap();
        worker.key(Key::Release { code: S_KEY }).unwrap();
        assert!(inspect(&worker).1);

        worker
            .key(Key::Press {
                code: F_KEY,
                ch: 'f',
            })
            .unwrap();
        assert!(inspect(&worker).0);
        worker.release_keys().unwrap();
        let (pressed, _, voltage, _, _, _) = inspect(&worker);
        assert!(!pressed);
        assert!(voltage < 0.1);

        worker.resume().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        worker
            .key(Key::Press {
                code: F_KEY,
                ch: 'f',
            })
            .unwrap();
        let (pressed, _, _, before, _, _) = inspect(&worker);
        assert!(pressed);
        worker.key(Key::Release { code: F_KEY }).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (pressed, _, _, time, _, _) = inspect(&worker);
            if !pressed && time > before {
                break;
            }
            assert!(Instant::now() < deadline, "short key press did not finish");
            thread::sleep(Duration::from_millis(5));
        }

        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }

    #[test]
    fn editing_gestures_do_not_modify_or_stop_simulation() {
        let mut worker = Worker::start(
            INTERACTIVE_CIRCUIT.into(),
            "interactive.sim1".into(),
            egui::Context::default(),
            None,
        )
        .unwrap();
        wait_event(&worker, |event| matches!(event, Event::Started));
        worker.pause().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Paused));
        let snapshot = |worker: &Worker| {
            let (sender, receiver) = mpsc::channel();
            worker
                .inspect(move |canvas| {
                    sender
                        .send((canvas.to_circ1(), canvas.sim_running(), canvas.circ_time()))
                        .unwrap();
                })
                .unwrap();
            receiver.recv_timeout(Duration::from_secs(10)).unwrap()
        };
        let (original, _, _) = snapshot(&worker);
        for paused in [true, false] {
            if !paused {
                worker.resume().unwrap();
                wait_event(&worker, |event| matches!(event, Event::Started));
            }
            for start in [Point::new(80.0, 0.0), Point::new(40.0, 0.0)] {
                worker.pointer(Pointer::Press(start)).unwrap();
                worker
                    .pointer(Pointer::Move(Point::new(400.0, 120.0)))
                    .unwrap();
                worker
                    .pointer(Pointer::Release(Point::new(400.0, 120.0)))
                    .unwrap();
            }
            let (after, running, _) = snapshot(&worker);
            assert_eq!(after, original);
            assert!(running);
        }
        let before = snapshot(&worker).2;
        let deadline = Instant::now() + Duration::from_secs(10);
        while snapshot(&worker).2 <= before {
            assert!(Instant::now() < deadline, "simulation stopped advancing");
            thread::sleep(Duration::from_millis(5));
        }
        worker.stop().unwrap();
        wait_event(&worker, |event| matches!(event, Event::Stopped));
        worker.join().unwrap();
    }
}
