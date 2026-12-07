//! Ty Output Parser
//! Parses `ty check` output in both concise and full formats.
//!
//! Concise format (default for this plugin):
//!   file.py:10:5: error[invalid-assignment] Object of type `int` is not assignable to `str`
//!
//! Full format (supported for compatibility):
//!   error[invalid-assignment]: Object of type `int` is not assignable to `str`
//!    --> file.py:10:5

use crate::core::{Issue, IssueLevel, Location, OutputParser, ParseResult};
use regex::Regex;
use std::sync::OnceLock;

/// `file:line:column: level[rule] message`
fn concise_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?P<file>.+?):(?P<line>\d+):(?P<col>\d+):\s*(?P<level>error|warning|info|note)(?:\[(?P<code>[^\]]+)\])?\s*:?\s*(?P<message>.*)$",
        )
        .expect("concise regex must compile")
    })
}

/// `level[rule]: message` (full format diagnostic header)
fn full_header_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?P<level>error|warning|info|note)(?:\[(?P<code>[^\]]+)\])?:\s*(?P<message>.*)$",
        )
        .expect("full header regex must compile")
    })
}

/// ` --> file:line[:column]` (full format location line)
fn arrow_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*-->\s+(?P<file>.+?):(?P<line>\d+)(?::(?P<col>\d+))?")
            .expect("arrow regex must compile")
    })
}

fn to_level(text: &str) -> IssueLevel {
    match text {
        "warning" => IssueLevel::Warning,
        "info" | "note" => IssueLevel::Info,
        _ => IssueLevel::Error,
    }
}

fn build_issue(
    level: IssueLevel,
    code: Option<&str>,
    message: &str,
    location: Location,
) -> Issue {
    let mut issue = Issue::new(level, message.trim(), location);
    if let Some(code) = code {
        if !code.is_empty() {
            issue = issue.with_code(code);
        }
    }
    issue
}

pub struct TyParser;

impl TyParser {
    pub fn new() -> Self {
        Self
    }

    /// Parse one concise-format diagnostic line.
    fn parse_concise_line(&self, line: &str) -> Option<Issue> {
        let trimmed = line.trim();
        let caps = concise_re().captures(trimmed)?;
        let line_num = caps.name("line")?.as_str().parse::<u32>().ok()?;
        let col_num = caps.name("col")?.as_str().parse::<u32>().ok()?;
        let file = caps.name("file")?.as_str().trim();
        if file.is_empty() {
            return None;
        }

        let location = Location::new(file)
            .with_line(line_num)
            .with_column(col_num);

        Some(build_issue(
            to_level(caps.name("level")?.as_str()),
            caps.name("code").map(|m| m.as_str()),
            caps.name("message").map(|m| m.as_str()).unwrap_or(""),
            location,
        ))
    }

    /// Parse a full-format diagnostic header into (level, rule code, message).
    fn parse_full_header(line: &str) -> Option<(IssueLevel, Option<String>, String)> {
        let caps = full_header_re().captures(line.trim())?;
        let level = to_level(caps.name("level")?.as_str());
        let code = caps.name("code").map(|m| m.as_str().to_string());
        let message = caps.name("message").map(|m| m.as_str()).unwrap_or("");
        if message.trim().is_empty() {
            return None;
        }
        Some((level, code, message.trim().to_string()))
    }

    /// Parse a full-format `--> file:line:col` location line.
    fn parse_arrow_location(line: &str) -> Option<Location> {
        let caps = arrow_re().captures(line)?;
        let file = caps.name("file")?.as_str().trim();
        if file.is_empty() {
            return None;
        }
        let line_num = caps.name("line")?.as_str().parse::<u32>().ok()?;
        let mut location = Location::new(file).with_line(line_num);
        if let Some(col) = caps.name("col") {
            if let Ok(col_num) = col.as_str().parse::<u32>() {
                location = location.with_column(col_num);
            }
        }
        Some(location)
    }

    /// Lines that are known not to carry a diagnostic.
    fn is_decoration_line(&self, line: &str) -> bool {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return true;
        }
        let lower = trimmed.to_lowercase();
        if lower.starts_with("found ") && lower.contains("diagnostic") {
            return true;
        }
        if lower == "all checks passed!" {
            return true;
        }
        if trimmed.starts_with("-->") || trimmed.starts_with('|') {
            return true;
        }
        // Source excerpts such as "4 | result: str = add(1, 2)" or
        // "  |         ---   ^^^^^ Incompatible value of type `int`".
        if trimmed.contains(" | ") {
            return true;
        }
        // Underlines such as "^^^^  Expected `str`".
        if trimmed
            .chars()
            .all(|c| c == '^' || c == '-' || c == ' ' || c == '|')
        {
            return true;
        }
        false
    }
}

