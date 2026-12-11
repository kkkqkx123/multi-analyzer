//! Meson Output Parser
//! Parses Meson build-system diagnostics plus backend compiler diagnostics.

use crate::core::{
    Issue, IssueLevel, Location, OutputParser, ParseResult, ParsedTestOutput, TestCase,
    TestOutputParser, TestStatus, TestSummary,
};
use crate::plugins::cpp::parser::{CompilerType, CppParser};
use regex::Regex;

/// Parser for Meson output.
///
/// Two kinds of diagnostics appear in Meson output:
/// 1. Meson's own messages: `meson.build:LINE:COL: ERROR: message`
///    (uppercase `ERROR` / `WARNING`).
/// 2. Backend compiler diagnostics emitted by Ninja -> gcc/clang/msvc:
///    `file:LINE:COL: error: message` (lowercase), handled by `CppParser`.
///
/// The uppercase/lowercase distinction keeps the two sources from matching
/// each other's lines.
pub struct MesonParser {
    meson_regex: Regex,
}

impl MesonParser {
    pub fn new() -> Self {
        // file:LINE[:COL]: LEVEL: message
        // COL is optional to tolerate `meson.build:1: WARNING: ...` forms.
        let meson_regex = Regex::new(
            r"^\s*(?P<file>.+?):(?P<line>\d+)(?::(?P<col>\d+))?:\s*(?P<sev>ERROR|WARNING):\s*(?P<msg>.*)$",
        )
        .unwrap();

        Self { meson_regex }
    }

    fn detect_compiler_type(&self, output: &str) -> CompilerType {
        CppParser::detect_compiler_type(output)
    }
}

impl Default for MesonParser {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputParser for MesonParser {
    fn parse(&self, output: &str) -> ParseResult<Vec<Issue>> {
        let mut issues = Vec::new();

        // Meson's own diagnostics.
        for line in output.lines() {
            if let Some(caps) = self.meson_regex.captures(line) {
                let file_path = caps.name("file").map(|m| m.as_str()).unwrap_or("meson.build");
                let line_num = caps.name("line").and_then(|m| m.as_str().parse::<u32>().ok());
                let col_num = caps.name("col").and_then(|m| m.as_str().parse::<u32>().ok());
                let severity = caps.name("sev").map(|m| m.as_str()).unwrap_or("ERROR");
                let message = caps.name("msg").map(|m| m.as_str().trim()).unwrap_or("");

                let mut location = Location::new(file_path.to_string());
                if let Some(ln) = line_num {
                    location = location.with_line(ln);
                }
                if let Some(cn) = col_num {
                    location = location.with_column(cn);
                }

                let (level, code) = if severity == "ERROR" {
                    (IssueLevel::Error, "Meson Error")
                } else {
                    (IssueLevel::Warning, "Meson Warning")
                };

                issues.push(Issue::new(level, message, location).with_code(code));
            }
        }

        // Backend compiler diagnostics.
        let compiler_type = self.detect_compiler_type(output);
        let cpp_parser = CppParser::new(compiler_type);
        let cpp_result = <CppParser as OutputParser>::parse(&cpp_parser, output);
        issues.extend(cpp_result.data_or_default_owned());

        ParseResult::Full(issues)
    }
}

/// Parser for `meson test` output.
///
/// `meson test` prints per-test progress rows and a final summary; build
/// diagnostics are not part of this output. Compiler diagnostics echoed via
/// `--print-errorlogs` are delegated to `MesonParser`.
///
/// Recognized shapes:
/// 1. Progress rows:  `N/T name  STATUS  <secs>s [ ... (exit code N)]`
///    (STATUS: OK / FAIL / SKIP / TIMEOUT / EXPECTEDFAIL / UNEXPECTEDPASS,
///    also the spaced `EXPECTED FAIL` / `UNEXPECTED PASS` variants)
/// 2. Legacy single-line summary:
///    `Ok: X  Fail: Y  Skipped: Z  Timeout: W`
/// 3. Multi-line summary (meson >= 0.57), one field per line:
///    `Ok:` / `Expected Fail:` / `Fail:` / `Unexpected Pass:` /
///    `Skipped:` / `Timeout:`
pub struct MesonTestParser {
    progress_regex: Regex,
    single_line_summary_regex: Regex,
    ok_regex: Regex,
    expected_fail_regex: Regex,
    fail_regex: Regex,
    unexpected_pass_regex: Regex,
    skipped_regex: Regex,
    timeout_regex: Regex,
    exit_code_regex: Regex,
    build_parser: MesonParser,
}

/// Accumulates the multi-line summary fields while scanning.
#[derive(Default)]
struct MultiSummary {
    ok: Option<usize>,
    expected_fail: Option<usize>,
    fail: Option<usize>,
    unexpected_pass: Option<usize>,
    skipped: Option<usize>,
    timeout: Option<usize>,
}

impl MultiSummary {
    fn tuple(&self) -> (usize, usize, usize, usize, usize) {
        (
            self.ok.unwrap_or(0),
            self.fail.unwrap_or(0),
            self.skipped.unwrap_or(0),
            self.timeout.unwrap_or(0),
            self.expected_fail.unwrap_or(0),
        )
    }

