use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_circuitsimulator-cli"))
        .args(args)
        .output()
        .expect("headless executable should start")
}

#[test]
fn help_and_argument_errors() {
    let help = run(&["--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("circuitsimulator-cli -runcirc"));

    for args in [&[][..], &["-runcirc"][..]] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2));
        assert!(!output.stderr.is_empty());
    }

    let missing = run(&["-runcirc", "circuit-does-not-exist.sim1"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("circuit not found"));
}

#[test]
fn circuit_starts_and_runs_until_interrupted() {
    let circuit = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("divider.sim1");
    let mut child = Command::new(env!("CARGO_BIN_EXE_circuitsimulator-cli"))
        .arg("-runcirc")
        .arg(circuit)
        .stdout(Stdio::piped())
        .spawn()
        .expect("headless executable should start");
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            match line {
                Ok(line) if line.contains("[runcirc] running") => {
                    let _ = tx.send(());
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    });
    let started = rx.recv_timeout(Duration::from_secs(30));
    let still_running = child.try_wait().expect("query process status").is_none();
    if still_running {
        child.kill().expect("stop headless executable");
    }
    child.wait().expect("reap headless executable");
    reader.join().expect("join output reader");

    assert!(started.is_ok(), "circuit did not start: {started:?}");
    assert!(still_running, "circuit exited before interruption");
}

#[test]
fn batch_reports_circuit_results() {
    let dir = std::env::temp_dir().join(format!("cs-headless-cli-{}", std::process::id()));
    fs::create_dir(&dir).expect("create test directory");
    let target = dir.join("test.sim1");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("batch");

    for (fixture, success, message) in [
        ("and_ok.sim1", true, "All tests passed"),
        ("and_fail.sim1", false, "Tests failed"),
    ] {
        fs::copy(fixtures.join(fixture), &target).expect("copy circuit fixture");
        let output = run(&["-nogui", "-test", dir.to_str().unwrap()]);
        assert_eq!(output.status.success(), success, "{fixture}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{fixture}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fs::remove_file(target).expect("remove test fixture");
    fs::remove_dir(dir).expect("remove test directory");
}
