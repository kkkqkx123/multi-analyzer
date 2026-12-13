//! ESLint output parsing (stylish text format and `--format json`).

use crate::core::{Issue, IssueLevel, Location};
use super::NpmParser;

impl NpmParser {
    /// Check if a line is a file path (file paths are on a separate line in ESLint format)
    pub(super) fn is_file_path_line(&self, line: &str) -> bool {
        let trimmed = line.trim();
        // File paths usually contain / or \ and do not begin with a number
        !trimmed.is_empty()
            && (trimmed.contains('/') || trimmed.contains('\\'))
            && !trimmed.chars().next().unwrap_or(' ').is_ascii_digit()
            && !trimmed.starts_with('✖')
            && !trimmed.starts_with('│')
            && !trimmed.starts_with('├')
            && !trimmed.starts_with('└')
            && !trimmed.starts_with("npm error")
            && !trimmed.starts_with("error")
    }

    /// Find the file path corresponding to the current line
    /// Prioritizes the nearest file path line, and looks up if there is none.
    /// `current_package` restricts the search to file-path lines belonging to
    /// the same package: turbo runs package tasks in parallel, so lines from
    /// different packages can interleave in the output and a naive backwards
    /// scan would attribute issues to another package's file.
    ///
    /// Unprefixed path lines are the interleaving hazard: they are ambiguous
    /// and sit inside whichever package's output run produced them (e.g. a
    /// path split off by `merge_and_clean_lines`, or a line whose turbo prefix
    /// was lost while streaming). Once the backwards scan crosses a line
    /// carrying a *different* package prefix, every unprefixed path line
    /// further back belongs to that other package's run and must be skipped.
    pub(super) fn find_eslint_file_path(
        &self,
        lines: &[(Option<String>, String)],
        current_index: usize,
        current_package: Option<&str>,
    ) -> String {
        // Whether unprefixed path lines are still trusted. Starts true and is
        // cleared when the scan crosses into another package's output run.
        let mut trust_unprefixed = true;

        // First look up the file path line
        for i in (0..current_index).rev() {
            let (pkg, line) = &lines[i];

            if let Some(cur) = current_package {
                match pkg {
                    // Line from another package: we have crossed into that
                    // package's output run; unprefixed lines behind it belong
                    // there as well.
                    Some(p) if p != cur => {
                        trust_unprefixed = false;
                        continue;
                    }
                    // Same package prefix: back inside the current package's
                    // output run.
                    Some(_) => trust_unprefixed = true,
                    // Unprefixed line from a foreign package's run.
                    None if !trust_unprefixed => continue,
                    None => {}
                }
            }

            if self.is_file_path_line(line) {
                return line.trim().to_string();
            }
        }
        String::from("unknown")
    }

    pub(super) fn parse_eslint_format(
        &self,
        lines: &[(Option<String>, String)],
        start_index: usize,
        current_package: Option<&str>,
    ) -> (Option<Issue>, usize) {
        if start_index >= lines.len() {
            return (None, start_index);
        }

        let line = &lines[start_index].1;
        let trimmed = line.trim();

        // ESLint format: " 3:7 warning message rule-name"
        // There may be a space at the beginning of the line, followed by the line number:column number
        let parts: Vec<&str> = trimmed.splitn(2, ':').collect();
        if parts.len() < 2 {
            return (None, start_index + 1);
        }

        // Parsing line numbers (handling leading spaces)
        let line_num = parts[0].trim().parse::<u32>().ok();
        if line_num.is_none() {
            return (None, start_index + 1);
        }

        let rest = parts[1];
        // The column number is followed by the level and message
        // Format: "7 warning message rule-name"
        let rest_parts: Vec<&str> = rest.splitn(2, |c: char| c.is_whitespace()).collect();
        if rest_parts.len() < 2 {
            return (None, start_index + 1);
        }

        let col_num = rest_parts[0].trim().parse::<u32>().ok();
        let after_col = rest_parts[1].trim();

        // Parse the level and message
        // Format: "warning message rule-name" or "error message rule-name"
        // Also support format: "warning  message  rule-name" (multiple spaces)
        let level_msg_parts: Vec<&str> = after_col.splitn(2, |c: char| c.is_whitespace()).collect();
        if level_msg_parts.is_empty() {
            return (None, start_index + 1);
        }

        let level_str = level_msg_parts[0].trim();
        let level = match level_str.to_lowercase().as_str() {
            "error" => IssueLevel::Error,
            "warning" | "warn" => IssueLevel::Warning,
            "info" => IssueLevel::Info,
            _ => return (None, start_index + 1),
        };

        // Extract message and rule
        // Format: "message  @typescript-eslint/no-unused-vars"
        // or: "'parseAndValidateAgentLoopConfig' is defined but never used. Allowed unused vars must match /^_/u  @typescript-eslint/no-unused-vars"
        let message = if level_msg_parts.len() > 1 {
            let msg_and_rule = level_msg_parts[1].trim();
            // Try to extract rule name from the end (format: "message  rule-name")
            self.extract_eslint_message(msg_and_rule)
        } else {
            String::new()
        };

        // Using Improved File Path Finding
        let file_path = self.find_eslint_file_path(lines, start_index, current_package);

        let location = if let Some(col) = col_num {
            Location::new(file_path)
                .with_line(line_num.unwrap())
                .with_column(col)
        } else {
            Location::new(file_path).with_line(line_num.unwrap())
        };

        (Some(Issue::new(level, message, location)), start_index + 1)
    }

