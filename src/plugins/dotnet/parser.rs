//! .NET Output Parser
//! Parsing the output of dotnet build and dotnet test

use crate::core::{
    BaseParser, Issue, IssueLevel, Location, OutputParser, ParseResult, ParsedTestOutput, TestCase,
    TestOutputParser, TestStatus, TestSummary,
};

pub struct DotnetParser {
    base: BaseParser,
}

impl DotnetParser {
    pub fn new() -> Self {
        Self {
            base: BaseParser::new(),
        }
    }

    /// Whether a captured path looks like a real source file instead of a
    /// wrapped test-runner log prefix such as
    /// `[xUnit.net 00:00:00.22]         /path/File.cs`.
    fn is_source_path(path: &str) -> bool {
        let path = path.trim();
        !path.is_empty()
            && !path.starts_with('[')
            && !path.contains("[xUnit.net")
            && !path.starts_with("at ")
            && (path.contains('/') || path.contains('\\') || path.contains('.'))
    }

    /// Strip the trailing duration suffix emitted by `dotnet test` detail
    /// lines, e.g. `Tests.Foo [12 ms]` -> `Tests.Foo`.
    fn strip_duration_suffix(name: &str) -> String {
        let name = name.trim();
        if let Some(open) = name.rfind(" [") {
            if let Some(inner) = name[open + 2..].strip_suffix(']') {
                let parts: Vec<&str> = inner.split_whitespace().collect();
                if parts.len() == 2
                    && matches!(parts[1], "ms" | "s" | "m" | "h")
                    && !parts[0].is_empty()
                    && parts[0]
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '.')
                {
                    return name[..open].trim_end().to_string();
                }
            }
        }
        name.to_string()
    }

    /// Remove duplicate diagnostics.
    ///
    /// MSBuild prints every compiler warning/error twice (once when it is
    /// emitted and again in the final build summary). Both copies carry the
    /// same level, code, location and message, so a stable tuple key collapses
    /// them without dropping genuinely distinct issues.
    fn dedup_issues(issues: Vec<Issue>) -> Vec<Issue> {
        let mut seen = std::collections::HashSet::new();
        issues
            .into_iter()
            .filter(|issue| {
                seen.insert((
                    issue.level.clone(),
                    issue.code.clone(),
                    issue.location.file_path.clone(),
                    issue.location.line_number,
                    issue.location.column_number,
                    issue.message.clone(),
                ))
            })
            .collect()
    }

    /// Parse MSBuild error format:
    ///   {file}({line},{col}): error|warning {code}: {message} [{project}]
    ///   {file}({line},{col},{end_line},{end_col}): error|warning {code}: {message} [{project}]
    fn parse_msbuild_error(&self, line: &str) -> Option<Issue> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }

        // Pattern: file(line,col): error|warning CODE: message [project]
        // Or:      file(line,col,end_line,end_col): error|warning CODE: message [project]
        let re = regex::Regex::new(
            r"^(.+?)\((\d+),\s*(\d+)(?:,\s*\d+,\s*\d+)?\)\s*:\s*(error|warning)\s+(\S+)\s*:\s*(.+?)(?:\s+\[.+?\])?$"
        ).ok()?;

        let caps = re.captures(trimmed)?;

        let file_path = caps.get(1)?.as_str();
        let line_num: u32 = caps.get(2)?.as_str().parse().ok()?;
        let col_num: u32 = caps.get(3)?.as_str().parse().ok()?;
        let level_str = caps.get(4)?.as_str();
        let code = caps.get(5)?.as_str().to_string();
        let message = caps.get(6)?.as_str().to_string();

        let level = self.base.detect_level(level_str)?;

        let location = Location::new(file_path.to_string())
            .with_line(line_num)
            .with_column(col_num);

        let issue = Issue::new(level, message, location).with_code(code);

        Some(issue)
    }

    /// Parse MSBuild error format that may not have column numbers:
    ///   {file}({line}): error|warning {code}: {message} [{project}]
    fn parse_msbuild_error_no_col(&self, line: &str) -> Option<Issue> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }

        let re = regex::Regex::new(
            r"^(.+?)\((\d+)\)\s*:\s*(error|warning)\s+(\S+)\s*:\s*(.+?)(?:\s+\[.+?\])?$",
        )
        .ok()?;

        let caps = re.captures(trimmed)?;

        let file_path = caps.get(1)?.as_str();
        let line_num: u32 = caps.get(2)?.as_str().parse().ok()?;
        let level_str = caps.get(3)?.as_str();
        let code = caps.get(4)?.as_str().to_string();
        let message = caps.get(5)?.as_str().to_string();

        let level = self.base.detect_level(level_str)?;

        let location = Location::new(file_path.to_string()).with_line(line_num);

        let issue = Issue::new(level, message, location).with_code(code);

        Some(issue)
    }

    /// Parse dotnet format output: style/whitespace formatting issues.
    ///
    /// Format variants:
    ///   {file}({line},{col}): Fix {description}
    ///   {file}({line},{col}): {description}
    ///
    /// These are always treated as Warning-level issues.
    fn parse_format_issue(&self, line: &str) -> Option<Issue> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }

        let re = regex::Regex::new(
            r"^(.+?)\((\d+),\s*(\d+)\)\s*:\s*(?:Fix\s+)?(.+)$"
        ).ok()?;

        let caps = re.captures(trimmed)?;

        let message = caps.get(4)?.as_str();
        // Bail out early on MSBuild lines whose severity token (error|warning)
        // would be mistakenly captured as part of the message.
        let first_word = message.split_whitespace().next().unwrap_or("");
        if matches!(first_word.to_lowercase().as_str(), "error" | "warning") {
            return None;
        }

        let file_path = caps.get(1)?.as_str();
        if !Self::is_source_path(file_path) {
            return None;
        }
        let line_num: u32 = caps.get(2)?.as_str().parse().ok()?;
        let col_num: u32 = caps.get(3)?.as_str().parse().ok()?;

        let location = Location::new(file_path.to_string())
            .with_line(line_num)
            .with_column(col_num);

        let issue = Issue::new(IssueLevel::Warning, message.to_string(), location)
            .with_code("FORMAT".to_string());

        Some(issue)
    }

    /// Parse dotnet format --verify-no-changes output: analyzer diagnostics.
    ///
    /// Format:
    ///   {file}({line},{col}): {analyzer_id}: {message}
    ///
    /// Example:
    ///   src/Program.cs(10,5): CA1822: Mark members as static
    fn parse_format_analyzer(&self, line: &str) -> Option<Issue> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }

        let re = regex::Regex::new(
            r"^(.+?)\((\d+),\s*(\d+)\)\s*:\s*(\S+)\s*:\s*(.+)$"
        ).ok()?;

        let caps = re.captures(trimmed)?;

        let kind = caps.get(4)?.as_str();
        // Bail out early on MSBuild lines whose severity token (error|warning)
        // would be mistakenly captured as the code group.
        if matches!(kind.to_lowercase().as_str(), "error" | "warning") {
            return None;
        }

        let file_path = caps.get(1)?.as_str();
        if !Self::is_source_path(file_path) {
            return None;
        }
        let line_num: u32 = caps.get(2)?.as_str().parse().ok()?;
        let col_num: u32 = caps.get(3)?.as_str().parse().ok()?;
        let code = kind.to_string();
        let message = caps.get(5)?.as_str().to_string();

        let location = Location::new(file_path.to_string())
            .with_line(line_num)
            .with_column(col_num);

        let issue = Issue::new(IssueLevel::Warning, message, location)
            .with_code(code);

        Some(issue)
    }

    /// Parse a NuGet restore diagnostic emitted by `dotnet restore`.
    ///
    /// Format:
    ///   {file}({line},{col}): error|warning NU{4 digits}: {message}
    ///   {file} : error|warning NU{4 digits}: {message}
    ///
    /// NuGet diagnostics carry an `NU\d{4}` code and may omit file/line/column.
    /// Requiring the `NU` code keeps ordinary MSBuild/compiler errors from being
    /// misclassified as restore diagnostics.
    fn parse_nuget_diagnostic(&self, line: &str) -> Option<Issue> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }

        let re = regex::Regex::new(
            r"^(.+?)(?:\((\d+)(?:,(\d+))?\))?\s*:\s*(error|warning)\s+(NU\d{4})\s*:\s*(.+?)\s*$",
        )
        .ok()?;

        let caps = re.captures(trimmed)?;

        let file_path = caps.get(1)?.as_str().trim().to_string();
        let level_str = caps.get(4)?.as_str();
        let code = caps.get(5)?.as_str().to_string();
        let message = caps.get(6)?.as_str().trim().to_string();

        let level = self.base.detect_level(level_str)?;

        let mut location = Location::new(file_path);
        if let Some(line_num) = caps.get(2).and_then(|m| m.as_str().parse::<u32>().ok()) {
            location = location.with_line(line_num);
        }
        if let Some(col_num) = caps.get(3).and_then(|m| m.as_str().parse::<u32>().ok()) {
            location = location.with_column(col_num);
        }

        Some(Issue::new(level, message, location).with_code(code))
    }

    /// Parse a single test result line from dotnet test output.
    ///   Passed  TestNamespace.TestClass.TestMethod
    ///   Failed  TestNamespace.TestClass.TestMethod
    ///   Skipped TestNamespace.TestClass.TestMethod
    fn parse_test_result_line(&self, line: &str) -> Option<TestCase> {
        let trimmed = line.trim();

        let (status_str, name) = if let Some(name) = trimmed.strip_prefix("Passed ") {
            ("Passed", name.trim())
        } else if let Some(name) = trimmed.strip_prefix("Failed ") {
            ("Failed", name.trim())
        } else {
            let name = trimmed.strip_prefix("Skipped ")?;
            ("Skipped", name.trim())
        };

        let status = match status_str {
            "Passed" => TestStatus::Passed,
            "Failed" => TestStatus::Failed,
            "Skipped" => TestStatus::Ignored(None),
            _ => return None,
        };

        Some(TestCase {
            name: Self::strip_duration_suffix(name),
            status,
            location: None,
            failure_details: None,
            execution_time: None,
        })
    }

    /// Parse the final test summary line:
    ///   Passed! - Failed: 0, Passed: 42, Skipped: 3, Total: 45
    fn parse_test_summary_line(&self, line: &str) -> Option<TestSummary> {
        let re = regex::Regex::new(
            r"(?:Passed|Failed)!?\s*-\s*Failed:\s*(\d+),\s*Passed:\s*(\d+),\s*Skipped:\s*(\d+),\s*Total:\s*(\d+)"
        ).ok()?;

        let caps = re.captures(line)?;

        let failed: usize = caps.get(1)?.as_str().parse().ok()?;
        let passed: usize = caps.get(2)?.as_str().parse().ok()?;
        let skipped: usize = caps.get(3)?.as_str().parse().ok()?;
        let total: usize = caps.get(4)?.as_str().parse().ok()?;

        Some(TestSummary {
            total,
            passed,
            failed,
            ignored: skipped,
            measured: 0,
            filtered: 0,
            execution_time: None,
        })
    }

    /// Parse the multi-line summary printed by `dotnet test` with a detailed
    /// console logger:
    ///
    ///   Test Run Failed.
    ///   Total tests: 3
    ///        Passed: 1
    ///        Failed: 1
    ///       Skipped: 1
    ///    Total time: 0.9313 Seconds
    fn parse_detailed_test_summary(&self, lines: &[&str]) -> Option<TestSummary> {
        let mut total: Option<usize> = None;
        let mut passed = 0usize;
        let mut failed = 0usize;
        let mut skipped = 0usize;
        let mut execution_time = None;
        let mut in_summary = false;

        for line in lines {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Total tests:") {
                total = rest
                    .trim()
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse().ok());
                in_summary = true;
                continue;
            }
            if !in_summary {
                continue;
            }

            if let Some(rest) = trimmed.strip_prefix("Passed:") {
                passed = rest
                    .trim()
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            } else if let Some(rest) = trimmed.strip_prefix("Failed:") {
                failed = rest
                    .trim()
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            } else if let Some(rest) = trimmed.strip_prefix("Skipped:") {
                skipped = rest
                    .trim()
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            } else if let Some(rest) = trimmed.strip_prefix("Total time:") {
                let value = rest.trim();
                let value = value.strip_suffix("Seconds").unwrap_or(value).trim();
                execution_time = value
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<f64>().ok());
            }
        }

        total.map(|total| TestSummary {
            total,
            passed,
            failed,
            ignored: skipped,
            measured: 0,
            filtered: 0,
            execution_time,
        })
    }
}

