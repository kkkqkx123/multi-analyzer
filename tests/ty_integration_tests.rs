//! Ty Integration Tests
//! Verify that the ty plugin parses real `ty check` output end-to-end.

use std::path::PathBuf;
use std::process::Command;

use analyzer::core::{BuildAnalyzer, IssueLevel, OutputParser, TechStack};
use analyzer::plugins::python::ty::parser::TyParser;
use analyzer::plugins::python::TyAnalyzer;

fn is_command_available(cmd: &str) -> bool {
    Command::new(cmd)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn ty_project_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test-projects/ty-python")
}

fn run_ty(args: &[&str]) -> String {
    let output = Command::new("ty")
        .args(args)
        .current_dir(ty_project_path())
        .output()
        .expect("failed to execute ty");
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn test_ty_tech_stack_and_aliases() {
    assert_eq!("ty".parse::<TechStack>().unwrap(), TechStack::Ty);
    assert_eq!(
        "python-type-check".parse::<TechStack>().unwrap(),
        TechStack::Ty
    );
    assert_eq!("TY".parse::<TechStack>().unwrap(), TechStack::Ty);
    assert_eq!(TechStack::Ty.as_str(), "ty");
}

#[test]
fn test_ty_analyzer_is_registered() {
    let analyzer = TyAnalyzer::new();
    assert_eq!(analyzer.tech_stack(), TechStack::Ty);
    assert_eq!(analyzer.name(), "ty");
    assert!(analyzer.supported_commands().contains(&"ty"));
    assert!(analyzer.parser().parse("").data_or_default_owned().is_empty());
}

#[test]
fn test_ty_parse_real_concise_output() {
    if !is_command_available("ty") {
        println!("Skipping test: ty is not installed");
        return;
    }

    let output = run_ty(&["check", "--color", "never", "--output-format", "concise", "."]);
    let issues = TyParser::new().parse(&output).data_or_default_owned();

    assert_eq!(issues.len(), 4, "expected 4 diagnostics from the sample project");
    assert!(issues.iter().all(|i| i.level == IssueLevel::Error));

    let codes: Vec<&str> = issues
        .iter()
        .filter_map(|i| i.code.as_deref())
        .collect();
    assert!(codes.contains(&"invalid-assignment"));
    assert!(codes.contains(&"unresolved-reference"));
    assert!(codes.contains(&"invalid-argument-type"));

    assert!(issues.iter().any(|i| i.location.file_path == "main.py"));
    assert!(issues.iter().any(|i| i.location.file_path == "utils.py"));
    assert!(issues.iter().all(|i| i.location.line_number.is_some()));
    assert!(issues.iter().all(|i| i.location.column_number.is_some()));
}

#[test]
fn test_ty_parse_real_warning_output() {
    if !is_command_available("ty") {
        println!("Skipping test: ty is not installed");
        return;
    }

    let output = run_ty(&[
        "check",
        "--color",
        "never",
        "--output-format",
        "concise",
        "--warn",
        "invalid-assignment",
        ".",
    ]);
    let issues = TyParser::new().parse(&output).data_or_default_owned();

    assert_eq!(issues.len(), 4);
    let warnings = issues
        .iter()
        .filter(|i| i.level == IssueLevel::Warning)
        .count();
    let errors = issues
        .iter()
        .filter(|i| i.level == IssueLevel::Error)
        .count();
    assert_eq!(warnings, 2, "--warn should downgrade invalid-assignment");
    assert_eq!(errors, 2);
}

#[test]
fn test_ty_parse_real_full_output() {
    if !is_command_available("ty") {
        println!("Skipping test: ty is not installed");
        return;
    }

    let output = run_ty(&["check", "--color", "never", "--output-format", "full", "."]);
    let issues = TyParser::new().parse(&output).data_or_default_owned();

    assert!(
        issues.len() >= 4,
        "full format should yield at least the 4 primary diagnostics"
    );
    assert!(
        issues
            .iter()
            .any(|i| i.level == IssueLevel::Error && i.code.as_deref() == Some("invalid-assignment"))
    );
}
