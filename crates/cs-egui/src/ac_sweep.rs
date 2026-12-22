use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use cs_engine::canvas::Canvas;
use cs_engine::i18n;
use cs_engine::simulation::AcTrace;
use cs_engine::theme::{ColorId, ColorTheme};
use cs_engine::units;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use resvg::tiny_skia;
use rfd::FileDialog;

use crate::theme_color;

struct PlotTrace {
    trace: AcTrace,
    unwrapped: Vec<f64>,
}

impl PlotTrace {
    fn new(trace: AcTrace) -> Self {
        let mut offset = 0.0;
        let mut last = None;
        let unwrapped = trace
            .points
            .iter()
            .map(|point| {
                if let Some(previous) = last {
                    let delta = point.phase_deg - previous;
                    if delta > 180.0 {
                        offset -= 360.0;
                    } else if delta < -180.0 {
                        offset += 360.0;
                    }
                }
                last = Some(point.phase_deg);
                point.phase_deg + offset
            })
            .collect();
        Self { trace, unwrapped }
    }

    fn label(&self) -> String {
        match &self.trace.ref_pin {
            Some(reference) => format!("{} - {reference}", self.trace.probe_pin),
            None => self.trace.probe_pin.clone(),
        }
    }
}

fn db(gain: f64) -> f64 {
    if gain > 1e-15 {
        20.0 * gain.log10()
    } else {
        -300.0
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    log_lo: f64,
    log_hi: f64,
    db_lo: f64,
    db_hi: f64,
}

struct SweepResult {
    snapshot: String,
    path: Option<String>,
    traces: Result<Vec<AcTrace>, String>,
}

struct Screenshot {
    path: PathBuf,
    rect: Rect,
    scale: f32,
}

pub struct AcSweep {
    pub open: bool,
    snapshot: String,
    path: Option<String>,
    sources: Vec<String>,
    probes: Vec<String>,
    source: String,
    probe: String,
    reference: String,
    extra_probes: Vec<String>,
    start: String,
    stop: String,
    per_decade: String,
    unwrap: bool,
    traces: Vec<PlotTrace>,
    bounds: Option<Bounds>,
    full_bounds: Option<Bounds>,
    pinned: Option<usize>,
    hover: Option<usize>,
    drag_start: Option<Pos2>,
    pending: Option<Receiver<SweepResult>>,
    status: String,
}

impl Default for AcSweep {
    fn default() -> Self {
        Self {
            open: false,
            snapshot: String::new(),
            path: None,
            sources: Vec::new(),
            probes: Vec::new(),
            source: String::new(),
            probe: String::new(),
            reference: String::new(),
            extra_probes: Vec::new(),
            start: "10".into(),
            stop: "100k".into(),
            per_decade: "20".into(),
            unwrap: false,
            traces: Vec::new(),
            bounds: None,
            full_bounds: None,
            pinned: None,
            hover: None,
            drag_start: None,
            pending: None,
            status: i18n::tr("Choose a voltage source and probe pin, then click Run Sweep."),
        }
    }
}

impl AcSweep {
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
        self.sources = circuit.ac_sources();
        self.probes = circuit.ac_probes();
        if !self.sources.contains(&self.source) {
            self.source = self.sources.first().cloned().unwrap_or_default();
        }
        if !self.probes.contains(&self.probe) {
            self.probe = self.probes.first().cloned().unwrap_or_default();
        }
        if !self.reference.is_empty() && !self.probes.contains(&self.reference) {
            self.reference.clear();
        }
        self.extra_probes
            .retain(|probe| self.probes.contains(probe));
        self.traces.clear();
        self.bounds = None;
        self.full_bounds = None;
        self.pinned = None;
        self.hover = None;
        if had_results {
            self.status = i18n::tr("Circuit changed. Run the sweep again.");
        }
    }

    fn run(&mut self, canvas: &Canvas, ctx: &egui::Context) {
        let Some(start) = units::try_parse_si(&self.start, "Hz") else {
            self.status = i18n::tr("Invalid start frequency");
            return;
        };
        let Some(stop) = units::try_parse_si(&self.stop, "Hz") else {
            self.status = i18n::tr("Invalid stop frequency");
            return;
        };
        let Ok(per_decade) = self.per_decade.trim().parse::<u32>() else {
            self.status = i18n::tr("Points per decade must be an integer from 1 to 10000");
            return;
        };
        if start <= 0.0 || stop < start {
            self.status = i18n::tr("Frequencies must be positive and stop must not precede start");
            return;
        }
        if !(1..=10_000).contains(&per_decade) {
            self.status = i18n::tr("Points per decade must be an integer from 1 to 10000");
            return;
        }
        if self.source.is_empty() || self.probe.is_empty() {
            self.status = i18n::tr("Choose a voltage source and a probe pin.");
            return;
        }
        let mut probes = vec![self.probe.clone()];
        for probe in &self.extra_probes {
            if !probes.contains(probe) {
                probes.push(probe.clone());
            }
        }
        let source = self.source.clone();
        let reference = self.reference.clone();
        let snapshot = self.snapshot.clone();
        let path = self.path.clone();
        let search = canvas.subc_search();
        let ctx = ctx.clone();
        let (sender, receiver) = mpsc::channel();
        match thread::Builder::new()
            .name("cs-egui-ac-sweep".into())
            .spawn(move || {
                let traces = (|| {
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
                    let mut circuit = copy.scene().to_circuit();
                    let reference = (!reference.is_empty()).then_some(reference.as_str());
                    let pairs: Vec<_> = probes
                        .iter()
                        .map(|probe| (probe.as_str(), reference))
                        .collect();
                    circuit
                        .ac_sweep_multi(&source, &pairs, start, stop, per_decade)
                        .map_err(|error| error.to_string())
                })();
                let _ = sender.send(SweepResult {
                    snapshot,
                    path,
                    traces,
                });
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.pending = Some(receiver);
                self.traces.clear();
                self.bounds = None;
                self.full_bounds = None;
                self.pinned = None;
                self.hover = None;
                self.status = i18n::tr("Running AC sweep...");
            }
            Err(error) => self.status = format!("Cannot start AC sweep: {error}"),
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
                match result.traces {
                    Ok(traces)
                        if traces.first().is_some_and(|t| !t.points.is_empty())
                            && traces.iter().all(|trace| {
                                trace.points.len() == traces[0].points.len()
                                    && trace.points.iter().all(|point| {
                                        point.hz.is_finite()
                                            && point.hz > 0.0
                                            && point.mag.is_finite()
                                            && point.gain.is_finite()
                                            && point.phase_deg.is_finite()
                                    })
                            }) =>
                    {
                        self.traces = traces.into_iter().map(PlotTrace::new).collect();
                        self.fit();
                        self.pinned = None;
                        self.hover = None;
                        self.status = self.summary();
                    }
                    Ok(_) => {
                        self.traces.clear();
                        self.bounds = None;
                        self.full_bounds = None;
                        self.status = i18n::tr("AC sweep returned empty or invalid results");
                    }
                    Err(error) => {
                        self.traces.clear();
                        self.bounds = None;
                        self.full_bounds = None;
                        self.status = error;
                    }
                }
            }
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.status = i18n::tr("AC sweep worker stopped unexpectedly");
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    fn fit(&mut self) {
        let Some(first) = self
            .traces
            .first()
            .and_then(|trace| trace.trace.points.first())
        else {
            return;
        };
        let last = self.traces[0].trace.points.last().expect("nonempty trace");
        let mut log_lo = first.hz.log10();
        let mut log_hi = last.hz.log10();
        if (log_hi - log_lo).abs() < 1e-12 {
            log_lo -= 0.5;
            log_hi += 0.5;
        }
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for point in self.traces.iter().flat_map(|t| &t.trace.points) {
            let value = db(point.gain);
            lo = lo.min(value);
            hi = hi.max(value);
        }
        if hi - lo > 80.0 {
            lo = hi - 80.0;
        }
        if hi - lo < 6.0 {
            let mid = (hi + lo) * 0.5;
            lo = mid - 3.0;
            hi = mid + 3.0;
        }
        let pad = (hi - lo) * 0.08;
        let bounds = Bounds {
            log_lo,
            log_hi,
            db_lo: lo - pad,
            db_hi: hi + pad,
        };
        self.bounds = Some(bounds);
        self.full_bounds = Some(bounds);
    }

    fn summary(&self) -> String {
        let Some(trace) = self.traces.first() else {
            return String::new();
        };
        let Some(peak) = trace
            .trace
            .points
            .iter()
            .max_by(|a, b| db(a.gain).total_cmp(&db(b.gain)))
        else {
            return String::new();
        };
        let threshold = db(peak.gain) - 3.0;
        let mut crossings = Vec::new();
        for pair in trace.trace.points.windows(2) {
            let a = db(pair[0].gain);
            let b = db(pair[1].gain);
            if (a >= threshold && b < threshold) || (a < threshold && b >= threshold) {
                let fraction = (threshold - a) / (b - a);
                let freq = 10_f64.powf(
                    pair[0].hz.log10() + fraction * (pair[1].hz.log10() - pair[0].hz.log10()),
                );
                crossings.push(format_hz(freq));
                if crossings.len() == 2 {
                    break;
                }
            }
        }
        let cutoff = if crossings.is_empty() {
            String::new()
        } else {
            format!(" | -3 dB: {}", crossings.join(", "))
        };
        format!(
            "{}{:.2} dB @ {}{cutoff}",
            i18n::tr("Peak: "),
            db(peak.gain),
            format_hz(peak.hz)
        )
    }

    fn csv(&self) -> String {
        let mut lines = vec!["freq_hz".to_string()];
        for trace in &self.traces {
            let label = trace.label().replace(',', "_");
            for suffix in ["db", "phase_deg", "mag_v", "gain"] {
                lines[0].push(',');
                lines[0].push_str(&csv_field(&format!("{label}_{suffix}")));
            }
        }
        if let Some(first) = self.traces.first() {
            for index in 0..first.trace.points.len() {
                let mut row = first.trace.points[index].hz.to_string();
                for trace in &self.traces {
                    let point = &trace.trace.points[index];
                    let phase = if self.unwrap {
                        trace.unwrapped[index]
                    } else {
                        point.phase_deg
                    };
                    row.push_str(&format!(
                        ",{},{},{},{}",
                        db(point.gain),
                        phase,
                        point.mag,
                        point.gain
                    ));
                }
                lines.push(row);
            }
        }
        lines.join("\n") + "\n"
    }

    fn choose_csv(&mut self) {
        if let Some(path) = FileDialog::new()
            .set_title(i18n::tr("Export AC Sweep CSV"))
            .add_filter("CSV", &["csv"])
            .set_file_name("ac-sweep.csv")
            .save_file()
        {
            let result = check_extension(&path, "csv").and_then(|()| {
                fs::write(&path, self.csv())
                    .map_err(|error| format!("Cannot save {}: {error}", path.display()))
            });
            match result {
                Ok(()) => self.status = format!("{}{}", i18n::tr("Exported CSV: "), path.display()),
                Err(error) => self.status = error,
            }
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
        egui::Window::new(i18n::tr("AC Sweep"))
            .id(egui::Id::new("ac_sweep"))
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
                ui.add_enabled_ui(self.pending.is_none(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(i18n::tr("Source:"));
                        combo(ui, "ac_source", &mut self.source, &self.sources, None);
                        ui.label(i18n::tr("Probe:"));
                        combo(ui, "ac_probe", &mut self.probe, &self.probes, None);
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
                            "ac_reference",
                            &mut self.reference,
                            &self.probes,
                            Some(&i18n::tr("GND")),
                        );
                        run = ui
                            .add_enabled(
                                self.pending.is_none(),
                                egui::Button::new(i18n::tr("Run Sweep")),
                            )
                            .clicked();
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(i18n::tr("Start (Hz):"));
                        ui.add_sized([72.0, 20.0], egui::TextEdit::singleline(&mut self.start));
                        ui.label(i18n::tr("Stop (Hz):"));
                        ui.add_sized([72.0, 20.0], egui::TextEdit::singleline(&mut self.stop));
                        ui.label(i18n::tr("Pts/dec:"));
                        ui.add_sized(
                            [48.0, 20.0],
                            egui::TextEdit::singleline(&mut self.per_decade),
                        );
                        ui.checkbox(&mut self.unwrap, i18n::tr("Unwrap phase"));
                        if ui
                            .add_enabled(
                                self.bounds.is_some(),
                                egui::Button::new(i18n::tr("Reset Zoom")),
                            )
                            .clicked()
                        {
                            self.bounds = self.full_bounds;
                        }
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
                                .set_title(i18n::tr("Save AC Sweep Plot Image"))
                                .add_filter("PNG", &["png"])
                                .set_file_name("ac-sweep.png")
                                .save_file();
                        }
                    });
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
                });
                ui.horizontal_wrapped(|ui| {
                    if self.traces.len() == 1 {
                        ui.colored_label(
                            trace_color(0, ui.visuals().dark_mode),
                            i18n::tr("Magnitude"),
                        );
                        ui.colored_label(phase_color(ui.visuals().dark_mode), i18n::tr("Phase"));
                    } else {
                        for (index, trace) in self.traces.iter().enumerate() {
                            ui.colored_label(
                                trace_color(index, ui.visuals().dark_mode),
                                trace.label(),
                            );
                        }
                    }
                });
                ui.label(self.readout());
                let plot_rect = self.plot(ui);
                if let Some(path) = png.take() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
                        Screenshot {
                            path,
                            rect: plot_rect,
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
        let Some(index) = self.hover else {
            return self.status.clone();
        };
        let Some(first) = self.traces.first().and_then(|t| t.trace.points.get(index)) else {
            return self.status.clone();
        };
        if let Some(pinned) = self.pinned.filter(|pinned| *pinned != index) {
            let origin = &self.traces[0].trace.points[pinned];
            let delta_phase = if self.unwrap {
                self.traces[0].unwrapped[index] - self.traces[0].unwrapped[pinned]
            } else {
                first.phase_deg - origin.phase_deg
            };
            let decades = (first.hz / origin.hz).log10();
            let delta_db = db(first.gain) - db(origin.gain);
            let slope = if decades.abs() > 1e-12 {
                delta_db / decades
            } else {
                0.0
            };
            return format!(
                "C1 {} → C2 {} | Δf {} ({decades:.2} dec) | ΔMag {delta_db:+.2} dB ({slope:.1} dB/dec) | ΔPh {delta_phase:+.1}°",
                format_hz(origin.hz),
                format_hz(first.hz),
                format_hz(first.hz - origin.hz)
            );
        }
        let mut text = format_hz(first.hz);
        for trace in &self.traces {
            let point = &trace.trace.points[index];
            let phase = if self.unwrap {
                trace.unwrapped[index]
            } else {
                point.phase_deg
            };
            text.push_str(&format!(
                " | {}: {:.2} dB / {:.1}° / {:.4} V",
                trace.label(),
                db(point.gain),
                phase,
                point.mag
            ));
        }
        text
    }

    fn phase_bounds(&self) -> (f64, f64) {
        if !self.unwrap || self.traces.is_empty() {
            return (-180.0, 180.0);
        }
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for &phase in self.traces.iter().flat_map(|t| &t.unwrapped) {
            lo = lo.min(phase);
            hi = hi.max(phase);
        }
        lo = (lo / 90.0).floor() * 90.0;
        hi = (hi / 90.0).ceil() * 90.0;
        if hi - lo < 90.0 {
            lo -= 90.0;
            hi += 90.0;
        }
        (lo, hi)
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
        let dark = ui.visuals().dark_mode;
        let palette = ColorTheme::qt_palette(dark);
        let background = theme_color(palette.base);
        let foreground = theme_color(palette.text);
        let grid = theme_color(palette.mid);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, background);
        let plot_left = rect.left() + 60.0;
        let plot_right = rect.right() - 15.0;
        let gap = 24.0;
        let top = rect.top() + 12.0;
        let pane_height = ((rect.height() - 48.0 - gap) * 0.5).max(1.0);
        let mag = Rect::from_min_max(
            Pos2::new(plot_left, top),
            Pos2::new(plot_right, top + pane_height),
        );
        let phase = mag.translate(Vec2::new(0.0, pane_height + gap));
        let bounds = self.bounds.unwrap_or(Bounds {
            log_lo: 1.0,
            log_hi: 5.0,
            db_lo: -40.0,
            db_hi: 10.0,
        });
        let phase_bounds = self.phase_bounds();
        let font = FontId::proportional(11.0);
        for (pane, (lo, hi), title) in [
            (
                mag,
                (bounds.db_lo, bounds.db_hi),
                i18n::tr("Magnitude (dB)"),
            ),
            (phase, phase_bounds, i18n::tr("Phase (deg)")),
        ] {
            painter.rect_stroke(pane, 0.0, Stroke::new(1.0_f32, grid), StrokeKind::Inside);
            painter.text(
                pane.left_top() + Vec2::new(6.0, 4.0),
                Align2::LEFT_TOP,
                title,
                font.clone(),
                foreground,
            );
            for line in 0..=4 {
                let fraction = line as f32 / 4.0;
                let y = pane.bottom() - pane.height() * fraction;
                let value = lo + (hi - lo) * f64::from(fraction);
                painter.line_segment(
                    [Pos2::new(pane.left(), y), Pos2::new(pane.right(), y)],
                    Stroke::new(0.5_f32, grid),
                );
                painter.text(
                    Pos2::new(pane.left() - 5.0, y),
                    Align2::RIGHT_CENTER,
                    format!("{value:.0}"),
                    font.clone(),
                    foreground,
                );
            }
            let first = bounds.log_lo.ceil() as i32;
            let last = bounds.log_hi.floor() as i32;
            for decade in first..=last.min(first + 20) {
                let x = map_x(decade as f64, bounds, pane);
                painter.line_segment(
                    [Pos2::new(x, pane.top()), Pos2::new(x, pane.bottom())],
                    Stroke::new(0.5_f32, grid),
                );
                if pane == phase {
                    let label = format_hz(10_f64.powi(decade));
                    let half_width = painter
                        .layout_no_wrap(label.clone(), font.clone(), foreground)
                        .size()
                        .x
                        * 0.5;
                    let label_x = x
                        .min(rect.right() - half_width)
                        .max(rect.left() + half_width);
                    painter.text(
                        Pos2::new(label_x, pane.bottom() + 4.0),
                        Align2::CENTER_TOP,
                        label,
                        font.clone(),
                        foreground,
                    );
                }
            }
        }
        for (index, trace) in self.traces.iter().enumerate() {
            for (pane, (lo, hi), is_phase) in [
                (mag, (bounds.db_lo, bounds.db_hi), false),
                (phase, phase_bounds, true),
            ] {
                let color = if self.traces.len() == 1 && is_phase {
                    phase_color(dark)
                } else {
                    trace_color(index, dark)
                };
                let clipped = painter.with_clip_rect(pane);
                for (idx, pair) in trace.trace.points.windows(2).enumerate() {
                    if is_phase
                        && !self.unwrap
                        && (pair[1].phase_deg - pair[0].phase_deg).abs() > 180.0
                    {
                        continue;
                    }
                    let value = |n: usize| {
                        if is_phase {
                            if self.unwrap {
                                trace.unwrapped[n]
                            } else {
                                trace.trace.points[n].phase_deg
                            }
                        } else {
                            db(trace.trace.points[n].gain)
                        }
                    };
                    clipped.line_segment(
                        [
                            Pos2::new(
                                map_x(pair[0].hz.log10(), bounds, pane),
                                map_y(value(idx), lo, hi, pane),
                            ),
                            Pos2::new(
                                map_x(pair[1].hz.log10(), bounds, pane),
                                map_y(value(idx + 1), lo, hi, pane),
                            ),
                        ],
                        Stroke::new(1.5_f32, color),
                    );
                }
                if trace.trace.points.len() == 1 {
                    let point = &trace.trace.points[0];
                    let value = if is_phase {
                        point.phase_deg
                    } else {
                        db(point.gain)
                    };
                    clipped.circle_filled(
                        Pos2::new(
                            map_x(point.hz.log10(), bounds, pane),
                            map_y(value, lo, hi, pane),
                        ),
                        2.5,
                        color,
                    );
                }
            }
        }
        if let Some(trace) = self.traces.first() {
            if response.secondary_clicked() {
                self.pinned = None;
            }
            if response.double_clicked() {
                self.bounds = self.full_bounds;
            }
            if response.drag_started() {
                self.drag_start = response.interact_pointer_pos();
            }
            if let Some(pos) = response
                .hover_pos()
                .filter(|pos| pos.x >= mag.left() && pos.x <= mag.right())
            {
                let log = bounds.log_lo
                    + f64::from((pos.x - mag.left()) / mag.width())
                        * (bounds.log_hi - bounds.log_lo);
                self.hover = trace
                    .trace
                    .points
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| {
                        (a.hz.log10() - log)
                            .abs()
                            .total_cmp(&(b.hz.log10() - log).abs())
                    })
                    .map(|(i, _)| i);
                let scroll = ui.input(|input| input.smooth_scroll_delta.y);
                if scroll != 0.0 && !trace.trace.points.is_empty() {
                    let full = self.full_bounds.unwrap_or(bounds);
                    let fraction = f64::from((pos.x - mag.left()) / mag.width()).clamp(0.0, 1.0);
                    let span = ((bounds.log_hi - bounds.log_lo)
                        * if scroll > 0.0 { 0.78 } else { 1.28 })
                    .clamp(
                        0.02_f64.min(full.log_hi - full.log_lo),
                        full.log_hi - full.log_lo,
                    );
                    let anchor = bounds.log_lo + fraction * (bounds.log_hi - bounds.log_lo);
                    let lo = (anchor - fraction * span).clamp(full.log_lo, full.log_hi - span);
                    self.bounds = Some(Bounds {
                        log_lo: lo,
                        log_hi: lo + span,
                        ..bounds
                    });
                }
            } else {
                self.hover = None;
            }
            if response.clicked() {
                self.pinned = if self.pinned == self.hover {
                    None
                } else {
                    self.hover
                };
            }
            if response.drag_stopped() {
                if let (Some(start), Some(end)) =
                    (self.drag_start.take(), response.interact_pointer_pos())
                {
                    if (end.x - start.x).abs() > 10.0 {
                        let x0 = start.x.min(end.x).clamp(mag.left(), mag.right());
                        let x1 = start.x.max(end.x).clamp(mag.left(), mag.right());
                        let log = |x: f32| {
                            bounds.log_lo
                                + f64::from((x - mag.left()) / mag.width())
                                    * (bounds.log_hi - bounds.log_lo)
                        };
                        if x1 - x0 > 1.0 {
                            let mut next = Bounds {
                                log_lo: log(x0),
                                log_hi: log(x1),
                                ..bounds
                            };
                            if mag.contains(start) && (end.y - start.y).abs() > 14.0 {
                                let value = |y: f32| {
                                    bounds.db_lo
                                        + f64::from(
                                            (mag.bottom() - y.clamp(mag.top(), mag.bottom()))
                                                / mag.height(),
                                        ) * (bounds.db_hi - bounds.db_lo)
                                };
                                let lo = value(start.y.max(end.y));
                                let hi = value(start.y.min(end.y));
                                if hi - lo >= 1.0 {
                                    next.db_lo = lo;
                                    next.db_hi = hi;
                                }
                            }
                            self.bounds = Some(next);
                        }
                    }
                }
            }
            for idx in [self.pinned, self.hover].into_iter().flatten() {
                if let Some(point) = trace.trace.points.get(idx) {
                    let x = map_x(point.hz.log10(), bounds, mag);
                    for pane in [mag, phase] {
                        painter.with_clip_rect(pane).line_segment(
                            [Pos2::new(x, pane.top()), Pos2::new(x, pane.bottom())],
                            Stroke::new(1.0_f32, foreground),
                        );
                    }
                }
            }
        }
        if response.dragged() {
            if let (Some(start), Some(end)) = (self.drag_start, response.interact_pointer_pos()) {
                let selection = Rect::from_two_pos(start, end).intersect(rect);
                painter.rect_stroke(
                    selection,
                    0.0,
                    Stroke::new(1.0_f32, theme_color(palette.highlight)),
                    StrokeKind::Inside,
                );
            }
        }
        rect
    }
}

