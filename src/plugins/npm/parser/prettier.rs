//! Prettier output parsing (`[warn]`/`[error]` lines and `--check` paths).

use crate::core::{Issue, IssueLevel, Location};
use super::NpmParser;

impl NpmParser {
    /// Parse prettier output. Also checks context to avoid false positives
    /// from ESLint output (where file path lines precede diagnostic lines).
    pub(super) fn parse_prettier_line_with_context(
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
    pub(super) fn is_prettier_target(path: &str) -> bool {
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
    pub(super) fn looks_like_file_path(path: &str) -> bool {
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
    pub(super) fn has_following_eslint_diagnostic(lines: &[String], index: usize) -> bool {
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
