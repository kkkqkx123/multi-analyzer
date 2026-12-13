//! NPM/Node.js Output Parser
//! Parsing the output of npm/pnpm/yarn lint and type-check

use crate::config::filter_compiler::compile_toml_filter;
use crate::config::filter_registry::FilterRegistry;
use crate::core::utils::{is_tui_border_line, OutputPostProcessor};
use crate::core::{
    BaseParser, Issue, IssueLevel, Location, OutputParser, ParseResult, ParsedTestOutput, TestCase,
    TestOutputParser, TestStatus, TestSummary,
};
use std::sync::OnceLock;

use super::scripts::NpmTool;

fn filter_registry() -> &'static FilterRegistry {
    static REGISTRY: OnceLock<FilterRegistry> = OnceLock::new();
    REGISTRY.get_or_init(FilterRegistry::load)
}

pub(crate) fn get_post_processor(command: &str) -> OutputPostProcessor {
    let registry = filter_registry();
    registry
        .find_filter(command)
        .map(compile_toml_filter)
        .unwrap_or_else(OutputPostProcessor::for_turbo)
}

pub struct NpmParser {
    base: BaseParser,
    /// Concrete tool resolved from the command/script, when known.
    ///
    /// With a hint the parser only enables the matching output formats; with
    /// no hint it keeps trying every format (the historical behaviour used for
    /// unknown or multi-tool scripts).
    tool: Option<NpmTool>,
}

impl NpmParser {
    pub fn new() -> Self {
        Self {
            base: BaseParser::new(),
            tool: None,
        }
    }

    /// Build a parser that only accepts the output format of `tool`.
    pub fn for_tool(tool: NpmTool) -> Self {
        // Tools without a dedicated parser (`Biome`, `Oxlint`) and the
        // multi-package `Turbo` orchestrator keep the generic multi-format
        // parser so their output is not dropped by a narrower hint.
        let tool = match tool {
            NpmTool::Unknown | NpmTool::Biome | NpmTool::Oxlint | NpmTool::Turbo => None,
            other => Some(other),
        };
        Self {
            base: BaseParser::new(),
            tool,
        }
    }

    fn allows_typescript(&self) -> bool {
        !matches!(
            self.tool,
            Some(NpmTool::Eslint)
                | Some(NpmTool::Prettier)
                | Some(NpmTool::Biome)
                | Some(NpmTool::Oxlint)
        )
    }

    fn allows_eslint(&self) -> bool {
        self.tool.is_none() || self.tool == Some(NpmTool::Eslint)
    }

    fn allows_prettier(&self) -> bool {
        self.tool.is_none() || self.tool == Some(NpmTool::Prettier)
    }

    fn allows_next(&self) -> bool {
        self.tool.is_none() || self.tool == Some(NpmTool::Next)
    }

    fn allows_bundler(&self) -> bool {
        self.tool.is_none() || self.tool.is_some_and(|tool| tool.is_bundler())
    }

