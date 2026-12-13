//! Bundler/transpiler diagnostics: Vite, tsup, esbuild, webpack, Rollup
//! and Next.js build output, plus the generic `ERROR` line fallback.

use crate::core::{Issue, IssueLevel, Location};
use super::NpmParser;

impl NpmParser {
    /// Parse diagnostics emitted by bundlers/transpilers (Vite, tsup,
    /// esbuild, webpack, Rollup, Next.js). These formats differ from plain
    /// ESLint/tsc output and were previously reduced to a generic `ERROR`
    /// line without a file/line location.
    ///
    /// Recognised shapes:
    /// - `src/app.ts:3:7: ERROR: message` (esbuild / tsup / Vite)
    /// - `✘ [ERROR] message` followed by `src/app.ts:3:7:` (esbuild)
    /// - `ERROR in ./src/app.js 3:0-20` plus the message line (webpack)
    /// - `[!] (plugin x) Error: message` plus `file (3:7)` (Rollup)
    /// - `error during build:` plus `Error: message` (Vite)
    pub(super) fn parse_bundler_error(&self, lines: &[String], index: usize) -> (Option<Issue>, usize) {
        let line = lines[index].trim();
        if line.is_empty() {
            return (None, index + 1);
        }

        if let Some(issue) = self.parse_colon_error(line) {
            return (Some(issue), index + 1);
        }

        if let Some(message) = line.strip_prefix("✘ [ERROR] ") {
            let (file, line_no, column) = self.find_following_location(lines, index + 1);
            let location = build_location(file, line_no, column);
            return (
                Some(Issue::new(
                    IssueLevel::Error,
                    message.trim().to_string(),
                    location,
                )),
                index + 1,
            );
        }

        if let Some(rest) = line.strip_prefix("ERROR in ") {
            let (file, line_no, column) = split_position(rest)
                .map(|(file, line_no, column)| (Some(file), line_no, column))
                .unwrap_or((None, None, None));
            let next_message = lines
                .get(index + 1)
                .map(|line| line.trim())
                .filter(|line| !line.is_empty())
                .map(str::to_string);
            let message = next_message
                .clone()
                .unwrap_or_else(|| "Webpack build error".to_string());
            let location = build_location(file, line_no, column);
            let consumed = if next_message.is_some() { 2 } else { 1 };
            return (
                Some(Issue::new(IssueLevel::Error, message, location)),
                (index + consumed).min(lines.len()),
            );
        }

        if let Some(rest) = line.strip_prefix("[!] ") {
            let message = rest.trim();
            if message.is_empty() {
                return (None, index + 1);
            }
            let (file, line_no, column) = self.find_rollup_location(lines, index + 1);
            let location = build_location(file, line_no, column);
            return (
                Some(Issue::new(
                    IssueLevel::Error,
                    message.to_string(),
                    location,
                )),
                index + 1,
            );
        }

        if line == "error during build:" || line == "error during prerender:" {
            if let Some(next) = lines.get(index + 1).map(|line| line.trim()) {
                if !next.is_empty() {
                    return (
                        Some(Issue::new(
                            IssueLevel::Error,
                            next.to_string(),
                            Location::new("unknown"),
                        )),
                        index + 2,
                    );
                }
            }
        }

        (None, index + 1)
    }

    /// Parse the `path:line:column: ERROR: message` shape.
    pub(super) fn parse_colon_error(&self, line: &str) -> Option<Issue> {
        let re = regex::Regex::new(
            r"^(?P<file>.+?):(?P<line>\d+):(?P<column>\d+):\s*(?:ERROR|error|Error):\s*(?P<message>.+)$",
        )
        .ok()?;
        let captures = re.captures(line)?;
        let file = captures.name("file")?.as_str().trim();
        let line_no = captures.name("line")?.as_str().parse::<u32>().ok()?;
        let column = captures.name("column")?.as_str().parse::<u32>().ok()?;
        let message = captures.name("message")?.as_str().trim();
        Some(Issue::new(
            IssueLevel::Error,
            message.to_string(),
            Location::new(file.to_string())
                .with_line(line_no)
                .with_column(column),
        ))
    }

    pub(super) fn find_following_location(
        &self,
        lines: &[String],
        start: usize,
    ) -> (Option<String>, Option<u32>, Option<u32>) {
        let re = regex::Regex::new(r"^(?P<file>\S+):(?P<line>\d+):(?P<column>\d+):?$").ok();
        for line in lines.iter().skip(start).take(5) {
            let trimmed = line.trim();
            if let Some(re) = re.as_ref() {
                if let Some(captures) = re.captures(trimmed) {
                    let file = captures.name("file").map(|m| m.as_str().to_string());
                    let line_no = captures
                        .name("line")
                        .and_then(|m| m.as_str().parse::<u32>().ok());
                    let column = captures
                        .name("column")
                        .and_then(|m| m.as_str().parse::<u32>().ok());
                    return (file, line_no, column);
                }
            }
        }
        (None, None, None)
    }

