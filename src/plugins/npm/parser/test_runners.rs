//! Test-runner output parsing: Jest/Vitest/Mocha text formats, TAP
//! (`node --test`) and the Playwright JSON reporter.

use crate::core::{ParsedTestOutput, TestCase, TestStatus, TestSummary};
use super::NpmParser;

impl NpmParser {
    /// Parse TAP output emitted by the Node.js built-in test runner
    /// (`node --test`) and other TAP-compatible runners.
    ///
    /// TAP is line-oriented: `ok N - name`, `not ok N - name`,
    /// `# SKIP`/`# TODO` directives, and a summary block with
    /// `# tests N` / `# pass N` / `# fail N` / `# skip N`.
    pub(super) fn parse_tap_output(&self, output: &str) -> Option<ParsedTestOutput> {
        let mut result = ParsedTestOutput::new();
        let mut saw_marker = false;
        let mut tests_total: Option<usize> = None;
        let mut passed_total: Option<usize> = None;
        let mut failed_total: Option<usize> = None;
        let mut skipped_total: Option<usize> = None;

        for raw_line in output.lines() {
            let line = raw_line.trim();
            if line.starts_with("TAP version") {
                saw_marker = true;
                continue;
            }
            if let Some(case) = Self::parse_tap_test_line(line) {
                saw_marker = true;
                match case.status {
                    TestStatus::Passed => result.passed_tests.push(case),
                    TestStatus::Failed => result.failed_tests.push(case),
                    TestStatus::Ignored(_) => result.ignored_tests.push(case),
                }
                continue;
            }
            let Some(directive) = line.strip_prefix('#') else {
                continue;
            };
            let directive = directive.trim();
            if let Some(v) = Self::tap_count(directive, "tests") {
                tests_total = Some(v);
                saw_marker = true;
            } else if let Some(v) = Self::tap_count(directive, "pass") {
                passed_total = Some(v);
                saw_marker = true;
            } else if let Some(v) = Self::tap_count(directive, "fail") {
                failed_total = Some(v);
                saw_marker = true;
            } else if let Some(v) = Self::tap_count(directive, "skip") {
                skipped_total = Some(v);
                saw_marker = true;
            }
        }

        if !saw_marker {
            return None;
        }

        let passed = passed_total.unwrap_or(result.passed_tests.len());
        let failed = failed_total.unwrap_or(result.failed_tests.len());
        let ignored = skipped_total.unwrap_or(result.ignored_tests.len());
        result.test_summary = Some(TestSummary {
            total: tests_total.unwrap_or(passed + failed + ignored),
            passed,
            failed,
            ignored,
            measured: 0,
            filtered: 0,
            execution_time: None,
        });
        Some(result)
    }

    /// Parse a single TAP test line: `ok 1 - name` / `not ok 1 - name`.
    pub(super) fn parse_tap_test_line(line: &str) -> Option<TestCase> {
        let (is_fail, rest) = if let Some(rest) = line.strip_prefix("not ok ") {
            (true, rest)
        } else {
            (false, line.strip_prefix("ok ")?)
        };

        let rest = rest.trim_start();
        let (number, description) = match rest.split_once(' ') {
            Some((number, description)) => (number, description),
            None => (rest, ""),
        };
        if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }

        let description = description.trim_start();
        let description = description.strip_prefix("- ").unwrap_or(description);
        let lower = description.to_ascii_lowercase();
        if lower.contains("# skip") || lower.contains("# todo") {
            let name = description.split('#').next().unwrap_or(description).trim();
            return Some(TestCase::new(name, TestStatus::Ignored(None)));
        }

