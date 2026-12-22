use std::path::PathBuf;
use std::time::{Duration, Instant};

use cs_engine::canvas::scene::Part;
use cs_engine::canvas::vello_draw::{self, color_of};
use cs_engine::canvas::{Canvas, Color, VelloGpu};
use cs_engine::components;
use cs_engine::instruments::{self, LA_CHANNELS, SCOPE_CHANNELS};
use cs_engine::plot::PlotBuffer;
use cs_engine::theme::{ColorId, ColorTheme};
use eframe::egui::{self, TextureId};
use eframe::egui_wgpu::RenderState;
use vello::wgpu::{
    Extent3d, FilterMode, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    TextureViewDescriptor,
};
use vello::{AaConfig, RenderParams, Scene};

use crate::Target;

#[derive(Clone, Debug, PartialEq)]
pub struct ScopeSettings {
    time_div: f64,
    time_pos: f64,
    volt_div: [f64; SCOPE_CHANNELS],
    volt_pos: [f64; SCOPE_CHANNELS],
    hidden: [bool; SCOPE_CHANNELS],
    tracks: i32,
    trigger: i32,
    trigger_level: f64,
    trigger_rising: bool,
    filter: f64,
}

impl Default for ScopeSettings {
    fn default() -> Self {
        Self {
            time_div: instruments::SCOPE_TIME_DIV_DEFAULT,
            time_pos: 0.0,
            volt_div: [1.0; SCOPE_CHANNELS],
            volt_pos: [0.0; SCOPE_CHANNELS],
            hidden: [false; SCOPE_CHANNELS],
            tracks: 1,
            trigger: -1,
            trigger_level: 0.0,
            trigger_rising: true,
            filter: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LaSettings {
    time_div: f64,
    time_pos: f64,
    trigger: i32,
    rise: f64,
    fall: f64,
}

impl Default for LaSettings {
    fn default() -> Self {
        Self {
            time_div: instruments::SCOPE_TIME_DIV_DEFAULT,
            time_pos: 0.0,
            trigger: -1,
            rise: instruments::LA_THRESHOLD_DEFAULT,
            fall: instruments::LA_THRESHOLD_DEFAULT,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScopeRequest {
    uid: String,
    settings: ScopeSettings,
    size: [f64; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct LaRequest {
    uid: String,
    settings: LaSettings,
    size: [f64; 2],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    scope: Option<ScopeRequest>,
    la: Option<LaRequest>,
}

pub struct Snapshot {
    scope: Option<Result<PlotBuffer, String>>,
    la: Option<Result<PlotBuffer, String>>,
}

pub fn snapshot(canvas: &mut Canvas, request: &Request, previous: &mut Request) -> Snapshot {
    let scope = request.scope.as_ref().map(|req| {
        let scopes = &canvas
            .running_circuit()
            .ok_or("Simulation is not running.")?
            .instruments
            .scopes;
        if scopes.len() != 1 || !scopes.contains_key(&req.uid) {
            return Err("The expanded oscilloscope requires exactly one oscilloscope in the running circuit.".into());
        }
        let old = previous.scope.as_ref();
        if old.is_none_or(|old| old.size != req.size) {
            canvas.set_scope_view(req.size[0], req.size[1]);
        }
        if old.is_none_or(|old| old.settings != req.settings) {
            let s = &req.settings;
            canvas.set_scope_time_div(s.time_div);
            canvas.set_scope_time_pos(s.time_pos);
            canvas.set_scope_tracks(s.tracks);
            canvas.set_scope_trigger(s.trigger);
            canvas.set_scope_trig_level(s.trigger_level);
            canvas.set_scope_trig_rising(s.trigger_rising);
            canvas.set_scope_filter(s.filter);
            for ch in 0..SCOPE_CHANNELS {
                canvas.set_scope_volt_div(ch, s.volt_div[ch]);
                canvas.set_scope_volt_pos(ch, s.volt_pos[ch]);
                canvas.set_scope_hidden(ch, s.hidden[ch]);
            }
        }
        Ok(canvas.scope_traces().clone())
    });
    let la = request.la.as_ref().map(|req| {
        let las = &canvas
            .running_circuit()
            .ok_or("Simulation is not running.")?
            .instruments
            .las;
        if las.len() != 1 || !las.contains_key(&req.uid) {
            return Err("The expanded logic analyzer requires exactly one logic analyzer in the running circuit.".into());
        }
        let old = previous.la.as_ref();
        if old.is_none_or(|old| old.size != req.size) {
            canvas.set_la_view(req.size[0], req.size[1]);
        }
        if old.is_none_or(|old| old.settings != req.settings) {
            let s = &req.settings;
            canvas.set_la_time_div(s.time_div);
            canvas.set_la_time_pos(s.time_pos);
            canvas.set_la_trigger(s.trigger);
            canvas.set_la_thresholds(s.rise, s.fall);
        }
        Ok(canvas.la_traces().clone())
    });
    *previous = request.clone();
    Snapshot { scope, la }
}

#[derive(Default)]
struct PlotTexture {
    target: Option<Target>,
    scene: Scene,
    dirty: bool,
}

impl PlotTexture {
    fn render(
        &mut self,
        gpu: &mut VelloGpu,
        render_state: &RenderState,
        size: [u32; 2],
        draw: impl FnOnce(&mut dyn cs_engine::canvas::Draw),
    ) -> Result<TextureId, String> {
        let [width, height] = size;
        let max = gpu.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max || height > max {
            return Err(format!(
                "Unsupported instrument texture size: {width} x {height}"
            ));
        }
        let resized = self
            .target
            .as_ref()
            .is_none_or(|t| t.width != width || t.height != height);
        if resized {
            let texture = gpu.device().create_texture(&TextureDescriptor {
                label: Some("cs-egui-instrument"),
                size: Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8Unorm,
                usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
                view_formats: &[TextureFormat::Rgba8UnormSrgb],
            });
            let storage_view = texture.create_view(&TextureViewDescriptor::default());
            let display_view = texture.create_view(&TextureViewDescriptor {
                format: Some(TextureFormat::Rgba8UnormSrgb),
                usage: Some(TextureUsages::TEXTURE_BINDING),
                ..Default::default()
            });
            let mut renderer = render_state.renderer.write();
            let id = if let Some(old) = &self.target {
                renderer.update_egui_texture_from_wgpu_texture(
                    gpu.device(),
                    &display_view,
                    FilterMode::Nearest,
                    old.id,
                );
                old.id
            } else {
                renderer.register_native_texture(gpu.device(), &display_view, FilterMode::Nearest)
            };
            self.target = Some(Target {
                _texture: texture,
                storage_view,
                id,
                width,
                height,
            });
        }
        if !self.dirty && !resized {
            return Ok(self
                .target
                .as_ref()
                .expect("instrument texture initialized")
                .id);
        }
        vello_draw::record_direct(&mut self.scene, f64::from(width), f64::from(height), draw);
        let (r, g, b, a) = ColorTheme::get_rgba(ColorId::ScopePaper, true);
        let params = RenderParams {
            base_color: color_of(Color { r, g, b, a }),
            width,
            height,
            antialiasing_method: AaConfig::Area,
        };
        let target = self
            .target
            .as_ref()
            .expect("instrument texture initialized");
        gpu.render_to_texture(&self.scene, &target.storage_view, &params)?;
        self.dirty = false;
        Ok(target.id)
    }

    fn free(&mut self, render_state: &RenderState) {
        if let Some(target) = self.target.take() {
            render_state.renderer.write().free_texture(&target.id);
        }
    }
}

#[derive(Default)]
pub struct InstrumentWindows {
    scope_uid: Option<String>,
    la_uid: Option<String>,
    scope: ScopeSettings,
    la: LaSettings,
    scope_traces: Option<Result<PlotBuffer, String>>,
    la_traces: Option<Result<PlotBuffer, String>>,
    scope_size: [f64; 2],
    la_size: [f64; 2],
    scope_texture: PlotTexture,
    la_texture: PlotTexture,
    selected_channel: usize,
    last_request: Option<Instant>,
    request_pending: bool,
    error: Option<String>,
    export: Option<(String, PathBuf)>,
    export_status: Option<String>,
    scope_info: Option<String>,
}

impl InstrumentWindows {
    pub fn open(&mut self, canvas: &Canvas, uid: &str) {
        let Some(item) = canvas.scene().item_by_id(uid) else {
            self.error = Some(format!("Instrument '{uid}' no longer exists."));
            return;
        };
        match item.kind {
            Part::Oscope(_) => {
                self.scope_uid = Some(uid.to_owned());
                self.scope_traces = None;
                self.scope_texture.dirty = true;
            }
            Part::LogicAnalyzer(_) => {
                self.la_uid = Some(uid.to_owned());
                self.la_traces = None;
                self.la_texture.dirty = true;
            }
            _ => self.error = Some(format!("'{uid}' is not an oscilloscope or logic analyzer.")),
        }
        self.last_request = None;
    }

    pub fn reset(&mut self) {
        self.scope_uid = None;
        self.la_uid = None;
        self.export = None;
        self.export_status = None;
        self.scope_info = None;
        self.clear_capture();
    }

    pub fn clear_capture(&mut self) {
        self.scope_traces = None;
        self.la_traces = None;
        self.request_pending = false;
        self.last_request = None;
        self.scope_texture.dirty = true;
        self.la_texture.dirty = true;
    }

    pub fn receive(&mut self, snapshot: Snapshot) {
        self.request_pending = false;
        if snapshot.scope.is_some() {
            self.scope_texture.dirty |= self.scope_traces != snapshot.scope;
            self.scope_traces = snapshot.scope;
        }
        if snapshot.la.is_some() {
            self.la_texture.dirty |= self.la_traces != snapshot.la;
            self.la_traces = snapshot.la;
        }
    }

    pub fn request(&mut self) -> Option<Request> {
        if self.request_pending
            || self
                .last_request
                .is_some_and(|last| last.elapsed() < Duration::from_millis(100))
        {
            return None;
        }
        let request = Request {
            scope: self.scope_uid.as_ref().map(|uid| ScopeRequest {
                uid: uid.clone(),
                settings: self.scope.clone(),
                size: self.scope_size,
            }),
            la: self.la_uid.as_ref().map(|uid| LaRequest {
                uid: uid.clone(),
                settings: self.la.clone(),
                size: self.la_size,
            }),
        };
        if request.scope.is_none() && request.la.is_none() {
            return None;
        }
        self.request_pending = true;
        self.last_request = Some(Instant::now());
        Some(request)
    }

    pub fn free(&mut self, state: &RenderState) {
        self.scope_texture.free(state);
        self.la_texture.free(state);
    }

    pub fn take_export(&mut self) -> Option<(String, PathBuf)> {
        self.export.take()
    }

    pub fn export_result(&mut self, result: Result<PathBuf, String>) {
        self.export_status = Some(match result {
            Ok(path) => format!("Exported VCD: {}", path.display()),
            Err(error) => format!("VCD export failed: {error}"),
        });
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        running: bool,
        gpu: &mut VelloGpu,
        render_state: &RenderState,
    ) {
        if running && (self.scope_uid.is_some() || self.la_uid.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if let Some(uid) = self.scope_uid.clone() {
            let before = self.scope.clone();
            let mut open = true;
            egui::Window::new(format!("Oscilloscope — {uid}"))
                .id(egui::Id::new("oscilloscope_window"))
                .open(&mut open)
                .default_size([900.0, 520.0])
                .min_size([480.0, 300.0])
                .show(ctx, |ui| {
                    if !running {
                        ui.label(if self.scope_traces.is_some() {
                            "Simulation stopped; showing the last captured data."
                        } else {
                            "Start simulation to capture signals."
                        });
                    }
                    ui.horizontal(|ui| {
                        let screen_size = egui::vec2(
                            (ui.available_width() - 230.0).max(200.0),
                            ui.available_height().max(200.0),
                        );
                        let (rect, response) =
                            ui.allocate_exact_size(screen_size, egui::Sense::hover());
                        self.scope_size = [f64::from(rect.width()), f64::from(rect.height())];
                        let dpr = f64::from(ctx.pixels_per_point());
                        let size = [
                            (self.scope_size[0] * dpr).round() as u32,
                            (self.scope_size[1] * dpr).round() as u32,
                        ];
                        let traces = self.scope_traces.as_ref().and_then(|r| r.as_ref().ok());
                        let settings = &self.scope;
                        match self.scope_texture.render(gpu, render_state, size, |draw| {
                            components::paint_scope_screen(
                                draw,
                                f64::from(size[0]),
                                f64::from(size[1]),
                                traces,
                                &settings.volt_div,
                                &settings.volt_pos,
                                settings.tracks,
                                &settings.hidden,
                                dpr,
                            );
                        }) {
                            Ok(id) => {
                                ui.painter().image(
                                    id,
                                    rect,
                                    egui::Rect::from_min_max(
                                        egui::Pos2::ZERO,
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    egui::Color32::WHITE,
                                );
                            }
                            Err(error) => {
                                self.error = Some(error);
                            }
                        }
                        if let (Some(pos), Some(traces)) = (response.hover_pos(), traces) {
                            let fraction = f64::from((pos.x - rect.left()) / rect.width());
                            let hits = components::scope_signal_at(
                                self.scope_size[0],
                                self.scope_size[1],
                                fraction,
                                instruments::SCOPE_DIV_PX,
                                traces,
                                &settings.volt_div,
                                &settings.volt_pos,
                                settings.tracks,
                                &settings.hidden,
                            );
                            response.on_hover_text(
                                hits.iter()
                                    .map(|hit| format!("CH{}: {:.4} V", hit.channel + 1, hit.value))
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            );
                        }
                        ui.vertical(|ui| {
                            ui.label("Tracks");
                            ui.horizontal(|ui| {
                                for tracks in [1, 2, 4] {
                                    ui.selectable_value(
                                        &mut self.scope.tracks,
                                        tracks,
                                        tracks.to_string(),
                                    );
                                }
                            });
                            let time_step = self.scope.time_div * 0.05;
                            value_control(
                                ui,
                                "Time/div (s)",
                                &mut self.scope.time_div,
                                1e-12..=1000.0,
                                time_step,
                            );
                            value_control(
                                ui,
                                "Time position (s)",
                                &mut self.scope.time_pos,
                                -1e6..=1e6,
                                time_step,
                            );
                            value_control(
                                ui,
                                "Filter (V)",
                                &mut self.scope.filter,
                                0.0..=1e6,
                                0.05,
                            );
                            ui.separator();
                            ui.label("Channel");
                            ui.horizontal(|ui| {
                                for ch in 0..SCOPE_CHANNELS {
                                    let label = egui::RichText::new(format!("CH{}", ch + 1)).color(
                                        channel_color(ColorTheme::scope_channel_color_id(ch)),
                                    );
                                    if ui
                                        .selectable_label(self.selected_channel == ch, label)
                                        .clicked()
                                    {
                                        self.selected_channel = ch;
                                    }
                                }
                            });
                            let ch = self.selected_channel;
                            ui.checkbox(&mut self.scope.hidden[ch], "Hide channel");
                            let volt_step = self.scope.volt_div[ch] * 0.05;
                            value_control(
                                ui,
                                "Volt/div (V)",
                                &mut self.scope.volt_div[ch],
                                1e-6..=1e6,
                                volt_step,
                            );
                            value_control(
                                ui,
                                "Volt position (V)",
                                &mut self.scope.volt_pos[ch],
                                -1e6..=1e6,
                                volt_step,
                            );
                            trigger_control(ui, &mut self.scope.trigger, SCOPE_CHANNELS);
                            value_control(
                                ui,
                                "Trigger level (V)",
                                &mut self.scope.trigger_level,
                                -1e6..=1e6,
                                volt_step,
                            );
                            ui.checkbox(&mut self.scope.trigger_rising, "Rising edge");
                            if ui.button("Auto scale").clicked() {
                                if let Some(traces) = traces {
                                    let divisions = instruments::scope_v_divs_per_track(
                                        self.scope_size[1],
                                        self.scope.tracks,
                                    );
                                    let (divs, positions) =
                                        instruments::fit_scope_buffer(traces, divisions);
                                    self.scope.volt_div = divs;
                                    self.scope.volt_pos = positions;
                                } else {
                                    self.scope_info = Some("No captured signal to scale.".into());
                                }
                            }
                            if ui.button("Spectrum").clicked() {
                                self.scope_info = Some(
                                    traces
                                        .and_then(|traces| traces.channels.get(ch))
                                        .filter(|channel| {
                                            channel.connected && channel.samples.len() >= 2
                                        })
                                        .and_then(|channel| {
                                            let span = self.scope.time_div
                                                * instruments::scope_h_divs(self.scope_size[0]);
                                            let sample_hz =
                                                (channel.samples.len() - 1) as f64 / span;
                                            cs_engine::spectrum::peak_bin(
                                                &cs_engine::spectrum::fft_mag(
                                                    &channel.samples,
                                                    sample_hz,
                                                ),
                                            )
                                        })
                                        .map_or_else(
                                            || "No captured signal for spectrum.".into(),
                                            |peak| format!("{:.3} Hz   {:.3} V", peak.hz, peak.mag),
                                        ),
                                );
                            }
                            if let Some(info) = &self.scope_info {
                                ui.label(info);
                            }
                            if let Some(Err(error)) = &self.scope_traces {
                                ui.colored_label(ui.visuals().error_fg_color, error);
                            }
                        });
                    });
                });
            if !open {
                self.scope_uid = None;
                self.scope_traces = None;
            }
            if self.scope != before {
                self.scope_texture.dirty = true;
                ctx.request_repaint();
            }
        }
        if let Some(uid) = self.la_uid.clone() {
            let before = self.la.clone();
            let mut open = true;
            egui::Window::new(format!("Logic analyzer — {uid}"))
                .id(egui::Id::new("logic_analyzer_window"))
                .open(&mut open)
                .default_size([900.0, 520.0])
                .min_size([480.0, 300.0])
                .show(ctx, |ui| {
                    if !running {
                        ui.label(if self.la_traces.is_some() {
                            "Simulation stopped; showing the last captured data."
                        } else {
                            "Start simulation to capture signals."
                        });
                    }
                    let screen_size = egui::vec2(
                        ui.available_width().max(200.0),
                        (ui.available_height() - 115.0).max(150.0),
                    );
                    let (rect, response) =
                        ui.allocate_exact_size(screen_size, egui::Sense::hover());
                    self.la_size = [f64::from(rect.width()), f64::from(rect.height())];
                    let dpr = f64::from(ctx.pixels_per_point());
                    let size = [
                        (self.la_size[0] * dpr).round() as u32,
                        (self.la_size[1] * dpr).round() as u32,
                    ];
                    let traces = self.la_traces.as_ref().and_then(|r| r.as_ref().ok());
                    match self.la_texture.render(gpu, render_state, size, |draw| {
                        components::paint_la_screen(
                            draw,
                            f64::from(size[0]),
                            f64::from(size[1]),
                            traces,
                            dpr,
                        );
                    }) {
                        Ok(id) => {
                            ui.painter().image(
                                id,
                                rect,
                                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                                egui::Color32::WHITE,
                            );
                        }
                        Err(error) => {
                            self.error = Some(error);
                        }
                    }
                    if let (Some(pos), Some(traces)) = (response.hover_pos(), traces) {
                        let fraction = f64::from((pos.x - rect.left()) / rect.width());
                        let hits = components::la_signal_at(
                            self.la_size[0],
                            self.la_size[1],
                            fraction,
                            components::LA_TRACE_INSET,
                            traces,
                        );
                        response.on_hover_text(
                            hits.iter()
                                .map(|hit| format!("CH{}: {:.0}", hit.channel + 1, hit.value))
                                .collect::<Vec<_>>()
                                .join("\n"),
                        );
                    }
                    ui.horizontal_wrapped(|ui| {
                        for ch in 0..LA_CHANNELS {
                            ui.colored_label(
                                channel_color(ColorTheme::la_channel_color_id(ch)),
                                format!("CH{}", ch + 1),
                            );
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        trigger_control(ui, &mut self.la.trigger, LA_CHANNELS);
                        let time_step = self.la.time_div * 0.05;
                        value_control(
                            ui,
                            "Time/div (s)",
                            &mut self.la.time_div,
                            1e-12..=1000.0,
                            time_step,
                        );
                        value_control(
                            ui,
                            "Time position (s)",
                            &mut self.la.time_pos,
                            -1e6..=1e6,
                            time_step,
                        );
                        value_control(ui, "Rise (V)", &mut self.la.rise, 0.0..=100.0, 0.1);
                        value_control(ui, "Fall (V)", &mut self.la.fall, 0.0..=100.0, 0.1);
                        if ui
                            .add_enabled(running, egui::Button::new("Export VCD"))
                            .clicked()
                        {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("VCD", &["vcd"])
                                .set_file_name("capture.vcd")
                                .save_file()
                            {
                                self.export = Some((uid.clone(), path));
                                self.export_status = Some("Exporting VCD...".into());
                            }
                        }
                    });
                    if let Some(status) = &self.export_status {
                        ui.label(status);
                    }
                    if let Some(Err(error)) = &self.la_traces {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                });
            if !open {
                self.la_uid = None;
                self.la_traces = None;
            }
            if self.la != before {
                self.la_texture.dirty = true;
                ctx.request_repaint();
            }
        }
        if let Some(error) = self.error.clone() {
            egui::Window::new("Instrument error")
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(error);
                    if ui.button("Dismiss").clicked() {
                        self.error = None;
                    }
                });
        }
    }
}

fn channel_color(id: ColorId) -> egui::Color32 {
    let (r, g, b, a) = ColorTheme::get_rgba(id, true);
    egui::Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn value_control(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    speed: f64,
) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(value).speed(speed).range(range));
    });
}

fn trigger_control(ui: &mut egui::Ui, trigger: &mut i32, channels: usize) {
    egui::ComboBox::from_id_salt(("trigger", channels))
        .selected_text(if *trigger < 0 {
            "Trigger: off".to_owned()
        } else {
            format!("Trigger: CH{}", *trigger + 1)
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(trigger, -1, "Off");
            for ch in 0..channels {
                ui.selectable_value(trigger, ch as i32, format!("CH{}", ch + 1));
            }
        });
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::thread;
    use std::time::SystemTime;

    use cs_engine::canvas::Wire;

    use super::*;
    use crate::simulation::{Event, Worker};

    fn test_circuit(extra_scope: bool) -> (String, String, String) {
        let mut canvas = Canvas::empty();
        let scope = canvas.scene_mut().add_oscope(100.0, 0.0);
        let la = canvas.scene_mut().add_lanalizer(400.0, 0.0);
        if extra_scope {
            canvas.scene_mut().add_oscope(700.0, 0.0);
        }
        for ch in 0..12 {
            let rail = canvas.scene_mut().add_rail(ch as f64 * 32.0, -200.0);
            let voltage = if ch < 4 {
                (ch + 1) as f64
            } else if ch % 2 == 0 {
                0.0
            } else {
                5.0
            };
            canvas.set_prop_text_for(&rail, "Voltage".into(), format!("{voltage} V"));
            let target = if ch < 4 {
                format!("{scope}-Pin{ch}")
            } else {
                format!("{la}-Pin{}", ch - 4)
            };
            canvas.scene_mut().add_saved_wire(Wire::from_saved(
                format!("wire-{ch}"),
                format!("{rail}-outnod"),
                target,
                vec![],
            ));
        }
        (canvas.to_circ1(), scope, la)
    }

    fn wait_for(worker: &Worker, test: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = worker.next_event() {
                if let Event::Failed(error) = &event {
                    panic!("{error}");
                }
                if test(&event) {
                    return event;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for simulation"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn worker_captures_all_channels_and_rejects_multiple_instruments() {
        for extra_scope in [false, true] {
            let (source, scope, la) = test_circuit(extra_scope);
            let mut worker =
                Worker::start(source, String::new(), egui::Context::default(), None).unwrap();
            wait_for(&worker, |event| matches!(event, Event::Started));
            thread::sleep(Duration::from_millis(120));
            worker.pause().unwrap();
            wait_for(&worker, |event| matches!(event, Event::Paused));
            worker
                .request_instruments(Request {
                    scope: Some(ScopeRequest {
                        uid: scope,
                        settings: ScopeSettings::default(),
                        size: [480.0, 480.0],
                    }),
                    la: Some(LaRequest {
                        uid: la.clone(),
                        settings: LaSettings::default(),
                        size: [480.0, 384.0],
                    }),
                })
                .unwrap();
            let Event::Instruments(snapshot) =
                wait_for(&worker, |event| matches!(event, Event::Instruments(_)))
            else {
                unreachable!()
            };
            let analog = snapshot.scope.unwrap();
            let digital = snapshot.la.unwrap().unwrap();
            if extra_scope {
                assert!(analog.unwrap_err().contains("exactly one"));
            } else {
                let analog = analog.unwrap();
                assert_eq!(analog.channels.len(), 4);
                for (ch, trace) in analog.channels.iter().enumerate() {
                    assert!(
                        trace.connected && !trace.samples.is_empty(),
                        "scope channel {ch}"
                    );
                    assert!((trace.samples.last().unwrap() - (ch + 1) as f64).abs() < 0.01);
                }
            }
            assert_eq!(digital.channels.len(), 8);
            for (ch, trace) in digital.channels.iter().enumerate() {
                assert!(
                    trace.connected && !trace.samples.is_empty(),
                    "logic channel {ch}"
                );
                assert_eq!(*trace.samples.last().unwrap(), (ch % 2) as f64);
            }
            if !extra_scope {
                let nonce = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos();
                let path = std::env::temp_dir()
                    .join(format!("cs-egui-vcd-{}-{nonce}.vcd", std::process::id()));
                worker.export_vcd(la.clone(), path.clone()).unwrap();
                let Event::ExportVcd(result) =
                    wait_for(&worker, |event| matches!(event, Event::ExportVcd(_)))
                else {
                    unreachable!()
                };
                assert_eq!(result.unwrap(), path);
                let vcd = fs::read_to_string(&path).unwrap();
                assert_eq!(vcd.matches("$var wire").count(), 8);
                fs::remove_file(&path).unwrap();
                worker.export_vcd(la, path.join("invalid.vcd")).unwrap();
                let Event::ExportVcd(result) =
                    wait_for(&worker, |event| matches!(event, Event::ExportVcd(_)))
                else {
                    unreachable!()
                };
                assert!(result.is_err());
            }
            worker.stop().unwrap();
            worker.join().unwrap();
        }
    }
}