impl Default for DotnetParser {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputParser for DotnetParser {
    fn parse(&self, output: &str) -> ParseResult<Vec<Issue>> {
        let mut issues = Vec::new();

        for line in output.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with("Formatted")
                || trimmed.starts_with("[xUnit.net")
                || trimmed.starts_with("Stack Trace:")
            {
                continue;
            }

            if let Some(issue) = self.parse_format_analyzer(line) {
                issues.push(issue);
                continue;
            }

            if let Some(issue) = self.parse_format_issue(line) {
                issues.push(issue);
                continue;
            }

            // NuGet restore diagnostics use an `NU\d{4}` code and may omit
            // line/column. Try them before the generic MSBuild formats so the
            // `path : error NU1101: msg` shape is captured explicitly.
            if let Some(issue) = self.parse_nuget_diagnostic(line) {
                issues.push(issue);
                continue;
            }

            // Try MSBuild format with column first, then without column
            if let Some(issue) = self.parse_msbuild_error(line) {
                issues.push(issue);
            } else if let Some(issue) = self.parse_msbuild_error_no_col(line) {
                issues.push(issue);
            }
        }

        ParseResult::Full(Self::dedup_issues(issues))
    }
}

impl TestOutputParser for DotnetParser {
    fn parse_test_output(&self, output: &str) -> ParsedTestOutput {
        let mut result = ParsedTestOutput::new();

        // 1. Extract compile issues from build output
        result.compile_issues = OutputParser::parse(self, output).data_or_default_owned();

        // 2. Parse test results
        let lines: Vec<&str> = output.lines().collect();

        for line in &lines {
            // Parse individual test case results
            if let Some(test_case) = self.parse_test_result_line(line) {
                match test_case.status {
                    TestStatus::Passed => result.passed_tests.push(test_case),
                    TestStatus::Failed => result.failed_tests.push(test_case),
                    TestStatus::Ignored(_) => result.ignored_tests.push(test_case),
                }
            }

            // Parse summary line
            if let Some(summary) = self.parse_test_summary_line(line) {
                result.test_summary = Some(summary);
            }
        }

        // Detailed console loggers replace the single-line summary with a
        // multi-line block ("Total tests:" / "Passed:" / ...).
        if result.test_summary.is_none() {
            result.test_summary = self.parse_detailed_test_summary(&lines);
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_msbuild_error_with_col() {
        let parser = DotnetParser::new();
        let line = "src/Program.cs(10,5): error CS1001: Identifier expected [MyApp.csproj]";
        let issue = parser.parse_msbuild_error(line).unwrap();

        assert_eq!(issue.location.file_path, "src/Program.cs");
        assert_eq!(issue.location.line_number, Some(10));
        assert_eq!(issue.location.column_number, Some(5));
        assert_eq!(issue.code, Some("CS1001".to_string()));
        assert_eq!(issue.message, "Identifier expected");
        assert!(matches!(issue.level, IssueLevel::Error));
    }

    #[test]
    fn test_parse_msbuild_warning() {
        let parser = DotnetParser::new();
        let line = "src/Util.cs(25,10): warning CA1050: Declare types in namespaces [MyApp.csproj]";
        let issue = parser.parse_msbuild_error(line).unwrap();

        assert_eq!(issue.location.file_path, "src/Util.cs");
        assert_eq!(issue.location.line_number, Some(25));
        assert_eq!(issue.location.column_number, Some(10));
        assert_eq!(issue.code, Some("CA1050".to_string()));
        assert!(matches!(issue.level, IssueLevel::Warning));
    }

    #[test]
    fn test_parse_msbuild_error_no_col() {
        let parser = DotnetParser::new();
        let line = "src/MyClass.cs(42): error CS0103: The name 'foo' does not exist in the current context [MyApp.csproj]";
        let issue = parser.parse_msbuild_error_no_col(line).unwrap();

        assert_eq!(issue.location.file_path, "src/MyClass.cs");
        assert_eq!(issue.location.line_number, Some(42));
        assert_eq!(issue.location.column_number, None);
        assert_eq!(issue.code, Some("CS0103".to_string()));
        assert!(matches!(issue.level, IssueLevel::Error));
    }

    #[test]
    fn test_parse_msbuild_four_part_location() {
        let parser = DotnetParser::new();
        // MSBuild can emit file(line,col,end_line,end_col) format
        let line =
            "src/Util.cs(25,10,30,15): warning CA1050: Declare types in namespaces [MyApp.csproj]";
        let issue = parser.parse_msbuild_error(line).unwrap();

        assert_eq!(issue.location.file_path, "src/Util.cs");
        assert_eq!(issue.location.line_number, Some(25));
        assert_eq!(issue.location.column_number, Some(10));
    }

    #[test]
    fn test_parse_test_result_passed() {
        let parser = DotnetParser::new();
        let line = "Passed  Tests.UnitTest1.TestMethod1";
        let test_case = parser.parse_test_result_line(line).unwrap();

        assert_eq!(test_case.name, "Tests.UnitTest1.TestMethod1");
        assert!(matches!(test_case.status, TestStatus::Passed));
    }

    #[test]
    fn test_parse_test_result_failed() {
        let parser = DotnetParser::new();
        let line = "Failed  Tests.UnitTest1.TestMethod2";
        let test_case = parser.parse_test_result_line(line).unwrap();

        assert_eq!(test_case.name, "Tests.UnitTest1.TestMethod2");
        assert!(matches!(test_case.status, TestStatus::Failed));
    }

    #[test]
    fn test_parse_test_summary() {
        let parser = DotnetParser::new();
        let line = "Passed! - Failed: 0, Passed: 42, Skipped: 3, Total: 45";
        let summary = parser.parse_test_summary_line(line).unwrap();

        assert_eq!(summary.total, 45);
        assert_eq!(summary.passed, 42);
        assert_eq!(summary.failed, 0);
        assert_eq!(summary.ignored, 3);
    }

    #[test]
    fn test_parse_failed_test_summary() {
        let parser = DotnetParser::new();
        let line = "Failed! - Failed: 2, Passed: 40, Skipped: 3, Total: 45";
        let summary = parser.parse_test_summary_line(line).unwrap();

        assert_eq!(summary.total, 45);
        assert_eq!(summary.passed, 40);
        assert_eq!(summary.failed, 2);
        assert_eq!(summary.ignored, 3);
    }

    #[test]
    fn test_parse_full_output() {
        let parser = DotnetParser::new();
        let output = "\
Build FAILED.
src/Program.cs(10,5): error CS1001: Identifier expected [MyApp.csproj]
src/Util.cs(25,10): warning CA1050: Declare types in namespaces [MyApp.csproj]
    0 Warning(s)
    1 Error(s)
";

        let result = parser.parse(output);
        let issues = result.data().unwrap();
        assert_eq!(issues.len(), 2);

        let error_count = issues
            .iter()
            .filter(|i| matches!(i.level, IssueLevel::Error))
            .count();
        let warning_count = issues
            .iter()
            .filter(|i| matches!(i.level, IssueLevel::Warning))
            .count();
        assert_eq!(error_count, 1);
        assert_eq!(warning_count, 1);
    }

    // ── NuGet restore diagnostics ────────────────────────────────────

    #[test]
    fn test_parse_nuget_error_without_location() {
        let parser = DotnetParser::new();
        let line = "/app/App.csproj : error NU1101: Unable to find package Foo. No packages exist with this id in source(s): nuget.org";
        let issue = parser.parse_nuget_diagnostic(line).unwrap();

        assert_eq!(issue.location.file_path, "/app/App.csproj");
        assert_eq!(issue.location.line_number, None);
        assert_eq!(issue.location.column_number, None);
        assert_eq!(issue.code, Some("NU1101".to_string()));
        assert!(matches!(issue.level, IssueLevel::Error));
        assert!(issue.message.starts_with("Unable to find package Foo"));
        assert!(issue.message.contains("source(s): nuget.org"));
        assert!(!issue.message.ends_with(' '));
    }

    #[test]
    fn test_parse_nuget_warning_without_location() {
        let parser = DotnetParser::new();
        let line = "/app/App.csproj : warning NU1603: Bar 1.0.0 depends on Baz >= 2.0.0 but Baz 1.0.0 was resolved.";
        let issue = parser.parse_nuget_diagnostic(line).unwrap();

        assert_eq!(issue.code, Some("NU1603".to_string()));
        assert!(matches!(issue.level, IssueLevel::Warning));
        assert!(issue.message.contains("Baz 1.0.0 was resolved"));
    }

    #[test]
    fn test_parse_nuget_with_line_and_column() {
        let parser = DotnetParser::new();
        let line = "App.csproj(12,7): error NU1301: Unable to load the service index for source.";
        let issue = parser.parse_nuget_diagnostic(line).unwrap();

        assert_eq!(issue.location.file_path, "App.csproj");
        assert_eq!(issue.location.line_number, Some(12));
        assert_eq!(issue.location.column_number, Some(7));
        assert_eq!(issue.code, Some("NU1301".to_string()));
        assert!(matches!(issue.level, IssueLevel::Error));
    }

    #[test]
    fn test_parse_nuget_with_line_only() {
        let parser = DotnetParser::new();
        let line = "App.csproj(9): warning NU1701: Package restored using a different framework.";
        let issue = parser.parse_nuget_diagnostic(line).unwrap();

        assert_eq!(issue.location.line_number, Some(9));
        assert_eq!(issue.location.column_number, None);
        assert_eq!(issue.code, Some("NU1701".to_string()));
    }

    #[test]
    fn test_parse_nuget_does_not_match_ordinary_msbuild_error() {
        let parser = DotnetParser::new();
        // Ordinary compiler/MSBuild errors carry non-NU codes; the NuGet
        // parser must not claim them so they stay on the MSBuild path.
        let line = "App.csproj : error CS1001: Identifier expected";
        assert!(parser.parse_nuget_diagnostic(line).is_none());
    }

    #[test]
    fn test_parse_full_restore_output() {
        let parser = DotnetParser::new();
        let output = "\
Determining packages to restore from \"/app/App.csproj\"...
/app/App.csproj : error NU1101: Unable to find package Foo. No packages exist with this id in source(s): nuget.org
/app/App.csproj : warning NU1603: Bar 1.0.0 depends on Baz >= 2.0.0 but Baz 1.0.0 was resolved.
Failed to restore /app/App.csproj (in 1.2 sec).
";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().any(|i| i.code.as_deref() == Some("NU1101")
            && matches!(i.level, IssueLevel::Error)));
        assert!(issues.iter().any(|i| i.code.as_deref() == Some("NU1603")
            && matches!(i.level, IssueLevel::Warning)));
    }

