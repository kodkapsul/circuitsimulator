use std::collections::BTreeSet;
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cs_engine::canvas::Canvas;
use cs_engine::settings;

const DEFAULT_SAMPLES: usize = 200;
const DEFAULT_WARMUP: usize = 5;

struct Options {
    path: PathBuf,
    samples: usize,
    warmup: usize,
}

struct Report {
    wall: Duration,
    simulated_ps: u64,
    ticks: Vec<Duration>,
    warnings: BTreeSet<String>,
}

fn parse_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Options, String> {
    let mut args = args.into_iter();
    let usage = "Usage: bench_canvas <circuit file> [sample ticks] [warmup ticks]";
    let path = PathBuf::from(args.next().ok_or(usage)?);
    let parse_count = |arg: Option<std::ffi::OsString>, default, name| {
        arg.map_or(Ok(default), |value| {
            value
                .to_str()
                .ok_or_else(|| format!("{name} must be a non-negative integer"))?
                .parse::<usize>()
                .map_err(|_| format!("{name} must be a non-negative integer"))
        })
    };
    let samples = parse_count(args.next(), DEFAULT_SAMPLES, "sample ticks")?;
    let warmup = parse_count(args.next(), DEFAULT_WARMUP, "warmup ticks")?;
    if samples == 0 {
        return Err("sample ticks must be greater than zero".into());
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

fn load_canvas(path: &Path) -> Result<Canvas, Box<dyn Error>> {
    let path_text = path
        .to_str()
        .ok_or_else(|| format!("Circuit path is not valid Unicode: {}", path.display()))?;
    let src = fs::read_to_string(path)
        .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
    let mut canvas = Canvas::new();
    canvas
        .load_circ1(&src, Some(path_text.to_owned()))
        .map_err(|error| format!("Cannot load {}: {error}", path.display()))?;
    Ok(canvas)
}

struct RunningCanvas<'a>(&'a mut Canvas);

impl Drop for RunningCanvas<'_> {
    fn drop(&mut self) {
        self.0.power_off();
    }
}

fn tick(canvas: &mut Canvas, warnings: &mut BTreeSet<String>) -> Result<Duration, String> {
    let start = Instant::now();
    let change = canvas.tick();
    let elapsed = start.elapsed();
    if let Some(error) = canvas.sim_error() {
        return Err(format!("Simulation error: {error}"));
    }
    if let Some(warning) = canvas.sim_warning() {
        warnings.insert(warning.to_owned());
    }
    if change.pause_sim || canvas.sim_paused() || !canvas.sim_running() {
        return Err("Simulation paused or stopped before the benchmark finished".into());
    }
    Ok(elapsed)
}

fn measure(canvas: &mut Canvas, warmup: usize, samples: usize) -> Result<Report, String> {
    let mut ticks = Vec::new();
    ticks
        .try_reserve_exact(samples)
        .map_err(|error| format!("Cannot allocate timing samples: {error}"))?;

    canvas.power_on();
    let running = RunningCanvas(canvas);
    if let Some(error) = running.0.sim_error() {
        return Err(format!("Simulation error: {error}"));
    }
    let mut warnings = BTreeSet::new();
    if let Some(warning) = running.0.sim_warning() {
        warnings.insert(warning.to_owned());
    }
    for _ in 0..warmup {
        tick(running.0, &mut warnings)?;
    }
    let initial_ps = running.0.circ_time();
    let start = Instant::now();
    for _ in 0..samples {
        ticks.push(tick(running.0, &mut warnings)?);
    }
    let wall = start.elapsed();
    let simulated_ps = running.0.circ_time().saturating_sub(initial_ps);
    Ok(Report {
        wall,
        simulated_ps,
        ticks,
        warnings,
    })
}

fn percentile(sorted: &[Duration], percent: usize) -> Duration {
    let rank = (sorted.len() * percent).div_ceil(100).max(1);
    sorted[rank - 1]
}

fn count_over_limit(ticks: &[Duration], limit: Duration) -> usize {
    ticks.iter().filter(|&&tick| tick > limit).count()
}

