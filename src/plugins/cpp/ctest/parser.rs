//! CTest Output Parser
//! Parses CTest test-runner output plus embedded compiler diagnostics.

use crate::core::{
    OutputParser, ParseResult, ParsedTestOutput, TestCase, TestOutputParser, TestStatus,
    TestSummary,
};
use crate::plugins::cpp::parser::{CompilerType, CppParser};
use regex::Regex;

/// Parser for CTest output.
///
/// CTest itself emits no compiler diagnostics, but with `--output-on-failure`
/// the stdout/stderr of failed tests is echoed, which may contain
/// gcc/clang/msvc diagnostics; those are delegated to `CppParser`.
///
/// Recognized CTest line shapes:
/// 1. Per-test rows:  `Test #N: name ... [***]STATUS [(X sec)]`
///    (STATUS: Passed / Failed / Timeout / Not Run / Subtly failed /
///    Exception[: cause])
/// 2. Summary row:    `<pct>% tests passed, <failed> tests failed out of <total>`
/// 3. Failure list under `The following tests FAILED:`:
///    `  <idx> - <name> (<reason>)`
pub struct CTestParser {
    test_line_regex: Regex,
    summary_regex: Regex,
    failed_list_regex: Regex,
}

impl CTestParser {
    pub fn new() -> Self {
        // `[N/T ]Test #N: name ... [***]STATUS [(]X sec[)]`
        // Verbose runs prefix each row with an `N/T` counter; the duration
        // appears both bare (`Passed    0.01 sec`) and wrapped
        // (`Passed (0.01 sec)`) depending on the ctest version.
        let test_line_regex = Regex::new(
            r"^\s*(?:\d+/\d+\s+)?Test\s+#\d+:\s*(?P<name>.+?)\s*\.{3}\s+(?P<stars>\*\*\*)?(?P<status>Passed|Failed|Timeout|Not Run|Subtly failed|Exception(?::\s*\w+)?)(?:\s*\(?\s*(?P<secs>[\d.]+)\s*sec\)?)?\s*$",
        )
        .unwrap();
        // `<pct>% tests passed, <failed> tests failed out of <total>`
        let summary_regex = Regex::new(
            r"^\s*(?P<pct>\d+)%\s+tests\s+passed,\s*(?P<failed>\d+)\s+tests?\s+failed\s+out\s+of\s+(?P<total>\d+)\s*$",
        )
        .unwrap();
        // `  <idx> - <name> (<reason>)` under "The following tests FAILED:"
        let failed_list_regex =
            Regex::new(r"^\s*(?P<idx>\d+)\s*-\s*(?P<name>.+?)\s*\((?P<reason>[^)]+)\)\s*$").unwrap();

        Self {
            test_line_regex,
            summary_regex,
            failed_list_regex,
        }
    }

    fn detect_compiler_type(&self, output: &str) -> CompilerType {
        CppParser::detect_compiler_type(output)
    }

    fn parse_test_line(&self, line: &str) -> Option<TestCase> {
        let caps = self.test_line_regex.captures(line)?;
        let name = caps.name("name")?.as_str().trim().to_string();
        let status_raw = caps.name("status")?.as_str();
        let mut tc = TestCase::new(name, Self::classify_status(status_raw));
        if let Some(secs) = caps.name("secs").and_then(|m| m.as_str().parse::<f64>().ok()) {
            tc = tc.with_execution_time(secs);
        }
        Some(tc)
    }

    fn classify_status(raw_status: &str) -> TestStatus {
        match raw_status {
            "Passed" => TestStatus::Passed,
            "Not Run" => TestStatus::Ignored(Some("Not Run".to_string())),
            // Failed / Timeout / Exception / Subtly failed all count as
            // failures for reporting purposes.
            _ => TestStatus::Failed,
        }
    }
}