    /// Parse the structured output of `eslint --format json`.
    ///
    /// ESLint emits an array of file results, each carrying a `messages`
    /// array. Detection requires at least one element with `filePath` or
    /// `messages`, which keeps plain-text output from being misread.
    pub(super) fn parse_eslint_json(&self, output: &str) -> Option<Vec<Issue>> {
        let trimmed = output.trim();
        if !trimmed.starts_with('[') {
            return None;
        }
        let value: serde_json::Value = serde_json::from_str(trimmed).ok()?;
        let results = value.as_array()?;
        if !results
            .iter()
            .any(|r| r.get("filePath").is_some() || r.get("messages").is_some())
        {
            return None;
        }

        let mut issues = Vec::new();
        for result in results {
            let file_path = result
                .get("filePath")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let Some(messages) = result.get("messages").and_then(|v| v.as_array()) else {
                continue;
            };
            for message in messages {
                let severity = message
                    .get("severity")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let level = match severity {
                    2 => IssueLevel::Error,
                    1 => IssueLevel::Warning,
                    _ => continue,
                };
                let text = message
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let mut location = Location::new(file_path);
                if let Some(line) = message.get("line").and_then(|v| v.as_u64()) {
                    location = location.with_line(line as u32);
                }
                if let Some(column) = message.get("column").and_then(|v| v.as_u64()) {
                    location = location.with_column(column as u32);
                }
                let mut issue = Issue::new(level, text, location);
                if let Some(rule) = message.get("ruleId").and_then(|v| v.as_str()) {
                    if !rule.is_empty() {
                        issue = issue.with_code(rule);
                    }
                }
                issues.push(issue);
            }
        }
        Some(issues)
    }

