use std::env;
use std::io;
use std::process::ExitCode;

use cs_engine::headless::{self, Cli, OpenKind};

fn main() -> ExitCode {
    match headless::parse_args(env::args()) {
        Cli::Help => {
            print!(
                "Circuit Simulator (headless)\n\n\
Usage:\n  \
circuitsimulator-cli -runcirc <circuit file>\n  \
circuitsimulator-cli -test <folder>\n  \
circuitsimulator-cli -h\n\n\
Options:\n  \
-nogui              Accepted for compatibility\n  \
-runcirc <file>     Load and run a circuit until interrupted\n  \
-test <folder>      Batch-test circuit files under folder\n  \
-h, --help          Show this help\n"
            );
            ExitCode::SUCCESS
        }
        Cli::Error(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
        Cli::RunCirc { path }
        | Cli::Gui {
            open: Some(OpenKind::Circuit(path)),
        } => match headless::run_circ(&path, |_| true) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        },
        Cli::Test { folder } => match headless::run_batch_folder(&folder) {
            Ok(report) => {
                if let Err(error) = headless::print_batch_report(&report, io::stderr().lock()) {
                    eprintln!("Failed to write batch report: {error}");
                    return ExitCode::FAILURE;
                }
                if report.ok() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        },
        Cli::Gui { .. } => {
            eprintln!("This executable has no GUI; use -runcirc <file> or -test <folder>.");
            ExitCode::from(2)
        }
    }
}