impl Default for CTestParser {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputParser for CTestParser {
    fn parse(&self, output: &str) -> ParseResult<Vec<crate::core::Issue>> {
        // CTest emits no compiler diagnostics itself; delegate to CppParser so
        // diagnostics echoed by --output-on-failure are still captured.
        let compiler_type = self.detect_compiler_type(output);
        let cpp_parser = CppParser::new(compiler_type);
        let issues = <CppParser as OutputParser>::parse(&cpp_parser, output).data_or_default_owned();
        ParseResult::Full(issues)
    }
}

/// Push a test case unless a case with the same name was already recorded.
///
/// The `The following tests FAILED:` list repeats the failed rows that were
/// already captured from per-test lines, so deduplication by name is needed.
fn push_unique(list: &mut Vec<TestCase>, tc: TestCase) {
    if !list.iter().any(|t| t.name == tc.name) {
        list.push(tc);
    }
}

impl TestOutputParser for CTestParser {
    fn parse_test_output(&self, output: &str) -> ParsedTestOutput {
        let mut result = ParsedTestOutput::new();
        result.compile_issues = <Self as OutputParser>::parse(self, output).data_or_default_owned();

        let mut in_failed_list = false;
        let mut summary: Option<(usize, usize)> = None; // (total, failed)
        let mut total_secs = 0.0;

        for line in output.lines() {
            if line.contains("The following tests FAILED:") {
                in_failed_list = true;
                continue;
            }

            if let Some(caps) = self.summary_regex.captures(line) {
                let total = caps
                    .name("total")
                    .and_then(|m| m.as_str().parse::<usize>().ok())
                    .unwrap_or(0);
                let failed = caps
                    .name("failed")
                    .and_then(|m| m.as_str().parse::<usize>().ok())
                    .unwrap_or(0);
                summary = Some((total, failed));
                in_failed_list = false;
                continue;
            }

            if let Some(tc) = self.parse_test_line(line) {
                if let Some(secs) = tc.execution_time {
                    total_secs += secs;
                }
                match tc.status {
                    TestStatus::Passed => push_unique(&mut result.passed_tests, tc),
                    TestStatus::Failed => push_unique(&mut result.failed_tests, tc),
                    TestStatus::Ignored(_) => push_unique(&mut result.ignored_tests, tc),
                }
                continue;
            }

            if in_failed_list {
                if let Some(caps) = self.failed_list_regex.captures(line) {
                    let name = caps
                        .name("name")
                        .map(|m| m.as_str().trim().to_string())
                        .unwrap_or_default();
                    if name.is_empty() {
                        continue;
                    }
                    let reason = caps.name("reason").map(|m| m.as_str()).unwrap_or("Failed");
                    let tc = TestCase::new(name, Self::classify_status(reason))
                        .with_failure_details(format!("({})", reason));
                    match tc.status {
                        TestStatus::Passed => push_unique(&mut result.passed_tests, tc),
                        TestStatus::Failed => push_unique(&mut result.failed_tests, tc),
                        TestStatus::Ignored(_) => push_unique(&mut result.ignored_tests, tc),
                    }
                }
            }
        }

        let line_passed = result.passed_tests.len();
        let line_failed = result.failed_tests.len();
        let line_ignored = result.ignored_tests.len();

        let mut test_summary = TestSummary {
            passed: line_passed,
            failed: line_failed,
            ignored: line_ignored,
            ..TestSummary::default()
        };
        match summary {
            Some((total, failed)) => {
                // Quiet runs (`ctest -Q`) print only the summary row; trust the
                // runner totals and fill passed from the remainder.
                test_summary.total = total;
                test_summary.failed = failed.max(line_failed);
                test_summary.ignored = line_ignored;
                let remainder = total.saturating_sub(test_summary.failed + line_ignored);
                test_summary.passed = line_passed.max(remainder);
            }
            None => {
                test_summary.total = line_passed + line_failed + line_ignored;
            }
        }
        test_summary.passed = test_summary.passed.min(test_summary.total);
        if total_secs > 0.0 {
            test_summary.execution_time = Some(total_secs);
        }

        if test_summary.total > 0 {
            result.test_summary = Some(test_summary);
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::IssueLevel;

    #[test]
    fn test_parse_passed_line() {
        let parser = CTestParser::new();
        let line = "    Test #12: math_add ...   Passed    0.01 sec";
        let tc = parser.parse_test_line(line).unwrap();
        assert_eq!(tc.name, "math_add");
        assert!(matches!(tc.status, TestStatus::Passed));
        assert_eq!(tc.execution_time, Some(0.01));
    }

    #[test]
    fn test_parse_failed_line() {
        let parser = CTestParser::new();
        let line = "    Test #3: math_fail ... ***Failed    0.50 sec";
        let tc = parser.parse_test_line(line).unwrap();
        assert_eq!(tc.name, "math_fail");
        assert!(matches!(tc.status, TestStatus::Failed));
        assert_eq!(tc.execution_time, Some(0.50));
    }

    #[test]
    fn test_parse_timeout_line() {
        let parser = CTestParser::new();
        let line = "    Test #5: hang ... ***Timeout   30.00 sec";
        let tc = parser.parse_test_line(line).unwrap();
        assert!(matches!(tc.status, TestStatus::Failed));
    }

    #[test]
    fn test_parse_not_run_line() {
        let parser = CTestParser::new();
        let line = "    Test #6: missing ... ***Not Run";
        let tc = parser.parse_test_line(line).unwrap();
        assert!(matches!(tc.status, TestStatus::Ignored(_)));
    }

    #[test]
    fn test_parse_exception_line() {
        let parser = CTestParser::new();
        let line = "    Test #7: crash ... ***Exception: Segmentation   0.20 sec";
        let tc = parser.parse_test_line(line).unwrap();
        assert!(matches!(tc.status, TestStatus::Failed));
    }

    #[test]
    fn test_full_failed_output() {
        let output = "\
Test project /tmp/demo
    Start  1: math_add
1/10 Test  #1: math_add ...   Passed    0.01 sec
    Start  2: math_fail
2/10 Test  #2: math_fail ... ***Failed    0.50 sec
    Start  3: math_skip
3/10 Test  #3: math_skip ... ***Not Run   0.00 sec

90% tests passed, 1 tests failed out of 10

Subproject Time Sum: 0.51 sec

The following tests FAILED:
	  2 - math_fail (Failed)
Errors while running CTest";

        let parsed = CTestParser::new().parse_test_output(output);
        let summary = parsed.test_summary.expect("summary must parse");
        assert_eq!(summary.total, 10);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.ignored, 1);
        assert!(summary.passed >= 8 && summary.passed <= 9);
        assert_eq!(parsed.failed_tests.len(), 1);
        assert_eq!(parsed.failed_tests[0].name, "math_fail");
        // The FAILED list must not duplicate the per-test row.
        assert_eq!(parsed.ignored_tests.len(), 1);
    }

    #[test]
    fn test_quiet_summary_only() {
        let output = "\
100% tests passed, 0 tests failed out of 3
Total Test time (real) =   0.10 sec";
        let parsed = CTestParser::new().parse_test_output(output);
        let summary = parsed.test_summary.expect("summary must parse");
        assert_eq!(summary.total, 3);
        assert_eq!(summary.passed, 3);
        assert_eq!(summary.failed, 0);
        assert!(parsed.failed_tests.is_empty());
    }

    #[test]
    fn test_compile_diagnostics_delegated() {
        let output = "\
2/10 Test  #2: compile_fail ... ***Failed    0.50 sec
main.cpp:7:34: error: 'undefined_var' was not declared in this scope
Errors while running CTest";
        let parser = CTestParser::new();
        let issues = OutputParser::parse(&parser, output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert!(matches!(issues[0].level, IssueLevel::Error));
        assert_eq!(issues[0].location.file_path, "main.cpp");
    }

    #[test]
    fn test_empty_output() {
        let parsed = CTestParser::new().parse_test_output("");
        assert!(parsed.test_summary.is_none());
        assert!(parsed.failed_tests.is_empty());
    }
}