    /// Extract ESLint message, separating the rule name from the message
    /// Format: "message text  @typescript-eslint/rule-name" or "message rule-name"
    pub(super) fn extract_eslint_message(&self, msg_and_rule: &str) -> String {
        // Look for rule name pattern at the end (e.g., "@typescript-eslint/no-unused-vars" or "rule-name")
        // Rule names typically contain "/" and may be prefixed with "@"
        // First try with double space (verbose format)
        if let Some(last_double_space) = msg_and_rule.rfind("  ") {
            let potential_rule = &msg_and_rule[last_double_space + 2..];
            if potential_rule.contains('/') || potential_rule.starts_with('@') {
                // This looks like a rule name, return just the message
                return msg_and_rule[..last_double_space].trim().to_string();
            }
        }

        // Try with single space, but check if the last part looks like a rule name
        // A rule name typically contains "-" (kebab-case) and may contain "/"
        if let Some(last_space) = msg_and_rule.rfind(' ') {
            let potential_rule = &msg_and_rule[last_space + 1..];
            // Check if it looks like a rule name: contains "-" or "/" or "@"
            let looks_like_rule = potential_rule.contains('-')
                || potential_rule.contains('/')
                || potential_rule.starts_with('@');

            if looks_like_rule {
                return msg_and_rule[..last_space].trim().to_string();
            }
        }

        // If no rule pattern found, return the whole thing
        msg_and_rule.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{IssueLevel, OutputParser};

    #[test]
    fn test_parse_eslint_format() {
        let parser = NpmParser::new();
        let lines = vec![
            (None, "/path/to/file.js".to_string()),
            (None, "  10:5  error  Message  rule-name".to_string()),
        ];

        let (issue, next_index) = parser.parse_eslint_format(&lines, 1, None);
        let issue = issue.unwrap();

        assert_eq!(issue.location.file_path, "/path/to/file.js");
        assert_eq!(issue.location.line_number, Some(10));
        assert_eq!(issue.location.column_number, Some(5));
        assert_eq!(issue.message, "Message");
        assert_eq!(next_index, 2);
    }
    #[test]
    fn test_eslint_file_path_scoped_to_current_package() {
        let parser = NpmParser::new();

        // Simulate turbo interleaving: web path line, utils path line, then
        // web issues. The web issue must NOT pick up utils' file path.
        let lines = vec![
            (
                Some("@pnpm-turbo/web".to_string()),
                "/workspace/pnpm-turbo/packages/web/src/main.ts".to_string(),
            ),
            (
                Some("@pnpm-turbo/utils".to_string()),
                "/workspace/pnpm-turbo/packages/utils/src/index.ts".to_string(),
            ),
            (
                Some("@pnpm-turbo/web".to_string()),
                "    8:7   error  'unusedVar' is assigned a value but never used  @typescript-eslint/no-unused-vars".to_string(),
            ),
            (
                Some("@pnpm-turbo/utils".to_string()),
                "    4:9   error  'unusedSum' is assigned a value but never used  @typescript-eslint/no-unused-vars".to_string(),
            ),
        ];

        // web issue: current_package = web, must resolve to web's file
        let (web_issue, idx) = parser.parse_eslint_format(&lines, 2, Some("@pnpm-turbo/web"));
        let web_issue = web_issue.expect("web issue should parse");
        assert_eq!(idx, 3);
        assert!(
            web_issue
                .location
                .file_path
                .contains("packages/web/src/main.ts"),
            "web issue got file: {}",
            web_issue.location.file_path
        );

        // utils issue: current_package = utils, must resolve to utils' file
        let (utils_issue, _) = parser.parse_eslint_format(&lines, 3, Some("@pnpm-turbo/utils"));
        let utils_issue = utils_issue.expect("utils issue should parse");
        assert!(
            utils_issue
                .location
                .file_path
                .contains("packages/utils/src/index.ts"),
            "utils issue got file: {}",
            utils_issue.location.file_path
        );
    }
    /// Regression test: a file-path line whose package prefix was lost (e.g.
    /// split off by `merge_and_clean_lines`, which turns a trailing
    /// `...rule-nameD:\path\file.ts` into a bare path line) sits inside
    /// whichever package's output run produced it. A backwards scan must
    /// reject such unprefixed lines once it crosses into another package's
    /// run; otherwise an issue picks up the wrong package's file path.
    #[test]
    fn test_eslint_file_path_skips_unprefixed_path_from_foreign_run() {
        let parser = NpmParser::new();

        // utils' run ends with an *unprefixed* path line (prefix lost during
        // merge-and-clean). The web issue below must not pick it up.
        let lines = vec![
            (
                Some("@pnpm-turbo/web".to_string()),
                "/workspace/pnpm-turbo/packages/web/src/main.ts".to_string(),
            ),
            (
                Some("@pnpm-turbo/utils".to_string()),
                "/workspace/pnpm-turbo/packages/utils/src/index.ts".to_string(),
            ),
            (
                None,
                "D:\\project\\packages\\utils\\src\\extra.ts".to_string(),
            ),
            (
                Some("@pnpm-turbo/utils".to_string()),
                "    4:9   error  'unusedSum' is assigned a value but never used  @typescript-eslint/no-unused-vars".to_string(),
            ),
            (
                Some("@pnpm-turbo/web".to_string()),
                "    8:7   error  'unusedVar' is assigned a value but never used  @typescript-eslint/no-unused-vars".to_string(),
            ),
        ];

        // The utils issue resolves to the nearest path inside utils' run —
        // the unprefixed extra.ts belongs to that run.
        let (utils_issue, _) = parser.parse_eslint_format(&lines, 3, Some("@pnpm-turbo/utils"));
        let utils_issue = utils_issue.expect("utils issue should parse");
        assert!(
            utils_issue
                .location
                .file_path
                .contains("packages\\utils\\src\\extra.ts"),
            "utils issue should pick up its own run's path, got: {}",
            utils_issue.location.file_path
        );

        // The web issue must skip the unprefixed line that belongs to utils'
        // run and resolve to web's own path.
        let (web_issue, _) = parser.parse_eslint_format(&lines, 4, Some("@pnpm-turbo/web"));
        let web_issue = web_issue.expect("web issue should parse");
        assert!(
            web_issue
                .location
                .file_path
                .contains("packages/web/src/main.ts"),
            "web issue must not pick up utils' unprefixed path, got: {}",
            web_issue.location.file_path
        );
    }
    #[test]
    fn test_parse_eslint_json_format() {
        let parser = NpmParser::new();
        let output = r#"[
            {
                "filePath": "src/index.ts",
                "messages": [
                    {
                        "ruleId": "@typescript-eslint/no-unused-vars",
                        "severity": 2,
                        "message": "'x' is unused",
                        "line": 4,
                        "column": 7
                    },
                    {
                        "ruleId": "semi",
                        "severity": 1,
                        "message": "Missing semicolon",
                        "line": 5,
                        "column": 10
                    }
                ],
                "errorCount": 1,
                "warningCount": 1
            }
        ]"#;
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].level, IssueLevel::Error);
        assert_eq!(
            issues[0].code.as_deref(),
            Some("@typescript-eslint/no-unused-vars")
        );
        assert_eq!(issues[0].location.file_path, "src/index.ts");
        assert_eq!(issues[0].location.line_number, Some(4));
        assert_eq!(issues[0].location.column_number, Some(7));
        assert_eq!(issues[1].level, IssueLevel::Warning);
        assert_eq!(issues[1].message, "Missing semicolon");
    }
    #[test]
    fn test_parse_eslint_json_ignores_non_json_text() {
        let parser = NpmParser::new();
        let output = "src/index.ts\n  4:7  error  'x' is unused  no-unused-vars\n";
        assert!(parser.parse_eslint_json(output).is_none());
    }
}
