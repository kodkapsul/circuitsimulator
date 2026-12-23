use cs_engine::i18n;
use cs_engine::settings::{self, AppSettings, LANGUAGES, TIME_UNITS};
use eframe::egui;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    App,
    Circuit,
    Simulation,
    Editor,
    Debug,
}

pub struct AppSettingsPanel {
    draft: AppSettings,
    tab: Tab,
    pub open: bool,
    pub error: Option<String>,
}

impl Default for AppSettingsPanel {
    fn default() -> Self {
        Self {
            draft: settings::get(),
            tab: Tab::default(),
            open: false,
            error: None,
        }
    }
}

impl AppSettingsPanel {
    pub fn open(&mut self) {
        self.draft = settings::get();
        self.error = None;
        self.open = true;
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<AppSettings> {
        let mut open = self.open;
        let mut apply = false;
        let mut cancel = false;
        egui::Window::new(i18n::tr("Settings"))
            .id(egui::Id::new("app_settings"))
            .open(&mut open)
            .default_width(480.0)
            .vscroll(true)
            .show(ctx, |ui| {
                self.contents(ui);
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(i18n::tr("Reset supported settings")).clicked() {
                        let mut defaults = AppSettings::default();
                        defaults.language = "en".into();
                        copy_supported(&mut self.draft, &defaults);
                    }
                    if ui.button(i18n::tr("Apply")).clicked() {
                        apply = true;
                    }
                    if ui.button(i18n::tr("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        self.open = open && !cancel;
        apply.then(|| self.draft.clone())
    }

    fn contents(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (tab, text) in [
                (Tab::App, "App"),
                (Tab::Circuit, "Circuit"),
                (Tab::Simulation, "Simulation"),
                (Tab::Editor, "Editor"),
                (Tab::Debug, "Debug"),
            ] {
                ui.selectable_value(&mut self.tab, tab, i18n::tr(text));
            }
        });
        ui.separator();
        match self.tab {
            Tab::App => {
                ui.heading(i18n::tr("App Settings"));
                ui.horizontal(|ui| {
                    ui.label(i18n::tr("Language"));
                    let name = LANGUAGES
                        .iter()
                        .find(|(code, _)| *code == self.draft.language)
                        .map_or("English", |(_, name)| *name);
                    egui::ComboBox::from_id_salt("app_settings_language")
                        .selected_text(name)
                        .show_ui(ui, |ui| {
                            for (code, name) in LANGUAGES {
                                ui.selectable_value(
                                    &mut self.draft.language,
                                    (*code).into(),
                                    *name,
                                );
                            }
                        });
                });
                ui.label(i18n::tr("Some interface text is not translated yet."));
                unavailable(
                    ui,
                    "Theme, font, user folder and update checks are not yet available in this interface.",
                );
                unavailable(ui, "Message panel word wrapping is not yet configurable.");
            }
            Tab::Circuit => {
                ui.heading(i18n::tr("Canvas"));
                ui.checkbox(&mut self.draft.draw_grid, i18n::tr("Draw Grid"));
                unavailable(ui, "Canvas scrollbars are not yet available.");
                number(ui, "Canvas Width", &mut self.draft.canvas_width, 1..=10_000);
                number(
                    ui,
                    "Canvas Height",
                    &mut self.draft.canvas_height,
                    1..=10_000,
                );
                ui.separator();
                ui.heading(i18n::tr("Defaults for new circuits"));
                ui.checkbox(&mut self.draft.animate_logic, i18n::tr("Animate Logic"));
                ui.checkbox(
                    &mut self.draft.animate_curr,
                    i18n::tr("Animate Current Flow"),
                );
                ui.checkbox(&mut self.draft.ansi_symbols, i18n::tr("ANSI Symbols"));
                ui.horizontal(|ui| {
                    ui.label(i18n::tr("Refresh Rate (fps)"));
                    ui.add(egui::DragValue::new(&mut self.draft.fps).range(1..=100));
                });
                number(ui, "Undo Steps", &mut self.draft.undo_steps, 5..=1000);
                ui.label(i18n::tr(
                    "Refresh rate takes effect when the simulation starts.",
                ));
            }
            Tab::Simulation => {
                let mut circ = self.draft.to_circ();
                ui.heading(i18n::tr("Speed"));
                ui.horizontal(|ui| {
                    ui.label(i18n::tr("Real Time Speed"));
                    let mut speed = circ.speed_percent();
                    if ui
                        .add(egui::Slider::new(&mut speed, 0.0..=100.0).suffix("%"))
                        .changed()
                    {
                        circ.set_speed_percent(speed);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(i18n::tr("Steps per Second"));
                    let mut steps = circ.steps_ps;
                    if ui
                        .add(egui::DragValue::new(&mut steps).range(1..=999_999_999))
                        .changed()
                    {
                        circ.set_step(steps);
                    }
                    let mut unit = circ.step_unit();
                    if time_unit(ui, "app_step_unit", &mut unit) {
                        circ.set_step_unit(unit);
                    }
                });
                ui.separator();
                ui.heading(i18n::tr("Accuracy"));
                ui.horizontal(|ui| {
                    ui.label(i18n::tr("Reactive Step"));
                    let mut value = circ.react_step_value();
                    let mut unit = circ.react_step_unit();
                    let changed = ui
                        .add(egui::DragValue::new(&mut value).range(1..=999_999_999))
                        .changed();
                    if time_unit(ui, "app_react_unit", &mut unit) || changed {
                        circ.set_react(value, unit);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(i18n::tr("Max Non-Linear Steps"));
                    ui.add(egui::DragValue::new(&mut circ.nl_steps).range(1..=100_000));
                });
                number(ui, "Slope Steps", &mut self.draft.slope_steps, 0..=100);
                self.draft.step_size = circ.step_size;
                self.draft.steps_per_sec = circ.steps_ps;
                self.draft.react_step = circ.react_step_ps;
                self.draft.max_nl_steps = circ.nl_steps;
                ui.label(i18n::tr("These are defaults for new circuits; the open circuit is edited from Circuit Settings."));
                ui.label(i18n::tr(
                    "Slope steps take effect when the simulation starts.",
                ));
            }
            Tab::Editor => {
                ui.heading(i18n::tr("Editor Settings"));
                unavailable(ui, "The code editor is not available in this interface.");
            }
            Tab::Debug => {
                ui.heading(i18n::tr("Canvas Diagnostics"));
                ui.checkbox(
                    &mut self.draft.show_component_rects,
                    i18n::tr("Show component bounding rectangles"),
                );
                unavailable(
                    ui,
                    "Canvas repaint and editor diagnostics are not yet available.",
                );
            }
        }
    }
}

pub fn copy_supported(target: &mut AppSettings, source: &AppSettings) {
    target.language = source.language.clone();
    target.draw_grid = source.draw_grid;
    target.canvas_width = source.canvas_width;
    target.canvas_height = source.canvas_height;
    target.animate_logic = source.animate_logic;
    target.animate_curr = source.animate_curr;
    target.ansi_symbols = source.ansi_symbols;
    target.fps = source.fps;
    target.undo_steps = source.undo_steps;
    target.step_size = source.step_size;
    target.steps_per_sec = source.steps_per_sec;
    target.react_step = source.react_step;
    target.max_nl_steps = source.max_nl_steps;
    target.slope_steps = source.slope_steps;
    target.show_component_rects = source.show_component_rects;
}

fn unavailable(ui: &mut egui::Ui, text: &str) {
    ui.add_enabled(false, egui::Label::new(i18n::tr(text)));
}

fn number(ui: &mut egui::Ui, label: &str, value: &mut i32, range: std::ops::RangeInclusive<i32>) {
    ui.horizontal(|ui| {
        ui.label(i18n::tr(label));
        ui.add(egui::DragValue::new(value).range(range));
    });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{painted_text, text_position};

    fn frame(
        ctx: &egui::Context,
        panel: &mut AppSettingsPanel,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<AppSettings>) {
        let mut applied = None;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| applied = panel.show(ctx),
        );
        (output, applied)
    }

    fn click(
        ctx: &egui::Context,
        panel: &mut AppSettingsPanel,
        label: &str,
    ) -> Option<AppSettings> {
        let (output, _) = frame(ctx, panel, vec![]);
        let pos = text_position(&output, label);
        let event = |pressed| {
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
        frame(ctx, panel, event(true));
        frame(ctx, panel, event(false)).1
    }

    #[test]
    fn settings_panel_edits_and_applies_only_supported_values() {
        let ctx = egui::Context::default();
        let mut panel = AppSettingsPanel {
            draft: AppSettings::default(),
            tab: Tab::default(),
            open: true,
            error: None,
        };
        frame(&ctx, &mut panel, vec![]);
        click(&ctx, &mut panel, &i18n::tr("Circuit"));
        let old_grid = panel.draft.draw_grid;
        click(&ctx, &mut panel, &i18n::tr("Draw Grid"));
        assert_ne!(panel.draft.draw_grid, old_grid);
        panel.draft.canvas_width = 1234;
        click(&ctx, &mut panel, &i18n::tr("Simulation"));
        assert!(
            painted_text(&frame(&ctx, &mut panel, vec![]).0).contains(&i18n::tr("Reactive Step"))
        );
        click(&ctx, &mut panel, &i18n::tr("Editor"));
        assert!(
            painted_text(&frame(&ctx, &mut panel, vec![]).0).contains(&i18n::tr(
                "The code editor is not available in this interface."
            ))
        );
        let applied = click(&ctx, &mut panel, &i18n::tr("Apply")).unwrap();
        let mut existing = AppSettings::default();
        existing.user_path = "keep-user-folder".into();
        existing.recent_circuits.push("keep-circuit".into());
        existing.theme = "Dark".into();
        copy_supported(&mut existing, &applied);
        assert_eq!(existing.canvas_width, 1234);
        assert_ne!(existing.draw_grid, old_grid);
        assert_eq!(existing.theme, "Dark");
        assert_eq!(existing.user_path, "keep-user-folder");
        assert_eq!(existing.recent_circuits, ["keep-circuit"]);
        let canvas = crate::canvas_with_defaults(&existing);
        assert_eq!(canvas.circ_settings().width, 1234);
        assert_eq!(canvas.show_grid(), existing.draw_grid);
        assert!(!canvas.is_modified());
        assert!(!canvas.can_undo());
    }
}