    pub(super) fn find_rollup_location(
        &self,
        lines: &[String],
        start: usize,
    ) -> (Option<String>, Option<u32>, Option<u32>) {
        let paren = regex::Regex::new(r"^(?P<file>.+?)\s+\((?P<line>\d+):(?P<column>\d+)\)$").ok();
        let colon = regex::Regex::new(r"^(?P<file>\S+):(?P<line>\d+):(?P<column>\d+)$").ok();

        for line in lines.iter().skip(start).take(3) {
            let trimmed = line.trim();
            for re in [paren.as_ref(), colon.as_ref()].into_iter().flatten() {
                if let Some(captures) = re.captures(trimmed) {
                    let file = captures.name("file").map(|m| m.as_str().to_string());
                    let line_no = captures
                        .name("line")
                        .and_then(|m| m.as_str().parse::<u32>().ok());
                    let column = captures
                        .name("column")
                        .and_then(|m| m.as_str().parse::<u32>().ok());
                    return (file, line_no, column);
                }
            }
        }
        (None, None, None)
    }

    pub(super) fn parse_generic_error(&self, line: &str) -> Option<Issue> {
        let trimmed = line.trim();

        // Skip Turborepo task-failure summary lines, e.g.:
        //   "ERROR  command (/path/to/pkg) /usr/local/bin/pnpm run lint exited (1)"
        // These are task-level meta-information (package + exit code) produced
        // after turbo's prefix is stripped; they carry no file/line/rule and
        // would otherwise inflate the report with one bogus issue per failed
        // package. Real failures are still surfaced either by the parsed
        // issues or by the command_failed fallback in run_analyzer.
        if trimmed.to_uppercase().starts_with("ERROR") {
            // Turbo uses two spaces between "ERROR" and "command"; normalize
            // whitespace so both "ERROR  command" and "ERROR command" match.
            let upper: String = trimmed
                .to_uppercase()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if upper.starts_with("ERROR COMMAND ") && upper.contains(" EXITED (") {
                return None;
            }

            let message = if let Some(space) = trimmed.find(|c: char| c.is_whitespace()) {
                trimmed[space..].trim().to_string()
            } else {
                trimmed.to_string()
            };

            return Some(Issue::new(
                IssueLevel::Error,
                message,
                Location::new("unknown"),
            ));
        }

        None
    }
    /// Parse Next.js build output. Handles:
    /// - `./path/to/file.tsx` or `./path/to/file.tsx:line:col` (location line)
    /// - `Error:` / `Type error:` / `Module not found:` / `Module build failed:`
    ///   on the next line
    pub(super) fn parse_next_build_pair(
        &self,
        lines: &[String],
        current_index: usize,
    ) -> (Option<Issue>, usize) {
        if current_index >= lines.len() {
            return (None, current_index);
        }

        let line = lines[current_index].trim();
        if line.is_empty() {
            return (None, current_index + 1);
        }

        // Next.js prints a source location line such as `./app/page.tsx:10:5`.
        // Strip the optional location first so the extension check works for
        // both the bare path and the `path:line:col` form.
        let candidate = line.split("  ").next().unwrap_or(line).trim();
        if candidate.chars().any(char::is_whitespace) {
            return (None, current_index);
        }

        let (file_path, file_line, file_col) = if let Some((path, loc)) = candidate.rsplit_once(':')
        {
            if loc.chars().all(|c| c.is_ascii_digit()) {
                if let Some((path_no_col, line_str)) = path.rsplit_once(':') {
                    if line_str.chars().all(|c| c.is_ascii_digit()) {
                        (
                            path_no_col,
                            line_str.parse::<u32>().ok(),
                            loc.parse::<u32>().ok(),
                        )
                    } else {
                        (path, None, loc.parse::<u32>().ok())
                    }
                } else {
                    (candidate, None, None)
                }
            } else {
                (candidate, None, None)
            }
        } else {
            (candidate, None, None)
        };

        let lower_path = file_path.to_ascii_lowercase();
        let is_source_file = [".tsx", ".ts", ".jsx", ".js", ".mjs", ".cjs", ".mts", ".cts"]
            .iter()
            .any(|ext| lower_path.ends_with(ext));
        let has_path_shape = file_path.starts_with("./")
            || file_path.starts_with("../")
            || file_path.contains('/')
            || file_path.contains('\\');

        if !is_source_file || !has_path_shape {
            return (None, current_index);
        }

        // Look at next line for the error message.
        if current_index + 1 < lines.len() {
            let next_line = lines[current_index + 1].trim();
            if let Some(msg) = next_line
                .strip_prefix("Error:")
                .or_else(|| next_line.strip_prefix("Type error:"))
                .or_else(|| next_line.strip_prefix("Module not found:"))
                .or_else(|| next_line.strip_prefix("Module build failed:"))
            {
                let location = {
                    let mut loc = Location::new(file_path.to_string());
                    if let Some(ln) = file_line {
                        loc = loc.with_line(ln);
                    }
                    if let Some(cn) = file_col {
                        loc = loc.with_column(cn);
                    }
                    loc
                };
                return (
                    Some(Issue::new(
                        IssueLevel::Error,
                        msg.trim().to_string(),
                        location,
                    )),
                    current_index + 2,
                );
            }
        }

        (None, current_index + 1)
    }
}

