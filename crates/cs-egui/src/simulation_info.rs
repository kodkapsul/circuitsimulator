use std::time::{Duration, Instant};

use cs_engine::canvas::{Canvas, DEFAULT_CURR_SPEED_SLIDER};
use cs_engine::i18n;
use eframe::egui;

use crate::simulation::Frame;

pub struct SimulationInfo {
    pub visible: bool,
    pub current_speed: i32,
    gui_reference: Option<Instant>,
    gui_busy: Duration,
    gui_load_percent: Option<f64>,
}

impl Default for SimulationInfo {
    fn default() -> Self {
        Self {
            visible: true,
            current_speed: DEFAULT_CURR_SPEED_SLIDER,
            gui_reference: None,
            gui_busy: Duration::ZERO,
            gui_load_percent: None,
        }
    }
}

fn format_time(ps: u64) -> String {
    let seconds = ps / 1_000_000_000_000;
    format!(
        "{:02}:{:02}:{:02} s  {:03} ms  {:03} µs  {:03} ns  {:03} ps",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        ps / 1_000_000_000 % 1000,
        ps / 1_000_000 % 1000,
        ps / 1000 % 1000,
        ps % 1000
    )
}

fn percent(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value:.2} %"))
}

impl SimulationInfo {
    pub fn reset_gui_load(&mut self) {
        self.gui_reference = None;
        self.gui_busy = Duration::ZERO;
        self.gui_load_percent = None;
    }

    pub fn record_gui_time(&mut self, start: Instant, end: Instant) {
        let reference = *self.gui_reference.get_or_insert(start);
        self.gui_busy += end.duration_since(start);
        let elapsed = end.duration_since(reference);
        if elapsed >= Duration::from_secs(1) {
            self.gui_load_percent =
                Some(self.gui_busy.as_secs_f64() / elapsed.as_secs_f64() * 100.0);
            self.gui_reference = Some(end);
            self.gui_busy = Duration::ZERO;
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        canvas: &Canvas,
        frame: Option<&Frame>,
        enabled: bool,
    ) -> Option<i32> {
        if !self.visible {
            return None;
        }
        let mut open = self.visible;
        let mut changed = false;
        let area = ctx.available_rect();
        egui::Window::new(i18n::tr("Simulation Time"))
            .id(egui::Id::new("simulation_info"))
            .open(&mut open)
            .default_pos(egui::pos2(
                (area.center().x - 150.0).max(area.left()),
                area.top() + 8.0,
            ))
            .default_width(300.0)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label(format_time(frame.map_or(0, |frame| frame.simulated_ps)));
                ui.separator();
                let (device, name, has_mcu) = canvas.mcu_info();
                egui::Grid::new("simulation_info_readouts")
                    .num_columns(2)
                    .spacing(egui::vec2(20.0, 4.0))
                    .show(ui, |ui| {
                        let target = frame.map_or(canvas.circ_settings().speed_percent(), |f| {
                            f.target_speed_percent
                        });
                        readout(ui, "Target Speed:", percent(Some(target)));
                        readout(
                            ui,
                            "Real Speed:",
                            percent(frame.and_then(|f| f.real_speed_percent)),
                        );
                        readout(
                            ui,
                            "Average Speed:",
                            percent(frame.and_then(|f| f.average_speed_percent)),
                        );
                        let load = frame.and_then(|f| f.sim_load_percent);
                        readout(ui, "Sim Load:", percent(load.map(|value| value.min(100.0))));
                        readout(ui, "GUI Load:", percent(self.gui_load_percent));
                        if let Some(overload) = load.filter(|value| *value > 101.0) {
                            readout(ui, "Over Load:", percent(Some(overload - 100.0)));
                        }
                        readout(
                            ui,
                            "FPS:",
                            frame
                                .and_then(|f| f.fps)
                                .map_or_else(|| "—".into(), |fps| format!("{fps:.0}")),
                        );
                        if has_mcu {
                            readout(ui, "MCU:", device);
                            readout(ui, "Name:", name);
                        }
                    });
                ui.separator();
                ui.label(i18n::tr("Current Flow Animation Speed"));
                ui.add_enabled_ui(enabled, |ui| {
                    changed |= ui
                        .add(egui::Slider::new(&mut self.current_speed, 1..=1000).show_value(false))
                        .changed();
                    if ui.button(i18n::tr("Default")).clicked() {
                        changed |= self.current_speed != DEFAULT_CURR_SPEED_SLIDER;
                        self.current_speed = DEFAULT_CURR_SPEED_SLIDER;
                    }
                });
            });
        self.visible = open;
        changed.then_some(self.current_speed)
    }
}

