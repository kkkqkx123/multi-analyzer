//! CTest / Meson test Integration Tests
//!
//! Two layers of coverage:
//! 1. Parser tests against fixtures captured from real test-runner output,
//!    stored under `tests/data/samples`.
//! 2. Command-classification tests ensuring `ctest` and `meson test` route to
//!    the test-analysis path.

use std::fs;

mod common;
use common::{samples_dir, save_raw_output};

use analyzer::core::{BuildAnalyzer, IssueLevel, OutputParser, TechStack, TestOutputParser};
use analyzer::discover::{classify_command, Classification};
use analyzer::plugins::cpp::ctest::parser::CTestParser;
use analyzer::plugins::cpp::meson::parser::MesonTestParser;

fn read_sample(name: &str) -> String {
    let path = samples_dir().join(format!("{}.txt", name));
    fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("Failed to read sample file {}: {}", path.display(), e))
}

// ─────────────────────────────────────────────────────────────────────────
// CTest parser tests (fixture from real ctest output)
// ─────────────────────────────────────────────────────────────────────────

#[test]
fn test_ctest_parser_real_failed_run() {
    let content = read_sample("ctest_basic_sample");
    let parsed = CTestParser::new().parse_test_output(&content);

    let summary = parsed
        .test_summary
        .expect("ctest summary line must produce a test summary");
    assert_eq!(summary.total, 10, "runner summary is authoritative");
    assert_eq!(summary.failed, 3);
    assert_eq!(summary.ignored, 1);

    let failed_names: Vec<&str> = parsed.failed_tests.iter().map(|t| t.name.as_str()).collect();
    assert!(
        failed_names.contains(&"math_fail"),
        "math_fail must be listed as failed, got {:?}",
        failed_names
    );
    assert!(
        failed_names.contains(&"hang"),
        "timeout tests count as failed"
    );
    assert!(
        failed_names.contains(&"crash"),
        "exception tests count as failed"
    );
    assert!(
        parsed.ignored_tests.iter().any(|t| t.name == "missing"),
        "Not Run tests map to ignored"
    );
    assert!(
        parsed.passed_tests.iter().any(|t| t.name == "math_add"),
        "passed tests are recorded"
    );
}

#[test]
fn test_ctest_output_parser_captures_embedded_compiler_diagnostics() {
    let output = "\
3/10 Test  #3: compile_fail ... ***Failed    0.50 sec
main.cpp:7:34: error: 'undefined_var' was not declared in this scope
Errors while running CTest";
    let issues = OutputParser::parse(&CTestParser::new(), output).data_or_default_owned();
    assert_eq!(issues.len(), 1, "echoed compiler diagnostics must surface");
    assert!(matches!(issues[0].level, IssueLevel::Error));
    assert_eq!(issues[0].location.file_path, "main.cpp");
    assert_eq!(issues[0].location.line_number, Some(7));
}

// ─────────────────────────────────────────────────────────────────────────
// Meson test parser tests (fixture from real meson test output)
// ─────────────────────────────────────────────────────────────────────────

#[test]
fn test_meson_test_parser_real_run() {
    let content = read_sample("meson_test_sample");
    let parsed = MesonTestParser::new().parse_test_output(&content);

    let summary = parsed
        .test_summary
        .expect("meson test summary must produce a test summary");
    assert_eq!(summary.total, 5);
    assert_eq!(summary.passed, 1);
    assert_eq!(summary.failed, 2, "FAIL and TIMEOUT count as failed");
    assert_eq!(summary.ignored, 2, "SKIP and EXPECTEDFAIL count as ignored");

    assert!(
        parsed
            .failed_tests
            .iter()
            .any(|t| t.name == "utils:test_fail" && t.failure_details.is_some()),
        "exit code of a failed test should be captured as failure details"
    );
    assert!(
        parsed.ignored_tests.iter().any(|t| t.name == "utils:test_skip"),
        "skipped tests map to ignored"
    );
    assert!(
        parsed.passed_tests.iter().any(|t| t.name == "utils:test_math"),
        "passed tests are recorded"
    );
}

