//! Ninja Output Parser
//! Parses Ninja build-executor diagnostics plus backend compiler diagnostics.

use crate::core::{Issue, IssueLevel, Location, OutputParser, ParseResult};
use crate::plugins::cpp::parser::{CompilerType, CppParser};
use regex::Regex;

/// Parser for Ninja output.
///
/// Ninja emits its own messages as `ninja: error|fatal|warning: message`
/// (for example `ninja: error: loading 'build.ninja': No such file or
/// directory`). Actual compile errors come from the backend compiler as
/// `file:LINE:COL: error: message` and are parsed via `CppParser`.
///
/// `FAILED:` lines are treated as target-failure markers and are NOT turned
/// into standalone issues, because the real diagnostic follows them and would
/// otherwise be double counted.
pub struct NinjaParser {
    ninja_regex: Regex,
}

impl NinjaParser {
    pub fn new() -> Self {
        let ninja_regex = Regex::new(r"^\s*ninja:\s*(?P<sev>error|fatal|warning):\s*(?P<msg>.*)$")
            .unwrap();
        Self { ninja_regex }
    }

    fn detect_compiler_type(&self, output: &str) -> CompilerType {
        CppParser::detect_compiler_type(output)
    }
}

impl Default for NinjaParser {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputParser for NinjaParser {
    fn parse(&self, output: &str) -> ParseResult<Vec<Issue>> {
        let mut issues = Vec::new();

        // Ninja's own diagnostics.
        for line in output.lines() {
            if let Some(caps) = self.ninja_regex.captures(line) {
                let severity = caps.name("sev").map(|m| m.as_str()).unwrap_or("error");
                let message = caps.name("msg").map(|m| m.as_str().trim()).unwrap_or("");

                let (level, code) = match severity {
                    "warning" => (IssueLevel::Warning, "Ninja Warning"),
                    _ => (IssueLevel::Error, "Ninja Error"),
                };

                issues.push(
                    Issue::new(level, message, Location::new("ninja")).with_code(code),
                );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ninja_loading_error() {
        let parser = NinjaParser::new();
        let output = "ninja: error: loading 'build.ninja': No such file or directory";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        let issue = &issues[0];
        assert_eq!(issue.level, IssueLevel::Error);
        assert_eq!(issue.location.file_path, "ninja");
        assert!(issue.message.contains("build.ninja"));
        assert_eq!(issue.code.as_deref(), Some("Ninja Error"));
    }

    #[test]
    fn test_ninja_fatal_error() {
        let parser = NinjaParser::new();
        let output = "ninja: fatal: chdir to 'out': No such file or directory";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].level, IssueLevel::Error);
    }

    #[test]
    fn test_ninja_warning() {
        let parser = NinjaParser::new();
        let output = "ninja: warning: multiple rules generate foo";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].level, IssueLevel::Warning);
        assert_eq!(issues[0].code.as_deref(), Some("Ninja Warning"));
    }

    #[test]
    fn test_ninja_compiler_error_reused() {
        let parser = NinjaParser::new();
        let output = "../src/main.cpp:7:34: error: 'undefined_var' was not declared in this scope";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        let issue = &issues[0];
        assert_eq!(issue.level, IssueLevel::Error);
        assert_eq!(issue.location.file_path, "../src/main.cpp");
        assert_eq!(issue.location.line_number, Some(7));
        assert!(issue.code.is_none());
    }

    #[test]
    fn test_ninja_failed_line_not_counted() {
        let parser = NinjaParser::new();
        let output = "\
ninja: Entering directory `builddir'
[1/2] Compiling C++ object demo.p/src_main.cpp.o
FAILED: [code=1] demo.p/src_main.cpp.o
../src/main.cpp:7:34: error: 'undefined_var' was not declared in this scope
ninja: build stopped: subcommand failed.";
        let issues = parser.parse(output).data_or_default_owned();
        // Only the compiler error should be reported; FAILED/stopped are markers.
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].location.file_path, "../src/main.cpp");
    }

    #[test]
    fn test_ninja_empty_output() {
        let parser = NinjaParser::new();
        let issues = parser.parse("").data_or_default_owned();
        assert!(issues.is_empty());
    }
}