impl Default for TyParser {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputParser for TyParser {
    fn parse(&self, output: &str) -> ParseResult<Vec<Issue>> {
        let mut issues = Vec::new();
        let mut pending: Option<(IssueLevel, Option<String>, String)> = None;
        let mut unknown = 0usize;

        for line in output.lines() {
            if let Some(issue) = self.parse_concise_line(line) {
                if let Some((level, code, message)) = pending.take() {
                    issues.push(build_issue(
                        level,
                        code.as_deref(),
                        &message,
                        Location::new("unknown"),
                    ));
                }
                issues.push(issue);
                continue;
            }

            if let Some(header) = Self::parse_full_header(line) {
                if let Some((level, code, message)) = pending.take() {
                    issues.push(build_issue(
                        level,
                        code.as_deref(),
                        &message,
                        Location::new("unknown"),
                    ));
                }
                pending = Some(header);
                continue;
            }

            if let Some(location) = Self::parse_arrow_location(line) {
                if let Some((level, code, message)) = pending.take() {
                    issues.push(build_issue(level, code.as_deref(), &message, location));
                }
                continue;
            }

            if self.is_decoration_line(line) {
                continue;
            }

            unknown += 1;
        }

        if let Some((level, code, message)) = pending.take() {
            issues.push(build_issue(
                level,
                code.as_deref(),
                &message,
                Location::new("unknown"),
            ));
        }

        if unknown == 0 {
            ParseResult::Full(issues)
        } else {
            ParseResult::Degraded(
                issues,
                vec![format!("Ty: {} lines could not be parsed", unknown)],
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_concise_error() {
        let parser = TyParser::new();
        let line =
            "main.py:4:15: error[invalid-assignment] Object of type `int` is not assignable to `str`";
        let issue = parser.parse_concise_line(line).expect("should parse");

        assert_eq!(issue.location.file_path, "main.py");
        assert_eq!(issue.location.line_number, Some(4));
        assert_eq!(issue.location.column_number, Some(15));
        assert_eq!(issue.level, IssueLevel::Error);
        assert_eq!(issue.code.as_deref(), Some("invalid-assignment"));
        assert!(issue.message.starts_with("Object of type"));
    }

    #[test]
    fn test_parse_concise_warning() {
        let parser = TyParser::new();
        let line = "utils.py:3:21: warning[invalid-assignment] Object of type `list[int]` is not assignable";
        let issue = parser.parse_concise_line(line).expect("should parse");

        assert_eq!(issue.level, IssueLevel::Warning);
        assert_eq!(issue.code.as_deref(), Some("invalid-assignment"));
    }

    #[test]
    fn test_parse_concise_message_with_colon() {
        let parser = TyParser::new();
        let line = "main.py:10:7: error[invalid-argument-type] Argument is incorrect: Expected `str`, found `Literal[42]`";
        let issue = parser.parse_concise_line(line).expect("should parse");

        assert_eq!(
            issue.message,
            "Argument is incorrect: Expected `str`, found `Literal[42]`"
        );
    }

    #[test]
    fn test_parse_concise_windows_path() {
        let parser = TyParser::new();
        let line = r"C:\work\src\main.py:12:3: error[unresolved-reference] Name `x` used when not defined";
        let issue = parser.parse_concise_line(line).expect("should parse");

        assert_eq!(issue.location.file_path, r"C:\work\src\main.py");
        assert_eq!(issue.location.line_number, Some(12));
    }

    #[test]
    fn test_parse_concise_without_code() {
        let parser = TyParser::new();
        let line = "main.py:1:1: error: invalid syntax";
        let issue = parser.parse_concise_line(line).expect("should parse");

        assert_eq!(issue.level, IssueLevel::Error);
        assert!(issue.code.is_none());
        assert_eq!(issue.message, "invalid syntax");
    }

    #[test]
    fn test_parse_full_format() {
        let parser = TyParser::new();
        let output = "\
error[invalid-assignment]: Object of type `int` is not assignable to `str`
 --> main.py:4:15
  |
4 | result: str = add(1, 2)
  |         ---   ^^^^^^^^^ Incompatible value of type `int`

info: Function defined here
 --> main.py:7:5
  |
7 | def greet(name: str) -> None:
";
        let issues = match parser.parse(output) {
            ParseResult::Full(issues) => issues,
            other => panic!("Expected Full result, got tier {}", other.tier()),
        };

        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].level, IssueLevel::Error);
        assert_eq!(issues[0].code.as_deref(), Some("invalid-assignment"));
        assert_eq!(issues[0].location.file_path, "main.py");
        assert_eq!(issues[0].location.line_number, Some(4));
        assert_eq!(issues[1].level, IssueLevel::Info);
        assert_eq!(issues[1].location.line_number, Some(7));
    }

    #[test]
    fn test_parse_full_output_with_summary() {
        let parser = TyParser::new();
        let output = "\
main.py:4:15: error[invalid-assignment] Object of type `int` is not assignable to `str`
main.py:5:11: error[unresolved-reference] Name `undefined_name` used when not defined
Found 2 diagnostics
";
        let issues = match parser.parse(output) {
            ParseResult::Full(issues) => issues,
            other => panic!("Expected Full result, got tier {}", other.tier()),
        };

        assert_eq!(issues.len(), 2);
        assert!(issues.iter().all(|i| i.level == IssueLevel::Error));
    }

    #[test]
    fn test_parse_empty_output() {
        let parser = TyParser::new();
        let issues = match parser.parse("All checks passed!\n") {
            ParseResult::Full(issues) => issues,
            other => panic!("Expected Full result, got tier {}", other.tier()),
        };

        assert!(issues.is_empty());
    }

    #[test]
    fn test_parse_degraded_on_unknown_lines() {
        let parser = TyParser::new();
        let output = "some unexpected output\nmain.py:1:1: error[invalid-syntax] Expected `)`\n";
        let result = parser.parse(output);

        assert!(!result.is_full());
        assert_eq!(result.warnings().len(), 1);
        assert_eq!(result.data_or_default(vec![]).len(), 1);
    }
}