    // ── Real .NET 10 output regression fixtures ──────────────────────
    //
    // These fixtures are captured from an actual `dotnet` 10.0.404 run
    // (build / test / format / restore), not hand-written samples. They cover
    // the duplicated MSBuild summary lines, the detailed console-logger
    // summary, per-case duration suffixes and xUnit stack lines.

    const REAL_BUILD_ERROR: &str =
        include_str!("../../../tests/data/raw_output/dotnet_build_error.txt");
    const REAL_BUILD_WARNINGS: &str =
        include_str!("../../../tests/data/raw_output/dotnet_build_warnings.txt");
    const REAL_TEST_DEFAULT: &str =
        include_str!("../../../tests/data/raw_output/dotnet_test_default.txt");
    const REAL_TEST_DETAILED: &str =
        include_str!("../../../tests/data/raw_output/dotnet_test_detailed.txt");
    const REAL_FORMAT: &str =
        include_str!("../../../tests/data/raw_output/dotnet_format_whitespace.txt");
    const REAL_RESTORE: &str =
        include_str!("../../../tests/data/raw_output/dotnet_restore_nu1101.txt");

    #[test]
    fn test_real_build_error_is_deduplicated() {
        let issues = DotnetParser::new()
            .parse(REAL_BUILD_ERROR)
            .data_or_default_owned();

        assert_eq!(
            issues.len(),
            1,
            "MSBuild prints each diagnostic twice; dedup must collapse it"
        );
        assert_eq!(issues[0].code.as_deref(), Some("CS1002"));
        assert!(matches!(issues[0].level, IssueLevel::Error));
        assert_eq!(issues[0].location.line_number, Some(10));
        assert_eq!(issues[0].location.column_number, Some(25));
    }