fn readout(ui: &mut egui::Ui, name: &str, value: String) {
    ui.label(i18n::tr(name));
    ui.label(value);
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulation::View;
    use crate::tests::{painted_text, text_position};
    use cs_engine::canvas::Point;

    #[test]
    fn time_format_preserves_picoseconds_and_large_hours() {
        assert_eq!(format_time(0), "00:00:00 s  000 ms  000 µs  000 ns  000 ps");
        assert_eq!(
            format_time(3_661_234_567_890_123),
            "01:01:01 s  234 ms  567 µs  890 ns  123 ps"
        );
        assert_eq!(
            format_time(u64::MAX),
            "5124:05:44 s  073 ms  709 µs  551 ns  615 ps"
        );
    }

    #[test]
    fn card_displays_telemetry_and_resets_animation_speed() {
        let ctx = egui::Context::default();
        let canvas = Canvas::empty();
        let frame = Frame {
            scene: vello::Scene::new(),
            view: View {
                width: 100,
                height: 100,
                dpr: 1.0,
                logical_width: 100.0,
                logical_height: 100.0,
                center: Point::new(0.0, 0.0),
                zoom: 1.0,
                show_grid: true,
                show_component_rect: false,
            },
            simulated_ps: 1_234_567_890_123,
            average_speed_percent: Some(12.0),
            target_speed_percent: 50.0,
            real_speed_percent: Some(25.0),
            sim_load_percent: Some(120.0),
            fps: Some(30.0),
            warning: None,
        };
        let mut info = SimulationInfo {
            current_speed: 400,
            ..SimulationInfo::default()
        };
        let mut changed = None;
        let mut canvas_hovered = false;
        let mut draw = |events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    changed = info.show(ctx, &canvas, Some(&frame), true);
                    egui::CentralPanel::default().show(ctx, |ui| {
                        canvas_hovered = ui
                            .allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag())
                            .1
                            .hovered();
                    });
                },
            )
        };
        let _ = draw(vec![]);
        let output = draw(vec![]);
        let text = painted_text(&output);
        assert!(
            text.iter()
                .any(|value| value == "00:00:01 s  234 ms  567 µs  890 ns  123 ps")
        );
        assert!(text.iter().any(|value| value == "50.00 %"));
        assert!(text.iter().any(|value| value == "25.00 %"));
        assert!(text.iter().any(|value| value == "20.00 %"));
        let pos = text_position(&output, &i18n::tr("Default"));
        for pressed in [true, false] {
            let _ = draw(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        assert_eq!(changed, Some(DEFAULT_CURR_SPEED_SLIDER));
        assert!(!canvas_hovered);
        assert_eq!(info.current_speed, DEFAULT_CURR_SPEED_SLIDER);
        info.visible = false;
        assert_eq!(info.show(&ctx, &canvas, Some(&frame), true), None);
    }

    #[test]
    fn gui_load_measures_application_update_time() {
        let start = Instant::now();
        let mut info = SimulationInfo::default();
        info.record_gui_time(start, start + Duration::from_millis(100));
        info.record_gui_time(
            start + Duration::from_millis(900),
            start + Duration::from_secs(1),
        );
        assert_eq!(info.gui_load_percent, Some(20.0));
        info.reset_gui_load();
        assert_eq!(info.gui_load_percent, None);
    }
}
