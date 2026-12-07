//! Semantic validation for loaded configuration.
//!
//! Deserialization only checks types. This module catches semantic errors early
//! (bad regular expressions, unknown tech-stack references, empty command exec)
//! so they surface at load time instead of failing silently during analysis.
//!
//! Validation is intentionally non-fatal: problems are reported as warnings and
//! the offending config section is ignored, keeping the CLI usable. Callers can
//! inspect [`ValidationReport`] to decide whether to abort.

use std::collections::HashMap;

use regex::Regex;

use super::global::AppConfig;
use super::modules::CommandConfig;

/// A single configuration problem found during validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationIssue {
    pub section: String,
    pub message: String,
}

impl std::fmt::Display for ValidationIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.section, self.message)
    }
}

/// Collected validation problems for one configuration.
#[derive(Debug, Default)]
pub struct ValidationReport {
    pub issues: Vec<ValidationIssue>,
}

impl ValidationReport {
    pub fn is_empty(&self) -> bool {
        self.issues.is_empty()
    }

    pub fn len(&self) -> usize {
        self.issues.len()
    }

    /// Print all issues as warnings to stderr.
    pub fn warn_all(&self) {
        for issue in &self.issues {
            eprintln!("Warning: invalid configuration - {}", issue);
        }
    }
}

/// Validate a configuration, returning all semantic problems found.
pub fn validate(config: &AppConfig) -> ValidationReport {
    let mut report = ValidationReport::default();

    // Validate report format and verbosity values.
    if !matches!(
        config.report.format.as_str(),
        "markdown" | "json" | "html" | "raw" | "raw-json" | "raw_json"
    ) {
        report.issues.push(ValidationIssue {
            section: "report.format".to_string(),
            message: format!(
                "unknown format '{}'; falling back to markdown",
                config.report.format
            ),
        });
    }
    if !matches!(
        config.report.verbosity.as_str(),
        "minimal" | "normal" | "verbose"
    ) {
        report.issues.push(ValidationIssue {
            section: "report.verbosity".to_string(),
            message: format!(
                "unknown verbosity '{}'; falling back to normal",
                config.report.verbosity
            ),
        });
    }

    // Validate noise / keep regex patterns in the filter section.
    for pattern in config
        .filter
        .noise_patterns
        .iter()
        .chain(config.filter.keep_patterns.iter())
    {
        if let Err(e) = Regex::new(pattern) {
            report.issues.push(ValidationIssue {
                section: "filter".to_string(),
                message: format!("invalid regex '{}': {}", pattern, e),
            });
        }
    }

    validate_commands(&config.commands, &mut report);
    validate_tech_stacks(&config.tech_stacks, &mut report);

    report
}

fn validate_commands(commands: &HashMap<String, CommandConfig>, report: &mut ValidationReport) {
    for (alias, cmd) in commands {
        if cmd.exec.trim().is_empty() {
            report.issues.push(ValidationIssue {
                section: format!("commands.{}", alias),
                message: "empty 'exec' command".to_string(),
            });
        }
    }
}

fn validate_tech_stacks(
    stacks: &HashMap<String, super::modules::TechStackConfig>,
    report: &mut ValidationReport,
) {
    for (name, stack) in stacks {
        for (cmd_name, cmd) in &stack.commands {
            if cmd.exec.trim().is_empty() {
                report.issues.push(ValidationIssue {
                    section: format!("tech_stacks.{}.commands.{}", name, cmd_name),
                    message: "empty 'exec' command".to_string(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::modules::CommandConfig;

    #[test]
    fn test_default_config_is_valid() {
        let report = validate(&AppConfig::default());
        assert!(report.is_empty());
    }

    #[test]
    fn test_bad_format_reported() {
        let mut config = AppConfig::default();
        config.report.format = "yaml".to_string();
        let report = validate(&config);
        assert_eq!(report.len(), 1);
        assert!(report.issues[0].section.contains("format"));
    }

    #[test]
    fn test_bad_regex_reported() {
        let mut config = AppConfig::default();
        config.filter.noise_patterns = vec!["([".to_string()];
        let report = validate(&config);
        assert_eq!(report.len(), 1);
        assert!(report.issues[0].message.contains("invalid regex"));
    }

    #[test]
    fn test_empty_exec_reported() {
        let mut config = AppConfig::default();
        config.commands.insert(
            "lint".to_string(),
            CommandConfig {
                exec: String::new(),
                description: None,
                tech_stacks: vec![],
                enabled: true,
            },
        );
        let report = validate(&config);
        assert_eq!(report.len(), 1);
        assert!(report.issues[0].message.contains("empty"));
    }
}