#[test]
fn test_meson_test_parser_ignores_non_progress_rows() {
    // Rows whose status column is not separated by 2+ spaces are not meson
    // progress rows and must not match (avoids false positives on names like
    // "test OK").
    let output = "\
1/2 utils:test_math OK 0.01s
Some random build line without status column";
    let parsed = MesonTestParser::new().parse_test_output(output);
    assert_eq!(
        parsed.passed_tests.len(),
        0,
        "single-space rows are not meson progress rows"
    );
    assert_eq!(parsed.failed_tests.len(), 0);
    assert_eq!(parsed.ignored_tests.len(), 0);
}

// ─────────────────────────────────────────────────────────────────────────
// Command classification
// ─────────────────────────────────────────────────────────────────────────

#[test]
fn test_ctest_command_classification() {
    match classify_command("ctest -R unit_tests") {
        Classification::Matched {
            tech_stack, subcommand, ..
        } => {
            assert_eq!(tech_stack, TechStack::CTest);
            assert_eq!(subcommand, "-R unit_tests");
        }
        other => panic!("ctest must classify as Matched, got {:?}", other),
    }

    match classify_command("ctest") {
        Classification::Matched { tech_stack, .. } => {
            assert_eq!(tech_stack, TechStack::CTest);
        }
        other => panic!("bare ctest must classify as Matched, got {:?}", other),
    }
}

#[test]
fn test_meson_test_command_classification() {
    match classify_command("meson test -C build") {
        Classification::Matched {
            tech_stack,
            subcommand,
            extra_args,
            ..
        } => {
            assert_eq!(tech_stack, TechStack::Meson);
            // The rule template captures the subcommand only; trailing
            // arguments land in extra_args and are folded back by the run
            // pipeline (main.rs resolve_raw_command).
            assert_eq!(subcommand, "test");
            assert_eq!(extra_args, vec!["-C".to_string(), "build".to_string()]);
        }
        other => panic!("meson test must classify as Matched, got {:?}", other),
    }
}

#[test]
fn test_test_analyzers_registered() {
    use analyzer::plugins::cpp::{CTestAnalyzer, MesonAnalyzer};

    let ctest = CTestAnalyzer::new();
    assert_eq!(ctest.tech_stack(), TechStack::CTest);
    let ctest_ta = ctest.as_test_analyzer().expect("CTest must be test-capable");
    assert!(ctest_ta.supports_test());
    assert!(ctest_ta.test_parser().is_some());

    let meson = MesonAnalyzer::new();
    assert_eq!(meson.tech_stack(), TechStack::Meson);
    let meson_ta = meson.as_test_analyzer().expect("Meson must be test-capable");
    assert!(meson_ta.supports_test());
    assert!(meson_ta.test_parser().is_some());
}

// ─────────────────────────────────────────────────────────────────────────
// Optional real-execution tests (skipped when the toolchain is missing)
// ─────────────────────────────────────────────────────────────────────────

#[test]
fn test_real_ctest_run_when_available() {
    if !common::is_command_available("ctest") {
        eprintln!("ctest not available; skipping real-run test");
        return;
    }
    let fixture_dir = common::fixtures_dir().join("cpp-cmake-project");
    let output = common::run_command("ctest", &["-V"], &fixture_dir)
        .expect("real ctest run must succeed");
    let clean = analyzer::core::strip_ansi(&output);
    save_raw_output("ctest_real_run", &clean);

    let parsed = CTestParser::new().parse_test_output(&clean);
    if let Some(summary) = parsed.test_summary {
        assert!(summary.total > 0, "real ctest run must report tests");
    }
}

#[test]
fn test_real_meson_test_run_when_available() {
    if !common::is_command_available("meson") {
        eprintln!("meson not available; skipping real-run test");
        return;
    }
    let fixture_dir = common::fixtures_dir().join("meson-project");
    let _ = common::run_command("meson", &["setup", "build"], &fixture_dir);
    let output =
        common::run_command("meson", &["test", "-C", "build"], &fixture_dir)
            .expect("real meson test run must succeed");
    let clean = analyzer::core::strip_ansi(&output);
    save_raw_output("meson_test_real_run", &clean);

    let parsed = MesonTestParser::new().parse_test_output(&clean);
    if let Some(summary) = parsed.test_summary {
        assert!(summary.total > 0, "real meson test run must report tests");
    }
}
