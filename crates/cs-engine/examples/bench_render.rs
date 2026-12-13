use std::env;
use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use cs_engine::canvas::vello_draw::{self, color_of};
use cs_engine::canvas::{Canvas, Palette, VelloGpu};
use vello::wgpu::{
    Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    TextureViewDescriptor,
};
use vello::{AaConfig, RenderParams, Scene};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const GPU_TIMEOUT: Duration = Duration::from_secs(10);

struct Options {
    path: PathBuf,
    samples: usize,
    warmup: usize,
}

fn parse_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Options, String> {
    let mut args = args.into_iter();
    let usage = "Usage: bench_render <circuit file> [sample frames] [warmup frames]";
    let path = PathBuf::from(args.next().ok_or(usage)?);
    let count = |arg: Option<std::ffi::OsString>, default, name| {
        arg.map_or(Ok(default), |value| {
            value
                .to_str()
                .ok_or_else(|| format!("{name} must be a non-negative integer"))?
                .parse::<usize>()
                .map_err(|_| format!("{name} must be a non-negative integer"))
        })
    };
    let samples = count(args.next(), 100, "sample frames")?;
    let warmup = count(args.next(), 5, "warmup frames")?;
    if samples == 0 {
        return Err("sample frames must be greater than zero".into());
    }
    if args.next().is_some() {
        return Err(usage.into());
    }
    Ok(Options {
        path,
        samples,
        warmup,
    })
}

#[derive(Default)]
struct Measurements {
    record: Vec<Duration>,
    submit: Vec<Duration>,
    completion: Vec<Duration>,
}

fn measure(
    canvas: &Canvas,
    gpu: &VelloGpu,
    warmup: usize,
    samples: usize,
) -> Result<Measurements, String> {
    let mut times = Measurements::default();
    for values in [&mut times.record, &mut times.submit, &mut times.completion] {
        values
            .try_reserve_exact(samples)
            .map_err(|error| format!("Cannot allocate timing samples: {error}"))?;
    }
    let texture = gpu.device().create_texture(&TextureDescriptor {
        label: Some("canvas-benchmark"),
        size: Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::STORAGE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&TextureViewDescriptor::default());
    let palette = Palette::light();
    let mut scene = Scene::new();
    let params = RenderParams {
        base_color: color_of(palette.canvas),
        width: WIDTH,
        height: HEIGHT,
        antialiasing_method: AaConfig::Area,
    };

    for measured in (0..warmup).map(|_| false).chain((0..samples).map(|_| true)) {
        let started = Instant::now();
        vello_draw::record(&mut scene, canvas, &palette, WIDTH, HEIGHT, 1.0);
        let record = started.elapsed();
        let started = Instant::now();
        let done = gpu.render_to_texture(&scene, &view, &params)?;
        let submit = started.elapsed();
        let started = Instant::now();
        if !gpu.wait_for_flag(&done, GPU_TIMEOUT, || false) {
            return Err(format!("GPU completion timed out after {GPU_TIMEOUT:?}"));
        }
        let wait = started.elapsed();
        if measured {
            times.record.push(record);
            times.submit.push(submit);
            times.completion.push(submit + wait);
        }
    }
    Ok(times)
}

fn print_stats(label: &str, values: &mut [Duration]) {
    values.sort_unstable();
    let p50 = values[(values.len() * 50).div_ceil(100) - 1];
    let p95 = values[(values.len() * 95).div_ceil(100) - 1];
    let ms = |value: Duration| value.as_secs_f64() * 1000.0;
    println!(
        "{label}: p50 {:.3} ms, p95 {:.3} ms, max {:.3} ms",
        ms(p50),
        ms(p95),
        ms(values[values.len() - 1])
    );
}

fn main() -> Result<(), Box<dyn Error>> {
    let options = parse_args(env::args_os().skip(1))?;
    let path = options.path.to_str().ok_or_else(|| {
        format!(
            "Circuit path is not valid Unicode: {}",
            options.path.display()
        )
    })?;
    let src = fs::read_to_string(&options.path)
        .map_err(|error| format!("Cannot read {}: {error}", options.path.display()))?;
    let mut canvas = Canvas::new();
    canvas
        .load_circ1(&src, Some(path.to_owned()))
        .map_err(|error| format!("Cannot load {}: {error}", options.path.display()))?;
    canvas.set_view_size(f64::from(WIDTH), f64::from(HEIGHT));
    canvas.zoom_to_fit();
    let gpu = VelloGpu::get().map_err(|error| format!("Cannot initialize GPU: {error}"))?;
    let mut times = measure(&canvas, gpu, options.warmup, options.samples)?;

    println!("\nStatic canvas rendering benchmark (no window or simulation)");
    println!("Circuit: {}", options.path.display());
    println!("Debug assertions: {}", cfg!(debug_assertions));
    println!("GPU: {:?}", gpu.adapter_info());
    println!("Frame: {WIDTH}x{HEIGHT}, DPR 1, light palette, full redraw");
    println!("Warmup frames: {}", options.warmup);
    println!("Measured frames: {}", options.samples);
    print_stats("CPU scene recording", &mut times.record);
    print_stats("CPU render submission", &mut times.submit);
    print_stats("Submission to completion", &mut times.completion);
    println!(
        "Completion is wall time, including GPU scheduling and polling, not GPU timestamp time."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn validates_arguments() {
        let args = |values: &[&str]| {
            values
                .iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        let options = parse_args(args(&["circuit.sim1", "3", "0"])).unwrap();
        assert_eq!((options.samples, options.warmup), (3, 0));
        assert!(parse_args(args(&[])).is_err());
        assert!(parse_args(args(&["circuit.sim1", "0"])).is_err());
        assert!(parse_args(args(&["circuit.sim1", "no"])).is_err());
        assert!(parse_args(args(&["circuit.sim1", "1", "0", "extra"])).is_err());
    }

    #[test]
    fn measures_static_circuit_on_gpu() {
        let Ok(gpu) = VelloGpu::get() else {
            eprintln!("GPU unavailable; skipping render measurement");
            return;
        };
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("divider.sim1");
        let mut canvas = Canvas::new();
        canvas
            .load_circ1(
                &fs::read_to_string(&path).unwrap(),
                path.to_str().map(str::to_owned),
            )
            .unwrap();
        canvas.set_view_size(f64::from(WIDTH), f64::from(HEIGHT));
        canvas.zoom_to_fit();
        let times = measure(&canvas, gpu, 1, 3).expect("GPU measurement");
        assert_eq!(times.record.len(), 3);
        assert_eq!(times.submit.len(), 3);
        assert_eq!(times.completion.len(), 3);
        for (submit, completion) in times.submit.iter().zip(times.completion.iter()) {
            assert!(completion >= submit);
        }
    }
}
