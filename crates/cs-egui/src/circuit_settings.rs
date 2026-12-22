use cs_engine::canvas::Canvas;
use cs_engine::i18n;
use cs_engine::settings::{self, TIME_UNITS};
use eframe::egui;

#[derive(Default)]
pub struct CircuitSettings {
    speed_dragging: bool,
}

impl CircuitSettings {
    pub fn finish(&mut self, canvas: &mut Canvas) {
        if self.speed_dragging {
            canvas.commit_circ_settings_edit();
            self.speed_dragging = false;
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, canvas: &mut Canvas, open: &mut bool) -> bool {
        let mut changed = false;
        egui::Window::new(i18n::tr("Circuit Settings"))
            .id(egui::Id::new("circuit_settings"))
            .open(open)
            .default_width(430.0)
            .vscroll(true)
            .show(ctx, |ui| {
                changed = self.contents(ui, canvas);
            });
        if !*open {
            self.finish(canvas);
        }
        changed
    }

    fn contents(&mut self, ui: &mut egui::Ui, canvas: &mut Canvas) -> bool {
        let mut value = canvas.circ_settings().clone();
        let defaults = settings::get().to_circ();
        let mut edited = false;

        ui.label(i18n::tr(
            "These settings are saved inside the circuit file.",
        ));
        ui.separator();
        ui.heading(i18n::tr("Canvas"));
        ui.horizontal(|ui| {
            ui.label(i18n::tr("Width in pixels"));
            edited |= ui
                .add(
                    egui::DragValue::new(&mut value.width)
                        .range(1..=10_000)
                        .clamp_existing_to_range(false),
                )
                .changed();
            if reset(
                ui,
                value.width != defaults.width,
                &format!("{} px", defaults.width),
            ) {
                value.width = defaults.width;
                edited = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label(i18n::tr("Height in pixels"));
            edited |= ui
                .add(
                    egui::DragValue::new(&mut value.height)
                        .range(1..=10_000)
                        .clamp_existing_to_range(false),
                )
                .changed();
            if reset(
                ui,
                value.height != defaults.height,
                &format!("{} px", defaults.height),
            ) {
                value.height = defaults.height;
                edited = true;
            }
        });

        ui.separator();
        ui.heading(i18n::tr("Animations"));
        edited |= bool_setting(
            ui,
            "Animate Logic",
            &mut value.animate_logic,
            defaults.animate_logic,
        );
        edited |= bool_setting(
            ui,
            "Animate Current Flow",
            &mut value.animate_curr,
            defaults.animate_curr,
        );

        ui.separator();
        ui.heading(i18n::tr("Components"));
        edited |= bool_setting(ui, "ANSI Symbols", &mut value.ansi, defaults.ansi);

        ui.separator();
        ui.heading(i18n::tr("Speed"));
        let mut speed = value.speed_percent();
        let slider = ui.add(
            egui::Slider::new(&mut speed, 0.0..=100.0)
                .suffix("%")
                .clamping(egui::SliderClamping::Edits),
        );
        if slider.drag_started() {
            canvas.begin_circ_settings_edit();
            self.speed_dragging = true;
        }
        if slider.changed() {
            value.set_speed_percent(speed);
            edited = true;
        }
        ui.horizontal(|ui| {
            ui.label(i18n::tr("Steps per Second"));
            let mut steps = value.steps_ps;
            let mut unit = value.step_unit();
            if ui
                .add(
                    egui::DragValue::new(&mut steps)
                        .range(1..=999_999_999)
                        .clamp_existing_to_range(false),
                )
                .changed()
            {
                value.set_step(steps);
                edited = true;
            }
            if time_unit(ui, "step_unit", &mut unit) {
                value.set_step_unit(unit);
                edited = true;
            }
        });
        if reset(
            ui,
            value.step_size != defaults.step_size || value.steps_ps != defaults.steps_ps,
            &format!("{:.2}%", defaults.speed_percent()),
        ) {
            value.step_size = defaults.step_size;
            value.steps_ps = defaults.steps_ps;
            edited = true;
        }

        ui.separator();
        ui.heading(i18n::tr("Reactive"));
        ui.horizontal(|ui| {
            ui.label(i18n::tr("Target Step"));
            let mut target = value.react_step_value();
            let mut unit = value.react_step_unit();
            let number_changed = ui
                .add(
                    egui::DragValue::new(&mut target)
                        .range(1..=999_999_999)
                        .clamp_existing_to_range(false),
                )
                .changed();
            let unit_changed = time_unit(ui, "react_step_unit", &mut unit);
            if number_changed || unit_changed {
                value.set_react(target, unit);
                edited = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label(i18n::tr("Real Step"));
            ui.label(format!(
                "{} {}",
                value.react_step_value(),
                TIME_UNITS[value.react_step_unit() as usize]
            ));
        });
        if reset(
            ui,
            value.react_step_ps != defaults.react_step_ps,
            &format!(
                "{} {}",
                defaults.react_step_value(),
                TIME_UNITS[defaults.react_step_unit() as usize]
            ),
        ) {
            value.react_step_ps = defaults.react_step_ps;
            edited = true;
        }

        ui.separator();
        ui.heading(i18n::tr("NonLinear"));
        ui.horizontal(|ui| {
            ui.label(i18n::tr("Max. Iterations"));
            edited |= ui
                .add(
                    egui::DragValue::new(&mut value.nl_steps)
                        .range(0..=100_000)
                        .clamp_existing_to_range(false),
                )
                .changed();
            if reset(
                ui,
                value.nl_steps != defaults.nl_steps,
                &defaults.nl_steps.to_string(),
            ) {
                value.nl_steps = defaults.nl_steps;
                edited = true;
            }
        });

        if edited {
            canvas.update_circ_settings(|settings| *settings = value);
        }
        if slider.drag_stopped() {
            self.finish(canvas);
        }
        edited
    }
}

fn time_unit(ui: &mut egui::Ui, id: &str, unit: &mut i32) -> bool {
    let before = *unit;
    egui::ComboBox::from_id_salt(id)
        .selected_text(TIME_UNITS[*unit as usize])
        .show_ui(ui, |ui| {
            for (index, label) in TIME_UNITS.iter().enumerate() {
                ui.selectable_value(unit, index as i32, *label);
            }
        });
    *unit != before
}

fn reset(ui: &mut egui::Ui, visible: bool, default: &str) -> bool {
    visible
        && ui
            .button(format!("{} ({default})", i18n::tr("Use app default")))
            .clicked()
}

fn bool_setting(ui: &mut egui::Ui, label: &str, value: &mut bool, default: bool) -> bool {
    ui.horizontal(|ui| {
        let mut changed = ui.checkbox(value, i18n::tr(label)).changed();
        let text = if default {
            i18n::tr("On")
        } else {
            i18n::tr("Off")
        };
        if reset(ui, *value != default, &text) {
            *value = default;
            changed = true;
        }
        changed
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::text_position;

    fn frame(
        ctx: &egui::Context,
        panel: &mut CircuitSettings,
        canvas: &mut Canvas,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 1000.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    panel.contents(ui, canvas);
                });
            },
        )
    }

    fn click(ctx: &egui::Context, panel: &mut CircuitSettings, canvas: &mut Canvas, label: &str) {
        let output = frame(ctx, panel, canvas, vec![]);
        let pos = text_position(&output, label);
        for pressed in [true, false] {
            frame(
                ctx,
                panel,
                canvas,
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
    }

    #[test]
    fn animation_edits_are_saved_undoable_and_resettable() {
        let ctx = egui::Context::default();
        let mut panel = CircuitSettings::default();
        let mut canvas = Canvas::empty();
        let initial = canvas.circ_settings().animate_logic;
        let source = canvas.to_circ1();
        click(&ctx, &mut panel, &mut canvas, &i18n::tr("Animate Logic"));
        assert_eq!(canvas.circ_settings().animate_logic, !initial);
        assert!(canvas.is_modified());
        let mut loaded = Canvas::empty();
        loaded.load_circ1(&canvas.to_circ1(), None).unwrap();
        assert_eq!(loaded.circ_settings().animate_logic, !initial);
        canvas.undo();
        assert_eq!(canvas.to_circ1(), source);
        canvas.redo();
        assert_eq!(canvas.circ_settings().animate_logic, !initial);
        let default = settings::get().to_circ().animate_logic;
        let default_label = if default {
            i18n::tr("On")
        } else {
            i18n::tr("Off")
        };
        click(
            &ctx,
            &mut panel,
            &mut canvas,
            &format!("{} ({default_label})", i18n::tr("Use app default")),
        );
        assert_eq!(canvas.circ_settings().animate_logic, default);
    }

    #[test]
    fn interrupted_speed_drag_is_one_undoable_edit() {
        let ctx = egui::Context::default();
        let mut panel = CircuitSettings::default();
        let mut canvas = Canvas::empty();
        let initial = canvas.circ_settings().clone();
        let output = frame(&ctx, &mut panel, &mut canvas, vec![]);
        let heading = text_position(&output, &i18n::tr("Speed"));
        let start = egui::pos2(30.0, heading.y + 25.0);
        frame(
            &ctx,
            &mut panel,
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
        for x in [55.0, 85.0] {
            frame(
                &ctx,
                &mut panel,
                &mut canvas,
                vec![egui::Event::PointerMoved(egui::pos2(x, start.y))],
            );
        }
        assert!(panel.speed_dragging);
        let edited = canvas.circ_settings().clone();
        assert_ne!(edited, initial);
        panel.finish(&mut canvas);
        canvas.undo();
        assert_eq!(*canvas.circ_settings(), initial);
        canvas.redo();
        assert_eq!(*canvas.circ_settings(), edited);
    }
}
