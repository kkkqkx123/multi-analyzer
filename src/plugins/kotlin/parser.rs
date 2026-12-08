//! Kotlin Output Parser
//! Parses the diagnostics emitted by the Kotlin compiler (`kotlinc`) as well as
//! the Gradle Kotlin plugin (`e:` / `w:` prefixed lines).
//!
//! Real kotlinc output looks like:
//!
//! ```text
//! src/Main.kt:6:18: error: initializer type mismatch: expected 'kotlin.Int', actual 'kotlin.String'.
//!     val n: Int = "not an int"
//!                  ^^^^^^^^^^^^
//! src/Warn.kt:5:13: warning: 'fun oldGreet(s: String): String' is deprecated.
//! ```
//!
//! The source line and the `^^^` caret line that follow a diagnostic are its
//! context and must be ignored (they never match the diagnostic regex).

use crate::core::{Issue, IssueLevel, Location, OutputParser, ParseResult};
use std::collections::HashSet;
use std::sync::OnceLock;

pub struct KotlinParser;

impl KotlinParser {
    pub fn new() -> Self {
        Self
    }

    /// `file.kt:line:col: error|warning: message`
    fn standard_regex() -> &'static regex::Regex {
        static RE: OnceLock<regex::Regex> = OnceLock::new();
        RE.get_or_init(|| {
            regex::Regex::new(r"^(.+?\.kt):(\d+):(\d+):\s*(error|warning):\s*(.*)$")
                .expect("valid kotlinc diagnostic regex")
        })
    }

    /// Gradle KGP new format: `e: file:///abs/Main.kt:6:18 message`
    fn kgp_new_regex() -> &'static regex::Regex {
        static RE: OnceLock<regex::Regex> = OnceLock::new();
        RE.get_or_init(|| {
            regex::Regex::new(r"^([ew]):\s*(?:file://)?(.+?\.kt):(\d+):(\d+)\s+(.*)$")
                .expect("valid KGP new-format regex")
        })
    }

    /// Gradle KGP legacy format: `e: /abs/Main.kt: (6, 18): message`
    fn kgp_old_regex() -> &'static regex::Regex {
        static RE: OnceLock<regex::Regex> = OnceLock::new();
        RE.get_or_init(|| {
            regex::Regex::new(r"^([ew]):\s*(.+?\.kt):\s*\((\d+),\s*(\d+)\):\s*(.*)$")
                .expect("valid KGP old-format regex")
        })
    }

    fn level_from_token(token: &str) -> IssueLevel {
        if token.eq_ignore_ascii_case("warning") || token.eq_ignore_ascii_case("w") {
            IssueLevel::Warning
        } else {
            IssueLevel::Error
        }
    }

    /// Try to parse a single line as a Kotlin diagnostic.
    fn parse_line(&self, line: &str) -> Option<Issue> {
        let line = line.trim_end();

        if let Some(caps) = Self::standard_regex().captures(line) {
            let file = caps.get(1)?.as_str().to_string();
            let line_no: u32 = caps.get(2)?.as_str().parse().ok()?;
            let col: u32 = caps.get(3)?.as_str().parse().ok()?;
            let level = Self::level_from_token(caps.get(4)?.as_str());
            let msg = caps.get(5)?.as_str().trim().to_string();
            return Some(Issue::new(
                level,
                msg,
                Location::new(file).with_line(line_no).with_column(col),
            ));
        }

        if let Some(caps) = Self::kgp_new_regex().captures(line) {
            let level = Self::level_from_token(caps.get(1)?.as_str());
            let file = caps.get(2)?.as_str().to_string();
            let line_no: u32 = caps.get(3)?.as_str().parse().ok()?;
            let col: u32 = caps.get(4)?.as_str().parse().ok()?;
            let msg = caps.get(5)?.as_str().trim().to_string();
            return Some(Issue::new(
                level,
                msg,
                Location::new(file).with_line(line_no).with_column(col),
            ));
        }

        if let Some(caps) = Self::kgp_old_regex().captures(line) {
            let level = Self::level_from_token(caps.get(1)?.as_str());
            let file = caps.get(2)?.as_str().to_string();
            let line_no: u32 = caps.get(3)?.as_str().parse().ok()?;
            let col: u32 = caps.get(4)?.as_str().parse().ok()?;
            let msg = caps.get(5)?.as_str().trim().to_string();
            return Some(Issue::new(
                level,
                msg,
                Location::new(file).with_line(line_no).with_column(col),
            ));
        }

        None
    }
}

