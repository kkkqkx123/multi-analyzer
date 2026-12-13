//! Prisma CLI error block parsing.

use crate::core::utils::is_tui_border_line;
use crate::core::{Issue, IssueLevel, Location};
use super::NpmParser;

impl NpmParser {
    /// Parse Prisma CLI error blocks.
    ///
    /// Prisma prints errors as a standalone `Error: Pdddd` (or, in Prisma 6.x,
    /// `Error code: Pdddd`) line followed by message lines. Decorative
    /// TUI/box-drawing lines (e.g. `─`, `│`, `╭`) are skipped. Multiple blocks
    /// may appear.
    ///
    /// Returns all issues found starting at `start_index` plus the index of
    /// the first unconsumed line.
    pub(super) fn parse_prisma_errors(
        &self,
        lines: &[(Option<String>, String)],
        start_index: usize,
    ) -> (Vec<Issue>, usize) {
        let mut issues = Vec::new();
        let mut i = start_index;

        while i < lines.len() {
            let content = lines[i].1.trim();
            let Some(code) = Self::prisma_error_code(content) else {
                break;
            };

            i += 1; // consume the `Error: Pdddd` marker line

            // Collect every non-empty, non-decoration line as part of the
            // message body. Blank lines separate paragraphs but do not end the
            // block; the next `Error: Pdddd` marker does.
            let mut message_lines: Vec<String> = Vec::new();
            while i < lines.len() {
                let candidate = lines[i].1.trim();
                if Self::prisma_error_code(candidate).is_some() {
                    break; // next error block
                }
                if candidate.is_empty() || is_tui_border_line(candidate) {
                    i += 1;
                    continue;
                }
                message_lines.push(Self::clean_prisma_decoration(candidate));
                i += 1;
            }

            let message = if message_lines.is_empty() {
                format!("Prisma error {}", code)
            } else {
                message_lines.join("\n")
            };

            let location = Self::extract_prisma_location(&message)
                .unwrap_or_else(|| Location::new("schema.prisma"));
            issues.push(
                Issue::new(IssueLevel::Error, message, location).with_code(code),
            );
        }

        (issues, i)
    }

    /// Return the `Pdddd` code when `line` is a Prisma error marker.
    ///
    /// Two CLI spellings are recognized:
    /// - `Error: P1001`       (design-doc sample / older CLI)
    /// - `Error code: P1012`  (Prisma 6.x `validate` output)
    pub(super) fn prisma_error_code(line: &str) -> Option<String> {
        let re = regex::Regex::new(r"^Error(?:\s+code)?:\s*(P\d{4})\s*$").ok()?;
        let caps = re.captures(line.trim())?;
        Some(caps.get(1)?.as_str().to_string())
    }

    /// Remove residual ASCII-art symbols from a Prisma message line.
    pub(super) fn clean_prisma_decoration(line: &str) -> String {
        let cleaned = line
            .trim_start_matches(|c: char| matches!(c, '│' | '┃' | '>' | '*' | '•'))
            .trim();
        cleaned.to_string()
    }

    /// Extract a `(file:line)` location hint from a Prisma message, if present.
    pub(super) fn extract_prisma_location(message: &str) -> Option<Location> {
        let re = regex::Regex::new(r"(?:(\S+\.\w+):(\d+))").ok()?;
        let caps = re.captures(message)?;
        let file = caps.get(1)?.as_str();
        let line: u32 = caps.get(2)?.as_str().parse().ok()?;
        Some(Location::new(file).with_line(line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{IssueLevel, OutputParser};

    #[test]
    fn test_parse_prisma_single_error() {
        let parser = NpmParser::new();
        let output = "\
Error: P1001

Can't reach database server at `localhost:5432`

Please make sure your database server is running at `localhost:5432`.
";
        let lines: Vec<(Option<String>, String)> = output
            .lines()
            .map(|l| (None, l.to_string()))
            .collect();
        let (issues, _) = parser.parse_prisma_errors(&lines, 0);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code.as_deref(), Some("P1001"));
        assert_eq!(issues[0].level, IssueLevel::Error);
        assert!(issues[0].message.contains("Can't reach database server"));
        assert!(issues[0].message.contains("localhost:5432"));
    }
    #[test]
    fn test_parse_prisma_multiple_errors_with_decoration() {
        let parser = NpmParser::new();
        let output = "\
Error: P1001
│
│ Can't reach database server at `localhost:5432`
╰─────────────────
Error: P4000

Introspection failed: The database schema is not healthy:

  - The `User` table has a column `email` with a type Prisma does not support.
";
        let lines: Vec<(Option<String>, String)> = output
            .lines()
            .map(|l| (None, l.to_string()))
            .collect();
        let (issues, _) = parser.parse_prisma_errors(&lines, 0);
        assert_eq!(issues.len(), 2, "both error blocks should be captured");
        assert!(issues.iter().any(|i| i.code.as_deref() == Some("P1001")));
        assert!(issues.iter().any(|i| i.code.as_deref() == Some("P4000")));
        let p1001 = issues.iter().find(|i| i.code.as_deref() == Some("P1001")).unwrap();
        // The `│ ` prefix is stripped from the message line.
        assert!(p1001.message.contains("Can't reach database server"));
        assert!(!p1001.message.contains('│'));
        assert!(issues
            .iter()
            .any(|i| i.message.contains("Introspection failed")));
    }
    #[test]
    fn test_parse_prisma_location_hint() {
        let parser = NpmParser::new();
        let output = "\
Error: P1012

Validation error: Type `Foo` does not exist at schema.prisma:15
";
        let lines: Vec<(Option<String>, String)> = output
            .lines()
            .map(|l| (None, l.to_string()))
            .collect();
        let (issues, _) = parser.parse_prisma_errors(&lines, 0);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].location.file_path, "schema.prisma");
        assert_eq!(issues[0].location.line_number, Some(15));
    }
    #[test]
    fn test_parse_prisma_via_full_parse() {
        let parser = NpmParser::new();
        let output = "\
Error: P1001

Can't reach database server at `localhost:5432`
";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code.as_deref(), Some("P1001"));
        assert!(matches!(issues[0].level, IssueLevel::Error));
    }
    #[test]
    fn test_parse_prisma_6_error_code_spelling() {
        // Prisma 6.x `validate` emits `Error code: P1012` followed by a
        // schema location hint in `file:line` form.
        let parser = NpmParser::new();
        let output = "\
Prisma schema loaded from prisma/schema.prisma

Error: Prisma schema validation - (validate wasm)
Error code: P1012
error: Type \"DoesNotExist\" is neither a built-in type.
  -->  prisma/schema.prisma:20
   |
19 |   authorId Int
20 |   missing  DoesNotExist
   |

Validation Error Count: 1
";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1, "the P1012 block should be captured");
        assert_eq!(issues[0].code.as_deref(), Some("P1012"));
        assert_eq!(issues[0].level, IssueLevel::Error);
        assert_eq!(issues[0].location.file_path, "prisma/schema.prisma");
        assert_eq!(issues[0].location.line_number, Some(20));
    }
}
