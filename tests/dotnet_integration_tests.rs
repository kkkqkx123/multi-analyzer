//! Dotnet Restore Integration Tests
//! Verify dotnet restore command discovery and NuGet diagnostic parsing end-to-end.

use analyzer::core::{BuildAnalyzer, IssueLevel, OutputParser, TechStack, TestOutputParser};
use analyzer::discover::{classify_command, rewrite_command, Classification};
use analyzer::plugins::dotnet::parser::DotnetParser;
use analyzer::plugins::dotnet::DotnetAnalyzer;

// ---------------------------------------------------------------------------
// Command discovery (rewrite / classify)
// ---------------------------------------------------------------------------

#[test]
fn test_rewrite_dotnet_restore() {
    let result = rewrite_command("dotnet restore").expect("restore should match a rule");
    let (stack, subcommand, extra) = result;
    assert_eq!(stack, TechStack::Dotnet);
    assert_eq!(subcommand, "restore");
    assert!(extra.is_empty());
}

#[test]
fn test_rewrite_dotnet_restore_with_force() {
    let result = rewrite_command("dotnet restore --force").expect("restore should match a rule");
    let (stack, subcommand, extra) = result;
    assert_eq!(stack, TechStack::Dotnet);
    assert_eq!(subcommand, "restore");
    assert_eq!(extra, vec!["--force"]);
}

#[test]
fn test_classify_dotnet_restore() {
    let result = classify_command("dotnet restore");
    assert!(matches!(
        result,
        Classification::Matched {
            tech_stack: TechStack::Dotnet,
            ..
        }
    ));
    if let Classification::Matched { subcommand, .. } = result {
        assert_eq!(subcommand, "restore");
    }
}

#[test]
fn test_rewrite_dotnet_existing_subcommands_unchanged() {
    for sub in ["build", "test", "format"] {
        let cmd = format!("dotnet {}", sub);
        let (stack, subcommand, _) = rewrite_command(&cmd).unwrap_or_else(|| {
            panic!("{} should still match a rule", cmd);
        });
        assert_eq!(stack, TechStack::Dotnet);
        assert_eq!(subcommand, sub);
    }
}

// ---------------------------------------------------------------------------
// NuGet diagnostic parsing
// ---------------------------------------------------------------------------

#[test]
fn test_parse_restore_nu1101() {
    let output = "\
Determining packages to restore from \"/app/App.csproj\"...
/app/App.csproj : error NU1101: Unable to find package Foo. No packages exist with this id in source(s): nuget.org
Failed to restore /app/App.csproj (in 1.2 sec).
";
    let issues = DotnetParser::new().parse(output).data_or_default_owned();
    assert_eq!(issues.len(), 1, "expected exactly one NU1101 diagnostic");
    let issue = &issues[0];
    assert_eq!(issue.code.as_deref(), Some("NU1101"));
    assert_eq!(issue.level, IssueLevel::Error);
    assert_eq!(issue.location.file_path, "/app/App.csproj");
    assert!(issue.message.contains("Unable to find package Foo"));
}

#[test]
fn test_parse_restore_multiple_diagnostics() {
    let output = "\
/app/App.csproj : error NU1101: Unable to find package Foo.
/app/App.csproj : warning NU1603: Bar 1.0.0 depends on Baz >= 2.0.0 but Baz 1.0.0 was resolved.
/app/App.csproj(12,7): error NU1301: Unable to load the service index.
";
    let issues = DotnetParser::new().parse(output).data_or_default_owned();
    assert_eq!(issues.len(), 3);
    assert_eq!(issues.iter().filter(|i| i.level == IssueLevel::Error).count(), 2);
    assert_eq!(
        issues.iter().filter(|i| i.level == IssueLevel::Warning).count(),
        1
    );
    let with_location = issues
        .iter()
        .find(|i| i.code.as_deref() == Some("NU1301"))
        .expect("NU1301 should be present");
    assert_eq!(with_location.location.line_number, Some(12));
    assert_eq!(with_location.location.column_number, Some(7));
}

