//! Scala Output Parser
//! Parses the diagnostics emitted by the Scala compiler (`scalac`) as well as
//! the `sbt` `[error]` / `[warn]` prefixed output.
//!
//! Real scalac output looks like:
//!
//! ```text
//! src/main/scala/App.scala:5: error: type mismatch;
//!  found   : String("not an int")
//!  required: Int
//!     val n: Int = "not an int"
//!                  ^
//! 2 errors
//! ```
//!
//! Note that scalac 2.13 reports a line number but no column. The `found` /
//! `required` lines are continuation context for the preceding diagnostic and
//! are merged into its message. The trailing `N errors` / `N warnings` line is
//! a summary, not a diagnostic.
//!
//! `sbt` re-emits these lines with a `[error]` / `[warn]` prefix and without the
//! inner `error:` token, e.g. `[error] /path/App.scala:5: type mismatch;`.

use crate::core::{Issue, IssueLevel, Location, OutputParser, ParseResult};
use std::collections::HashSet;
use std::sync::OnceLock;

pub struct ScalaParser;

impl ScalaParser {
    pub fn new() -> Self {
        Self
    }

    /// `file.scala:line:` optional `:col` then `error|warning: message`
    fn standard_regex() -> &'static regex::Regex {
        static RE: OnceLock<regex::Regex> = OnceLock::new();
        RE.get_or_init(|| {
            regex::Regex::new(
                r"^(.+?\.scala):(\d+):(?:(\d+):)?\s*(error|warning):\s*(.*)$",
            )
            .expect("valid scalac diagnostic regex")
        })
    }

    /// sbt stripped form: `file.scala:line:` optional `:col` then plain `message`
    /// (the level comes from the `[error]`/`[warn]` prefix).
    fn sbt_regex() -> &'static regex::Regex {
        static RE: OnceLock<regex::Regex> = OnceLock::new();
        RE.get_or_init(|| {
            regex::Regex::new(r"^(.+?\.scala):(\d+):(?:(\d+):)?\s*(.*)$")
                .expect("valid sbt diagnostic regex")
        })
    }

    /// Strip an optional `[error]` / `[warn]` / `[warning]` prefix, returning
    /// the level the prefix implies (if any) and the remainder.
    fn strip_prefix(line: &str) -> (Option<IssueLevel>, &str) {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("[error]") {
            (Some(IssueLevel::Error), rest.trim_start())
        } else if let Some(rest) = t.strip_prefix("[warn]") {
            (Some(IssueLevel::Warning), rest.trim_start())
        } else if let Some(rest) = t.strip_prefix("[warning]") {
            (Some(IssueLevel::Warning), rest.trim_start())
        } else {
            (None, line)
        }
    }

    fn parse_line(&self, raw: &str) -> Option<Issue> {
        let (prefix_level, _) = Self::strip_prefix(raw);
        let line = raw.trim_end();

        // 1. Direct scalac diagnostic (no build-tool prefix).
        if prefix_level.is_none() {
            if let Some(caps) = Self::standard_regex().captures(line) {
                return Self::build_from_standard(&caps, None);
            }
            return None;
        }

        // 2. Prefixed: strip and re-check both formats.
        let (_, rest) = Self::strip_prefix(line);
        let rest = rest.trim_end();
        if let Some(caps) = Self::standard_regex().captures(rest) {
            return Self::build_from_standard(&caps, prefix_level.clone());
        }
        if let Some(caps) = Self::sbt_regex().captures(rest) {
            let file = caps.get(1)?.as_str().to_string();
            let line_no: u32 = caps.get(2)?.as_str().parse().ok()?;
            let col: Option<u32> = caps.get(3).and_then(|m| m.as_str().parse().ok());
            let msg = caps.get(4)?.as_str().trim().to_string();
            if msg.is_empty() {
                return None;
            }
            let level = prefix_level.unwrap_or(IssueLevel::Error);
            let mut location = Location::new(file).with_line(line_no);
            if let Some(c) = col {
                location = location.with_column(c);
            }
            return Some(Issue::new(level, msg, location));
        }
        None
    }

    fn build_from_standard(
        caps: &regex::Captures,
        prefix_level: Option<IssueLevel>,
    ) -> Option<Issue> {
        let file = caps.get(1)?.as_str().to_string();
        let line_no: u32 = caps.get(2)?.as_str().parse().ok()?;
        let col: Option<u32> = caps.get(3).and_then(|m| m.as_str().parse().ok());
        let level = match caps.get(4).map(|m| m.as_str()) {
            Some("warning") => IssueLevel::Warning,
            Some(_) => IssueLevel::Error,
            None => prefix_level.unwrap_or(IssueLevel::Error),
        };
        let msg = caps.get(5).map(|m| m.as_str().trim().to_string()).unwrap_or_default();
        let mut location = Location::new(file).with_line(line_no);
        if let Some(c) = col {
            location = location.with_column(c);
        }
        Some(Issue::new(level, msg, location))
    }

    /// True when a (prefix-stripped) line is a `found …` / `required …`
    /// continuation belonging to the preceding diagnostic.
    fn is_continuation(raw: &str) -> bool {
        let (_, rest) = Self::strip_prefix(raw);
        let t = rest.trim_start();
        t.starts_with("found") || t.starts_with("required")
    }
}

