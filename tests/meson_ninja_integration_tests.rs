//! Meson / Ninja Integration Tests
//!
//! Two layers of coverage:
//! 1. Parser tests against fixtures captured from real toolchain runs
//!    (meson 1.12.1 / ninja 1.13.2 / g++ 12.3.1), stored under
//!    `tests/data/samples`.
//! 2. Optional real-execution tests that run meson/ninja against
//!    `tests/data/fixtures/meson-project` when the toolchain is available,
//!    then parse the (ANSI-stripped) real output and persist it.

use std::fs;

mod common;
use common::{fixtures_dir, is_command_available, run_command, samples_dir, save_raw_output};

use analyzer::core::{strip_ansi, IssueLevel, OutputParser, TechStack};
use analyzer::plugins::cpp::meson::parser::MesonParser;
use analyzer::plugins::cpp::ninja::parser::NinjaParser;

fn read_sample(name: &str) -> String {
    let path = samples_dir().join(format!("{}.txt", name));
    fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("Failed to read sample file {}: {}", path.display(), e))
}

// ─────────────────────────────────────────────────────────────────────────
// Parser tests (fixtures from real toolchain output)
// ─────────────────────────────────────────────────────────────────────────

#[test]
fn test_meson_parser_real_build_error() {
    let content = read_sample("meson_build_error_sample");
    let parser = MesonParser::new();
    let issues = OutputParser::parse(&parser, &content).data_or_default_owned();

    let errors: Vec<_> = issues
        .iter()
        .filter(|i| i.level == IssueLevel::Error)
        .collect();
    assert_eq!(errors.len(), 1, "expected exactly one compiler error, got {}", issues.len());

    let err = errors[0];
    assert!(
        err.message.contains("undefined_var"),
        "message should mention undefined_var, got: {}",
        err.message
    );
    assert_eq!(err.location.file_path, "../src/main.cpp");
    assert_eq!(err.location.line_number, Some(7));
    assert_eq!(err.location.column_number, Some(34));
}

#[test]
fn test_meson_parser_real_build_warning() {
    let content = read_sample("meson_build_warning_sample");
    let parser = MesonParser::new();
    let issues = OutputParser::parse(&parser, &content).data_or_default_owned();

    let warnings: Vec<_> = issues
        .iter()
        .filter(|i| i.level == IssueLevel::Warning)
        .collect();
    assert_eq!(warnings.len(), 1, "expected exactly one compiler warning");
    assert!(warnings[0].message.contains("unused variable"));
    assert_eq!(warnings[0].location.file_path, "../src/util.cpp");
    assert_eq!(warnings[0].location.line_number, Some(4));
}

#[test]
fn test_meson_parser_real_setup_error() {
    let content = read_sample("meson_setup_error_sample");
    let parser = MesonParser::new();
    let issues = OutputParser::parse(&parser, &content).data_or_default_owned();

    assert_eq!(issues.len(), 1, "only the meson.build ERROR should be parsed");
    let issue = &issues[0];
    assert_eq!(issue.level, IssueLevel::Error);
    assert_eq!(issue.location.file_path, "meson.build");
    assert_eq!(issue.location.line_number, Some(2));
    assert_eq!(issue.location.column_number, Some(0));
    assert!(issue.message.contains("missing.cpp"));
    assert_eq!(issue.code.as_deref(), Some("Meson Error"));
}

#[test]
fn test_ninja_parser_real_build_error() {
    let content = read_sample("ninja_build_error_sample");
    let parser = NinjaParser::new();
    let issues = OutputParser::parse(&parser, &content).data_or_default_owned();

    let errors: Vec<_> = issues
        .iter()
        .filter(|i| i.level == IssueLevel::Error)
        .collect();
    assert_eq!(
        errors.len(),
        1,
        "FAILED/stopped markers must not be counted; expected one compiler error"
    );
    assert!(errors[0].message.contains("undefined_var"));
    assert_eq!(errors[0].location.file_path, "../src/main.cpp");
}

// ─────────────────────────────────────────────────────────────────────────
// Discover / TechStack wiring tests
// ─────────────────────────────────────────────────────────────────────────

#[test]
fn test_tech_stack_parsing() {
    assert_eq!("meson".parse::<TechStack>().unwrap(), TechStack::Meson);
    assert_eq!("ninja".parse::<TechStack>().unwrap(), TechStack::Ninja);
    assert_eq!("meson-build".parse::<TechStack>().unwrap(), TechStack::Meson);
    assert_eq!("ninja-build".parse::<TechStack>().unwrap(), TechStack::Ninja);
}