    #[test]
    fn test_real_build_warnings_are_deduplicated() {
        let issues = DotnetParser::new()
            .parse(REAL_BUILD_WARNINGS)
            .data_or_default_owned();

        assert_eq!(issues.len(), 2, "two unique warnings, each printed twice");
        assert!(issues.iter().all(|i| matches!(i.level, IssueLevel::Warning)));
        assert!(issues.iter().any(|i| i.code.as_deref() == Some("CS0219")));
        assert!(issues.iter().any(|i| i.code.as_deref() == Some("CS8602")));
    }

    #[test]
    fn test_real_format_whitespace_issues() {
        let issues = DotnetParser::new()
            .parse(REAL_FORMAT)
            .data_or_default_owned();

        assert_eq!(issues.len(), 4);
        assert!(issues
            .iter()
            .all(|i| i.code.as_deref() == Some("WHITESPACE")));
        assert!(issues.iter().all(|i| matches!(i.level, IssueLevel::Error)));
        assert!(issues
            .iter()
            .all(|i| i.message.starts_with("Fix whitespace formatting")));
    }

    #[test]
    fn test_real_restore_diagnostic() {
        let issues = DotnetParser::new()
            .parse(REAL_RESTORE)
            .data_or_default_owned();

        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code.as_deref(), Some("NU1101"));
        assert!(matches!(issues[0].level, IssueLevel::Error));
        assert!(issues[0]
            .location
            .file_path
            .ends_with("BadRestore.csproj"));
    }

    #[test]
    fn test_real_test_default_output() {
        let parsed = DotnetParser::new().parse_test_output(REAL_TEST_DEFAULT);

        let summary = parsed.test_summary.expect("default summary must parse");
        assert_eq!(summary.total, 3);
        assert_eq!(summary.passed, 1);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.ignored, 1);

        assert_eq!(parsed.failed_tests.len(), 1);
        assert_eq!(
            parsed.failed_tests[0].name,
            "DemoApp.Tests.UnitTest1.Fails",
            "duration suffix must be stripped"
        );
        assert_eq!(parsed.ignored_tests.len(), 1);
        assert_eq!(
            parsed.ignored_tests[0].name,
            "DemoApp.Tests.UnitTest1.Skipped"
        );
        assert!(parsed.passed_tests.is_empty(), "default output has no passed detail line");
        assert!(parsed.compile_issues.is_empty());
    }

    #[test]
    fn test_real_test_detailed_output() {
        let parsed = DotnetParser::new().parse_test_output(REAL_TEST_DETAILED);

        let summary = parsed
            .test_summary
            .expect("detailed multi-line summary must parse");
        assert_eq!(summary.total, 3);
        assert_eq!(summary.passed, 1);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.ignored, 1);
        assert!(summary.execution_time.is_some());

        assert_eq!(parsed.passed_tests.len(), 1);
        assert_eq!(parsed.passed_tests[0].name, "DemoApp.Tests.UnitTest1.Passes");
        assert_eq!(parsed.failed_tests[0].name, "DemoApp.Tests.UnitTest1.Fails");
        assert!(parsed.compile_issues.is_empty(), "xUnit stack lines must not become issues");
    }

    #[test]
    fn test_duration_suffix_and_xunit_stack_filtering() {
        assert_eq!(
            DotnetParser::strip_duration_suffix("Tests.Foo [12 ms]"),
            "Tests.Foo"
        );
        assert_eq!(
            DotnetParser::strip_duration_suffix("Tests.Foo [1.5 s]"),
            "Tests.Foo"
        );
        assert_eq!(
            DotnetParser::strip_duration_suffix("Tests.Foo"),
            "Tests.Foo"
        );

        let line = "[xUnit.net 00:00:00.22]         /app/Tests/UnitTest1.cs(14,0): at DemoApp.Tests.UnitTest1.Fails()";
        assert!(DotnetParser::new().parse_format_issue(line).is_none());
    }
}