pub(crate) fn combo(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut String,
    options: &[String],
    empty: Option<&str>,
) {
    let selected = if value.is_empty() {
        empty.unwrap_or("—")
    } else {
        value.as_str()
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(selected)
        .width(125.0)
        .show_ui(ui, |ui| {
            if let Some(label) = empty {
                ui.selectable_value(value, String::new(), label);
            }
            for option in options {
                ui.selectable_value(value, option.clone(), option);
            }
        });
}

fn map_x(log: f64, bounds: Bounds, pane: Rect) -> f32 {
    pane.left() + ((log - bounds.log_lo) / (bounds.log_hi - bounds.log_lo)) as f32 * pane.width()
}

pub(crate) fn map_y(value: f64, lo: f64, hi: f64, pane: Rect) -> f32 {
    pane.bottom() - ((value - lo) / (hi - lo)) as f32 * pane.height()
}

pub(crate) fn trace_color(index: usize, dark: bool) -> Color32 {
    let ids = [
        ColorId::LaChannel1,
        ColorId::LaChannel4,
        ColorId::LaChannel2,
        ColorId::LaChannel7,
        ColorId::LaChannel5,
        ColorId::LaChannel3,
        ColorId::ScopeChannel4,
    ];
    let (r, g, b, a) = ColorTheme::get_rgba(ids[index % ids.len()], dark);
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn phase_color(dark: bool) -> Color32 {
    let (r, g, b, a) = ColorTheme::get_rgba(ColorId::LaChannel2, dark);
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

pub(crate) fn check_extension(path: &Path, extension: &str) -> Result<(), String> {
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    {
        Ok(())
    } else {
        Err(format!("Use a .{extension} file name"))
    }
}

pub(crate) fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

pub(crate) fn save_screenshot(
    path: &Path,
    image: &egui::ColorImage,
    rect: Rect,
    scale: f32,
) -> Result<(), String> {
    check_extension(path, "png")?;
    let min_x = (rect.left() * scale).floor() as i64;
    let min_y = (rect.top() * scale).floor() as i64;
    let max_x = (rect.right() * scale).ceil() as i64;
    let max_y = (rect.bottom() * scale).ceil() as i64;
    if min_x < 0
        || min_y < 0
        || max_x > image.size[0] as i64
        || max_y > image.size[1] as i64
        || max_x <= min_x
        || max_y <= min_y
    {
        return Err("The plot must be completely visible to export PNG".into());
    }
    let width = (max_x - min_x) as u32;
    let height = (max_y - min_y) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("Cannot allocate plot image")?;
    for y in 0..height as usize {
        for x in 0..width as usize {
            let source =
                image.pixels[(min_y as usize + y) * image.size[0] + min_x as usize + x].to_array();
            let offset = (y * width as usize + x) * 4;
            pixmap.data_mut()[offset..offset + 4].copy_from_slice(&source);
        }
    }
    pixmap
        .save_png(path)
        .map_err(|error| format!("Cannot save {}: {error}", path.display()))
}
fn format_hz(hz: f64) -> String {
    if hz.abs() >= 1e6 {
        format!("{:.2} MHz", hz / 1e6)
    } else if hz.abs() >= 1e3 {
        format!("{:.2} kHz", hz / 1e3)
    } else {
        format!("{hz:.2} Hz")
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use cs_engine::simulation::AcPoint;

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
        let source = fs::read_to_string(path).unwrap();
        canvas.load_circ1(&source, None).unwrap();
        canvas
    }

    fn frame(
        ctx: &egui::Context,
        panel: &mut AcSweep,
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

    #[test]
    fn ui_runs_multi_probe_sweep_and_invalidates_changed_circuit() {
        let mut canvas = divider();
        let original = canvas.to_circ1();
        let ctx = egui::Context::default();
        let mut panel = AcSweep {
            open: true,
            ..Default::default()
        };
        let _ = frame(&ctx, &mut panel, &canvas, vec![]);
        panel.source = "Fixed Voltage-1".into();
        panel.probe = "Resistor-2-rPin".into();
        panel.reference = "Ground-4-Gnd".into();
        panel.extra_probes.push("Resistor-2-lPin".into());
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
        let deadline = Instant::now() + Duration::from_secs(10);
        while panel.pending.is_some() {
            let _ = frame(&ctx, &mut panel, &canvas, vec![]);
            assert!(Instant::now() < deadline, "{}", panel.status);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(panel.traces.len(), 2, "{}", panel.status);
        assert_eq!(
            panel.traces[0].trace.ref_pin.as_deref(),
            Some("Ground-4-Gnd")
        );
        assert_eq!(panel.traces[0].trace.points.len(), 81);
        assert!((panel.traces[0].trace.points[0].gain - 0.5).abs() < 1e-4);
        assert!((panel.traces[1].trace.points[0].gain - 1.0).abs() < 1e-4);
        assert_eq!(canvas.to_circ1(), original);
        let csv = panel.csv();
        assert_eq!(csv.lines().count(), 82);
        assert!(csv.starts_with("freq_hz,Resistor-2-rPin - Ground-4-Gnd_db,"));
        let output = frame(&ctx, &mut panel, &canvas, vec![]);
        assert!(painted_text(&output).contains(&i18n::tr("Magnitude (dB)")));
        assert!(painted_text(&output).contains(&i18n::tr("Phase (deg)")));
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
    fn invalid_inputs_do_not_start_worker_and_phase_unwrap_is_exported() {
        let canvas = divider();
        let mut panel = AcSweep::default();
        panel.synchronize(&canvas);
        panel.start = "invalid".into();
        panel.run(&canvas, &egui::Context::default());
        assert!(panel.pending.is_none());
        assert_eq!(panel.status, i18n::tr("Invalid start frequency"));
        let trace = AcTrace {
            probe_pin: "P".into(),
            ref_pin: None,
            points: vec![
                AcPoint {
                    hz: 1.0,
                    mag: 1.0,
                    phase_deg: 170.0,
                    gain: 1.0,
                },
                AcPoint {
                    hz: 10.0,
                    mag: 1.0,
                    phase_deg: -170.0,
                    gain: 1.0,
                },
            ],
        };
        panel.traces = vec![PlotTrace::new(trace)];
        panel.unwrap = true;
        panel.fit();
        assert_eq!(panel.traces[0].unwrapped, vec![170.0, 190.0]);
        assert!(panel.csv().contains("10,0,190,1,1"));
    }

    #[test]
    fn plot_fits_visible_viewport_when_layout_is_larger() {
        let ctx = egui::Context::default();
        let mut panel = AcSweep::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_min_size(Vec2::new(980.0, 640.0));
                    ui.add_space(100.0);
                    let rect = panel.plot(ui);
                    assert!(screen.contains_rect(rect), "{rect:?}");
                    assert!(ui.clip_rect().contains_rect(rect), "{rect:?}");
                });
            },
        );
    }

    #[test]
    fn screenshot_export_crops_and_rejects_invisible_or_wrong_extension() {
        let mut image = egui::ColorImage::new([4, 3], Color32::BLACK);
        image.pixels[5] = Color32::WHITE;
        let path = std::env::temp_dir().join(format!(
            "cs-ac-sweep-{}-{}.png",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let rect = Rect::from_min_max(Pos2::new(1.0, 1.0), Pos2::new(3.0, 3.0));
        save_screenshot(&path, &image, rect, 1.0).unwrap();
        let png = tiny_skia::Pixmap::load_png(&path).unwrap();
        assert_eq!((png.width(), png.height()), (2, 2));
        assert_eq!(png.pixel(0, 0).unwrap().red(), 255);
        assert!(save_screenshot(&path, &image, rect.translate(Vec2::new(-2.0, 0.0)), 1.0).is_err());
        assert!(save_screenshot(&path.with_extension("circ1"), &image, rect, 1.0).is_err());
        fs::remove_file(path).unwrap();
    }
}
