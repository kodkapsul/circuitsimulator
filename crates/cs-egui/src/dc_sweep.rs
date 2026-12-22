use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use cs_engine::canvas::Canvas;
use cs_engine::i18n;
use cs_engine::simulation::{DcPoint, DcSourceInfo, DcSweepMultiParams, DcSweepMultiResult};
use cs_engine::theme::ColorTheme;
use cs_engine::units;
use eframe::egui::{self, Align2, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use rfd::FileDialog;

use crate::ac_sweep::{check_extension, combo, csv_field, map_y, save_screenshot, trace_color};
use crate::theme_color;

#[derive(Clone, Copy, PartialEq, Eq)]
enum XAxis {
    Source,
    Voltage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum YAxis {
    Current,
    Voltage,
    Power,
}

#[derive(Clone, Copy)]
struct Bounds {
    x_min: f64,
    x_max: f64,
    y_min: f64,
    y_max: f64,
}

struct Trace {
    label: String,
    probe: String,
    points: Vec<DcPoint>,
}

struct SweepResult {
    snapshot: String,
    path: Option<String>,
    result: Result<DcSweepMultiResult, String>,
}

struct Screenshot {
    path: PathBuf,
    rect: Rect,
    scale: f32,
}

pub struct DcSweep {
    pub open: bool,
    snapshot: String,
    path: Option<String>,
    sources: Vec<DcSourceInfo>,
    probes: Vec<String>,
    primary: String,
    primary_start: String,
    primary_stop: String,
    primary_step: String,
    secondary_enabled: bool,
    secondary: String,
    secondary_start: String,
    secondary_stop: String,
    secondary_step: String,
    probe: String,
    reference: String,
    extra_probes: Vec<String>,
    x_axis: XAxis,
    y_axis: YAxis,
    log_x: bool,
    log_y: bool,
    result_unit: String,
    traces: Vec<Trace>,
    bounds: Option<Bounds>,
    full_bounds: Option<Bounds>,
    hover: Option<(usize, usize)>,
    pinned: Option<(usize, usize)>,
    drag_start: Option<Pos2>,
    pending: Option<Receiver<SweepResult>>,
    status: String,
}

impl Default for DcSweep {
    fn default() -> Self {
        Self {
            open: false,
            snapshot: String::new(),
            path: None,
            sources: Vec::new(),
            probes: Vec::new(),
            primary: String::new(),
            primary_start: "0".into(),
            primary_stop: "5".into(),
            primary_step: "0.1".into(),
            secondary_enabled: false,
            secondary: String::new(),
            secondary_start: "10u".into(),
            secondary_stop: "50u".into(),
            secondary_step: "10u".into(),
            probe: String::new(),
            reference: String::new(),
            extra_probes: Vec::new(),
            x_axis: XAxis::Source,
            y_axis: YAxis::Current,
            log_x: false,
            log_y: false,
            result_unit: String::new(),
            traces: Vec::new(),
            bounds: None,
            full_bounds: None,
            hover: None,
            pinned: None,
            drag_start: None,
            pending: None,
            status: i18n::tr("Configure sources and probe, then click Run Sweep."),
        }
    }
}

impl DcSweep {
    fn synchronize(&mut self, canvas: &Canvas) {
        let snapshot = canvas.to_circ1();
        let path = canvas.file_path().map(str::to_owned);
        if snapshot == self.snapshot && path == self.path {
            return;
        }
        let had_results = !self.traces.is_empty();
        self.snapshot = snapshot;
        self.path = path;
        let mut circuit = canvas.scene().to_circuit();
        self.sources = circuit.dc_sources();
        self.probes = circuit.dc_probes();
        if !self.sources.iter().any(|source| source.id == self.primary) {
            self.primary = self
                .sources
                .first()
                .map(|s| s.id.clone())
                .unwrap_or_default();
        }
        if !self
            .sources
            .iter()
            .any(|source| source.id == self.secondary)
        {
            self.secondary = self
                .sources
                .iter()
                .find(|source| source.id != self.primary)
                .map(|s| s.id.clone())
                .unwrap_or_default();
        }
        if !self.probes.contains(&self.probe) {
            self.probe = self.probes.first().cloned().unwrap_or_default();
        }
        if !self.reference.is_empty() && !self.probes.contains(&self.reference) {
            self.reference.clear();
        }
        self.extra_probes
            .retain(|probe| self.probes.contains(probe));
        self.clear_results();
        if had_results {
            self.status = i18n::tr("Circuit changed. Run the sweep again.");
        }
    }

    fn clear_results(&mut self) {
        self.traces.clear();
        self.bounds = None;
        self.full_bounds = None;
        self.hover = None;
        self.pinned = None;
        self.drag_start = None;
    }

    fn source_unit(&self, id: &str) -> &str {
        self.sources
            .iter()
            .find(|source| source.id == id)
            .map(|source| source.unit.as_str())
            .unwrap_or("")
    }

    fn params(&self) -> Result<DcSweepMultiParams, String> {
        if self.primary.is_empty() || self.probe.is_empty() {
            return Err(i18n::tr("Select a primary source and a probe pin."));
        }
        if self.secondary_enabled && (self.secondary.is_empty() || self.secondary == self.primary) {
            return Err(i18n::tr(
                "Primary and secondary sources must be different components.",
            ));
        }
        let parse = |value: &str, unit: &str| {
            units::try_parse_si(value, unit).ok_or_else(|| i18n::tr("Invalid sweep value"))
        };
        let mut probe_pins = vec![self.probe.clone()];
        for probe in &self.extra_probes {
            if !probe_pins.contains(probe) {
                probe_pins.push(probe.clone());
            }
        }
        let unit = self.source_unit(&self.primary);
        let secondary_unit = self.source_unit(&self.secondary);
        let (secondary_start, secondary_stop, secondary_step) = if self.secondary_enabled {
            (
                parse(&self.secondary_start, secondary_unit)?,
                parse(&self.secondary_stop, secondary_unit)?,
                parse(&self.secondary_step, secondary_unit)?,
            )
        } else {
            (0.0, 0.0, 1.0)
        };
        Ok(DcSweepMultiParams {
            primary_source: self.primary.clone(),
            primary_start: parse(&self.primary_start, unit)?,
            primary_stop: parse(&self.primary_stop, unit)?,
            primary_step: parse(&self.primary_step, unit)?,
            secondary_source: self.secondary_enabled.then(|| self.secondary.clone()),
            secondary_start,
            secondary_stop,
            secondary_step,
            probe_pins,
            ref_pin: (!self.reference.is_empty()).then(|| self.reference.clone()),
        })
    }

    fn run(&mut self, canvas: &Canvas, ctx: &egui::Context) {
        let params = match self.params() {
            Ok(params) => params,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        let snapshot = self.snapshot.clone();
        let path = self.path.clone();
        let search = canvas.subc_search();
        let ctx = ctx.clone();
        let (sender, receiver) = mpsc::channel();
        match thread::Builder::new()
            .name("cs-egui-dc-sweep".into())
            .spawn(move || {
                let result = (|| {
                    let mut copy = Canvas::new();
                    copy.set_catalog(search.catalog);
                    if let Some(dir) = search.data_dirs.first() {
                        let dir = dir.to_str().ok_or_else(|| {
                            format!("Project path is not valid Unicode: {}", dir.display())
                        })?;
                        copy.set_project_dir(Some(dir.to_owned()));
                    }
                    copy.load_circ1(&snapshot, path.clone())
                        .map_err(|error| error.to_string())?;
                    copy.scene()
                        .to_circuit()
                        .dc_sweep_multi(&params)
                        .map_err(|error| error.to_string())
                })();
                let _ = sender.send(SweepResult {
                    snapshot,
                    path,
                    result,
                });
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.pending = Some(receiver);
                self.clear_results();
                self.status = i18n::tr("Running DC sweep...");
            }
            Err(error) => self.status = format!("Cannot start DC sweep: {error}"),
        }
    }

    fn poll(&mut self) {
        let Some(receiver) = &self.pending else {
            return;
        };
        match receiver.try_recv() {
            Ok(result) => {
                self.pending = None;
                if result.snapshot != self.snapshot || result.path != self.path {
                    self.status = i18n::tr("Circuit changed. Run the sweep again.");
                    return;
                }
                match result.result {
                    Ok(result) => {
                        let secondary = result.secondary_source.as_deref();
                        let unit = secondary.map(|id| self.source_unit(id)).unwrap_or("");
                        let mut traces = Vec::new();
                        for series in &result.series {
                            for curve in &series.curves {
                                let label = match secondary {
                                    Some(id) => format!(
                                        "{} ({id} = {} {unit})",
                                        series.probe_pin, curve.secondary_val
                                    ),
                                    None => series.probe_pin.clone(),
                                };
                                traces.push(Trace {
                                    label,
                                    probe: series.probe_pin.clone(),
                                    points: curve.points.clone(),
                                });
                            }
                        }
                        if traces.is_empty()
                            || traces.iter().any(|trace| {
                                trace.points.is_empty()
                                    || trace.points.iter().any(|p| {
                                        !p.primary_val.is_finite()
                                            || !p.secondary_val.is_finite()
                                            || !p.v_probe.is_finite()
                                            || !p.i_probe.is_finite()
                                            || !(p.v_probe * p.i_probe).is_finite()
                                    })
                            })
                        {
                            self.status = i18n::tr("DC sweep returned empty or invalid results");
                            return;
                        }
                        self.status = format!(
                            "{}{} / {}",
                            i18n::tr("Sweep completed: "),
                            traces.len(),
                            traces[0].points.len()
                        );
                        self.result_unit = self.source_unit(&result.primary_source).to_owned();
                        self.traces = traces;
                        self.fit();
                    }
                    Err(error) => self.status = error,
                }
            }
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.status = i18n::tr("DC sweep worker stopped unexpectedly");
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    fn raw(&self, point: &DcPoint) -> (f64, f64) {
        let x = match self.x_axis {
            XAxis::Source => point.primary_val,
            XAxis::Voltage => point.v_probe,
        };
        let y = match self.y_axis {
            YAxis::Current => point.i_probe,
            YAxis::Voltage => point.v_probe,
            YAxis::Power => point.v_probe * point.i_probe,
        };
        (x, y)
    }

    fn plotted(&self, point: &DcPoint) -> Option<(f64, f64)> {
        let (x, y) = self.raw(point);
        if (self.log_x && x.abs() < 1e-15) || (self.log_y && y.abs() < 1e-15) {
            return None;
        }
        Some((
            if self.log_x { x.abs().log10() } else { x },
            if self.log_y { y.abs().log10() } else { y },
        ))
    }

    fn fit(&mut self) {
        let mut bounds = Bounds {
            x_min: f64::INFINITY,
            x_max: f64::NEG_INFINITY,
            y_min: f64::INFINITY,
            y_max: f64::NEG_INFINITY,
        };
        for point in self.traces.iter().flat_map(|trace| &trace.points) {
            if let Some((x, y)) = self.plotted(point) {
                bounds.x_min = bounds.x_min.min(x);
                bounds.x_max = bounds.x_max.max(x);
                bounds.y_min = bounds.y_min.min(y);
                bounds.y_max = bounds.y_max.max(y);
            }
        }
        if !bounds.x_min.is_finite() {
            self.bounds = None;
            self.full_bounds = None;
            return;
        }
        for (min, max, fallback) in [
            (
                &mut bounds.x_min,
                &mut bounds.x_max,
                if self.log_x { 1.0_f64 } else { 0.001_f64 },
            ),
            (
                &mut bounds.y_min,
                &mut bounds.y_max,
                if self.log_y { 1.0 } else { 0.001 },
            ),
        ] {
            let span = *max - *min;
            let pad = if span < 1e-15 {
                fallback.max(min.abs() * 0.05)
            } else {
                span * 0.08
            };
            *min -= pad;
            *max += pad;
        }
        self.bounds = Some(bounds);
        self.full_bounds = Some(bounds);
        self.hover = None;
        self.pinned = None;
    }

    fn csv(&self) -> String {
        let mut result =
            String::from("probe_pin,secondary_val,primary_val,v_probe_v,i_probe_a,power_w\n");
        for trace in &self.traces {
            for point in &trace.points {
                result.push_str(&format!(
                    "{},{},{},{},{},{}\n",
                    csv_field(&trace.probe),
                    point.secondary_val,
                    point.primary_val,
                    point.v_probe,
                    point.i_probe,
                    point.v_probe * point.i_probe
                ));
            }
        }
        result
    }

    fn choose_csv(&mut self) {
        if let Some(path) = FileDialog::new()
            .set_title(i18n::tr("Export DC Sweep CSV"))
            .add_filter("CSV", &["csv"])
            .set_file_name("dc-sweep.csv")
            .save_file()
        {
            let result = check_extension(&path, "csv").and_then(|()| {
                fs::write(&path, self.csv())
                    .map_err(|error| format!("Cannot save {}: {error}", path.display()))
            });
            self.status = match result {
                Ok(()) => format!("{}{}", i18n::tr("Exported CSV: "), path.display()),
                Err(error) => error,
            };
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, canvas: &Canvas, running: bool) {
        ctx.input(|input| {
            for event in &input.events {
                if let egui::Event::Screenshot {
                    user_data, image, ..
                } = event
                {
                    if let Some(request) = user_data
                        .data
                        .as_ref()
                        .and_then(|data| data.downcast_ref::<Screenshot>())
                    {
                        self.status = match save_screenshot(
                            &request.path,
                            image,
                            request.rect,
                            request.scale,
                        ) {
                            Ok(()) => format!(
                                "{}{}",
                                i18n::tr("Saved plot image: "),
                                request.path.display()
                            ),
                            Err(error) => error,
                        };
                    }
                }
            }
        });
        if !self.open {
            return;
        }
        self.synchronize(canvas);
        self.poll();
        let mut open = self.open;
        let mut run = false;
        let mut png = None;
        egui::Window::new(i18n::tr("DC Parameter Sweep / Curve Tracer"))
            .id(egui::Id::new("dc_sweep"))
            .open(&mut open)
            .default_size([980.0, 640.0])
            .min_size([550.0, 400.0])
            .vscroll(true)
            .show(ctx, |ui| {
                if running {
                    ui.label(i18n::tr(
                        "The sweep uses the editor circuit, not live simulation state.",
                    ));
                }
                ui.label(i18n::tr(
                    "Unconverged steps may repeat the last converged value.",
                ));
                let source_ids: Vec<_> = self.sources.iter().map(|s| s.id.clone()).collect();
                ui.add_enabled_ui(self.pending.is_none(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(i18n::tr("Primary Source:"));
                        combo(ui, "dc_primary", &mut self.primary, &source_ids, None);
                        fields(
                            ui,
                            &mut self.primary_start,
                            &mut self.primary_stop,
                            &mut self.primary_step,
                        );
                        ui.label(self.source_unit(&self.primary));
                        run = ui.button(i18n::tr("Run Sweep")).clicked();
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut self.secondary_enabled, i18n::tr("Secondary (Family):"));
                        ui.add_enabled_ui(self.secondary_enabled, |ui| {
                            combo(ui, "dc_secondary", &mut self.secondary, &source_ids, None);
                            fields(
                                ui,
                                &mut self.secondary_start,
                                &mut self.secondary_stop,
                                &mut self.secondary_step,
                            );
                            ui.label(self.source_unit(&self.secondary));
                        });
                        if ui
                            .add_enabled(!self.traces.is_empty(), egui::Button::new("CSV"))
                            .clicked()
                        {
                            self.choose_csv();
                        }
                        if ui
                            .add_enabled(!self.traces.is_empty(), egui::Button::new("PNG"))
                            .clicked()
                        {
                            png = FileDialog::new()
                                .set_title(i18n::tr("Save DC Sweep Plot Image"))
                                .add_filter("PNG", &["png"])
                                .set_file_name("dc-sweep.png")
                                .save_file();
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(i18n::tr("Probe:"));
                        combo(ui, "dc_probe", &mut self.probe, &self.probes, None);
                        if ui
                            .add_enabled(
                                !self.probe.is_empty() && !self.extra_probes.contains(&self.probe),
                                egui::Button::new("+"),
                            )
                            .clicked()
                        {
                            self.extra_probes.push(self.probe.clone());
                        }
                        ui.label(i18n::tr("Ref:"));
                        combo(
                            ui,
                            "dc_ref",
                            &mut self.reference,
                            &self.probes,
                            Some(&i18n::tr("GND")),
                        );
                    });
                });
                let old_axes = (self.x_axis, self.y_axis, self.log_x, self.log_y);
                ui.horizontal_wrapped(|ui| {
                    ui.label(i18n::tr("Y:"));
                    egui::ComboBox::from_id_salt("dc_y")
                        .selected_text(i18n::tr(match self.y_axis {
                            YAxis::Current => "Current (I)",
                            YAxis::Voltage => "Voltage (V)",
                            YAxis::Power => "Power (W)",
                        }))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.y_axis,
                                YAxis::Current,
                                i18n::tr("Current (I)"),
                            );
                            ui.selectable_value(
                                &mut self.y_axis,
                                YAxis::Voltage,
                                i18n::tr("Voltage (V)"),
                            );
                            ui.selectable_value(
                                &mut self.y_axis,
                                YAxis::Power,
                                i18n::tr("Power (W)"),
                            );
                        });
                    ui.label(i18n::tr("X:"));
                    egui::ComboBox::from_id_salt("dc_x")
                        .selected_text(i18n::tr(match self.x_axis {
                            XAxis::Source => "Source Value",
                            XAxis::Voltage => "Probe Voltage (V)",
                        }))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.x_axis,
                                XAxis::Source,
                                i18n::tr("Source Value"),
                            );
                            ui.selectable_value(
                                &mut self.x_axis,
                                XAxis::Voltage,
                                i18n::tr("Probe Voltage (V)"),
                            );
                        });
                    ui.checkbox(&mut self.log_x, i18n::tr("Log X"));
                    ui.checkbox(&mut self.log_y, i18n::tr("Log Y"));
                    if ui
                        .add_enabled(
                            self.full_bounds.is_some(),
                            egui::Button::new(i18n::tr("Reset Zoom")),
                        )
                        .clicked()
                    {
                        self.bounds = self.full_bounds;
                    }
                });
                if old_axes != (self.x_axis, self.y_axis, self.log_x, self.log_y) {
                    self.fit();
                }
                if !self.extra_probes.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(i18n::tr("Pinned probes:"));
                        let mut remove = None;
                        for (index, probe) in self.extra_probes.iter().enumerate() {
                            if ui.button(format!("{probe} ×")).clicked() {
                                remove = Some(index);
                            }
                        }
                        if let Some(index) = remove {
                            self.extra_probes.remove(index);
                        }
                    });
                }
                if self.traces.len() > 1 {
                    ui.horizontal_wrapped(|ui| {
                        for (index, trace) in self.traces.iter().take(16).enumerate() {
                            ui.colored_label(
                                trace_color(index, ui.visuals().dark_mode),
                                &trace.label,
                            );
                        }
                        if self.traces.len() > 16 {
                            ui.label(format!("+{} {}", self.traces.len() - 16, i18n::tr("more")));
                        }
                    });
                }
                if !self.traces.is_empty() && self.bounds.is_none() {
                    ui.label(i18n::tr(
                        "No nonzero points to display on the selected logarithmic axes.",
                    ));
                } else {
                    ui.label(self.readout());
                }
                let rect = self.plot(ui);
                if let Some(path) = png.take() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
                        Screenshot {
                            path,
                            rect,
                            scale: ctx.pixels_per_point(),
                        },
                    )));
                    self.status = i18n::tr("Capturing plot image...");
                }
            });
        self.open = open;
        if run && self.pending.is_none() {
            self.run(canvas, ctx);
        }
    }

    fn readout(&self) -> String {
        let Some((trace, index)) = self.hover else {
            return self.status.clone();
        };
        let point = &self.traces[trace].points[index];
        let (x, y) = self.raw(point);
        if let Some((p_trace, p_index)) = self.pinned {
            if (trace, index) != (p_trace, p_index) {
                let (px, py) = self.raw(&self.traces[p_trace].points[p_index]);
                let (dx, dy) = (x - px, y - py);
                let slope = if dx.abs() > 1e-15 {
                    format!(" | ΔY/ΔX = {:.5e}", dy / dx)
                } else {
                    String::new()
                };
                return format!("C1 → C2 | ΔX = {dx:.6e} | ΔY = {dy:.6e}{slope}");
            }
        }
        format!(
            "{} | X = {x:.6e} | Y = {y:.6e} | V = {:.6e} V | I = {:.6e} A | P = {:.6e} W",
            self.traces[trace].label,
            point.v_probe,
            point.i_probe,
            point.v_probe * point.i_probe
        )
    }

    fn plot(&mut self, ui: &mut egui::Ui) -> Rect {
        let visible = ui.clip_rect().intersect(ui.ctx().screen_rect());
        let origin = ui.cursor().min;
        let desired = Vec2::new(
            ui.available_width()
                .max(400.0)
                .min((visible.right() - origin.x).max(1.0)),
            ui.available_height()
                .max(260.0)
                .min((visible.bottom() - origin.y).max(1.0)),
        );
        let (rect, response) = ui.allocate_exact_size(desired, Sense::click_and_drag());
        let palette = ColorTheme::qt_palette(ui.visuals().dark_mode);
        let foreground = theme_color(palette.text);
        let grid = theme_color(palette.mid);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme_color(palette.base));
        let pane = Rect::from_min_max(
            rect.min + Vec2::new(78.0, 16.0),
            rect.max - Vec2::new(20.0, 46.0),
        );
        if pane.width() <= 0.0 || pane.height() <= 0.0 {
            return rect;
        }
        let bounds = self.bounds.unwrap_or(Bounds {
            x_min: 0.0,
            x_max: 5.0,
            y_min: 0.0,
            y_max: 0.02,
        });
        let map_x = |x: f64| {
            pane.left() + ((x - bounds.x_min) / (bounds.x_max - bounds.x_min)) as f32 * pane.width()
        };
        let map = |x: f64, y: f64| Pos2::new(map_x(x), map_y(y, bounds.y_min, bounds.y_max, pane));
        painter.rect_stroke(pane, 0.0, Stroke::new(1.0_f32, grid), StrokeKind::Inside);
        let font = FontId::proportional(11.0);
        for tick in 0..=5 {
            let fraction = tick as f64 / 5.0;
            let x = bounds.x_min + fraction * (bounds.x_max - bounds.x_min);
            let y = bounds.y_min + fraction * (bounds.y_max - bounds.y_min);
            let pos = map(x, y);
            painter.line_segment(
                [
                    Pos2::new(pos.x, pane.top()),
                    Pos2::new(pos.x, pane.bottom()),
                ],
                Stroke::new(0.5_f32, grid),
            );
            painter.line_segment(
                [
                    Pos2::new(pane.left(), pos.y),
                    Pos2::new(pane.right(), pos.y),
                ],
                Stroke::new(0.5_f32, grid),
            );
            let x_value = if self.log_x { 10_f64.powf(x) } else { x };
            let y_value = if self.log_y { 10_f64.powf(y) } else { y };
            let label = format!("{x_value:.2e}");
            let half_width = painter
                .layout_no_wrap(label.clone(), font.clone(), foreground)
                .size()
                .x
                * 0.5;
            let label_x = pos
                .x
                .min(rect.right() - half_width)
                .max(rect.left() + half_width);
            painter.text(
                Pos2::new(label_x, pane.bottom() + 4.0),
                Align2::CENTER_TOP,
                label,
                font.clone(),
                foreground,
            );
            painter.text(
                Pos2::new(pane.left() - 5.0, pos.y),
                Align2::RIGHT_CENTER,
                format!("{y_value:.2e}"),
                font.clone(),
                foreground,
            );
        }
        let x_label = if self.x_axis == XAxis::Voltage {
            "V"
        } else if self.traces.is_empty() {
            self.source_unit(&self.primary)
        } else {
            &self.result_unit
        };
        let y_label = match self.y_axis {
            YAxis::Current => "A",
            YAxis::Voltage => "V",
            YAxis::Power => "W",
        };
        painter.text(
            Pos2::new(pane.center().x, rect.bottom() - 4.0),
            Align2::CENTER_BOTTOM,
            format!("X [{x_label}]{}", if self.log_x { " log |x|" } else { "" }),
            font.clone(),
            foreground,
        );
        painter.text(
            Pos2::new(pane.left() + 5.0, pane.top() + 4.0),
            Align2::LEFT_TOP,
            format!("Y [{y_label}]{}", if self.log_y { " log |y|" } else { "" }),
            font.clone(),
            foreground,
        );
        let clipped = painter.with_clip_rect(pane);
        for (index, trace) in self.traces.iter().enumerate() {
            let color = trace_color(index, ui.visuals().dark_mode);
            for pair in trace.points.windows(2) {
                if let (Some((x1, y1)), Some((x2, y2))) =
                    (self.plotted(&pair[0]), self.plotted(&pair[1]))
                {
                    clipped.line_segment([map(x1, y1), map(x2, y2)], Stroke::new(1.5_f32, color));
                }
            }
            if trace.points.len() == 1 {
                if let Some((x, y)) = self.plotted(&trace.points[0]) {
                    clipped.circle_filled(map(x, y), 2.5, color);
                }
            }
        }
        if !self.traces.is_empty() {
            if response.secondary_clicked() {
                self.pinned = None;
            }
            if response.double_clicked() {
                self.bounds = self.full_bounds;
            }
            if response.drag_started() {
                self.drag_start = response
                    .interact_pointer_pos()
                    .filter(|pos| pane.contains(*pos));
            }
            self.hover = response
                .hover_pos()
                .filter(|pos| pane.contains(*pos))
                .and_then(|pos| {
                    let mut best = None;
                    let mut distance = 28.0_f32.powi(2);
                    for (trace_index, trace) in self.traces.iter().enumerate() {
                        for (point_index, point) in trace.points.iter().enumerate() {
                            if let Some((x, y)) = self.plotted(point) {
                                let point_pos = map(x, y);
                                if pane.contains(point_pos) {
                                    let next = point_pos.distance_sq(pos);
                                    if next < distance {
                                        distance = next;
                                        best = Some((trace_index, point_index));
                                    }
                                }
                            }
                        }
                    }
                    best
                });
            if response.clicked() {
                self.pinned = self.hover;
            }
            if let Some(pos) = response.hover_pos().filter(|pos| pane.contains(*pos)) {
                let scroll = ui.input(|input| input.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    if let Some(full) = self.full_bounds {
                        let fx = f64::from((pos.x - pane.left()) / pane.width()).clamp(0.0, 1.0);
                        let fy = f64::from((pane.bottom() - pos.y) / pane.height()).clamp(0.0, 1.0);
                        let factor = if scroll > 0.0 { 0.78 } else { 1.28 };
                        let (x_min, x_max) = zoom_axis(
                            bounds.x_min,
                            bounds.x_max,
                            full.x_min,
                            full.x_max,
                            fx,
                            factor,
                        );
                        let (y_min, y_max) = zoom_axis(
                            bounds.y_min,
                            bounds.y_max,
                            full.y_min,
                            full.y_max,
                            fy,
                            factor,
                        );
                        self.bounds = Some(Bounds {
                            x_min,
                            x_max,
                            y_min,
                            y_max,
                        });
                    }
                }
            }
            if response.drag_stopped() {
                if let (Some(start), Some(end)) =
                    (self.drag_start.take(), response.interact_pointer_pos())
                {
                    let x0 = start.x.min(end.x).clamp(pane.left(), pane.right());
                    let x1 = start.x.max(end.x).clamp(pane.left(), pane.right());
                    let y0 = start.y.min(end.y).clamp(pane.top(), pane.bottom());
                    let y1 = start.y.max(end.y).clamp(pane.top(), pane.bottom());
                    if x1 - x0 > 10.0 && y1 - y0 > 10.0 {
                        let x = |p: f32| {
                            bounds.x_min
                                + f64::from((p - pane.left()) / pane.width())
                                    * (bounds.x_max - bounds.x_min)
                        };
                        let y = |p: f32| {
                            bounds.y_min
                                + f64::from((pane.bottom() - p) / pane.height())
                                    * (bounds.y_max - bounds.y_min)
                        };
                        self.bounds = Some(Bounds {
                            x_min: x(x0),
                            x_max: x(x1),
                            y_min: y(y1),
                            y_max: y(y0),
                        });
                    }
                }
            }
            for (trace, index) in [self.pinned, self.hover].into_iter().flatten() {
                if let Some((x, y)) = self.plotted(&self.traces[trace].points[index]) {
                    clipped.circle_stroke(map(x, y), 4.0, Stroke::new(1.0_f32, foreground));
                }
            }
            if response.dragged() {
                if let (Some(start), Some(end)) = (self.drag_start, response.interact_pointer_pos())
                {
                    painter.rect_stroke(
                        Rect::from_two_pos(start, end).intersect(pane),
                        0.0,
                        Stroke::new(1.0_f32, theme_color(palette.highlight)),
                        StrokeKind::Inside,
                    );
                }
            }
        }
        rect
    }
}

