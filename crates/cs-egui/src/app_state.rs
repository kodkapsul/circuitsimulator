use std::fs;
use std::path::PathBuf;

use directories::ProjectDirs;
use eframe::egui;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct WindowState {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    window: Option<WindowState>,
    theme: String,
    auto_save: bool,
    last_opened_dir: Option<PathBuf>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            window: None,
            theme: "system".into(),
            auto_save: true,
            last_opened_dir: None,
        }
    }
}

impl AppState {
    pub fn load() -> Result<Self, String> {
        let Some(path) = state_path() else {
            return Err("cannot determine the application settings directory".into());
        };
        if !path.exists() {
            return Ok(Self::default());
        }
        let data = fs::read_to_string(&path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        serde_json::from_str(&data)
            .map_err(|error| format!("cannot parse {}: {error}", path.display()))
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = state_path() else {
            return Err("cannot determine the application settings directory".into());
        };
        let parent = path
            .parent()
            .ok_or_else(|| "invalid state path".to_string())?;
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        let data = serde_json::to_string_pretty(self)
            .map_err(|error| format!("cannot serialize application state: {error}"))?;
        fs::write(&path, data).map_err(|error| format!("cannot write {}: {error}", path.display()))
    }

    pub fn apply_window(&self, viewport: egui::ViewportBuilder) -> egui::ViewportBuilder {
        let Some(window) = self.window.as_ref().filter(|window| {
            window.x.is_finite()
                && window.y.is_finite()
                && window.width.is_finite()
                && window.height.is_finite()
                && window.width >= 320.0
                && window.height >= 240.0
        }) else {
            return viewport;
        };
        viewport
            .with_position(egui::pos2(window.x, window.y))
            .with_inner_size(egui::vec2(window.width, window.height))
    }

    pub fn capture_window(&mut self, outer: Option<egui::Rect>, inner: Option<egui::Rect>) {
        if let (Some(outer), Some(inner)) = (outer, inner) {
            self.window = Some(WindowState {
                x: outer.left(),
                y: outer.top(),
                width: inner.width(),
                height: inner.height(),
            });
        }
    }
}

fn state_path() -> Option<PathBuf> {
    ProjectDirs::from("org", "CircuitSimulator", "CircuitSimulator")
        .map(|dirs| dirs.config_dir().join("cs-egui-state.json"))
}