#[test]
fn test_discover_meson_compile() {
    let resolved = analyzer::discover::rewrite_command("meson compile -C builddir");
    let (ts, sub, extra) = resolved.expect("meson compile should be classified");
    assert_eq!(ts, TechStack::Meson);
    assert_eq!(sub, "compile");
    assert!(extra.contains(&"-C".to_string()));
    assert!(extra.contains(&"builddir".to_string()));
}

#[test]
fn test_discover_meson_setup() {
    let resolved = analyzer::discover::rewrite_command("meson setup builddir");
    let (ts, sub, extra) = resolved.expect("meson setup should be classified");
    assert_eq!(ts, TechStack::Meson);
    assert_eq!(sub, "setup");
    assert!(extra.contains(&"builddir".to_string()));
}

#[test]
fn test_discover_ninja() {
    let resolved = analyzer::discover::rewrite_command("ninja -C build");
    let (ts, sub, extra) = resolved.expect("ninja should be classified");
    assert_eq!(ts, TechStack::Ninja);
    assert_eq!(sub, "-C build");
    assert!(extra.is_empty());
}

// ─────────────────────────────────────────────────────────────────────────
// Real end-to-end execution (skipped when the toolchain is absent)
// ─────────────────────────────────────────────────────────────────────────

fn meson_project_path() -> std::path::PathBuf {
    fixtures_dir().join("meson-project")
}

#[test]
fn test_meson_real_compile_e2e() {
    if !is_command_available("meson") || !is_command_available("ninja") {
        println!("Skipping test: meson/ninja not available");
        return;
    }

    let project = meson_project_path();
    if !project.join("meson.build").exists() {
        println!("Skipping test: meson fixture project not found");
        return;
    }

    let build_dir_name = "build_e2e_meson";
    let build_dir = project.join(build_dir_name);
    if build_dir.exists() {
        fs::remove_dir_all(&build_dir).ok();
    }

    // Configure (best effort).
    let _ = run_command("meson", &["setup", build_dir_name], &project);

    // Build: expected to fail because the fixture has an intentional error.
    let output = match run_command("meson", &["compile", "-C", build_dir_name], &project) {
        Ok(o) => o,
        Err(e) => e,
    };
    let clean = strip_ansi(&output);
    save_raw_output("meson_build_error_e2e", &clean);

    let parser = MesonParser::new();
    let issues = OutputParser::parse(&parser, &clean).data_or_default_owned();
    let has_undefined = issues
        .iter()
        .any(|i| i.message.contains("undefined_var"));
    assert!(
        has_undefined,
        "expected an 'undefined_var' compiler error from real meson build, got {} issues:\n{}",
        issues.len(),
        clean
    );

    fs::remove_dir_all(&build_dir).ok();
}

#[test]
fn test_ninja_real_build_e2e() {
    if !is_command_available("meson") || !is_command_available("ninja") {
        println!("Skipping test: meson/ninja not available");
        return;
    }

    let project = meson_project_path();
    if !project.join("meson.build").exists() {
        println!("Skipping test: meson fixture project not found");
        return;
    }

    let build_dir_name = "build_e2e_ninja";
    let build_dir = project.join(build_dir_name);
    if build_dir.exists() {
        fs::remove_dir_all(&build_dir).ok();
    }

    // Generate build.ninja via meson, then drive ninja directly.
    if run_command("meson", &["setup", build_dir_name], &project).is_err() {
        println!("Skipping test: meson setup failed");
        return;
    }

    let output = match run_command("ninja", &["-C", build_dir_name], &project) {
        Ok(o) => o,
        Err(e) => e,
    };
    let clean = strip_ansi(&output);
    save_raw_output("ninja_build_error_e2e", &clean);

    let parser = NinjaParser::new();
    let issues = OutputParser::parse(&parser, &clean).data_or_default_owned();
    let has_undefined = issues
        .iter()
        .any(|i| i.message.contains("undefined_var"));
    assert!(
        has_undefined,
        "expected an 'undefined_var' compiler error from real ninja build, got {} issues:\n{}",
        issues.len(),
        clean
    );

    fs::remove_dir_all(&build_dir).ok();
}