    fn is_complete(&self) -> bool {
        self.ok.is_some() && self.fail.is_some() && self.skipped.is_some() && self.timeout.is_some()
    }
}

impl MesonTestParser {
    pub fn new() -> Self {
        // `1/3 utils:test_math        OK              0.01s   10.02s`
        let progress_regex = Regex::new(
            r"^\s*\d+/\d+\s+(?P<name>\S.*?)\s{2,}(?P<status>OK|FAIL|SKIP|TIMEOUT|EXPECTEDFAIL|EXPECTED FAIL|UNEXPECTEDPASS|UNEXPECTED PASS)\s+(?P<secs>[\d.]+)s",
        )
        .unwrap();
        // `Ok:  2  Fail:  1  Skipped:  0  Timeout:  0`
        let single_line_summary_regex = Regex::new(
            r"^\s*Ok:\s*(\d+)\s+Fail:\s*(\d+)\s+Skipped:\s*(\d+)\s+Timeout:\s*(\d+)\s*$",
        )
        .unwrap();
        let ok_regex = Regex::new(r"^\s*Ok:\s+(\d+)\s*$").unwrap();
        let expected_fail_regex = Regex::new(r"^\s*Expected Fail:\s+(\d+)\s*$").unwrap();
        let fail_regex = Regex::new(r"^\s*Fail:\s+(\d+)\s*$").unwrap();
        let unexpected_pass_regex = Regex::new(r"^\s*Unexpected Pass:\s+(\d+)\s*$").unwrap();
        let skipped_regex = Regex::new(r"^\s*Skipped:\s+(\d+)\s*$").unwrap();
        let timeout_regex = Regex::new(r"^\s*Timeout:\s+(\d+)\s*$").unwrap();
        let exit_code_regex = Regex::new(r"\(exit (?:code|status)\s+(\d+)\)").unwrap();

        Self {
            progress_regex,
            single_line_summary_regex,
            ok_regex,
            expected_fail_regex,
            fail_regex,
            unexpected_pass_regex,
            skipped_regex,
            timeout_regex,
            exit_code_regex,
            build_parser: MesonParser::new(),
        }
    }

    fn classify_status(status: &str) -> TestStatus {
        match status {
            "OK" | "UNEXPECTEDPASS" | "UNEXPECTED PASS" => TestStatus::Passed,
            "SKIP" => TestStatus::Ignored(Some("Skipped".to_string())),
            "EXPECTEDFAIL" | "EXPECTED FAIL" => {
                TestStatus::Ignored(Some("Expected Fail".to_string()))
            }
            // FAIL / TIMEOUT
            _ => TestStatus::Failed,
        }
    }