        let mut name = description
            .split(" # ")
            .next()
            .unwrap_or(description)
            .trim()
            .to_string();
        if name.is_empty() {
            name = format!("test {}", number);
        }
        let status = if is_fail {
            TestStatus::Failed
        } else {
            TestStatus::Passed
        };
        Some(TestCase::new(name, status))
    }

    /// Extract a count from a TAP summary directive such as `tests: 3`.
    pub(super) fn tap_count(directive: &str, key: &str) -> Option<usize> {
        let rest = directive.strip_prefix(key)?;
        let rest = rest.trim_start();
        let rest = rest.strip_prefix(':').unwrap_or(rest).trim();
        rest.split_whitespace().next()?.parse().ok()
    }

    /// Parsing Jest Test Case Lines
    /// Format: "✓ test name (5 ms)" or "✕ test name (5 ms)"
    pub(super) fn parse_jest_test_line(&self, line: &str) -> Option<TestCase> {
        let trimmed = line.trim();

        // Pass: "✓ test name"
        if let Some(name) = trimmed.strip_prefix('✓') {
            let name = name.trim();
            // Extract time: "test name (5 ms)"
            let (name, time) = self.extract_time_from_name(name);
            return Some(TestCase {
                name,
                status: TestStatus::Passed,
                location: None,
                failure_details: None,
                execution_time: time,
            });
        }

        // Fail: "✕ test name"
        if let Some(name) = trimmed.strip_prefix('✕') {
            let name = name.trim();
            let (name, time) = self.extract_time_from_name(name);
            return Some(TestCase {
                name,
                status: TestStatus::Failed,
                location: None,
                failure_details: None,
                execution_time: time,
            });
        }

        // Skip: "○ test name"
        if let Some(name) = trimmed.strip_prefix('○') {
            let name = name.trim();
            return Some(TestCase {
                name: name.to_string(),
                status: TestStatus::Ignored(None),
                location: None,
                failure_details: None,
                execution_time: None,
            });
        }

        None
    }

    /// Parsing Vitest Test Case Lines
    /// Format: " ✓ test name 5ms" or " ✗ test name 5ms"
    pub(super) fn parse_vitest_test_line(&self, line: &str) -> Option<TestCase> {
        let trimmed = line.trim();

        // Pass: "✓ test name 5ms"
        if trimmed.starts_with("✓ ") {
            let rest = &trimmed[2..];
            let (name, time) = self.extract_vitest_time(rest);
            return Some(TestCase {
                name,
                status: TestStatus::Passed,
                location: None,
                failure_details: None,
                execution_time: time,
            });
        }

        // Fail: "✗ test name 5ms"
        if trimmed.starts_with("✗ ") {
            let rest = &trimmed[2..];
            let (name, time) = self.extract_vitest_time(rest);
            return Some(TestCase {
                name,
                status: TestStatus::Failed,
                location: None,
                failure_details: None,
                execution_time: time,
            });
        }

        // Skip: "⏭ test name"
        if trimmed.starts_with("⏭ ") {
            let name = trimmed[2..].trim().to_string();
            return Some(TestCase {
                name,
                status: TestStatus::Ignored(None),
                location: None,
                failure_details: None,
                execution_time: None,
            });
        }

        None
    }

    /// Parsing Mocha Test Case Lines
    /// Format: " ✓ test name" or " 1) test name"
    pub(super) fn parse_mocha_test_line(&self, line: &str) -> Option<TestCase> {
        let trimmed = line.trim();

        // Pass: "✓ test name"
        if trimmed.starts_with("✓ ") {
            let name = trimmed[2..].trim().to_string();
            return Some(TestCase {
                name,
                status: TestStatus::Passed,
                location: None,
                failure_details: None,
                execution_time: None,
            });
        }

        // Fail: "1) test name"
        if let Some(caps) = regex::Regex::new(r"^\d+\)\s+(.+)$").ok()?.captures(trimmed) {
            let name = caps.get(1)?.as_str().to_string();
            return Some(TestCase {
                name,
                status: TestStatus::Failed,
                location: None,
                failure_details: None,
                execution_time: None,
            });
        }

        None
    }

    /// Extract time from test name
    /// Format: "test name (5 ms)" -> ("test name", Some(0.005))
    pub(super) fn extract_time_from_name(&self, name: &str) -> (String, Option<f64>) {
        if let Some(start) = name.rfind("(") {
            if let Some(end) = name[start..].find(")") {
                let time_str = &name[start + 1..start + end];
                // Parsing "5 ms" or "0.5 s"
                let time = if time_str.contains("ms") {
                    time_str
                        .trim()
                        .strip_suffix("ms")
                        .unwrap_or("")
                        .trim()
                        .parse::<f64>()
                        .map(|t| t / 1000.0)
                        .ok()
                } else if time_str.contains('s') {
                    time_str
                        .trim()
                        .strip_suffix('s')
                        .unwrap_or("")
                        .trim()
                        .parse::<f64>()
                        .ok()
                } else {
                    None
                };
                return (name[..start].trim().to_string(), time);
            }
        }
        (name.to_string(), None)
    }

    /// Extracting time from Vitest rows
    /// Format: "test name 5ms" -> ("test name", Some(0.005))
    pub(super) fn extract_vitest_time(&self, rest: &str) -> (String, Option<f64>) {
        // lookup time from the end
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if parts.len() >= 2 {
            let last = parts.last().unwrap();
            if last.ends_with("ms") {
                if let Ok(time) = last.strip_suffix("ms").unwrap_or("").parse::<f64>() {
                    let name = parts[..parts.len() - 1].join(" ");
                    return (name, Some(time / 1000.0));
                }
            }
        }
        (rest.to_string(), None)
    }

    /// Parsing Jest Test Results Summary
    /// Format: "Tests: 5 passed, 1 failed, 2 skipped, 10 total"
    pub(super) fn parse_jest_summary(&self, line: &str) -> Option<TestSummary> {
        let re = regex::Regex::new(
            r"Tests:\s+(\d+)\s+passed,?\s*(?:(\d+)\s+failed,?)?\s*(?:(\d+)\s+skipped,?)?\s*(?:(\d+)\s+total)?",
        )
        .ok()?;

        let caps = re.captures(line)?;

        let passed: usize = caps.get(1)?.as_str().parse().ok()?;
        let failed: usize = caps
            .get(2)
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(0);
        let ignored: usize = caps
            .get(3)
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(0);

        Some(TestSummary {
            total: passed + failed + ignored,
            passed,
            failed,
            ignored,
            measured: 0,
            filtered: 0,
            execution_time: None,
        })
    }

    /// Analyzing the Vitest "Tests" summary line.
    ///
    /// Vitest reports counts as a single pipe-separated line whose segments
    /// vary with the outcome:
    ///
    /// ```text
    ///       Tests  5 passed (5)
    ///       Tests  2 failed | 2 passed (4)
    ///       Tests  1 failed | 3 passed | 2 skipped (6)
    /// ```
    ///
    /// Each status is therefore matched independently. The trailing
    /// parenthesised value is the authoritative total when present, because it
    /// also accounts for statuses this parser does not model individually.
    pub(super) fn parse_vitest_summary(&self, line: &str) -> Option<TestSummary> {
        let counts = line.split('(').next().unwrap_or(line);

        let count_of = |status: &str| -> usize {
            regex::Regex::new(&format!(r"(\d+)\s+{}", status))
                .ok()
                .and_then(|re| re.captures(counts))
                .and_then(|caps| caps.get(1))
                .and_then(|m| m.as_str().parse().ok())
                .unwrap_or(0)
        };

        let passed = count_of("passed");
        let failed = count_of("failed");
        let ignored = count_of("skipped") + count_of("todo");

        let reported_total = regex::Regex::new(r"\((\d+)\)")
            .ok()
            .and_then(|re| re.captures(line))
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<usize>().ok());

        // A line that mentions no status at all is not a summary.
        if passed == 0 && failed == 0 && ignored == 0 && reported_total.is_none() {
            return None;
        }

        Some(TestSummary {
            total: reported_total.unwrap_or(passed + failed + ignored),
            passed,
            failed,
            ignored,
            measured: 0,
            filtered: 0,
            execution_time: None,
        })
    }

    /// Analyzing Mocha Test Results Summary
    /// Format: " 5 passing (10ms)" or " 5 passing (10ms)\n 1 failing"
    pub(super) fn parse_mocha_summary(&self, line: &str) -> Option<TestSummary> {
        let re = regex::Regex::new(r"(\d+)\s+passing").ok()?;
        let caps = re.captures(line)?;
        let passed: usize = caps.get(1)?.as_str().parse().ok()?;

        let failed_re = regex::Regex::new(r"(\d+)\s+failing").ok()?;
        let failed = failed_re
            .captures(line)
            .and_then(|c| c.get(1))
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(0);

        Some(TestSummary {
            total: passed + failed,
            passed,
            failed,
            ignored: 0,
            measured: 0,
            filtered: 0,
            execution_time: None,
        })
    }

    /// Parse Playwright JSON reporter output into a structured test result.
    ///
    /// Detection requires a top-level `suites` array and a `stats` object with
    /// `expected`/`unexpected`/`skipped` keys. These markers are mutually
    /// exclusive with Jest's `testResults` top-level key.
    ///
    /// Test names are composed as `suite title › spec title (projectName)`.
    /// Status mapping: `passed` -> Passed, `failed`/`timedOut` -> Failed,
    /// `skipped` -> Ignored. The runner-declared `stats` counters are the
    /// authoritative summary; `duration` (milliseconds) is converted to seconds.
    pub(super) fn parse_playwright_json(&self, text: &str) -> Option<ParsedTestOutput> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let obj = value.as_object()?;

        let suites = obj.get("suites")?.as_array()?;
        let stats = obj.get("stats")?.as_object()?;

        let expected = stats.get("expected")?.as_u64()? as usize;
        let unexpected = stats.get("unexpected")?.as_u64()? as usize;
        let skipped = stats.get("skipped")?.as_u64()? as usize;

        let mut result = ParsedTestOutput::new();

        for suite in suites {
            let suite_title = suite.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let specs = match suite.get("specs").and_then(|v| v.as_array()) {
                Some(specs) => specs,
                None => continue,
            };

            for spec in specs {
                let spec_title = spec.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let tests = match spec.get("tests").and_then(|v| v.as_array()) {
                    Some(tests) => tests,
                    None => continue,
                };

                for test in tests {
                    let project = test
                        .get("projectName")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let name = if project.is_empty() {
                        format!("{} › {}", suite_title, spec_title)
                    } else {
                        format!("{} › {} ({})", suite_title, spec_title, project)
                    };

                    let results = match test.get("results").and_then(|v| v.as_array()) {
                        Some(results) if !results.is_empty() => results,
                        _ => {
                            // A test with no results is treated as skipped.
                            result.ignored_tests.push(TestCase::new(
                                name,
                                TestStatus::Ignored(None),
                            ));
                            continue;
                        }
                    };

                    // Playwright may emit multiple results (retries). The last
                    // result is the final outcome, matching its reporter.
                    let final_result = match results.last() {
                        Some(result) => result,
                        None => continue,
                    };
                    let status_str = final_result
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let duration_ms = final_result
                        .get("duration")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let execution_time = duration_ms as f64 / 1000.0;

                    let failure_message = final_result
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|v| v.as_str());

                    let test_case = match status_str {
                        "passed" => {
                            TestCase::new(name, TestStatus::Passed).with_execution_time(execution_time)
                        }
                        "failed" | "timedOut" => {
                            let mut tc = TestCase::new(name, TestStatus::Failed)
                                .with_execution_time(execution_time);
                            if let Some(msg) = failure_message {
                                tc = tc.with_failure_details(msg);
                            }
                            tc
                        }
                        "skipped" => TestCase::new(name, TestStatus::Ignored(None)),
                        _ => continue,
                    };

                    match test_case.status {
                        TestStatus::Passed => result.passed_tests.push(test_case),
                        TestStatus::Failed => result.failed_tests.push(test_case),
                        TestStatus::Ignored(_) => result.ignored_tests.push(test_case),
                    }
                }
            }
        }

        result.test_summary = Some(TestSummary {
            total: expected + unexpected + skipped,
            passed: expected,
            failed: unexpected,
            ignored: skipped,
            measured: 0,
            filtered: 0,
            execution_time: None,
        });

        Some(result)
    }
}