impl Default for ScalaParser {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputParser for ScalaParser {
    fn parse(&self, output: &str) -> ParseResult<Vec<Issue>> {
        let mut issues: Vec<Issue> = Vec::new();

        for raw in output.lines() {
            // Merge found/required continuation lines into the previous issue.
            if Self::is_continuation(raw) {
                let (_, rest) = Self::strip_prefix(raw);
                if let Some(last) = issues.last_mut() {
                    last.message.push('\n');
                    last.message.push_str(rest.trim());
                }
                continue;
            }

            if let Some(issue) = self.parse_line(raw) {
                issues.push(issue);
            }
        }

        // Exact de-duplication.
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
    fn test_parse_scalac_errors() {
        let output = "\
src/main/scala/App.scala:5: error: type mismatch;
 found   : String(\"not an int\")
 required: Int
    val n: Int = \"not an int\"
                 ^
src/main/scala/App.scala:6: error: type mismatch;
 found   : Int(42)
 required: String
    println(greet(42))
                  ^
2 errors
";
        let issues = ScalaParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 2, "the '2 errors' summary must not be an issue");
        assert_eq!(issues[0].level, IssueLevel::Error);
        assert_eq!(issues[0].location.file_path, "src/main/scala/App.scala");
        assert_eq!(issues[0].location.line_number, Some(5));
        assert!(issues[0].message.contains("type mismatch"));
        assert!(issues[0].message.contains("String(\"not an int\")"));
        assert!(issues[0].message.contains("required"));
        assert_eq!(issues[1].location.line_number, Some(6));
    }

    #[test]
    fn test_parse_scalac_warning() {
        let output = "\
src/main/scala/App.scala:3: warning: method foo is deprecated
    foo()
    ^
";
        let issues = ScalaParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].level, IssueLevel::Warning);
        assert_eq!(issues[0].location.line_number, Some(3));
    }

    #[test]
    fn test_parse_scalac_with_column() {
        // Some wrappers/tools include a column; the regex tolerates it.
        let output = "src/App.scala:10:5: error: value foo is not a member\n";
        let issues = ScalaParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].location.line_number, Some(10));
        assert_eq!(issues[0].location.column_number, Some(5));
    }

    #[test]
    fn test_parse_sbt_prefixed_output() {
        let output = "\
[info] compiling 1 Scala source to /proj/target/scala-2.13/classes ...
[error] /proj/src/main/scala/App.scala:5: type mismatch;
[error]  found   : String(\"x\")
[error]  required: Int
[error]     val n: Int = \"x\"
[error]     ^
[error] one error found
[error] (Compile / compileIncremental) Compilation failed
";
        let issues = ScalaParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1, "sbt wrapper noise must not create extra issues");
        assert_eq!(issues[0].level, IssueLevel::Error);
        assert_eq!(issues[0].location.file_path, "/proj/src/main/scala/App.scala");
        assert_eq!(issues[0].location.line_number, Some(5));
        assert!(issues[0].message.contains("type mismatch"));
    }

    #[test]
    fn test_sbt_prefixed_warning() {
        let output = "[warn] /proj/App.scala:7: unused import\n";
        let issues = ScalaParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].level, IssueLevel::Warning);
        assert_eq!(issues[0].location.line_number, Some(7));
    }

    #[test]
    fn test_summary_and_noise_ignored() {
        let output = "\
[info] welcome to sbt
[success] Total time: 1 s
1 error found
";
        let issues = ScalaParser::new().parse(output).data_or_default_owned();
        assert!(issues.is_empty());
    }

    #[test]
    fn test_deduplicates_duplicate_diagnostics() {
        let output = "\
src/App.scala:5: error: type mismatch;
src/App.scala:5: error: type mismatch;
";
        let issues = ScalaParser::new().parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
    }

    #[test]
    fn test_parse_empty_output() {
        let result = ScalaParser::new().parse("");
        assert!(result.is_full());
        assert!(result.data().unwrap().is_empty());
    }
}
