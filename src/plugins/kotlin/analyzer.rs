//! Kotlin Analyzer
//! Runs Kotlin compiler/build commands and parses the output.

use crate::core::{
    run_analyzer, AnalysisResult, AnalyzeOptions, AnalyzerError, BuildAnalyzer, CommandBuilder,
    OutputParser, TechStack,
};

use super::parser::KotlinParser;

/// Executables that can drive a Kotlin analysis. When the subcommand's first
/// token is one of these, it is used directly as the program; otherwise the
/// analyzer falls back to the standalone `kotlinc` compiler.
const KOTLIN_TOOL_PROGRAMS: &[&str] = &["kotlinc", "kotlin", "gradle", "gradlew", "mvn"];

pub struct KotlinAnalyzer {
    parser: KotlinParser,
}

impl KotlinAnalyzer {
    pub fn new() -> Self {
        Self {
            parser: KotlinParser::new(),
        }
    }

    /// Build the command to execute.
    ///
    /// Strategy: if the subcommand starts with a known Kotlin-capable tool
    /// (`kotlinc`/`kotlin`/`gradle`/`gradlew`/`mvn`), use it as the program and
    /// pass the remaining tokens as arguments. Otherwise treat the whole
    /// subcommand as arguments to `kotlinc` (e.g. `src/Main.kt -d out`).
    fn create_command_builder(&self, options: &AnalyzeOptions) -> CommandBuilder {
        let command_str = options
            .subcommand
            .as_ref()
            .map(|s| s.as_str().trim())
            .unwrap_or("");

        if command_str.is_empty() {
            return CommandBuilder::new("kotlinc");
        }

        let mut tokens = command_str.split_whitespace();
        let first = tokens.next().unwrap_or("kotlinc");

        if KOTLIN_TOOL_PROGRAMS.contains(&first) {
            let mut builder = CommandBuilder::new(first);
            for arg in tokens {
                builder = builder.arg(arg);
            }
            builder
        } else {
            let mut builder = CommandBuilder::new("kotlinc");
            for arg in command_str.split_whitespace() {
                builder = builder.arg(arg);
            }
            builder
        }
    }
}

impl Default for KotlinAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl BuildAnalyzer for KotlinAnalyzer {
    fn tech_stack(&self) -> TechStack {
        TechStack::Kotlin
    }

    fn supported_commands(&self) -> Vec<&str> {
        vec!["kotlin", "kotlinc"]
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
    use crate::core::SubCommand;

    #[test]
    fn test_kotlin_analyzer_name() {
        let analyzer = KotlinAnalyzer::new();
        assert_eq!(analyzer.name(), "kotlin");
    }

    #[test]
    fn test_supported_commands() {
        let analyzer = KotlinAnalyzer::new();
        let commands = analyzer.supported_commands();
        assert!(commands.contains(&"kotlin"));
        assert!(commands.contains(&"kotlinc"));
    }

    #[test]
    fn test_default_program_is_kotlinc() {
        let analyzer = KotlinAnalyzer::new();
        let options = AnalyzeOptions {
            subcommand: Some(SubCommand::new("src/Main.kt -d out")),
            ..Default::default()
        };
        let builder = analyzer.create_command_builder(&options);
        assert_eq!(builder.command_string(), "kotlinc src/Main.kt -d out");
    }

    #[test]
    fn test_explicit_program_preserved() {
        let analyzer = KotlinAnalyzer::new();
        let options = AnalyzeOptions {
            subcommand: Some(SubCommand::new("gradle compileKotlin")),
            ..Default::default()
        };
        let builder = analyzer.create_command_builder(&options);
        assert_eq!(builder.command_string(), "gradle compileKotlin");
    }

    #[test]
    fn test_empty_subcommand_defaults_to_kotlinc() {
        let analyzer = KotlinAnalyzer::new();
        let builder = analyzer.create_command_builder(&AnalyzeOptions::default());
        assert_eq!(builder.command_string(), "kotlinc");
    }
}
