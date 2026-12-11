//! Kotlin Integration / E2E Tests
//!
//! Covers three layers:
//! 1. Command discovery (`rewrite` / `classify`).
//! 2. `KotlinParser` against real `kotlinc` output (both error and clean runs).
//! 3. Full CLI pipeline via the compiled `analyzer` binary.
//!
//! The compiler-driven tests are skipped (not failed) when `kotlinc` is not on
//! PATH, so the suite stays green on machines without the JVM toolchain.

use std::path::PathBuf;
use std::process::Command;

mod common;
use common::{
    fixtures_dir, generate_report, is_command_available, run_command, save_raw_output,
};

use analyzer::core::{BuildAnalyzer, IssueLevel, OutputParser, TechStack};
use analyzer::discover::{classify_command, rewrite_command, Classification};
use analyzer::plugins::kotlin::parser::KotlinParser;
use analyzer::plugins::kotlin::KotlinAnalyzer;

// ---------------------------------------------------------------------------
// Command discovery
// ---------------------------------------------------------------------------

#[test]
fn test_rewrite_kotlinc() {
    let (stack, subcommand, extra) =
        rewrite_command("kotlinc src/Main.kt -d out").expect("kotlinc should match");
    assert_eq!(stack, TechStack::Kotlin);
    assert_eq!(subcommand, "src/Main.kt -d out");
    assert!(extra.is_empty());
}

#[test]
fn test_rewrite_kotlin_runner() {
    let (stack, subcommand, _) =
        rewrite_command("kotlin src/App.kt").expect("kotlin should match");
    assert_eq!(stack, TechStack::Kotlin);
    assert_eq!(subcommand, "src/App.kt");
}

#[test]
fn test_classify_kotlinc() {
    let result = classify_command("kotlinc src/Main.kt");
    assert!(matches!(
        result,
        Classification::Matched {
            tech_stack: TechStack::Kotlin,
            ..
        }
    ));
}

#[test]
fn test_existing_gradle_and_maven_rules_unchanged() {
    assert_eq!(
        rewrite_command("gradle test").unwrap().0,
        TechStack::Gradle
    );
    assert_eq!(
        rewrite_command("mvn compile").unwrap().0,
        TechStack::Maven
    );
}

// ---------------------------------------------------------------------------
// Parser against a captured real kotlinc sample
// ---------------------------------------------------------------------------

#[test]
fn test_parse_real_kotlinc_sample() {
    let output = "\
src/main/kotlin/com/example/Broken.kt:4:21: error: initializer type mismatch: expected 'kotlin.Int', actual 'kotlin.String'.
    val text: Int = \"this is not an int\"
                    ^^^^^^^^^^^^^^^^^^^^
src/main/kotlin/com/example/Broken.kt:5:19: error: unresolved reference 'undefinedFunction'.
    return text + undefinedFunction()
                  ^^^^^^^^^^^^^^^^^
";
    let issues = KotlinParser::new().parse(output).data_or_default_owned();
    assert_eq!(issues.len(), 2, "context/caret lines must not create issues");
    assert_eq!(issues[0].level, IssueLevel::Error);
    assert_eq!(issues[0].location.line_number, Some(4));
    assert_eq!(issues[0].location.column_number, Some(21));
    assert!(issues[1].message.contains("unresolved reference"));
}

// ---------------------------------------------------------------------------
// Analyzer registration
// ---------------------------------------------------------------------------

#[test]
fn test_kotlin_analyzer_registered() {
    let analyzer = KotlinAnalyzer::new();
    assert_eq!(analyzer.tech_stack(), TechStack::Kotlin);
    assert_eq!(analyzer.name(), "kotlin");
    assert!(analyzer.supported_commands().contains(&"kotlinc"));
}

// ---------------------------------------------------------------------------
// E2E: real kotlinc compilation of the broken fixture
// ---------------------------------------------------------------------------

fn kotlin_project() -> PathBuf {
    fixtures_dir().join("kotlin-project")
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
fn test_e2e_kotlinc_broken() {
    if !is_command_available("kotlinc") {
        println!("Skipping e2e: kotlinc not available in PATH");
        return;
    }

    let project = kotlin_project();
    let out = unique_out_dir("kt_broken");
    let output = run_command(
        "kotlinc",
        &[
            "src/main/kotlin/com/example/Broken.kt",
            "-d",
            out.to_str().unwrap(),
        ],
        &project,
    )
    .expect("kotlinc should execute");

    save_raw_output("kotlin_compile", &output);

    let issues = KotlinParser::new().parse(&output).data_or_default_owned();
    assert!(
        issues.len() >= 2,
        "expected >= 2 kotlinc errors, got {}: \n{}",
        issues.len(),
        output
    );
    assert!(issues.iter().any(|i| {
        i.level == IssueLevel::Error
            && i.location.file_path.ends_with("Broken.kt")
            && i.message.contains("initializer type mismatch")
    }));
    assert!(issues
        .iter()
        .any(|i| i.message.contains("unresolved reference")));
    assert!(issues
        .iter()
        .all(|i| i.location.file_path.ends_with(".kt")));

    generate_report(
        "kotlin_compile",
        "Kotlin Compile",
        "kotlinc Broken.kt",
        &issues,
        Some("raw_output/kotlin_compile.txt"),
    );
}

#[test]
fn test_e2e_kotlinc_clean() {
    if !is_command_available("kotlinc") {
        println!("Skipping e2e: kotlinc not available in PATH");
        return;
    }

    let project = kotlin_project();
    let out = unique_out_dir("kt_clean");
    let output = run_command(
        "kotlinc",
        &[
            "src/main/kotlin/com/example/Main.kt",
            "-d",
            out.to_str().unwrap(),
        ],
        &project,
    )
    .expect("kotlinc should execute");

    let issues = KotlinParser::new().parse(&output).data_or_default_owned();
    assert!(
        issues.is_empty(),
        "clean Kotlin file must produce no issues, got: {:?}",
        issues
    );
}

// ---------------------------------------------------------------------------
// E2E: full CLI pipeline (analyzer binary -> parser -> reporter) on real output
// ---------------------------------------------------------------------------

#[test]
fn test_cli_kotlin_log_pipeline() {
    if !is_command_available("kotlinc") {
        println!("Skipping CLI e2e: kotlinc not available in PATH");
        return;
    }

    let project = kotlin_project();
    let out = unique_out_dir("kt_cli");
    let output = run_command(
        "kotlinc",
        &[
            "src/main/kotlin/com/example/Broken.kt",
            "-d",
            out.to_str().unwrap(),
        ],
        &project,
    )
    .expect("kotlinc should execute");
    let raw_path = save_raw_output("kotlin_compile", &output);

    let bin = env!("CARGO_BIN_EXE_analyzer");
    let cli = Command::new(bin)
        .args([
            "run",
            "--stack",
            "kotlin",
            "src/main/kotlin/com/example/Broken.kt",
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
        stdout.contains("Broken.kt"),
        "CLI JSON report should reference Broken.kt, got: {}",
        stdout
    );
    assert!(
        stdout.contains("initializer type mismatch") || stdout.contains("unresolved reference"),
        "CLI JSON report should contain parsed diagnostics, got: {}",
        stdout
    );
}
