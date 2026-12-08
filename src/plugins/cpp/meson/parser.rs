//! Meson Output Parser
//! Parses Meson build-system diagnostics plus backend compiler diagnostics.

use crate::core::{Issue, IssueLevel, Location, OutputParser, ParseResult};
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