fn fields(ui: &mut egui::Ui, start: &mut String, stop: &mut String, step: &mut String) {
    for (label, value) in [("Start:", start), ("Stop:", stop), ("Step:", step)] {
        ui.label(i18n::tr(label));
        ui.add_sized([68.0, 20.0], egui::TextEdit::singleline(value));
    }
}

fn zoom_axis(
    min: f64,
    max: f64,
    full_min: f64,
    full_max: f64,
    fraction: f64,
    factor: f64,
) -> (f64, f64) {
    let full_span = full_max - full_min;
    let span = ((max - min) * factor).clamp(full_span * 1e-4, full_span);
    let anchor = min + fraction * (max - min);
    let start = (anchor - fraction * span).clamp(full_min, full_max - span);
    (start, start + span)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::tests::{painted_text, text_position};

    fn divider() -> Canvas {
        let mut canvas = Canvas::empty();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("divider.sim1");
        canvas
            .load_circ1(&fs::read_to_string(path).unwrap(), None)
            .unwrap();
        canvas
    }

    fn frame(
        ctx: &egui::Context,
        panel: &mut DcSweep,
        canvas: &Canvas,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 900.0))),
                events,
                ..Default::default()
            },
            |ctx| panel.show(ctx, canvas, false),
        )
    }

    fn wait(ctx: &egui::Context, panel: &mut DcSweep, canvas: &Canvas) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while panel.pending.is_some() {
            let _ = frame(ctx, panel, canvas, vec![]);
            assert!(Instant::now() < deadline, "{}", panel.status);
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn ui_sweeps_family_and_multiple_differential_probes() {
        let mut canvas = divider();
        let original = canvas.to_circ1();
        let ctx = egui::Context::default();
        let mut panel = DcSweep {
            open: true,
            ..Default::default()
        };
        let _ = frame(&ctx, &mut panel, &canvas, vec![]);
        panel.primary = "Fixed Voltage-1".into();
        panel.primary_stop = "4V".into();
        panel.primary_step = "2V".into();
        panel.secondary_enabled = true;
        panel.secondary = "Resistor-2".into();
        panel.secondary_start = "1k".into();
        panel.secondary_stop = "2k".into();
        panel.secondary_step = "1k".into();
        panel.probe = "Resistor-2-rPin".into();
        panel.extra_probes.push("Resistor-2-lPin".into());
        panel.reference = "Ground-4-Gnd".into();
        let output = frame(&ctx, &mut panel, &canvas, vec![]);
        let pos = text_position(&output, &i18n::tr("Run Sweep"));
        for pressed in [true, false] {
            let _ = frame(
                &ctx,
                &mut panel,
                &canvas,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(panel.pending.is_some());
        wait(&ctx, &mut panel, &canvas);
        assert_eq!(panel.traces.len(), 4, "{}", panel.status);
        assert_eq!(panel.traces[0].points.len(), 3);
        assert!((panel.traces[0].points[2].v_probe - 2.0).abs() < 1e-4);
        assert!((panel.traces[1].points[2].v_probe - 4.0 / 3.0).abs() < 1e-4);
        assert!((panel.traces[2].points[2].v_probe - 4.0).abs() < 1e-4);
        assert_eq!(canvas.to_circ1(), original);
        let csv = panel.csv();
        assert_eq!(csv.lines().count(), 13);
        assert!(
            csv.starts_with("probe_pin,secondary_val,primary_val,v_probe_v,i_probe_a,power_w\n")
        );
        assert!(
            painted_text(&frame(&ctx, &mut panel, &canvas, vec![])).contains(&"Y [A]".to_string())
        );
        canvas
            .try_set_prop_text_for("Resistor-2", "Resistance".into(), "2 kΩ".into())
            .unwrap();
        let _ = frame(&ctx, &mut panel, &canvas, vec![]);
        assert!(panel.traces.is_empty());
        assert_eq!(
            panel.status,
            i18n::tr("Circuit changed. Run the sweep again.")
        );
    }

    #[test]
    fn rejects_invalid_and_identical_sources_and_ignores_stale_worker_results() {
        let mut canvas = divider();
        let ctx = egui::Context::default();
        let mut panel = DcSweep {
            open: true,
            ..Default::default()
        };
        let _ = frame(&ctx, &mut panel, &canvas, vec![]);
        panel.primary = "Fixed Voltage-1".into();
        panel.probe = "Resistor-2-rPin".into();
        panel.primary_start = "invalid".into();
        panel.run(&canvas, &ctx);
        assert!(panel.pending.is_none());
        assert_eq!(panel.status, i18n::tr("Invalid sweep value"));
        panel.primary_start = "0".into();
        panel.secondary_enabled = true;
        panel.secondary = panel.primary.clone();
        panel.run(&canvas, &ctx);
        assert!(panel.pending.is_none());
        assert_eq!(
            panel.status,
            i18n::tr("Primary and secondary sources must be different components.")
        );
        panel.secondary_enabled = false;
        panel.run(&canvas, &ctx);
        assert!(panel.pending.is_some());
        canvas
            .try_set_prop_text_for("Resistor-2", "Resistance".into(), "2 kΩ".into())
            .unwrap();
        wait(&ctx, &mut panel, &canvas);
        assert!(panel.traces.is_empty());
        assert_eq!(
            panel.status,
            i18n::tr("Circuit changed. Run the sweep again.")
        );
    }

    #[test]
    fn logarithmic_axes_use_magnitudes_and_handle_zero() {
        let mut panel = DcSweep::default();
        let point = DcPoint {
            primary_val: -10.0,
            secondary_val: 0.0,
            v_probe: 2.0,
            i_probe: -0.001,
        };
        panel.log_x = true;
        panel.log_y = true;
        let (x, y) = panel.plotted(&point).unwrap();
        assert!((x - 1.0).abs() < 1e-12);
        assert!((y + 3.0).abs() < 1e-12);
        panel.y_axis = YAxis::Power;
        assert!((panel.plotted(&point).unwrap().1 - 0.002_f64.log10()).abs() < 1e-12);
        assert!(
            panel
                .plotted(&DcPoint {
                    i_probe: 0.0,
                    ..point
                })
                .is_none()
        );
        panel.traces.push(Trace {
            label: "zero".into(),
            probe: "zero".into(),
            points: vec![DcPoint {
                i_probe: 0.0,
                ..point
            }],
        });
        panel.fit();
        assert!(panel.bounds.is_none());
    }
}
