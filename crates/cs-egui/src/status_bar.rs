use cs_engine::canvas::Point;
use cs_engine::i18n;
use cs_engine::logging;
use cs_engine::theme::ColorTheme;
use eframe::egui;

use crate::component_library::rasterize_svg;
use crate::{MainMenuAction, MainMenuState, theme_color};

include!(env!("CS_UI_ICONS"));

struct Icons {
    play: egui::TextureHandle,
    pause: egui::TextureHandle,
    stop: egui::TextureHandle,
}

impl Icons {
    fn load(ctx: &egui::Context) -> Result<Self, String> {
        fn icon(ctx: &egui::Context, name: &str) -> Result<egui::TextureHandle, String> {
            let bytes = UI_ICONS
                .iter()
                .find_map(|(icon_name, bytes)| (*icon_name == name).then_some(*bytes))
                .ok_or_else(|| format!("UI icon not found: {name}"))?;
            let image = rasterize_svg(name, bytes, 32)?;
            Ok(ctx.load_texture(
                format!("status-icon:{name}"),
                image,
                egui::TextureOptions::LINEAR,
            ))
        }
        Ok(Self {
            play: icon(ctx, "play_arrow.svg")?,
            pause: icon(ctx, "pause.svg")?,
            stop: icon(ctx, "stop.svg")?,
        })
    }
}

#[derive(Default)]
pub struct StatusBar {
    icons: Option<Result<Icons, String>>,
}

impl StatusBar {
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        state: &MainMenuState,
        position: Option<Point>,
    ) -> Option<MainMenuAction> {
        let icons = self.icons.get_or_insert_with(|| {
            let result = Icons::load(ctx);
            if let Err(error) = &result {
                logging::log_default(error);
            }
            result
        });
        let palette = ColorTheme::qt_palette(ctx.style().visuals.dark_mode);
        let frame = egui::Frame::new()
            .fill(theme_color(palette.window))
            .inner_margin(egui::Margin::symmetric(6, 1));
        let mut action = None;
        egui::TopBottomPanel::bottom("status_bar")
            .resizable(false)
            .frame(frame)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let mut button =
                        |label: &str,
                         icon: Option<&egui::TextureHandle>,
                         enabled: bool,
                         selected: MainMenuAction| {
                            let label = i18n::tr(label);
                            let widget = match icon {
                                Some(icon) => {
                                    let color = theme_color(if enabled {
                                        palette.button_text
                                    } else {
                                        palette.disabled_button_text
                                    });
                                    let image =
                                        egui::Image::new((icon.id(), egui::vec2(16.0, 16.0)))
                                            .tint(color);
                                    egui::Button::image_and_text(image, label)
                                }
                                None => egui::Button::new(label),
                            };
                            if ui.add_enabled(enabled, widget).clicked() {
                                action = Some(selected);
                            }
                        };
                    let available = icons.as_ref().ok();
                    button(
                        "Run",
                        available.map(|icons| &icons.play),
                        !state.running && state.can_edit && state.has_document,
                        MainMenuAction::Start,
                    );
                    button(
                        if state.paused { "Resume" } else { "Pause" },
                        available.map(|icons| {
                            if state.paused {
                                &icons.play
                            } else {
                                &icons.pause
                            }
                        }),
                        state.running && state.started && !state.stopping,
                        MainMenuAction::PauseResume,
                    );
                    button(
                        "Stop",
                        available.map(|icons| &icons.stop),
                        state.running && !state.stopping,
                        MainMenuAction::Stop,
                    );
                    if let Err(error) = icons {
                        ui.label(format!("Icon error: {error}"));
                    } else if state.stopping {
                        ui.label("Stopping...");
                    } else if state.running && !state.started {
                        ui.label("Starting...");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(coordinates(position));
                    });
                });
            });
        action
    }
}

fn coordinates(position: Option<Point>) -> String {
    match position {
        Some(point) => {
            let x = if point.x.abs() < 0.5 { 0.0 } else { point.x };
            let y = if point.y.abs() < 0.5 { 0.0 } else { point.y };
            format!("X {x:.0}  Y {y:.0}")
        }
        None => "X —  Y —".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{painted_text, text_position};

    #[test]
    fn formats_cursor_coordinates_and_missing_position() {
        assert_eq!(
            coordinates(Some(Point::new(180.0, -210.0))),
            "X 180  Y -210"
        );
        assert_eq!(coordinates(Some(Point::new(-0.2, 0.3))), "X 0  Y 0");
        assert_eq!(coordinates(None), "X —  Y —");
    }

    #[test]
    fn buttons_dispatch_only_available_simulation_actions() {
        let ctx = egui::Context::default();
        let mut bar = StatusBar::default();
        let mut state = MainMenuState {
            can_edit: true,
            has_document: true,
            ..Default::default()
        };
        let mut frame = |state: &MainMenuState, events| {
            let mut action = None;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| action = bar.show(ctx, state, Some(Point::new(180.0, -210.0))),
            );
            (output, action)
        };
        let mut click = |state: &MainMenuState, label: &str| {
            let (output, _) = frame(state, vec![]);
            let pos = text_position(&output, &i18n::tr(label));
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
            frame(state, pointer(true));
            frame(state, pointer(false)).1
        };
        assert_eq!(click(&state, "Run"), Some(MainMenuAction::Start));
        assert_eq!(click(&state, "Pause"), None);
        assert_eq!(click(&state, "Stop"), None);
        state.running = true;
        state.started = true;
        state.can_edit = false;
        assert_eq!(click(&state, "Run"), None);
        assert_eq!(click(&state, "Pause"), Some(MainMenuAction::PauseResume));
        assert_eq!(click(&state, "Stop"), Some(MainMenuAction::Stop));
        state.paused = true;
        assert_eq!(click(&state, "Resume"), Some(MainMenuAction::PauseResume));
        state.stopping = true;
        assert_eq!(click(&state, "Stop"), None);
        let (output, _) = frame(&state, vec![]);
        assert!(painted_text(&output).contains(&"X 180  Y -210".to_owned()));
        assert!(bar.icons.as_ref().unwrap().is_ok());
    }
}