/// Report whether a line is Vitest's per-test count summary.
///
/// The line looks like `      Tests  2 failed | 2 passed (4)`. It must be
/// distinguished from the neighbouring `Test Files  1 failed (1)` line, which
/// counts *files* rather than tests and would otherwise overwrite the summary
/// with the wrong numbers.
pub(super) fn is_vitest_tests_summary_line(line: &str) -> bool {
    let trimmed = line.trim_start();

    // `Test Files ...` also starts with "Test", so require the exact keyword.
    let Some(rest) = trimmed.strip_prefix("Tests") else {
        return false;
    };

    // Jest uses `Tests:` and is handled by its own branch.
    if rest.starts_with(':') {
        return false;
    }

    // Require whitespace right after the keyword plus at least one count.
    rest.starts_with(char::is_whitespace)
        && rest.contains(|c: char| c.is_ascii_digit())
        && (rest.contains("passed") || rest.contains("failed") || rest.contains("skipped"))
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::TestOutputParser;

    #[test]
    fn test_is_vitest_tests_summary_line() {
        assert!(is_vitest_tests_summary_line(
            "      Tests  2 failed | 2 passed (4)"
        ));
        assert!(is_vitest_tests_summary_line("      Tests  5 passed (5)"));

        // "Test Files" counts files, not tests.
        assert!(!is_vitest_tests_summary_line(" Test Files  1 failed (1)"));
        // Jest's summary has its own branch.
        assert!(!is_vitest_tests_summary_line("Tests: 1 failed, 2 passed"));
        assert!(!is_vitest_tests_summary_line("   Duration  2.32s"));
    }
    #[test]
    fn test_parse_vitest_summary_mixed_results() {
        let parser = NpmParser::new();
        let summary = parser
            .parse_vitest_summary("      Tests  2 failed | 2 passed (4)")
            .expect("summary should parse");

        assert_eq!(summary.total, 4);
        assert_eq!(summary.passed, 2);
        assert_eq!(summary.failed, 2);
        assert_eq!(summary.ignored, 0);
    }
    #[test]
    fn test_parse_vitest_summary_all_passed() {
        let parser = NpmParser::new();
        let summary = parser
            .parse_vitest_summary("      Tests  5 passed (5)")
            .expect("summary should parse");

        assert_eq!(summary.total, 5);
        assert_eq!(summary.passed, 5);
        assert_eq!(summary.failed, 0);
    }
    #[test]
    fn test_parse_vitest_summary_with_skipped() {
        let parser = NpmParser::new();
        let summary = parser
            .parse_vitest_summary("      Tests  1 failed | 3 passed | 2 skipped (6)")
            .expect("summary should parse");

        assert_eq!(summary.total, 6);
        assert_eq!(summary.passed, 3);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.ignored, 2);
    }
    /// Regression test: piped Vitest output carries no per-case lines, so the
    /// summary is the only signal that tests failed.
    #[test]
    fn test_parse_test_output_non_tty_vitest() {
        let parser = NpmParser::new();
        let output = " Test Files  1 failed (1)\n      Tests  2 failed | 2 passed (4)\n   Duration  2.32s\n";
        let parsed = <NpmParser as TestOutputParser>::parse_test_output(&parser, output);

        let summary = parsed.test_summary.expect("summary should be detected");
        assert_eq!(summary.failed, 2, "failures must survive the file-count line");
        assert_eq!(summary.passed, 2);
        assert_eq!(summary.total, 4);
    }
    const PLAYWRIGHT_SAMPLE: &str = r#"{
  "config": { "rootDir": "/app" },
  "suites": [{
    "title": "checkout.spec.ts",
    "specs": [{
      "title": "applies coupon",
      "tests": [{
        "projectName": "chromium",
        "results": [{ "status": "passed", "duration": 120 }]
      }]
    }, {
      "title": "rejects expired coupon",
      "tests": [{
        "projectName": "chromium",
        "results": [{ "status": "failed", "duration": 250, "error": { "message": "expected 10 to be 20", "stack": "at checkout.spec.ts:12" } }]
      }]
    }, {
      "title": "skips gift wrap",
      "tests": [{
        "projectName": "firefox",
        "results": [{ "status": "skipped" }]
      }]
    }]
  }],
  "stats": { "expected": 1, "unexpected": 1, "skipped": 1 }
}"#;
    #[test]
    fn test_parse_playwright_json_summary() {
        let parser = NpmParser::new();
        let result = parser
            .parse_playwright_json(PLAYWRIGHT_SAMPLE)
            .expect("playwright JSON should be detected");
        let summary = result.test_summary.expect("summary should be present");
        assert_eq!(summary.total, 3);
        assert_eq!(summary.passed, 1);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.ignored, 1);
    }
    #[test]
    fn test_parse_playwright_json_names_and_status() {
        let parser = NpmParser::new();
        let result = parser
            .parse_playwright_json(PLAYWRIGHT_SAMPLE)
            .expect("playwright JSON should be detected");
        assert_eq!(result.passed_tests.len(), 1);
        assert_eq!(result.failed_tests.len(), 1);
        assert_eq!(result.ignored_tests.len(), 1);

        assert_eq!(
            result.passed_tests[0].name,
            "checkout.spec.ts › applies coupon (chromium)"
        );
        assert!(matches!(
            result.failed_tests[0].status,
            TestStatus::Failed
        ));
        assert_eq!(
            result.failed_tests[0].failure_details.as_deref(),
            Some("expected 10 to be 20")
        );
        assert!(matches!(
            result.ignored_tests[0].status,
            TestStatus::Ignored(_)
        ));
    }
    #[test]
    fn test_parse_playwright_json_execution_time_seconds() {
        let parser = NpmParser::new();
        let result = parser
            .parse_playwright_json(PLAYWRIGHT_SAMPLE)
            .expect("playwright JSON should be detected");
        // 120 ms -> 0.12 s, 250 ms -> 0.25 s
        assert!((result.passed_tests[0].execution_time.unwrap() - 0.12).abs() < 1e-9);
        assert!((result.failed_tests[0].execution_time.unwrap() - 0.25).abs() < 1e-9);
    }
    #[test]
    fn test_parse_playwright_json_timed_out_is_failed() {
        let parser = NpmParser::new();
        let json = r#"{
  "suites": [{ "title": "s.spec.ts", "specs": [{ "title": "slow", "tests": [
    { "projectName": "chromium", "results": [{ "status": "timedOut", "duration": 1000, "error": { "message": "Timeout 1000ms exceeded" } }] }
  ] }] }],
  "stats": { "expected": 0, "unexpected": 1, "skipped": 0 }
}"#;
        let result = parser
            .parse_playwright_json(json)
            .expect("playwright JSON should be detected");
        assert_eq!(result.failed_tests.len(), 1);
        assert_eq!(
            result.failed_tests[0].failure_details.as_deref(),
            Some("Timeout 1000ms exceeded")
        );
    }
    #[test]
    fn test_parse_playwright_json_rejects_jest_shape() {
        let parser = NpmParser::new();
        let jest = r#"{"numTotalTests": 1, "testResults": []}"#;
        assert!(parser.parse_playwright_json(jest).is_none());
    }
    #[test]
    fn test_parse_test_output_dispatches_playwright() {
        let parser = NpmParser::new();
        let result = <NpmParser as TestOutputParser>::parse_test_output(&parser, PLAYWRIGHT_SAMPLE);
        let summary = result.test_summary.expect("summary should be present");
        assert_eq!(summary.failed, 1);
        assert_eq!(result.failed_tests.len(), 1);
    }
    #[test]
    fn test_parse_tap_output() {
        let parser = NpmParser::new();
        let output = "\
TAP version 13
ok 1 - adds numbers
not ok 2 - rejects bad input
ok 3 - skipped case # SKIP not ready
1..3
# tests 3
# pass 1
# fail 1
# skip 1
";
        let parsed = <NpmParser as TestOutputParser>::parse_test_output(&parser, output);
        assert_eq!(parsed.passed_tests.len(), 1);
        assert_eq!(parsed.failed_tests.len(), 1);
        assert_eq!(parsed.ignored_tests.len(), 1);
        let summary = parsed.test_summary.expect("TAP summary should be present");
        assert_eq!(summary.total, 3);
        assert_eq!(summary.passed, 1);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.ignored, 1);
    }
    #[test]
    fn test_parse_tap_ignores_non_tap_output() {
        let parser = NpmParser::new();
        assert!(parser.parse_tap_output("PASS src/a.test.js\n").is_none());
    }
}
