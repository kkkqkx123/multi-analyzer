//! Ty Analyzer
//! Run ty check commands and parse the output

use crate::core::{
    run_analyzer, AnalysisResult, AnalyzeOptions, AnalyzerError, BuildAnalyzer, CommandBuilder,
    OutputParser, TechStack,
};

use super::parser::TyParser;

pub struct TyAnalyzer {
    parser: TyParser,
}

impl TyAnalyzer {
    pub fn new() -> Self {
        Self {
            parser: TyParser::new(),
        }
    }

    /// Build the command string passed to `ty`.
    ///
    /// The default subcommand requests the concise output format, which is
    /// stable and easy to parse. When the user supplies a subcommand, we keep
    /// it but append the concise output format and disable colors unless they
    /// already specified those options. This keeps parser input predictable
    /// while still allowing advanced ty flags such as `--warn` / `--error`.
    fn create_command_builder(&self, options: &AnalyzeOptions) -> CommandBuilder {
        let raw = options
            .subcommand
            .as_ref()
            .map(|s| s.as_str())
            .unwrap_or("check .");

        let mut command = raw.trim().to_string();
        if !command.contains("--output-format") {
            command.push_str(" --output-format concise");
        }
        if !command.contains("--color") {
            command.push_str(" --color never");
        }

        CommandBuilder::from_exec_string(&format!("ty {}", command))
    }
}

impl Default for TyAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl BuildAnalyzer for TyAnalyzer {
    fn tech_stack(&self) -> TechStack {
        TechStack::Ty
    }

    fn supported_commands(&self) -> Vec<&str> {
        vec!["ty", "python-type-check"]
    }

    fn analyze(&self, options: &AnalyzeOptions) -> Result<AnalysisResult, AnalyzerError> {
        let builder = self.create_command_builder(options);
        let result = run_analyzer(&builder, &self.parser, options)?;
        eprintln!("Found {} issues", result.total_issues);
        Ok(result)
    }

    fn parser(&self) -> &dyn OutputParser {
        &self.parser
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tech_stack_and_commands() {
        let analyzer = TyAnalyzer::new();
        assert_eq!(analyzer.tech_stack(), TechStack::Ty);
        assert!(analyzer.supported_commands().contains(&"ty"));
        assert!(analyzer.supported_commands().contains(&"python-type-check"));
    }
}
