//! Integration tests for the `run` resolution echo.
//!
//! `analyzer run` must print the resolved analyzer-equivalent invocation to
//! stderr before execution so the command transformation stays verifiable.
//! stderr is used so stdout keeps the clean report output.

use std::process::Command;

fn analyzer_cli() -> &'static str {
    env!("CARGO_BIN_EXE_analyzer")
}

fn write_stub_log(name: &str) -> std::path::PathBuf {
    let log = std::env::temp_dir().join(name);
    std::fs::write(&log, "warning: stub\n").expect("write stub log");
    log
}

/// Auto-classification path: `run` echoes the resolved invocation on stderr.
///
/// `--log-file` is used so the pipeline never executes the underlying tool;
/// the echo happens during argument resolution, before the pipeline runs.
#[test]
fn run_echoes_resolution_on_stderr() {
    let log = write_stub_log("analyzer_run_echo_stub.log");

    let output = Command::new(analyzer_cli())
        .args(["run", "cargo check --all-targets", "--log-file"])
        .arg(&log)
        .output()
        .expect("spawn analyzer");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!(
            "resolved: analyzer cargo \"check --all-targets\" --log-file {}",
            log.display()
        )),
        "expected resolved echo on stderr, got: {stderr}"
    );
}

/// Unrecognized commands produce no resolution echo and exit with code 1.
#[test]
fn run_unrecognized_has_no_echo() {
    let output = Command::new(analyzer_cli())
        .args(["run", "echo hello"])
        .output()
        .expect("spawn analyzer");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("resolved: "),
        "unexpected resolved echo on stderr, got: {stderr}"
    );
}

/// The echo must not pollute stdout: stdout stays clean for report output.
#[test]
fn run_echo_goes_to_stderr_not_stdout() {
    let log = write_stub_log("analyzer_run_echo_stub_stdout.log");

    let output = Command::new(analyzer_cli())
        .args(["run", "cargo check --all-targets", "--log-file"])
        .arg(&log)
        .output()
        .expect("spawn analyzer");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("resolved: "),
        "resolved echo must not appear on stdout, got: {stdout}"
    );
}