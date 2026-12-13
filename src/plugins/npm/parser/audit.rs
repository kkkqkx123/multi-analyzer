//! npm built-in output parsing: `npm error` lines, missing dependencies
//! and `npm audit` vulnerability reports.

use crate::core::{Issue, IssueLevel, Location};
use super::NpmParser;

impl NpmParser {
    /// Parsing NPM Audit Error Formats
    /// Format: "npm error code CODE" or "npm error message"
    pub(super) fn parse_npm_error(&self, line: &str) -> Option<Issue> {
        let trimmed = line.trim();

        // Matches "npm error code XXX"
        if trimmed.starts_with("npm error code") {
            let code = trimmed.strip_prefix("npm error code").unwrap_or("").trim();
            return Some(Issue::new(
                IssueLevel::Error,
                format!("NPM error code: {}", code),
                Location::new("package.json"),
            ));
        }

        // Matches "npm error XXX" (excluding the code line)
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
    /// Format: "npm error missing: package@version, required by package@version"
    pub(super) fn parse_npm_missing_dep(&self, line: &str) -> Option<Issue> {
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
    pub(super) fn parse_npm_audit_vulnerability(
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

        // Parse severity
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
}