impl Default for KotlinParser {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputParser for KotlinParser {
    fn parse(&self, output: &str) -> ParseResult<Vec<Issue>> {
        let mut issues = Vec::new();
        for line in output.lines() {
            if let Some(issue) = self.parse_line(line) {
                issues.push(issue);
            }
        }

        // Exact de-duplication: the same diagnostic may be echoed by both the
        // compiler and a wrapping build tool.
        let mut seen: HashSet<(IssueLevel, String, Option<u32>, Option<u32>, String)> =
            HashSet::new();
        issues.retain(|i| {
            seen.insert((
                i.level.clone(),
                i.location.file_path.clone(),
                i.location.line_number,
                i.location.column_number,
                i.message.clone(),
            ))
        });

        ParseResult::Full(issues)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_kotlinc_errors() {
        let output = "\
src/Main.kt:6:18: error: initializer type mismatch: expected 'kotlin.Int', actual 'kotlin.String'.
    val n: Int = \"not an int\"
                 ^^^^^^^^^^^^
src/Main.kt:7:19: error: argument type mismatch: actual type is 'kotlin.Int', but 'kotlin.String' was expected.
    println(greet(42))
                  ^^
";
        let issues = KotlinParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].level, IssueLevel::Error);
        assert_eq!(issues[0].location.file_path, "src/Main.kt");
        assert_eq!(issues[0].location.line_number, Some(6));
        assert_eq!(issues[0].location.column_number, Some(18));
        assert!(issues[0].message.contains("initializer type mismatch"));
        assert_eq!(issues[1].location.line_number, Some(7));
        assert_eq!(issues[1].location.column_number, Some(19));
    }

    #[test]
    fn test_parse_kotlinc_warning() {
        let output = "\
src/Warn.kt:5:13: warning: 'fun oldGreet(s: String): String' is deprecated. use newGreet instead.
    println(oldGreet(\"x\"))
            ^^^^^^^^
";
        let issues = KotlinParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].level, IssueLevel::Warning);
        assert_eq!(issues[0].location.line_number, Some(5));
        assert_eq!(issues[0].location.column_number, Some(13));
    }

    #[test]
    fn test_context_lines_are_not_issues() {
        // Source lines and caret lines must not be reported as issues.
        let output = "\
src/Main.kt:6:18: error: initializer type mismatch
    val n: Int = \"x\"
    ^^^^^^^^
                 ^^^^
";
        let issues = KotlinParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
    }

    #[test]
    fn test_parse_gradle_kgp_new_format() {
        let output = "e: file:///work/src/main/kotlin/App.kt:10:5 unresolved reference: foo\n";
        let issues = KotlinParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].level, IssueLevel::Error);
        assert_eq!(issues[0].location.file_path, "/work/src/main/kotlin/App.kt");
        assert_eq!(issues[0].location.line_number, Some(10));
        assert_eq!(issues[0].location.column_number, Some(5));
        assert!(issues[0].message.contains("unresolved reference"));
    }

    #[test]
    fn test_parse_gradle_kgp_old_format() {
        let output = "w: /work/App.kt: (3, 9): variable 'x' is never used\n";
        let issues = KotlinParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].level, IssueLevel::Warning);
        assert_eq!(issues[0].location.line_number, Some(3));
        assert_eq!(issues[0].location.column_number, Some(9));
    }

    #[test]
    fn test_deduplicates_duplicate_diagnostics() {
        let output = "\
src/Main.kt:6:18: error: initializer type mismatch
src/Main.kt:6:18: error: initializer type mismatch
";
        let issues = KotlinParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
    }

    #[test]
    fn test_parse_empty_output() {
        let result = KotlinParser::new().parse("");
        assert!(result.is_full());
        assert!(result.data().unwrap().is_empty());
    }

    #[test]
    fn test_non_diagnostic_lines_ignored() {
        let output = "\
info: kotlinc-jvm 2.0.21 (JRE 17)
warning: some compiler flag
BUILD SUCCESSFUL
";
        let issues = KotlinParser::new().parse(output).data_or_default_owned();
        // "warning: some compiler flag" has no file:line:col prefix → ignored.
        assert_eq!(issues.len(), 0);
    }
}
