//! NPM/Node.js Output Parser
//! Parsing the output of npm/pnpm/yarn lint and type-check

use crate::config::filter_compiler::compile_toml_filter;
use crate::config::filter_registry::FilterRegistry;
use crate::core::utils::OutputPostProcessor;
use crate::core::{
    BaseParser, Issue, OutputParser, ParseResult, ParsedTestOutput, TestOutputParser, TestStatus,
};
use std::sync::OnceLock;

use super::scripts::NpmTool;
use self::test_runners::is_vitest_tests_summary_line;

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
}


mod audit;
mod bundler;
mod eslint;
mod prisma;
mod prettier;
mod test_runners;
mod typescript;

impl NpmParser {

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::IssueLevel;

    // ── Tool dispatch & turbo pipeline ─────────────────────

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
}
