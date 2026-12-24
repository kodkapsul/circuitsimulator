use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process;
use std::sync::Arc;
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use cs_engine::canvas::scene::HitTarget;
use cs_engine::canvas::{ImageBuf, Item, read_texture, readback_stride};
use cs_engine::elements::Kind;
use cs_engine::memdata;
use cs_engine::subcircuit;
use eframe::egui::mutex::RwLock;
use eframe::egui_wgpu::Renderer;
use vello::util::RenderContext;
use vello::wgpu::{BufferDescriptor, BufferUsages, TextureFormat};

use super::*;
use crate::package_pins::Footprint;
use crate::peripheral_monitor::MonitorPort;
use crate::simulation::{Event as SimulationEvent, RegisterValue};

mod documents;
mod editor;
mod input;
mod menus;
mod monitor;
mod rendering;

pub(crate) fn painted_text(output: &egui::FullOutput) -> Vec<String> {
    fn collect(shape: &egui::Shape, texts: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => texts.push(text.galley.job.text.clone()),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, texts);
                }
            }
            _ => {}
        }
    }
    let mut texts = Vec::new();
    for shape in &output.shapes {
        collect(&shape.shape, &mut texts);
    }
    texts
}

pub(crate) fn text_position(output: &egui::FullOutput, text: &str) -> egui::Pos2 {
    fn find(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(shape) if shape.galley.job.text == text => {
                Some(shape.pos + shape.galley.size() * 0.5)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|shape| find(&shape.shape, text))
        .unwrap_or_else(|| panic!("text not painted: {text}"))
}

fn row_text_position(output: &egui::FullOutput, text: &str, y: f32) -> egui::Pos2 {
    fn find(shape: &egui::Shape, text: &str, y: f32) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(shape) if shape.galley.job.text == text => {
                let pos = shape.pos + shape.galley.size() * 0.5;
                ((pos.y - y).abs() < 5.0).then_some(pos)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text, y)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|shape| find(&shape.shape, text, y))
        .unwrap()
}

fn input_frame(ctx: &egui::Context, canvas: &mut Canvas, events: Vec<egui::Event>) -> egui::Rect {
    let mut canvas_rect = egui::Rect::NOTHING;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(320.0, 240.0),
        )),
        events,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let size = ui.available_size();
            canvas.set_view_size(f64::from(size.x), f64::from(size.y));
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            canvas_rect = rect;
            canvas_input::canvas_input(canvas, ui, &response, None).unwrap();
        });
    });
    canvas_rect
}