    /// Check if a line is a file path (file paths are on a separate line in ESLint format)
    fn is_file_path_line(&self, line: &str) -> bool {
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
    fn find_eslint_file_path(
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

    fn parse_eslint_format(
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

        // ESLint 格式: " 3:7 warning message rule-name"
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
        // 格式: "7 warning message rule-name"
        let rest_parts: Vec<&str> = rest.splitn(2, |c: char| c.is_whitespace()).collect();
        if rest_parts.len() < 2 {
            return (None, start_index + 1);
        }

        let col_num = rest_parts[0].trim().parse::<u32>().ok();
        let after_col = rest_parts[1].trim();

        // Resolution Levels and Messages
        // 格式: "warning message rule-name" 或 "error message rule-name"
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
    fn parse_eslint_json(&self, output: &str) -> Option<Vec<Issue>> {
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
    fn extract_eslint_message(&self, msg_and_rule: &str) -> String {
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

    /// Extract package name and clean content from a line with turbo/pnpm prefix.
    /// Returns (package_name, cleaned_content).
    /// TUI frame stripping, ANSI removal, and noise filtering are handled by
    /// `OutputPostProcessor` before this method is called.
    fn extract_package_and_content(&self, line: &str) -> (Option<String>, String) {
        let trimmed = line.trim();

        // Skip empty lines
        if trimmed.is_empty() {
            return (None, line.to_string());
        }

        // Bundler diagnostics are not turbo/pnpm package-prefixed output.
        // Their lines carry colons (e.g. `[!] (plugin x) Error: ...` or
        // `[vite:esbuild] ...`), which the generic prefix splitter below would
        // misread as `package:task:` prefixes.
        if trimmed.starts_with('[')
            || trimmed.starts_with('✘')
            || trimmed.starts_with("error during ")
        {
            return (None, line.to_string());
        }

        // Handle format: "@scope/package#task:" (pnpm workspace style with hash)
        // This must be checked before the colon format because @scope/pkg#task: has a #
        if line.starts_with('@') && line.contains('#') {
            if let Some(hash_pos) = line.find('#') {
                // Extract package name: @scope/package
                let package_name = line[..hash_pos].to_string();

                if let Some(colon_pos) = line[hash_pos..].find(':') {
                    let full_prefix_end = hash_pos + colon_pos + 1;
                    if full_prefix_end < line.len() {
                        return (Some(package_name), line[full_prefix_end..].to_string());
                    }
                }
            }
        }

        // Handle format: "@scope/package:task:" (scoped package with colon separator)
        // Format: @graph-agent/common-utils:lint:content
        if line.starts_with('@') {
            if let Some(first_colon) = line.find(':') {
                let package_name = line[..first_colon].to_string();
                let after_first = &line[first_colon + 1..];
                if let Some(second_colon) = after_first.find(':') {
                    let between_colons = &after_first[..second_colon];
                    if between_colons.parse::<u32>().is_err() {
                        let content_start = first_colon + 1 + second_colon + 1;
                        if content_start <= line.len() {
                            return (Some(package_name), line[content_start..].to_string());
                        }
                    }
                }
            }
        }

        // Handle format: "package:task:" (standard turbo style for non-scoped packages)
        if !line.starts_with('@') {
            if let Some(first_colon) = line.find(':') {
                let before_first = &line[..first_colon];

                // If it contains path separators, it's a file path, not a package prefix
                if before_first.contains('/') || before_first.contains('\\') {
                    return (None, line.to_string());
                }

                // Extract package name
                let package_name = before_first.to_string();

                if let Some(second_colon) = line[first_colon + 1..].find(':') {
                    let second_colon_pos = first_colon + 1 + second_colon;
                    let between_colons = &line[first_colon + 1..second_colon_pos];

                    // If between colons is a number, it's a line number, not a task
                    if between_colons.parse::<u32>().is_ok() {
                        return (None, line.to_string());
                    }

                    if second_colon_pos < line.len() {
                        return (Some(package_name), line[second_colon_pos + 1..].to_string());
                    }
                }
            }
        }

        (None, line.to_string())
    }

    /// Strip turbo prefixes from output lines.
    /// ANSI stripping and TUI frame filtering are handled by `OutputPostProcessor`
    /// before this method is called. This method only handles package prefix extraction.
    pub fn strip_turbo_prefixes(&self, output: &str) -> String {
        let lines: Vec<String> = output.lines().map(|s| s.to_string()).collect();
        let processed_lines = self.merge_and_clean_lines(&lines);

        processed_lines
            .into_iter()
            .filter_map(|line| {
                let (_package, content) = self.extract_package_and_content(&line);
                let trimmed = content.trim();
                if trimmed.is_empty() {
                    return None;
                }
                Some(content)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Strip turbo prefixes and return lines with package information.
    /// ANSI stripping and TUI frame filtering are handled by `OutputPostProcessor`
    /// before this method is called. This method only handles package prefix extraction.
    pub fn strip_turbo_prefixes_with_package(&self, output: &str) -> Vec<(Option<String>, String)> {
        let lines: Vec<String> = output.lines().map(|s| s.to_string()).collect();
        let processed_lines = self.merge_and_clean_lines(&lines);

        processed_lines
            .into_iter()
            .filter_map(|line| {
                let (package, content) = self.extract_package_and_content(&line);
                let trimmed = content.trim();
                if trimmed.is_empty() {
                    return None;
                }
                Some((package, content))
            })
            .collect()
    }

    /// Merge lines that have been split or concatenated incorrectly
    /// Handles cases where:
    /// 1. Rule names are split across lines: "@typescript-eslint/no-ex" + "xplicit-any"
    /// 2. File paths are concatenated with previous lines: "...rule-nameD:\path\file.ts"
    fn merge_and_clean_lines(&self, lines: &[String]) -> Vec<String> {
        let mut result: Vec<String> = Vec::new();
        let mut i = 0;

        while i < lines.len() {
            let line = &lines[i];
            let trimmed = line.trim();

            // Skip empty lines
            if trimmed.is_empty() {
                i += 1;
                continue;
            }

            // Check if this line ends with a partial rule name that should be merged with next line
            // Pattern: line ends with "@typescript-eslint/no-ex" and next line starts with "xplicit-any"
            if i + 1 < lines.len() {
                let next_line = &lines[i + 1];
                let next_trimmed = next_line.trim();

                // Check for split rule names
                let line_ends_with_partial = trimmed.ends_with("/no-ex")
                    || trimmed.ends_with("/no-unus")
                    || trimmed.ends_with("/no-expl")
                    || trimmed.ends_with("/no-impl")
                    || trimmed.ends_with("/requ")
                    || trimmed.ends_with("/no-un")
                    || trimmed.ends_with("licit-")
                    || trimmed.ends_with("used-")
                    || trimmed.ends_with("plicit-")
                    || trimmed.ends_with("quired-")
                    || trimmed.ends_with("nused-")
                    || trimmed.ends_with("vars ")
                    || trimmed.ends_with("any ");

                let next_starts_with_continuation = next_trimmed.starts_with("xplicit-any")
                    || next_trimmed.starts_with("ed-vars")
                    || next_trimmed.starts_with("icit-any")
                    || next_trimmed.starts_with("icit-any")
                    || next_trimmed.starts_with("ire")
                    || next_trimmed.starts_with("ed-v")
                    || next_trimmed.starts_with("ars")
                    || next_trimmed.starts_with("ny");

                if line_ends_with_partial && next_starts_with_continuation {
                    // Merge the lines
                    let merged = format!("{}{}", line, next_line);
                    result.push(merged);
                    i += 2;
                    continue;
                }
            }

            // Check if this line has a file path concatenated at the end
            // Pattern: "...rule-nameD:\path\file.ts" -> split into "...rule-name" and "D:\path\file.ts"
            if let Some(path_start) = trimmed.find("D:\\") {
                // Check if there's content before the path (like a rule name without space)
                if path_start > 0 {
                    let before_path = &trimmed[..path_start];
                    let path_part = &trimmed[path_start..];

                    // If before_path doesn't end with space, it's likely concatenated
                    if !before_path.ends_with(' ') && !before_path.ends_with('\t') {
                        // Add the rule part to previous line if exists, or as separate line
                        if let Some(last) = result.last_mut() {
                            *last = format!("{} {}", last.trim(), before_path.trim());
                        } else {
                            result.push(before_path.to_string());
                        }
                        // Add the path as a new line
                        result.push(path_part.to_string());
                        i += 1;
                        continue;
                    }
                }
            }

            // Check for Unix-style paths too
            if trimmed.contains('/') && !trimmed.starts_with("@") {
                // Find the last potential rule name before a path
                if let Some(pos) = trimmed.rfind("  /") {
                    let potential_rule = &trimmed[pos + 2..];
                    if potential_rule.contains('/') && !potential_rule.contains(':') {
                        // This might be a split line, try to find where path starts
                    }
                }
            }

            result.push(line.clone());
            i += 1;
        }

        result
    }

    fn parse_typescript_format(&self, line: &str) -> Option<Issue> {
        self.base.parse_parentheses_format(line).or_else(|| {
            let parts: Vec<&str> = line.splitn(4, ':').collect();
            if parts.len() >= 3 {
                let file_path = parts[0].trim();
                let line_num = parts[1].trim().parse::<u32>().ok()?;
                let rest = parts[2..].join(":");

                let rest_parts: Vec<&str> = rest.splitn(2, ['-', ':']).collect();
                if rest_parts.len() >= 2 {
                    let col_num = rest_parts[0].trim().parse::<u32>().ok()?;
                    let level_msg = rest_parts[1].trim();

                    let level = self.base.detect_level(level_msg)?;

                    let message = if let Some(colon_pos) = level_msg.find(':') {
                        level_msg[colon_pos + 1..].trim().to_string()
                    } else {
                        level_msg.to_string()
                    };

                    let location = Location::new(file_path.to_string())
                        .with_line(line_num)
                        .with_column(col_num);

                    return Some(Issue::new(level, message, location));
                }
            }
            None
        })
    }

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
    fn parse_bundler_error(&self, lines: &[String], index: usize) -> (Option<Issue>, usize) {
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
    fn parse_colon_error(&self, line: &str) -> Option<Issue> {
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

    fn find_following_location(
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

    fn find_rollup_location(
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

    fn parse_generic_error(&self, line: &str) -> Option<Issue> {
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

    /// Parsing NPM Audit Error Formats
    /// 格式: "npm error code CODE" 或 "npm error message"
    fn parse_npm_error(&self, line: &str) -> Option<Issue> {
        let trimmed = line.trim();

        // 匹配 "npm error code XXX"
        if trimmed.starts_with("npm error code") {
            let code = trimmed.strip_prefix("npm error code").unwrap_or("").trim();
            return Some(Issue::new(
                IssueLevel::Error,
                format!("NPM error code: {}", code),
                Location::new("package.json"),
            ));
        }

        // 匹配 "npm error XXX"（不包括 code 行）
        if trimmed.starts_with("npm error") && !trimmed.starts_with("npm error code") {
            let message = trimmed.strip_prefix("npm error").unwrap_or("").trim();
            // Skip some known non-error message lines
            if message.starts_with("A complete log")
                || message.starts_with("audit")
                || message.is_empty()
            {
                return None;
            }
            return Some(Issue::new(
                IssueLevel::Error,
                message.to_string(),
                Location::new("package.json"),
            ));
        }

        None
    }

    /// Resolving NPM Dependency Missing Errors
    /// 格式: "npm error missing: package@version, required by package@version"
    fn parse_npm_missing_dep(&self, line: &str) -> Option<Issue> {
        let trimmed = line.trim();

        if trimmed.starts_with("npm error missing:") {
            // Extracting missing package information
            let rest = trimmed
                .strip_prefix("npm error missing:")
                .unwrap_or("")
                .trim();
            return Some(Issue::new(
                IssueLevel::Error,
                format!("Missing dependency: {}", rest),
                Location::new("package.json"),
            ));
        }

        None
    }

    /// Analyzing npm audit security vulnerability reports
    /// Format.
    ///   package  version_range
    ///   Severity: level
    ///   description - https://...
    fn parse_npm_audit_vulnerability(
        &self,
        lines: &[String],
        start_index: usize,
    ) -> (Option<Issue>, usize) {
        if start_index >= lines.len() {
            return (None, start_index);
        }

        let line = &lines[start_index];
        let trimmed = line.trim();

        // Check if it is a package name line (format: "package version_range")
        // This is usually the package name and version range before the severity line in the audit report.
        if trimmed.starts_with("Severity:") || trimmed.is_empty() {
            return (None, start_index + 1);
        }

        // Look ahead one row to check if it is a Severity row
        if start_index + 1 >= lines.len() {
            return (None, start_index + 1);
        }

        let next_line = &lines[start_index + 1];
        if !next_line.trim().starts_with("Severity:") {
            return (None, start_index + 1);
        }

        // Extract package name and version range
        let package_info = trimmed.to_string();

        // 解析 severity
        let severity_line = next_line.trim();
        let severity = severity_line
            .strip_prefix("Severity:")
            .unwrap_or("")
            .trim()
            .to_lowercase();

        let level = match severity.as_str() {
            "critical" => IssueLevel::Error,
            "high" => IssueLevel::Error,
            "moderate" => IssueLevel::Warning,
            "low" => IssueLevel::Info,
            _ => IssueLevel::Warning,
        };

        // Collect descriptive information (may be on multiple lines)
        let mut descriptions = Vec::new();
        let mut i = start_index + 2;

        while i < lines.len() {
            let desc_line = &lines[i];
            let desc_trimmed = desc_line.trim();

            // Stop conditions: empty line, next set of vulnerabilities, dependency tree or fix suggestion
            if desc_trimmed.is_empty()
                || desc_trimmed.starts_with("fix available")
                || desc_trimmed.starts_with("node_modules/")
                || desc_trimmed.starts_with("Severity:")
                || (desc_trimmed.contains(" vulnerabilities")
                    && desc_trimmed
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_digit())
                        .unwrap_or(false))
            {
                break;
            }

            // Collection description (excluding dependency tree rows)
            if !desc_trimmed.starts_with("Depends on vulnerable")
                && !desc_trimmed.starts_with("node_modules/")
            {
                descriptions.push(desc_trimmed.to_string());
            }

            i += 1;
        }

        let message = if descriptions.is_empty() {
            format!("NPM error: Security vulnerability in {}", package_info)
        } else {
            format!(
                "NPM error: Security vulnerability in {} - {}",
                package_info,
                descriptions.join(" ")
            )
        };

        (
            Some(Issue::new(level, message, Location::new("package.json"))),
            i,
        )
    }

    /// Parse prettier output. Also checks context to avoid false positives
    /// from ESLint output (where file path lines precede diagnostic lines).
    fn parse_prettier_line_with_context(
        &self,
        lines: &[String],
        index: usize,
    ) -> (Option<Issue>, usize) {
        let line = &lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return (None, index + 1);
        }

        // Skip if a following line looks like an ESLint diagnostic: the current
        // line is then an ESLint file-path context line, not a Prettier report.
        if Self::has_following_eslint_diagnostic(lines, index) {
            return (None, index + 1);
        }

        // Prettier error format: "[error] src/file.js: SyntaxError: message (line:col)"
        if let Some(rest) = trimmed.strip_prefix("[error] ") {
            let rest = rest.trim();
            if let Some((path, msg)) = rest.split_once(": ") {
                if msg.starts_with("SyntaxError") {
                    return (
                        Some(Issue::new(
                            IssueLevel::Error,
                            msg.to_string(),
                            Location::new(path.to_string()),
                        )),
                        index + 1,
                    );
                }
            }
            return (None, index + 1);
        }

        // Prettier warn format: "[warn] src/file.js"
        if let Some(rest) = trimmed.strip_prefix("[warn] ") {
            let file_path = rest.trim();
            if Self::is_prettier_target(file_path) {
                return (
                    Some(Issue::new(
                        IssueLevel::Warning,
                        "Code style issues found".to_string(),
                        Location::new(file_path.to_string()),
                    )),
                    index + 1,
                );
            }
            return (None, index + 1);
        }

        // Prettier --check output: a standalone line that looks like a file path.
        let path = trimmed.split("  ").next().unwrap_or(trimmed).trim();
        if Self::looks_like_file_path(path) && Self::is_prettier_target(path) {
            return (
                Some(Issue::new(
                    IssueLevel::Warning,
                    "File not formatted with Prettier".to_string(),
                    Location::new(path.to_string()),
                )),
                index + 1,
            );
        }

        (None, index + 1)
    }

    /// Extensions Prettier can format and therefore report during `--check`.
    fn is_prettier_target(path: &str) -> bool {
        const EXTENSIONS: [&str; 29] = [
            ".js", ".jsx", ".ts", ".tsx", ".mjs", ".cjs", ".mts", ".cts", ".json", ".json5",
            ".css", ".scss", ".sass", ".less", ".html", ".vue", ".svelte", ".astro", ".md",
            ".mdx", ".yaml", ".yml", ".graphql", ".gql", ".toml", ".hbs", ".handlebars",
            ".xml", ".sh",
        ];
        let lower = path.to_ascii_lowercase();
        EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
    }

    /// True when a standalone line can be a file path Prettier reported.
    fn looks_like_file_path(path: &str) -> bool {
        !path.is_empty()
            && !path.chars().any(char::is_whitespace)
            && !path.starts_with('[')
            && !path.starts_with('-')
            && (path.contains('/')
                || path.contains('\\')
                || Self::is_prettier_target(path))
    }

    /// True when one of the next few lines is an ESLint diagnostic.
    ///
    /// Turbo runs multiple linters in parallel, so an ESLint file-path line
    /// may be separated from its diagnostic by another package's path line.
    /// Scanning a small window avoids misreading those paths as Prettier
    /// `--check` output while still keeping genuine Prettier path lists.
    fn has_following_eslint_diagnostic(lines: &[String], index: usize) -> bool {
        let Ok(re) = regex::Regex::new(r"^\s*\d+:\d+\s+(error|warning|info)\b") else {
            return false;
        };
        for next in lines.iter().skip(index + 1).take(3) {
            let trimmed = next.trim();
            if trimmed.is_empty() {
                continue;
            }
            if re.is_match(trimmed) {
                return true;
            }
            if trimmed.starts_with("[warn]")
                || trimmed.starts_with("[error]")
                || trimmed.starts_with("All matched files")
                || trimmed.starts_with("Checking formatting")
            {
                return false;
            }
            if !Self::looks_like_file_path(trimmed) {
                return false;
            }
        }
        false
    }

    /// Parse Next.js build output. Handles:
    /// - `./path/to/file.tsx` or `./path/to/file.tsx:line:col` (location line)
    /// - `Error:` / `Type error:` / `Module not found:` / `Module build failed:`
    ///   on the next line
    fn parse_next_build_pair(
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

    /// Parse Prisma CLI error blocks.
    ///
    /// Prisma prints errors as a standalone `Error: Pdddd` (or, in Prisma 6.x,
    /// `Error code: Pdddd`) line followed by message lines. Decorative
    /// TUI/box-drawing lines (e.g. `─`, `│`, `╭`) are skipped. Multiple blocks
    /// may appear.
    ///
    /// Returns all issues found starting at `start_index` plus the index of
    /// the first unconsumed line.
    fn parse_prisma_errors(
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
    fn prisma_error_code(line: &str) -> Option<String> {
        let re = regex::Regex::new(r"^Error(?:\s+code)?:\s*(P\d{4})\s*$").ok()?;
        let caps = re.captures(line.trim())?;
        Some(caps.get(1)?.as_str().to_string())
    }

    /// Remove residual ASCII-art symbols from a Prisma message line.
    fn clean_prisma_decoration(line: &str) -> String {
        let cleaned = line
            .trim_start_matches(|c: char| matches!(c, '│' | '┃' | '>' | '*' | '•'))
            .trim();
        cleaned.to_string()
    }

    /// Extract a `(file:line)` location hint from a Prisma message, if present.
    fn extract_prisma_location(message: &str) -> Option<Location> {
        let re = regex::Regex::new(r"(?:(\S+\.\w+):(\d+))").ok()?;
        let caps = re.captures(message)?;
        let file = caps.get(1)?.as_str();
        let line: u32 = caps.get(2)?.as_str().parse().ok()?;
        Some(Location::new(file).with_line(line))
    }
}

impl Default for NpmParser {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputParser for NpmParser {
    // Custom parse implementation for NPM output
    fn parse(&self, output: &str) -> ParseResult<Vec<Issue>> {
        // ESLint's JSON formatter (`--format json`) is a structured document,
        // not line-oriented text; parse it before any line preprocessing.
        if let Some(issues) = self.parse_eslint_json(output) {
            return ParseResult::Full(issues);
        }

        // Pre-process: find matching filter from TOML config, fallback to for_turbo()
        let processor = get_post_processor("turbo run");
        let clean = processor.process(output);

        // Strip turbo prefixes from lines with package information
        let lines_with_packages = self.strip_turbo_prefixes_with_package(&clean);

        let mut issues = Vec::new();
        let mut i = 0;

        // Pre-extract plain lines for multi-line format parsing
        let plain_lines: Vec<String> =
            lines_with_packages.iter().map(|(_, l)| l.clone()).collect();

        // Track current package context
        let mut current_package: Option<String> = None;

        while i < lines_with_packages.len() {
            let (package, line) = &lines_with_packages[i];

            // Update current package context when we see a new package
            if package.is_some() {
                current_package = package.clone();
            }

            // Prisma error blocks are multi-line and start with `Error: Pdddd`.
            // Consume the whole block at once so its message lines are not
            // misparsed as ESLint/TypeScript diagnostics.
            if NpmParser::prisma_error_code(line).is_some() {
                let (mut prisma_issues, new_index) =
                    self.parse_prisma_errors(&lines_with_packages, i);
                for issue in &mut prisma_issues {
                    if let Some(ref pkg) = current_package {
                        issue.package = Some(pkg.clone());
                    }
                }
                issues.append(&mut prisma_issues);
                i = new_index;
                continue;
            }

            // Prisma 6.x prints a free-form `Error: <description>` line right
            // before the `Error code: Pdddd` marker. Skip it here so the
            // generic error parser does not emit a duplicate issue; the next
            // iteration consumes it as part of the Prisma block.
            if line.trim().starts_with("Error:")
                && i + 1 < lines_with_packages.len()
                && NpmParser::prisma_error_code(lines_with_packages[i + 1].1.trim()).is_some()
            {
                i += 1;
                continue;
            }

            // Vite's dedicated failure markers belong to bundler output. When
            // the resolved tool is not a bundler, skip the marker and its
            // paired `Error:` line instead of letting the generic fallback
            // report them as lint/type diagnostics.
            if !self.allows_bundler() {
                let trimmed = line.trim();
                if trimmed == "error during build:" || trimmed == "error during prerender:" {
                    i += 1;
                    if i < lines_with_packages.len()
                        && lines_with_packages[i].1.trim().starts_with("Error:")
                    {
                        i += 1;
                    }
                    continue;
                }
            }

            // Prioritize parsing of TypeScript formats (formats with parentheses)
            if self.allows_typescript() {
                if let Some(mut issue) = self.parse_typescript_format(line) {
                    // Add package information
                    if let Some(ref pkg) = current_package {
                        issue = issue.with_package(pkg);
                    }
                    issues.push(issue);
                    i += 1;
                    continue;
                }
            }

            // Bundler/transpiler diagnostics (Vite, tsup, esbuild, webpack,
            // Rollup, Next.js). These have their own error shapes and are only
            // enabled when the resolved tool is a bundler (or the tool is
            // unknown, preserving the generic multi-format fallback).
            if self.allows_bundler() {
                let (bundler_issue_opt, new_index) = self.parse_bundler_error(&plain_lines, i);
                if let Some(mut issue) = bundler_issue_opt {
                    if let Some(ref pkg) = current_package {
                        issue = issue.with_package(pkg);
                    }
                    issues.push(issue);
                    i = new_index;
                    continue;
                }
            }

            // Next.js build output format: "./path/file.tsx\nError: message"
            if self.allows_next() {
                let (next_issue_opt, new_index) = self.parse_next_build_pair(&plain_lines, i);
                if let Some(mut issue) = next_issue_opt {
                    if let Some(ref pkg) = current_package {
                        issue = issue.with_package(pkg);
                    }
                    issues.push(issue);
                    i = new_index;
                    continue;
                }
            }

            // Parsing the ESLint Format
            if self.allows_eslint() {
                let (issue_opt, new_index) = self.parse_eslint_format(
                    &lines_with_packages,
                    i,
                    current_package.as_deref(),
                );
                if let Some(mut issue) = issue_opt {
                    // Add package information
                    if let Some(ref pkg) = current_package {
                        issue.package = Some(pkg.clone());
                    }
                    issues.push(issue);
                    i = new_index;
                    continue;
                }
            }

            // Prettier output format: standalone file paths or [error]/[warn] lines
            // Must come after ESLint to avoid stealing ESLint context lines
            if self.allows_prettier() {
                let (prettier_issue_opt, new_index) =
                    self.parse_prettier_line_with_context(&plain_lines, i);
                if let Some(mut issue) = prettier_issue_opt {
                    if let Some(ref pkg) = current_package {
                        issue = issue.with_package(pkg);
                    }
                    issues.push(issue);
                    i = new_index;
                    continue;
                }
            }

            // Parsing NPM Errors
            if let Some(mut issue) = self.parse_npm_error(line) {
                if let Some(ref pkg) = current_package {
                    issue = issue.with_package(pkg);
                }
                issues.push(issue);
                i += 1;
                continue;
            }

            // Resolving NPM Dependency Missing Errors
            if let Some(mut issue) = self.parse_npm_missing_dep(line) {
                if let Some(ref pkg) = current_package {
                    issue = issue.with_package(pkg);
                }
                issues.push(issue);
                i += 1;
                continue;
            }

            // Analyzing npm audit security vulnerabilities
            let (audit_issue_opt, new_index) = self.parse_npm_audit_vulnerability(&plain_lines, i);
            if let Some(mut issue) = audit_issue_opt {
                if let Some(ref pkg) = current_package {
                    issue.package = Some(pkg.clone());
                }
                issues.push(issue);
                i = new_index;
                continue;
            }

            // Generic error analysis
            if let Some(mut issue) = self.parse_generic_error(line) {
                if let Some(ref pkg) = current_package {
                    issue = issue.with_package(pkg);
                }
                issues.push(issue);
            }

            i += 1;
        }

        ParseResult::Full(issues)
    }
}

impl TestOutputParser for NpmParser {
    fn parse_test_output(&self, output: &str) -> ParsedTestOutput {
        // Playwright's JSON reporter output is structured rather than line-based.
        // Detect it before the text-based Jest/Vitest/Mocha parsers so the JSON
        // body is not misread as generic diagnostics.
        if let Some(playwright) = self.parse_playwright_json(output) {
            return playwright;
        }

        // Node.js built-in test runner (`node --test`) emits TAP.
        if let Some(tap) = self.parse_tap_output(output) {
            return tap;
        }

        let mut result = ParsedTestOutput::new();

        // 1. Reuse of existing logic to resolve compilation/type-checking issues
        result.compile_issues = <Self as OutputParser>::parse(self, output).data_or_default_owned();

        // 2. Parsing test execution results
        let lines: Vec<&str> = output.lines().collect();
        let mut i = 0;

        while i < lines.len() {
            let line = lines[i];

            // Parse Jest test case line: "✓ <name> (<time>)" or "✕ <name> (<time>)"
            if let Some(test_case) = self.parse_jest_test_line(line) {
                match test_case.status {
                    TestStatus::Passed => result.passed_tests.push(test_case),
                    TestStatus::Failed => result.failed_tests.push(test_case),
                    TestStatus::Ignored(_) => result.ignored_tests.push(test_case),
                }
                i += 1;
                continue;
            }

            // Parsing Vitest test case line: " ✓ <name> <time>"
            if let Some(test_case) = self.parse_vitest_test_line(line) {
                match test_case.status {
                    TestStatus::Passed => result.passed_tests.push(test_case),
                    TestStatus::Failed => result.failed_tests.push(test_case),
                    TestStatus::Ignored(_) => result.ignored_tests.push(test_case),
                }
                i += 1;
                continue;
            }

            // Parsing Mocha Test Case Lines
            if let Some(test_case) = self.parse_mocha_test_line(line) {
                match test_case.status {
                    TestStatus::Passed => result.passed_tests.push(test_case),
                    TestStatus::Failed => result.failed_tests.push(test_case),
                    TestStatus::Ignored(_) => result.ignored_tests.push(test_case),
                }
                i += 1;
                continue;
            }

            // Parsing Jest Test Results Summary
            if line.starts_with("Tests:") {
                result.test_summary = self.parse_jest_summary(line);
            }

            // Analyzing Vitest Test Results Summary.
            // Vitest prints a "Tests  2 failed | 2 passed (4)" line; in a
            // non-TTY run that summary is the *only* per-test information
            // emitted, so it has to be recognised on its own rather than via
            // the neighbouring "Test Files" line.
            if is_vitest_tests_summary_line(line) {
                result.test_summary = self.parse_vitest_summary(line);
            }

            // Analyzing Mocha Test Results Summary
            if line.starts_with("  ") && line.contains(" passing") && line.contains(" failing") {
                result.test_summary = self.parse_mocha_summary(line);
            }

            i += 1;
        }

        result
    }
}

impl NpmParser {
    /// Parse TAP output emitted by the Node.js built-in test runner
    /// (`node --test`) and other TAP-compatible runners.
    ///
    /// TAP is line-oriented: `ok N - name`, `not ok N - name`,
    /// `# SKIP`/`# TODO` directives, and a summary block with
    /// `# tests N` / `# pass N` / `# fail N` / `# skip N`.
    fn parse_tap_output(&self, output: &str) -> Option<ParsedTestOutput> {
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
    fn parse_tap_test_line(line: &str) -> Option<TestCase> {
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
    fn tap_count(directive: &str, key: &str) -> Option<usize> {
        let rest = directive.strip_prefix(key)?;
        let rest = rest.trim_start();
        let rest = rest.strip_prefix(':').unwrap_or(rest).trim();
        rest.split_whitespace().next()?.parse().ok()
    }

    /// Parsing Jest Test Case Lines
    /// 格式: "✓ test name (5 ms)" 或 "✕ test name (5 ms)"
    fn parse_jest_test_line(&self, line: &str) -> Option<TestCase> {
        let trimmed = line.trim();

        // 通过: "✓ test name"
        if let Some(name) = trimmed.strip_prefix('✓') {
            let name = name.trim();
            // 提取时间: "test name (5 ms)"
            let (name, time) = self.extract_time_from_name(name);
            return Some(TestCase {
                name,
                status: TestStatus::Passed,
                location: None,
                failure_details: None,
                execution_time: time,
            });
        }

        // 失败: "✕ test name"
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

        // 跳过: "○ test name"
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
    /// 格式: " ✓ test name 5ms" 或 " ✗ test name 5ms"
    fn parse_vitest_test_line(&self, line: &str) -> Option<TestCase> {
        let trimmed = line.trim();

        // 通过: "✓ test name 5ms"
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

        // 失败: "✗ test name 5ms"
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

        // 跳过: "⏭ test name"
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
    /// 格式: " ✓ test name" 或 " 1) test name"
    fn parse_mocha_test_line(&self, line: &str) -> Option<TestCase> {
        let trimmed = line.trim();

        // 通过: "✓ test name"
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

        // 失败: "1) test name"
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
    /// 格式: "test name (5 ms)" -> ("test name", Some(0.005))
    fn extract_time_from_name(&self, name: &str) -> (String, Option<f64>) {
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
    /// 格式: "test name 5ms" -> ("test name", Some(0.005))
    fn extract_vitest_time(&self, rest: &str) -> (String, Option<f64>) {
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
    /// 格式: "Tests: 5 passed, 1 failed, 2 skipped, 10 total"
    fn parse_jest_summary(&self, line: &str) -> Option<TestSummary> {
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
    fn parse_vitest_summary(&self, line: &str) -> Option<TestSummary> {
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
    /// 格式: " 5 passing (10ms)" 或 " 5 passing (10ms)\n 1 failing"
    fn parse_mocha_summary(&self, line: &str) -> Option<TestSummary> {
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
    fn parse_playwright_json(&self, text: &str) -> Option<ParsedTestOutput> {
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

/// Report whether a line is Vitest's per-test count summary.
///
/// The line looks like `      Tests  2 failed | 2 passed (4)`. It must be
/// distinguished from the neighbouring `Test Files  1 failed (1)` line, which
/// counts *files* rather than tests and would otherwise overwrite the summary
/// with the wrong numbers.
fn is_vitest_tests_summary_line(line: &str) -> bool {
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

    // ── Tool-specific dispatch ──────────────────────────────────────

    #[test]
    fn test_for_tool_eslint_parses_eslint_output() {
        let parser = NpmParser::for_tool(NpmTool::Eslint);
        let output = "src/index.ts\n  4:7  error  'unusedVar' is assigned a value but never used  @typescript-eslint/no-unused-vars\n";
        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].location.file_path, "src/index.ts");
        assert_eq!(issues[0].location.line_number, Some(4));
    }

    #[test]
    fn test_for_tool_prettier_ignores_eslint_diagnostics() {
        let parser = NpmParser::for_tool(NpmTool::Prettier);
        let output = "src/index.ts\n  4:7  error  unexpected token  no-unused-vars\n";
        let issues = parser.parse(output).data_or_default_owned();
        assert!(
            issues.is_empty(),
            "ESLint output must not be read as Prettier: {issues:?}"
        );
    }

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
    fn test_bundler_shape_respects_tool_hint() {
        let webpack_output =
            "ERROR in ./src/app.js 3:0-20\nModule not found: Error: Can't resolve './missing'\n";
        let vite = NpmParser::for_tool(NpmTool::Vite);
        let lint = NpmParser::for_tool(NpmTool::Eslint);

        let with_bundler_hint = vite.parse(webpack_output).data_or_default_owned();
        let with_lint_hint = lint.parse(webpack_output).data_or_default_owned();

        assert_eq!(with_bundler_hint[0].location.file_path, "./src/app.js");
        // With a lint hint the bundler format is not enabled, so the generic
        // error fallback yields an unknown location.
        assert_eq!(with_lint_hint[0].location.file_path, "unknown");
    }

    // ── Vitest summary parsing ──────────────────────────────────────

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

    #[test]
    fn test_parse_typescript_parentheses() {
        let parser = NpmParser::new();
        let line = "src/file.ts(10,5): error TS1234: Message";
        let issue = parser
            .parse_typescript_format(line)
            .expect("Failed to parse");

        assert_eq!(issue.location.file_path, "src/file.ts");
        assert_eq!(issue.location.line_number, Some(10));
        assert_eq!(issue.location.column_number, Some(5));
        assert_eq!(issue.message, "Message");
        assert!(matches!(issue.level, IssueLevel::Error));
        assert!(issue.code.is_some());
    }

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
    fn test_parse_interleaved_turbo_output() {
        let parser = NpmParser::new();

        // Full end-to-end parse of interleaved turbo output: each package's
        // issues must keep both their package and their own file path.
        let output = r#"@pnpm-turbo/web:lint: $ eslint src --ext .ts
@pnpm-turbo/utils:lint: $ eslint src --ext .ts
@pnpm-turbo/web:lint: /workspace/test-projects/pnpm-turbo/packages/web/src/main.ts
@pnpm-turbo/utils:lint: /workspace/test-projects/pnpm-turbo/packages/utils/src/index.ts
@pnpm-turbo/web:lint:    8:7   error  'unusedVar' is assigned a value but never used  @typescript-eslint/no-unused-vars
@pnpm-turbo/utils:lint:    4:9   error  'unusedSum' is assigned a value but never used  @typescript-eslint/no-unused-vars
@pnpm-turbo/web:lint:   11:1   error  Unexpected console statement                    no-console
@pnpm-turbo/utils:lint:   16:35  error  Unexpected any. Specify a different type        @typescript-eslint/no-explicit-any"#;

        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 4, "Should parse 4 issues, got {issues:?}");

        let web_issues: Vec<_> = issues
            .iter()
            .filter(|i| i.package.as_deref() == Some("@pnpm-turbo/web"))
            .collect();
        let utils_issues: Vec<_> = issues
            .iter()
            .filter(|i| i.package.as_deref() == Some("@pnpm-turbo/utils"))
            .collect();

        assert_eq!(web_issues.len(), 2);
        assert_eq!(utils_issues.len(), 2);

        for issue in web_issues {
            assert!(
                issue.location.file_path.contains("packages/web/src/main.ts"),
                "web issue file: {}",
                issue.location.file_path
            );
        }
        for issue in utils_issues {
            assert!(
                issue.location.file_path.contains("packages/utils/src/index.ts"),
                "utils issue file: {}",
                issue.location.file_path
            );
        }
    }

    #[test]
    fn test_strip_turbo_prefixes() {
        let parser = NpmParser::new();

        // Test basic turbo prefix stripping
        let input = "web:lint:    4:7   error    'unusedVariable' is assigned a value but never used  @typescript-eslint/no-unused-vars";
        let result = parser.strip_turbo_prefixes(input);
        assert_eq!(result, "    4:7   error    'unusedVariable' is assigned a value but never used  @typescript-eslint/no-unused-vars");

        // Test multi-line output
        let input = "web:lint: line 1\nweb:lint:    4:7   error    message  rule\nnormal line";
        let result = parser.strip_turbo_prefixes(input);
        assert_eq!(
            result,
            " line 1\n    4:7   error    message  rule\nnormal line"
        );

        // Test with task name containing hyphen
        let input = "docs:type-check:    1:1   error    message  rule";
        let result = parser.strip_turbo_prefixes(input);
        assert_eq!(result, "    1:1   error    message  rule");
    }

    #[test]
    fn test_parse_with_turbo_prefix() {
        let parser = NpmParser::new();

        // Test parsing output with turbo prefixes
        let output = r#"web:lint: src/index.ts
web:lint:    4:7   error    'unusedVariable' is assigned a value but never used  @typescript-eslint/no-unused-vars
web:lint:    7:24  warning  'unusedParam' is defined but never used              @typescript-eslint/no-unused-vars"#;

        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(issues.len(), 2, "Should parse 2 issues with turbo prefix");

        let first = &issues[0];
        assert_eq!(first.location.line_number, Some(4));
        assert!(matches!(first.level, IssueLevel::Error));

        let second = &issues[1];
        assert_eq!(second.location.line_number, Some(7));
        assert!(matches!(second.level, IssueLevel::Warning));
    }

    #[test]
    fn test_parse_turbo_tui_format() {
        let parser = NpmParser::new();

        // Test parsing output with turbo TUI format (from user's real output)
        let output = r#"┌─ @graph-agent/storage#lint > cache hit, replaying logs f184635148ed46e6 

> @graph-agent/storage@1.0.0 lint D:\project\packages\storage
> eslint . --ext .ts


D:\project\packages\storage\src\json\base-json-storage.ts
   16:3   warning  'CompressionResult' is defined but never used  @typescript-eslint/no-unused-vars
   422:17  warning  'id' is assigned a value but never used        @typescript-eslint/no-unused-vars

✖ 7 problems (0 errors, 7 warnings)
└─ @graph-agent/storage#lint ──"#;

        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(
            issues.len(),
            2,
            "Should parse 2 ESLint issues from turbo TUI output, found {}",
            issues.len()
        );

        let first = &issues[0];
        assert_eq!(
            first.location.file_path,
            "D:\\project\\packages\\storage\\src\\json\\base-json-storage.ts"
        );
        assert_eq!(first.location.line_number, Some(16));
        assert_eq!(first.location.column_number, Some(3));
        assert!(matches!(first.level, IssueLevel::Warning));
        assert!(first.message.contains("CompressionResult"));

        let second = &issues[1];
        assert_eq!(second.location.line_number, Some(422));
        assert_eq!(second.location.column_number, Some(17));
        assert!(matches!(second.level, IssueLevel::Warning));
        assert!(second.message.contains("id"));
    }

    #[test]
    fn test_strip_turbo_tui_borders() {
        let parser = NpmParser::new();

        // TUI borders are now handled by OutputPostProcessor, not by strip_turbo_prefixes
        let input = "\u{2514}\u{2500} @graph-agent/storage#lint > cache hit, replaying logs";
        let result = parser.strip_turbo_prefixes(input);
        assert!(
            !result.is_empty(),
            "Non-empty because TUI handling moved to OutputPostProcessor"
        );

        // strip_turbo_prefixes still handles package prefix extraction
        let input = "@graph-agent/storage#lint:   16:3   warning  message  rule";
        let result = parser.strip_turbo_prefixes(input);
        assert_eq!(result, "   16:3   warning  message  rule");
    }

    #[test]
    fn test_parse_eslint_compact_format() {
        let parser = NpmParser::new();

        // Test ESLint compact format: file:line:col: level message
        let line = "src/index.js:1:1: error: Missing semicolon semi";
        let issue = parser.parse_typescript_format(line);

        assert!(issue.is_some(), "Should parse ESLint compact format");
        let issue = issue.unwrap();
        assert_eq!(issue.location.file_path, "src/index.js");
        assert_eq!(issue.location.line_number, Some(1));
        assert_eq!(issue.location.column_number, Some(1));
        assert!(matches!(issue.level, IssueLevel::Error));
        assert!(issue.message.contains("Missing semicolon"));
    }

    #[test]
    fn test_parse_eslint_compact_format_warning() {
        let parser = NpmParser::new();

        // Test ESLint compact format with warning
        let line = "src/index.js:2:5: warning: Unused variable 'foo' no-unused-vars";
        let issue = parser.parse_typescript_format(line);

        assert!(
            issue.is_some(),
            "Should parse ESLint compact format warning"
        );
        let issue = issue.unwrap();
        assert_eq!(issue.location.file_path, "src/index.js");
        assert_eq!(issue.location.line_number, Some(2));
        assert_eq!(issue.location.column_number, Some(5));
        assert!(matches!(issue.level, IssueLevel::Warning));
        assert!(issue.message.contains("Unused variable"));
    }

    #[test]
    fn test_extract_package_from_turbo_output() {
        let parser = NpmParser::new();

        // Test scoped package with hash format
        let line = "@graph-agent/storage#lint:   16:3   warning  message  rule";
        let (package, content) = parser.extract_package_and_content(line);
        assert_eq!(package, Some("@graph-agent/storage".to_string()));
        assert_eq!(content, "   16:3   warning  message  rule");

        // Test scoped package with colon format
        let line = "@graph-agent/common-utils:lint:   10:5  error  message";
        let (package, content) = parser.extract_package_and_content(line);
        assert_eq!(package, Some("@graph-agent/common-utils".to_string()));
        assert_eq!(content, "   10:5  error  message");

        // Test non-scoped package
        let line = "web:lint:   4:7   error  message  rule";
        let (package, content) = parser.extract_package_and_content(line);
        assert_eq!(package, Some("web".to_string()));
        assert_eq!(content, "   4:7   error  message  rule");

        // Test file path (should not extract package)
        let line = "src/index.ts:   4:7   error  message";
        let (package, _content) = parser.extract_package_and_content(line);
        assert_eq!(package, None);
    }

    #[test]
    fn test_parse_with_package_information() {
        let parser = NpmParser::new();

        // Test parsing output with multiple packages
        let output = r#"@graph-agent/storage#lint: D:\project\packages\storage\src\index.ts
@graph-agent/storage#lint:    16:3   warning  'CompressionResult' is defined but never used  @typescript-eslint/no-unused-vars
@graph-agent/common-utils#lint: D:\project\packages\common-utils\src\utils.ts
@graph-agent/common-utils#lint:    10:5  error  Unexpected any  @typescript-eslint/no-explicit-any"#;

        let issues = parser.parse(output).data_or_default_owned();
        assert_eq!(
            issues.len(),
            2,
            "Should parse 2 issues from different packages"
        );

        // Verify first issue has package information
        let first = &issues[0];
        assert_eq!(first.package, Some("@graph-agent/storage".to_string()));
        assert_eq!(first.location.line_number, Some(16));
        assert!(matches!(first.level, IssueLevel::Warning));

        // Verify second issue has package information
        let second = &issues[1];
        assert_eq!(
            second.package,
            Some("@graph-agent/common-utils".to_string())
        );
        assert_eq!(second.location.line_number, Some(10));
        assert!(matches!(second.level, IssueLevel::Error));
    }

    #[test]
    fn test_strip_turbo_prefixes_with_package() {
        let parser = NpmParser::new();

        let output = r#"web:lint: src/index.ts
web:lint:    4:7   error  'unusedVariable' is assigned a value but never used  @typescript-eslint/no-unused-vars
app:lint: src/utils.ts
app:lint:    10:5  warning  Unexpected any  @typescript-eslint/no-explicit-any"#;

        let lines_with_packages = parser.strip_turbo_prefixes_with_package(output);

        // Should have 4 lines (2 file paths + 2 issues)
        assert!(
            lines_with_packages.len() >= 2,
            "Should have at least 2 lines with content"
        );

        // Check that package information is preserved
        let package_lines: Vec<_> = lines_with_packages
            .iter()
            .filter(|(pkg, _)| pkg.is_some())
            .collect();
        assert!(
            package_lines.len() >= 2,
            "Should have at least 2 lines with package info"
        );
    }

    #[test]
    fn test_parse_tsc_native_format() {
        let parser = NpmParser::new();
        // tsc native format: file.ts(line,col): error TS2345: message
        let line = "src/app.ts(10,5): error TS2345: Type 'X' is not assignable to type 'Y'";
        let issue = parser
            .parse_typescript_format(line)
            .expect("Should parse tsc native format");

        assert_eq!(issue.location.file_path, "src/app.ts");
        assert_eq!(issue.location.line_number, Some(10));
        assert_eq!(issue.location.column_number, Some(5));
        assert!(matches!(issue.level, IssueLevel::Error));
        assert!(issue.message.contains("Type 'X' is not assignable"));
    }

    #[test]
    fn test_parse_tsc_flag_format() {
        let parser = NpmParser::new();
        // tsc flag format: file.ts:line:col - error TS2345: message
        let line =
            "src/app.ts:5:3 - error TS2322: Type 'string' is not assignable to type 'number'";
        let issue = parser
            .parse_typescript_format(line)
            .expect("Should parse tsc flag format");

        assert_eq!(issue.location.file_path, "src/app.ts");
        assert_eq!(issue.location.line_number, Some(5));
        assert_eq!(issue.location.column_number, Some(3));
        assert!(matches!(issue.level, IssueLevel::Error));
        assert!(issue.message.contains("Type 'string' is not assignable"));
    }

    #[test]
    fn test_parse_tsc_warning_flag_format() {
        let parser = NpmParser::new();
        // tsc with warning: file.ts:line:col - warning TS6133: message
        let line = "src/util.ts:10:7 - warning TS6133: 'unusedVar' is declared but its value is never read";
        let issue = parser
            .parse_typescript_format(line)
            .expect("Should parse tsc warning format");

        assert_eq!(issue.location.file_path, "src/util.ts");
        assert_eq!(issue.location.line_number, Some(10));
        assert_eq!(issue.location.column_number, Some(7));
        assert!(matches!(issue.level, IssueLevel::Warning));
        assert!(issue.message.contains("unusedVar"));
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
    fn test_parse_turbo_output_with_failure_summary() {
        let parser = NpmParser::new();

        // Full turbo CI output: real ESLint issues + failure summary lines
        let output = r#"@pnpm-turbo/web:lint: $ eslint src --ext .ts
@pnpm-turbo/web:lint: /workspace/test-projects/pnpm-turbo/packages/web/src/main.ts
@pnpm-turbo/web:lint:    8:7   error  'unusedVar' is assigned a value but never used  @typescript-eslint/no-unused-vars
@pnpm-turbo/web:lint:   11:1   error  Unexpected console statement                    no-console
@pnpm-turbo/web:lint: [ELIFECYCLE] Command failed with exit code 1.
@pnpm-turbo/web#lint:  ERROR  command (/workspace/test-projects/pnpm-turbo/packages/web) /usr/local/bin/pnpm run lint exited (1)
Failed:    @pnpm-turbo/web#lint
 ERROR  run failed: command  exited (1)"#;

        let issues = parser.parse(output).data_or_default_owned();

        assert_eq!(
            issues.len(),
            2,
            "Only the 2 real ESLint issues should be parsed, found {}: {:?}",
            issues.len(),
            issues.iter().map(|i| &i.message).collect::<Vec<_>>()
        );

        assert_eq!(issues[0].location.line_number, Some(8));
        assert_eq!(issues[1].location.line_number, Some(11));
        assert_eq!(
            issues[0].package.as_deref(),
            Some("@pnpm-turbo/web"),
            "Package context should be preserved"
        );
    }

    // ── Playwright JSON reporter ─────────────────────────────────────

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

    // ── Prisma CLI errors ────────────────────────────────────────────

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

    #[test]
    fn test_prettier_recognizes_modern_extensions() {
        let parser = NpmParser::new();
        for path in [
            "src/app.mjs",
            "lib/util.tsx",
            "styles/main.scss",
            "docs/guide.mdx",
            "config/app.yaml",
            "src/App.vue",
        ] {
            let lines = vec![format!("[warn] {}", path)];
            let (issue, _) = parser.parse_prettier_line_with_context(&lines, 0);
            let issue = issue.unwrap_or_else(|| panic!("expected prettier issue for {}", path));
            assert_eq!(issue.location.file_path, path);
        }
    }

    #[test]
    fn test_prettier_recognizes_standalone_paths() {
        let parser = NpmParser::new();
        let lines = vec!["components/Button.mjs".to_string()];
        let (issue, _) = parser.parse_prettier_line_with_context(&lines, 0);
        assert_eq!(
            issue.expect("standalone path should be parsed").location.file_path,
            "components/Button.mjs"
        );
    }

    #[test]
    fn test_prettier_ignores_summary_line() {
        let parser = NpmParser::new();
        let lines =
            vec!["[warn] Code style issues found in the above file(s).".to_string()];
        let (issue, _) = parser.parse_prettier_line_with_context(&lines, 0);
        assert!(issue.is_none());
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