fn main() -> Result<(), Box<dyn Error>> {
    let options = parse_args(env::args_os().skip(1))?;
    let app_settings = settings::get();
    let fps = app_settings.fps.clamp(1, 100);
    let mut canvas = load_canvas(&options.path)?;
    let circuit_settings = canvas.circ_settings().clone();
    let mut report = measure(&mut canvas, options.warmup, options.samples)?;
    report.ticks.sort_unstable();
    let ms = |duration: Duration| duration.as_secs_f64() * 1000.0;
    let simulated_seconds = report.simulated_ps as f64 / 1e12;
    let wall_seconds = report.wall.as_secs_f64();
    println!("\nCanvas tick benchmark (no GUI or rendering)");
    println!("Circuit: {}", options.path.display());
    println!(
        "Debug assertions: {}",
        if cfg!(debug_assertions) {
            "enabled (use --release for measurements)"
        } else {
            "disabled"
        }
    );
    println!("Configured FPS: {fps}");
    println!("Slope steps: {}", app_settings.slope_steps);
    println!("Circuit settings: {circuit_settings:?}");
    println!("Warmup ticks: {}", options.warmup);
    println!("Measured ticks: {}", report.ticks.len());
    println!("Wall time: {:.3} ms", ms(report.wall));
    println!("Tick p50: {:.3} ms", ms(percentile(&report.ticks, 50)));
    println!("Tick p95: {:.3} ms", ms(percentile(&report.ticks, 95)));
    println!("Tick max: {:.3} ms", ms(*report.ticks.last().unwrap()));
    let frame_interval = Duration::from_secs_f64(1.0 / fps as f64);
    let engine_budget = Duration::from_millis((1000 / fps * 3 / 4).max(1));
    println!(
        "Ticks above configured frame interval ({:.3} ms): {} / {}",
        ms(frame_interval),
        count_over_limit(&report.ticks, frame_interval),
        report.ticks.len()
    );
    println!(
        "Ticks above internal solver budget ({} ms): {} / {}",
        engine_budget.as_millis(),
        count_over_limit(&report.ticks, engine_budget),
        report.ticks.len()
    );
    println!("Simulated time: {simulated_seconds:.9} s");
    if wall_seconds > 0.0 {
        println!(
            "Ticks per wall second: {:.1}",
            report.ticks.len() as f64 / wall_seconds
        );
        println!(
            "Simulated seconds per wall second: {:.3}",
            simulated_seconds / wall_seconds
        );
    }
    if report.simulated_ps == 0 {
        println!("Warning: simulated time did not advance");
    }
    for warning in &report.warnings {
        println!("Simulation warning: {warning}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_validate_tick_counts() {
        let args = |values: &[&str]| {
            values
                .iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        let parsed = parse_args(args(&["circuit.sim1", "3", "0"])).unwrap();
        assert_eq!((parsed.samples, parsed.warmup), (3, 0));
        assert!(parse_args(args(&[])).is_err());
        assert!(parse_args(args(&["circuit.sim1", "0"])).is_err());
        assert!(parse_args(args(&["circuit.sim1", "invalid"])).is_err());
        assert!(parse_args(args(&["circuit.sim1", "1", "0", "extra"])).is_err());
    }

    #[test]
    fn measures_real_circuit_ticks_and_stops_simulation() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("divider.sim1");
        let mut canvas = load_canvas(&path).unwrap();
        let mut report = measure(&mut canvas, 1, 3).unwrap();
        assert_eq!(report.ticks.len(), 3);
        assert!(report.simulated_ps > 0);
        assert!(!canvas.sim_running());
        report.ticks.sort_unstable();
        assert!(percentile(&report.ticks, 50) <= percentile(&report.ticks, 95));
    }

    #[test]
    fn counts_only_ticks_strictly_over_limit() {
        let ticks = [
            Duration::from_millis(10),
            Duration::from_millis(20),
            Duration::from_millis(21),
        ];
        assert_eq!(count_over_limit(&ticks, Duration::from_millis(20)), 1);
        assert_eq!(count_over_limit(&ticks, Duration::from_millis(21)), 0);
    }
}
