use std::env;
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;

use cs_engine::canvas::vello_draw::{self, color_of};
use cs_engine::canvas::{Canvas, Palette, VelloGpu};
use eframe::egui::{self, TextureId};
use eframe::egui_wgpu::RenderState;
use vello::wgpu::{
    DownlevelFlags, Extent3d, FilterMode, Texture, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, TextureView, TextureViewDescriptor,
};
use vello::{AaConfig, RenderParams, Scene};

struct Target {
    _texture: Texture,
    storage_view: TextureView,
    id: TextureId,
    width: u32,
    height: u32,
}

struct Viewer {
    canvas: Canvas,
    palette: Palette,
    gpu: VelloGpu,
    render_state: RenderState,
    scene: Scene,
    target: Option<Target>,
    fit_on_first_frame: bool,
}

impl Viewer {
    fn new(canvas: Canvas, render_state: RenderState, fit: bool) -> Result<Self, String> {
        if !render_state
            .adapter
            .get_downlevel_capabilities()
            .flags
            .contains(DownlevelFlags::COMPUTE_SHADERS)
        {
            return Err(
                "The selected GPU does not support compute shaders required by Vello".into(),
            );
        }
        let gpu = VelloGpu::from_device(
            render_state.device.clone(),
            render_state.queue.clone(),
            render_state.adapter.get_info(),
        )?;
        Ok(Self {
            canvas,
            palette: Palette::light(),
            gpu,
            render_state,
            scene: Scene::new(),
            target: None,
            fit_on_first_frame: fit,
        })
    }

    fn draw(&mut self, width: u32, height: u32, dpr: f64) -> Result<TextureId, String> {
        let max_dim = self.gpu.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(format!(
                "Unsupported canvas texture size: {width} x {height}"
            ));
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
        vello_draw::record(
            &mut self.scene,
            &self.canvas,
            &self.palette,
            width,
            height,
            dpr,
        );
        let params = RenderParams {
            base_color: color_of(self.palette.canvas),
            width,
            height,
            antialiasing_method: AaConfig::Area,
        };
        self.gpu
            .render_to_texture(&self.scene, &target.storage_view, &params)?;
        Ok(target.id)
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        if let Some(target) = self.target.take() {
            self.render_state.renderer.write().free_texture(&target.id);
        }
    }
}

impl eframe::App for Viewer {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Experimental read-only viewer");
                if ui.button("+").clicked() {
                    self.canvas.zoom_in();
                }
                if ui.button("-").clicked() {
                    self.canvas.zoom_out();
                }
                if ui.button("Fit").clicked() {
                    self.canvas.zoom_to_fit();
                }
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            let size = ui.available_size();
            if size.x < 1.0 || size.y < 1.0 {
                return;
            }
            self.canvas
                .set_view_size(f64::from(size.x), f64::from(size.y));
            if self.fit_on_first_frame {
                self.canvas.zoom_to_fit();
                self.fit_on_first_frame = false;
            }
            let dpr = ctx.pixels_per_point();
            let width = (size.x * dpr).round() as u32;
            let height = (size.y * dpr).round() as u32;
            match self.draw(width, height, f64::from(dpr)) {
                Ok(id) => {
                    ui.image((id, size));
                }
                Err(error) => {
                    ui.label(error);
                }
            }
        });
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = args.next().map(PathBuf::from);
    if args.next().is_some() {
        return Err("Usage: cs-egui [circuit file]".into());
    }
    let mut canvas = Canvas::new();
    if let Some(path) = &path {
        let src = fs::read_to_string(path)?;
        canvas.load_circ1(&src, Some(path.to_string_lossy().into_owned()))?;
    }
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "Circuit Simulator - experimental viewer",
        options,
        Box::new(move |cc| {
            let state = cc.wgpu_render_state.clone().ok_or_else(|| {
                io::Error::other("The experimental viewer requires the wgpu renderer")
            })?;
            let viewer = Viewer::new(canvas, state, path.is_some()).map_err(io::Error::other)?;
            Ok(Box::new(viewer))
        }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use cs_engine::canvas::{read_texture, readback_stride};
    use eframe::egui::mutex::RwLock;
    use eframe::egui_wgpu::Renderer;
    use vello::util::RenderContext;
    use vello::wgpu::{BufferDescriptor, BufferUsages};

    use super::*;

    #[test]
    fn shared_gpu_texture_renders_and_survives_resize() {
        let mut context = RenderContext::new();
        let Some(index) = pollster::block_on(context.device(None)) else {
            eprintln!("skipping GPU test: no compatible device");
            return;
        };
        let device = context.devices[index].device.clone();
        let queue = context.devices[index].queue.clone();
        let adapter = context.devices[index].adapter().clone();
        let renderer = Renderer::new(&device, TextureFormat::Rgba8Unorm, None, 1, false);
        let state = RenderState {
            adapter,
            available_adapters: Vec::new(),
            device: device.clone(),
            queue: queue.clone(),
            target_format: TextureFormat::Rgba8Unorm,
            renderer: Arc::new(RwLock::new(renderer)),
        };
        let mut viewer = Viewer::new(Canvas::new(), state, false).expect("initialize Vello");
        viewer.canvas.set_show_grid(false);
        viewer.canvas.set_view_size(64.0, 64.0);
        let id = viewer.draw(64, 64, 1.0).expect("draw first frame");
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("cs-egui-test-readback"),
            size: u64::from(readback_stride(64)) * 64,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let image =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read test texture");
        let color = viewer.palette.canvas;
        assert_eq!(
            image.pixel(0, 0),
            Some([color.r, color.g, color.b, color.a])
        );

        let circuit_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("divider.sim1");
        let circuit = fs::read_to_string(&circuit_path).expect("read circuit fixture");
        viewer
            .canvas
            .load_circ1(&circuit, Some(circuit_path.to_string_lossy().into_owned()))
            .expect("load circuit fixture");
        viewer.canvas.zoom_to_fit();
        assert_eq!(viewer.draw(64, 64, 1.0).expect("draw circuit"), id);
        let texture = &viewer.target.as_ref().unwrap()._texture;
        let circuit_image =
            read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read circuit texture");
        let changed_pixels = (0..64)
            .flat_map(|y| (0..64).map(move |x| (x, y)))
            .filter(|&(x, y)| circuit_image.pixel(x, y) != image.pixel(x, y))
            .count();
        assert!(changed_pixels > 20, "circuit was not visible");

        assert_eq!(viewer.draw(32, 32, 1.0).expect("draw resized frame"), id);
        assert!(viewer.draw(0, 32, 1.0).is_err());
        assert!(viewer.render_state.renderer.read().texture(&id).is_some());
        let state = viewer.render_state.clone();
        drop(viewer);
        assert!(state.renderer.read().texture(&id).is_none());
    }
}