    fn parse_progress_line(&self, line: &str) -> Option<TestCase> {
        let caps = self.progress_regex.captures(line)?;
        let name = caps.name("name")?.as_str().trim().to_string();
        let status_raw = caps.name("status")?.as_str();
        let mut tc = TestCase::new(name, Self::classify_status(status_raw));
        if let Some(secs) = caps.name("secs").and_then(|m| m.as_str().parse::<f64>().ok()) {
            tc = tc.with_execution_time(secs);
        }
        if let Some(code) = self
            .exit_code_regex
            .captures(line)
            .and_then(|c| c.get(1))
            .and_then(|m| m.as_str().parse::<i32>().ok())
        {
            tc = tc.with_failure_details(format!("exit code {}", code));
        }
        Some(tc)
    }
}

impl Default for MesonTestParser {
    fn default() -> Self {
        Self::new()
    }
}

impl TestOutputParser for MesonTestParser {
    fn parse_test_output(&self, output: &str) -> ParsedTestOutput {
        let mut result = ParsedTestOutput::new();
        result.compile_issues = <MesonParser as OutputParser>::parse(&self.build_parser, output)
            .data_or_default_owned();

        let mut multi = MultiSummary::default();
        let mut single: Option<(usize, usize, usize, usize)> = None;
        let mut total_secs = 0.0;

        for line in output.lines() {
            if let Some(tc) = self.parse_progress_line(line) {
                if let Some(secs) = tc.execution_time {
                    total_secs += secs;
                }
                match tc.status {
                    TestStatus::Passed => result.passed_tests.push(tc),
                    TestStatus::Failed => result.failed_tests.push(tc),
                    TestStatus::Ignored(_) => result.ignored_tests.push(tc),
                }
                continue;
            }

            if let Some(caps) = self.single_line_summary_regex.captures(line) {
                let get = |i: usize| caps.get(i).and_then(|m| m.as_str().parse::<usize>().ok());
                single = Some((
                    get(1).unwrap_or(0),
                    get(2).unwrap_or(0),
                    get(3).unwrap_or(0),
                    get(4).unwrap_or(0),
                ));
                continue;
            }

            let parse_count = |re: &Regex, line: &str| {
                re.captures(line)
                    .and_then(|c| c.get(1))
                    .and_then(|m| m.as_str().parse::<usize>().ok())
            };
            if let Some(v) = parse_count(&self.ok_regex, line) {
                multi.ok = Some(v);
            } else if let Some(v) = parse_count(&self.expected_fail_regex, line) {
                multi.expected_fail = Some(v);
            } else if let Some(v) = parse_count(&self.fail_regex, line) {
                multi.fail = Some(v);
            } else if let Some(v) = parse_count(&self.unexpected_pass_regex, line) {
                multi.unexpected_pass = Some(v);
            } else if let Some(v) = parse_count(&self.skipped_regex, line) {
                multi.skipped = Some(v);
            } else if let Some(v) = parse_count(&self.timeout_regex, line) {
                multi.timeout = Some(v);
            }
        }

        let line_passed = result.passed_tests.len();
        let line_failed = result.failed_tests.len();
        let line_ignored = result.ignored_tests.len();

        let (ok, fail, skipped, timeout, expected_fail) = if multi.is_complete() {
            multi.tuple()
        } else if let Some((ok, fail, skipped, timeout)) = single {
            (ok, fail, skipped, timeout, 0)
        } else {
            // No summary block (e.g. verbose mode without the trailing table):
            // fall back to the counts collected from progress rows.
            (0, 0, 0, 0, 0)
        };

        let mut test_summary = TestSummary {
            passed: line_passed.max(ok + multi.unexpected_pass.unwrap_or(0)),
            failed: line_failed.max(fail + timeout),
            ignored: line_ignored.max(skipped + expected_fail),
            ..TestSummary::default()
        };
        // The runner summary is authoritative when present; otherwise fall
        // back to the counts collected from progress rows.
        let summary_total = ok + fail + skipped + timeout + expected_fail;
        test_summary.total = if summary_total > 0 {
            summary_total
        } else {
            line_passed + line_failed + line_ignored
        };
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
mod meson_test_parser_tests {
    use super::*;

    #[test]
    fn test_progress_row_ok() {
        let parser = MesonTestParser::new();
        let line = " 1/3 utils:test_math        OK              0.01s   10.02s";
        let tc = parser.parse_progress_line(line).unwrap();
        assert_eq!(tc.name, "utils:test_math");
        assert!(matches!(tc.status, TestStatus::Passed));
        assert_eq!(tc.execution_time, Some(0.01));
    }

    #[test]
    fn test_progress_row_fail_with_exit_code() {
        let parser = MesonTestParser::new();
        let line = " 2/3 utils:test_fail        FAIL            0.02s   9.10s (exit code 1)";
        let tc = parser.parse_progress_line(line).unwrap();
        assert!(matches!(tc.status, TestStatus::Failed));
        assert_eq!(
            tc.failure_details.as_deref(),
            Some("exit code 1"),
            "the (exit code N) suffix must be captured"
        );
    }

    #[test]
    fn test_progress_row_skip() {
        let parser = MesonTestParser::new();
        let line = " 3/3 utils:test_skip        SKIP            0.00s";
        let tc = parser.parse_progress_line(line).unwrap();
        assert!(matches!(tc.status, TestStatus::Ignored(_)));
    }

    #[test]
    fn test_progress_row_timeout() {
        let parser = MesonTestParser::new();
        let line = " 4/4 hang                    TIMEOUT         30.00s";
        let tc = parser.parse_progress_line(line).unwrap();
        assert!(matches!(tc.status, TestStatus::Failed));
    }

    #[test]
    fn test_multi_line_summary() {
        let output = "\
 1/3 utils:test_ok          OK              0.01s
 2/3 utils:test_fail        FAIL            0.02s   9.10s (exit code 1)
 3/3 utils:test_skip        SKIP            0.00s

Ok:                 1
Expected Fail:      0
Fail:               1
Unexpected Pass:    0
Skipped:            1
Timeout:            0
";
        let parsed = MesonTestParser::new().parse_test_output(output);
        let summary = parsed.test_summary.expect("summary must parse");
        assert_eq!(summary.total, 3);
        assert_eq!(summary.passed, 1);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.ignored, 1);
        assert_eq!(parsed.failed_tests.len(), 1);
    }

    #[test]
    fn test_single_line_summary() {
        let output = "\
 1/2 demo:test_a            OK              0.10s
 2/2 demo:test_b            OK              0.20s
Ok:  2  Fail:  0  Skipped:  0  Timeout:  0";
        let parsed = MesonTestParser::new().parse_test_output(output);
        let summary = parsed.test_summary.expect("summary must parse");
        assert_eq!(summary.total, 2);
        assert_eq!(summary.passed, 2);
        assert_eq!(summary.failed, 0);
    }

    #[test]
    fn test_progress_rows_only() {
        let output = "\
 1/2 demo:test_a            OK              0.10s
 2/2 demo:test_b            FAIL            0.20s";
        let parsed = MesonTestParser::new().parse_test_output(output);
        let summary = parsed.test_summary.expect("row counts must produce a summary");
        assert_eq!(summary.total, 2);
        assert_eq!(summary.passed, 1);
        assert_eq!(summary.failed, 1);
    }

    #[test]
    fn test_compiler_diagnostics_delegated() {
        let output = "\
 1/2 compile_fail           FAIL            0.20s   5.00s (exit code 1)
../src/main.cpp:7:34: error: 'undefined_var' was not declared in this scope";
        let parsed = MesonTestParser::new().parse_test_output(output);
        assert_eq!(parsed.compile_issues.len(), 1);
        assert!(matches!(parsed.compile_issues[0].level, IssueLevel::Error));
    }

    #[test]
    fn test_empty_output() {
        let parsed = MesonTestParser::new().parse_test_output("");
        assert!(parsed.test_summary.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_meson_setup_error() {
        let parser = MesonParser::new();
        let output = "meson.build:2:0: ERROR: File src/missing.cpp does not exist.";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        let issue = &issues[0];
        assert_eq!(issue.level, IssueLevel::Error);
        assert_eq!(issue.location.file_path, "meson.build");
        assert_eq!(issue.location.line_number, Some(2));
        assert_eq!(issue.location.column_number, Some(0));
        assert!(issue.message.contains("missing.cpp"));
        assert_eq!(issue.code.as_deref(), Some("Meson Error"));
    }

    #[test]
    fn test_meson_warning_without_column() {
        let parser = MesonParser::new();
        let output = "meson.build:5: WARNING: Project targets an old version.";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        let issue = &issues[0];
        assert_eq!(issue.level, IssueLevel::Warning);
        assert_eq!(issue.location.line_number, Some(5));
        assert!(issue.location.column_number.is_none());
        assert_eq!(issue.code.as_deref(), Some("Meson Warning"));
    }

    #[test]
    fn test_meson_subdir_error() {
        let parser = MesonParser::new();
        let output = "subdir/meson.build:12:4: ERROR: Unknown function \"foo\".";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].location.file_path, "subdir/meson.build");
        assert_eq!(issues[0].location.line_number, Some(12));
        assert_eq!(issues[0].location.column_number, Some(4));
        assert_eq!(issues[0].level, IssueLevel::Error);
    }

    #[test]
    fn test_meson_compiler_error_reused() {
        let parser = MesonParser::new();
        let output = "../src/main.cpp:7:34: error: 'undefined_var' was not declared in this scope";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        let issue = &issues[0];
        assert_eq!(issue.level, IssueLevel::Error);
        assert_eq!(issue.location.file_path, "../src/main.cpp");
        assert_eq!(issue.location.line_number, Some(7));
        assert_eq!(issue.location.column_number, Some(34));
        // Compiler diagnostics do not carry the Meson-specific code.
        assert!(issue.code.is_none());
    }

    #[test]
    fn test_meson_build_mixed_sources() {
        let parser = MesonParser::new();
        let output = "\
FAILED: [code=1] demo.p/src_main.cpp.o
../src/util.cpp:4:9: warning: unused variable 'unused' [-Wunused-variable]
../src/main.cpp:7:34: error: 'undefined_var' was not declared in this scope
ninja: build stopped: subcommand failed.";
        let issues = parser.parse(output).data_or_default_owned();
        let errors = issues.iter().filter(|i| i.level == IssueLevel::Error).count();
        let warnings = issues.iter().filter(|i| i.level == IssueLevel::Warning).count();
        assert_eq!(errors, 1, "one compiler error expected");
        assert_eq!(warnings, 1, "one compiler warning expected");
    }

    #[test]
    fn test_meson_ignores_version_header() {
        let parser = MesonParser::new();
        let output = "\
The Meson build system
Version: 1.12.1
Source dir: /tmp/meson-cfg
Build type: native build
meson.build:2:0: ERROR: File src/missing.cpp does not exist.";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1, "only the ERROR line should be parsed");
    }

    #[test]
    fn test_meson_empty_output() {
        let parser = MesonParser::new();
        let issues = parser.parse("").data_or_default_owned();
        assert!(issues.is_empty());
    }
}