fn build_location(file: Option<String>, line: Option<u32>, column: Option<u32>) -> Location {
    let mut location = Location::new(file.unwrap_or_else(|| "unknown".to_string()));
    if let Some(line) = line {
        location = location.with_line(line);
    }
    if let Some(column) = column {
        location = location.with_column(column);
    }
    location
}

/// Split a trailing `file line:column` position such as
/// `./src/app.js 3:0-20` into its parts.
fn split_position(text: &str) -> Option<(String, Option<u32>, Option<u32>)> {
    let (file, position) = text.rsplit_once(' ')?;
    let first = position.split('-').next().unwrap_or(position);
    let mut parts = first.split(':');
    let line = parts.next().and_then(|value| value.parse::<u32>().ok());
    let column = parts.next().and_then(|value| value.parse::<u32>().ok());
    Some((file.to_string(), line, column))
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::npm::NpmTool;
    use crate::core::OutputParser;

    #[test]
    fn test_bundler_webpack_error() {
        let parser = NpmParser::for_tool(NpmTool::Webpack);
        let output = "ERROR in ./src/app.js 3:0-20\nModule not found: Error: Can't resolve './missing' in '/project/src'\n";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].location.file_path, "./src/app.js");
        assert_eq!(issues[0].location.line_number, Some(3));
        assert_eq!(issues[0].location.column_number, Some(0));
    }
    #[test]
    fn test_bundler_esbuild_error() {
        let parser = NpmParser::for_tool(NpmTool::Esbuild);
        let output = "✘ [ERROR] Could not resolve \"./missing\"\n\n    src/index.ts:1:19:\n      1 │ import x from './missing'\n";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].message, "Could not resolve \"./missing\"");
        assert_eq!(issues[0].location.file_path, "src/index.ts");
        assert_eq!(issues[0].location.line_number, Some(1));
        assert_eq!(issues[0].location.column_number, Some(19));
    }
    #[test]
    fn test_bundler_rollup_error() {
        let parser = NpmParser::for_tool(NpmTool::Rollup);
        let output = "[!] (plugin typescript) Error: TS2304: Cannot find name 'foo'.\nsrc/file.ts (2:1)\n";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(
            issues[0].message,
            "(plugin typescript) Error: TS2304: Cannot find name 'foo'."
        );
        assert_eq!(issues[0].location.file_path, "src/file.ts");
        assert_eq!(issues[0].location.line_number, Some(2));
        assert_eq!(issues[0].location.column_number, Some(1));
    }
    #[test]
    fn test_bundler_vite_failure_without_location() {
        let parser = NpmParser::for_tool(NpmTool::Vite);
        let output = "error during build:\nError: Could not resolve entry module \"index.html\".\n";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].location.file_path, "unknown");
    }
    #[test]
    fn test_parse_generic_error_skips_turbo_failure_summary() {
        let parser = NpmParser::new();

        // Turbo failure summary lines (after prefix stripping) must NOT become issues
        let summary_variants = [
            "ERROR  command (/path/to/pkg) /usr/local/bin/pnpm run lint exited (1)",
            "ERROR command (/path/to/pkg) pnpm run typecheck exited (2)",
            "ERROR  command (/path) /usr/local/bin/pnpm run build exited (1)",
        ];
        for line in &summary_variants {
            assert!(
                parser.parse_generic_error(line).is_none(),
                "turbo summary line should be skipped: {line}"
            );
        }

        // Real generic errors still parsed
        let real = "ERROR  Cannot find module 'eslint'";
        let issue = parser
            .parse_generic_error(real)
            .expect("Real error should still be parsed");
        assert!(matches!(issue.level, IssueLevel::Error));
        assert!(issue.message.contains("Cannot find module 'eslint'"));
    }
    #[test]
    fn test_parse_next_build_path_with_location() {
        let parser = NpmParser::new();
        let output = "\
Failed to compile.

./app/page.tsx:10:5
Type error: Property 'foo' does not exist on type 'Props'.

> Build failed because of webpack errors
";
        let issues = parser.parse(output).data_or_default_owned();
        assert!(issues.iter().any(|issue| {
            issue.location.file_path == "./app/page.tsx"
                && issue.location.line_number == Some(10)
                && issue.location.column_number == Some(5)
                && issue.message.contains("Property 'foo'")
        }));
    }
    #[test]
    fn test_parse_next_build_bare_relative_path() {
        let parser = NpmParser::new();
        let output = "app/dashboard/page.tsx\nModule not found: Can't resolve './chart'\n";
        let issues = parser.parse(output).data_or_default_owned();
        assert!(issues.iter().any(|issue| {
            issue.location.file_path == "app/dashboard/page.tsx"
                && issue.message.contains("Can't resolve")
        }));
    }
}
