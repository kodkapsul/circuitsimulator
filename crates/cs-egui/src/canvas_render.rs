use cs_engine::canvas::vello_draw::{self, color_of};
use cs_engine::canvas::{Canvas, Item, Palette, Point};
use eframe::egui::{self, TextureId};
use vello::wgpu::{
    Extent3d, FilterMode, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    TextureViewDescriptor,
};
use vello::{AaConfig, RenderParams};

use crate::simulation::View;
use crate::{Target, Viewer};

pub(super) fn window_moved_without_input(
    previous: Option<egui::Rect>,
    current: Option<egui::Rect>,
    no_input: bool,
) -> bool {
    no_input
        && previous
            .zip(current)
            .is_some_and(|(old, new)| old.min != new.min && old.size() == new.size())
}

impl Viewer {
    /// Vello ve egui aynı GPU cihazını kullanır; sonuç CPU'ya geri okunmadan sunulur.
    /// Önbellek yalnızca görünüm, kare sürümü ve kirli durum uygun olduğunda kullanılır.
    pub(super) fn draw(
        &mut self,
        width: u32,
        height: u32,
        dpr: f64,
        simulation_view: Option<View>,
        preview: Option<&Item>,
        window_move_only: bool,
    ) -> Result<TextureId, String> {
        let max_dim = self.gpu.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(format!(
                "Unsupported canvas texture size: {width} x {height}"
            ));
        }
        let cache_key = simulation_view.and_then(|view| {
            if preview.is_some() {
                None
            } else if self.simulation.is_none() {
                Some((view, None))
            } else {
                self.simulation_frame
                    .as_ref()
                    .filter(|frame| frame.view == view)
                    .map(|_| (view, Some(self.simulation_frame_revision)))
            }
        });
        if window_move_only
            && self.editor_pointer.is_none()
            && !self.canvas.scene().drawing()
            && (self.simulation.is_some() || self.canvas.peek_dirty().is_empty())
            && cache_key.is_some()
            && self.cached_canvas == cache_key
        {
            if let Some(target) = &self.target {
                if target.width == width && target.height == height {
                    return Ok(target.id);
                }
            }
        }
        if self
            .target
            .as_ref()
            .is_none_or(|target| target.width != width || target.height != height)
        {
            let texture = self.gpu.device().create_texture(&TextureDescriptor {
                label: Some("cs-egui-canvas"),
                size: Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8Unorm,
                usage: TextureUsages::STORAGE_BINDING
                    | TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_SRC,
                view_formats: &[TextureFormat::Rgba8UnormSrgb],
            });
            let storage_view = texture.create_view(&TextureViewDescriptor::default());
            let display_view = texture.create_view(&TextureViewDescriptor {
                format: Some(TextureFormat::Rgba8UnormSrgb),
                usage: Some(TextureUsages::TEXTURE_BINDING),
                ..Default::default()
            });
            let mut renderer = self.render_state.renderer.write();
            let id = if let Some(old) = &self.target {
                renderer.update_egui_texture_from_wgpu_texture(
                    self.gpu.device(),
                    &display_view,
                    FilterMode::Nearest,
                    old.id,
                );
                old.id
            } else {
                renderer.register_native_texture(
                    self.gpu.device(),
                    &display_view,
                    FilterMode::Nearest,
                )
            };
            self.target = Some(Target {
                _texture: texture,
                storage_view,
                id,
                width,
                height,
            });
        }

        let target = self.target.as_ref().expect("canvas target initialized");
        let simulation_scene = self
            .simulation_frame
            .as_ref()
            .filter(|frame| simulation_view == Some(frame.view))
            .map(|frame| &frame.scene);
        let scene = if let Some(scene) = simulation_scene {
            scene
        } else {
            vello_draw::record(
                &mut self.scene,
                &self.canvas,
                &self.palette,
                width,
                height,
                dpr,
            );
            if let Some(item) = preview {
                vello_draw::append_placement_preview(
                    &mut self.scene,
                    &self.canvas,
                    &self.palette,
                    item,
                    width,
                    height,
                    dpr,
                );
            }
            &self.scene
        };
        let params = RenderParams {
            base_color: color_of(self.palette.canvas),
            width,
            height,
            antialiasing_method: AaConfig::Area,
        };
        self.gpu
            .render_to_texture(scene, &target.storage_view, &params)?;
        self.cached_canvas = cache_key;
        if self.simulation.is_none() {
            self.canvas.take_dirty();
        }
        Ok(target.id)
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.instruments.free(&self.render_state);
        if let Some(target) = self.target.take() {
            self.render_state.renderer.write().free_texture(&target.id);
        }
    }
}

pub(super) fn paint_canvas_origin(
    ui: &egui::Ui,
    canvas: &Canvas,
    rect: egui::Rect,
    palette: &Palette,
) {
    let origin = canvas.viewport().map_from_circuit(Point::zero());
    let center = rect.min + egui::vec2(origin.x as f32, origin.y as f32);
    if !rect.expand(4.0).contains(center) {
        return;
    }
    let color = palette.border;
    let stroke = egui::Stroke::new(
        1.0_f32,
        egui::Color32::from_rgba_unmultiplied(color.r, color.g, color.b, color.a),
    );
    let painter = ui.painter_at(rect);
    painter.line_segment(
        [center - egui::vec2(4.0, 0.0), center + egui::vec2(4.0, 0.0)],
        stroke,
    );
    painter.line_segment(
        [center - egui::vec2(0.0, 4.0), center + egui::vec2(0.0, 4.0)],
        stroke,
    );
}
