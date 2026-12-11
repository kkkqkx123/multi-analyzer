//! Scala Integration / E2E Tests
//!
//! Covers:
//! 1. Command discovery (`rewrite` / `classify`) for scalac / sbt / scala-cli.
//! 2. `ScalaParser` against real `scalac` output (error + clean runs).
//! 3. Full CLI pipeline via the compiled `analyzer` binary.
//!
//! Compiler-driven tests are skipped (not failed) when `scalac` is unavailable.

use std::path::PathBuf;
use std::process::Command;

mod common;
use common::{
    fixtures_dir, generate_report, is_command_available, run_command, save_raw_output,
};

use analyzer::core::{BuildAnalyzer, IssueLevel, OutputParser, TechStack};
use analyzer::discover::{classify_command, rewrite_command, Classification};
use analyzer::plugins::scala::parser::ScalaParser;
use analyzer::plugins::scala::ScalaAnalyzer;

// ---------------------------------------------------------------------------
// Command discovery
// ---------------------------------------------------------------------------

#[test]
fn test_rewrite_scalac() {
    let (stack, subcommand, extra) =
        rewrite_command("scalac src/App.scala -d out").expect("scalac should match");
    assert_eq!(stack, TechStack::Scala);
    assert_eq!(subcommand, "src/App.scala -d out");
    assert!(extra.is_empty());
}

#[test]
fn test_rewrite_sbt() {
    let (stack, subcommand, _) = rewrite_command("sbt compile").expect("sbt should match");
    assert_eq!(stack, TechStack::Scala);
    assert_eq!(subcommand, "compile");
}

#[test]
fn test_rewrite_scala_cli() {
    let (stack, subcommand, _) =
        rewrite_command("scala-cli compile .").expect("scala-cli should match");
    assert_eq!(stack, TechStack::Scala);
    assert_eq!(subcommand, "scala-cli compile .");
}

#[test]
fn test_classify_sbt() {
    let result = classify_command("sbt test");
    assert!(matches!(
        result,
        Classification::Matched {
            tech_stack: TechStack::Scala,
            ..
        }
    ));
}

// ---------------------------------------------------------------------------
// Parser against a captured real scalac sample
// ---------------------------------------------------------------------------

#[test]
fn test_parse_real_scalac_sample() {
    let output = "\
src/main/scala/com/example/Broken.scala:5: error: type mismatch;
 found   : String(\"not an int\")
 required: Int
    val text: Int = \"not an int\"
                    ^
src/main/scala/com/example/Broken.scala:6: error: not found: value undefinedFunction
    text + undefinedFunction()
           ^
2 errors
";
    let issues = ScalaParser::new().parse(output).data_or_default_owned();
    assert_eq!(issues.len(), 2, "'2 errors' summary must not be an issue");
    assert_eq!(issues[0].level, IssueLevel::Error);
    assert_eq!(issues[0].location.line_number, Some(5));
    assert!(issues[0].message.contains("type mismatch"));
    assert!(issues[0].message.contains("required"));
    assert_eq!(issues[1].location.line_number, Some(6));
    assert!(issues[1].message.contains("not found"));
}

// ---------------------------------------------------------------------------
// Analyzer registration
// ---------------------------------------------------------------------------

#[test]
fn test_scala_analyzer_registered() {
    let analyzer = ScalaAnalyzer::new();
    assert_eq!(analyzer.tech_stack(), TechStack::Scala);
    assert_eq!(analyzer.name(), "scala");
    assert!(analyzer.supported_commands().contains(&"scalac"));
}

// ---------------------------------------------------------------------------
// E2E: real scalac compilation of the broken fixture
// ---------------------------------------------------------------------------

fn scala_project() -> PathBuf {
    fixtures_dir().join("scala-project")
}

fn unique_out_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "analyzer_{}_{}_{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[test]
fn test_e2e_scalac_broken() {
    if !is_command_available("scalac") {
        println!("Skipping e2e: scalac not available in PATH");
        return;
    }

    let project = scala_project();
    // scalac requires the output directory to exist.
    let out = unique_out_dir("sc_broken");
    let output = run_command(
        "scalac",
        &[
            "-d",
            out.to_str().unwrap(),
            "src/main/scala/com/example/Broken.scala",
        ],
        &project,
    )
    .expect("scalac should execute");

    save_raw_output("scala_compile", &output);

    let issues = ScalaParser::new().parse(&output).data_or_default_owned();
    assert!(
        issues.len() >= 2,
        "expected >= 2 scalac errors, got {}: \n{}",
        issues.len(),
        output
    );
    assert!(issues.iter().any(|i| {
        i.level == IssueLevel::Error
            && i.location.file_path.ends_with("Broken.scala")
            && i.message.contains("type mismatch")
    }));
    assert!(issues.iter().any(|i| i.message.contains("not found")));
    assert!(issues
        .iter()
        .all(|i| i.location.file_path.ends_with(".scala")));

    generate_report(
        "scala_compile",
        "Scala Compile",
        "scalac Broken.scala",
        &issues,
        Some("raw_output/scala_compile.txt"),
    );
}

#[test]
fn test_e2e_scalac_clean() {
    if !is_command_available("scalac") {
        println!("Skipping e2e: scalac not available in PATH");
        return;
    }

    let project = scala_project();
    let out = unique_out_dir("sc_clean");
    let output = run_command(
        "scalac",
        &[
            "-d",
            out.to_str().unwrap(),
            "src/main/scala/com/example/App.scala",
        ],
        &project,
    )
    .expect("scalac should execute");

    let issues = ScalaParser::new().parse(&output).data_or_default_owned();
    assert!(
        issues.is_empty(),
        "clean Scala file must produce no issues, got: {:?}",
        issues
    );
}

// ---------------------------------------------------------------------------
// E2E: full CLI pipeline (analyzer binary -> parser -> reporter) on real output
// ---------------------------------------------------------------------------

#[test]
fn test_cli_scala_log_pipeline() {
    if !is_command_available("scalac") {
        println!("Skipping CLI e2e: scalac not available in PATH");
        return;
    }

    let project = scala_project();
    let out = unique_out_dir("sc_cli");
    let output = run_command(
        "scalac",
        &[
            "-d",
            out.to_str().unwrap(),
            "src/main/scala/com/example/Broken.scala",
        ],
        &project,
    )
    .expect("scalac should execute");
    let raw_path = save_raw_output("scala_compile", &output);

    let bin = env!("CARGO_BIN_EXE_analyzer");
    let cli = Command::new(bin)
        .args([
            "run",
            "--stack",
            "scala",
            "src/main/scala/com/example/Broken.scala",
            "--log-file",
            raw_path.to_str().unwrap(),
            "--format",
            "json",
            "--stdout",
            "--no-short-circuit",
        ])
        .current_dir(&project)
        .output()
        .expect("analyzer binary should run");

    let stdout = String::from_utf8_lossy(&cli.stdout);
    assert!(
        stdout.contains("Broken.scala"),
        "CLI JSON report should reference Broken.scala, got: {}",
        stdout
    );
    assert!(
        stdout.contains("type mismatch") || stdout.contains("not found"),
        "CLI JSON report should contain parsed diagnostics, got: {}",
        stdout
    );
}