#[test]
fn test_restore_does_not_break_msbuild_errors() {
    let output = "\
src/Program.cs(10,5): error CS1001: Identifier expected [MyApp.csproj]
";
    let issues = DotnetParser::new().parse(output).data_or_default_owned();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].code.as_deref(), Some("CS1001"));
    assert_eq!(issues[0].level, IssueLevel::Error);
}

#[test]
fn test_dotnet_analyzer_restore_registration() {
    let analyzer = DotnetAnalyzer::new();
    assert_eq!(analyzer.tech_stack(), TechStack::Dotnet);
    assert_eq!(analyzer.name(), "dotnet");
    assert!(analyzer.supported_commands().contains(&"dotnet"));
}

// ---------------------------------------------------------------------------
// Real .NET 10 output fixtures (captured from dotnet 10.0.404 on linux-arm64)
// ---------------------------------------------------------------------------

const REAL_BUILD_ERROR: &str = include_str!("data/raw_output/dotnet_build_error.txt");
const REAL_BUILD_WARNINGS: &str = include_str!("data/raw_output/dotnet_build_warnings.txt");
const REAL_TEST_DEFAULT: &str = include_str!("data/raw_output/dotnet_test_default.txt");
const REAL_TEST_DETAILED: &str = include_str!("data/raw_output/dotnet_test_detailed.txt");
const REAL_FORMAT: &str = include_str!("data/raw_output/dotnet_format_whitespace.txt");

#[test]
fn test_real_build_warnings_are_deduplicated() {
    let issues = DotnetParser::new()
        .parse(REAL_BUILD_WARNINGS)
        .data_or_default_owned();

    assert_eq!(
        issues.len(),
        2,
        "MSBuild repeats every warning in the build summary; dedup must collapse it"
    );
    assert!(issues.iter().all(|i| i.level == IssueLevel::Warning));
}

#[test]
fn test_real_build_error_is_deduplicated() {
    let issues = DotnetParser::new()
        .parse(REAL_BUILD_ERROR)
        .data_or_default_owned();

    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].code.as_deref(), Some("CS1002"));
    assert_eq!(issues[0].level, IssueLevel::Error);
}

#[test]
fn test_real_format_whitespace_output() {
    let issues = DotnetParser::new()
        .parse(REAL_FORMAT)
        .data_or_default_owned();

    assert_eq!(issues.len(), 4);
    assert!(issues
        .iter()
        .all(|i| i.code.as_deref() == Some("WHITESPACE")));
    assert!(issues.iter().all(|i| i.level == IssueLevel::Error));
}

#[test]
fn test_real_test_default_output() {
    let parsed = DotnetParser::new().parse_test_output(REAL_TEST_DEFAULT);
    let summary = parsed.test_summary.expect("default summary must parse");

    assert_eq!(
        (
            summary.total,
            summary.passed,
            summary.failed,
            summary.ignored
        ),
        (3, 1, 1, 1)
    );
    assert_eq!(parsed.failed_tests.len(), 1);
    assert_eq!(
        parsed.failed_tests[0].name,
        "DemoApp.Tests.UnitTest1.Fails"
    );
    assert!(parsed.compile_issues.is_empty());
}

#[test]
fn test_real_test_detailed_output() {
    let parsed = DotnetParser::new().parse_test_output(REAL_TEST_DETAILED);
    let summary = parsed
        .test_summary
        .expect("detailed multi-line summary must parse");

    assert_eq!(
        (
            summary.total,
            summary.passed,
            summary.failed,
            summary.ignored
        ),
        (3, 1, 1, 1)
    );
    assert_eq!(parsed.passed_tests.len(), 1);
    assert_eq!(
        parsed.passed_tests[0].name,
        "DemoApp.Tests.UnitTest1.Passes"
    );
    assert!(
        parsed.compile_issues.is_empty(),
        "xUnit stack lines must not become FORMAT issues"
    );
}
