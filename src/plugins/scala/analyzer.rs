//! Scala Analyzer
//! Runs Scala compiler/build commands and parses the output.

use crate::core::{
    run_analyzer, AnalysisResult, AnalyzeOptions, AnalyzerError, BuildAnalyzer, CommandBuilder,
    OutputParser, TechStack,
};

use super::parser::ScalaParser;

/// Executables that can drive a Scala analysis. When the subcommand's first
/// token is one of these, it is used directly as the program; otherwise the
/// analyzer falls back to the standalone `scalac` compiler.
const SCALA_TOOL_PROGRAMS: &[&str] = &[
    "scalac", "scala", "sbt", "scala-cli", "gradle", "gradlew", "mvn",
];

pub struct ScalaAnalyzer {
    parser: ScalaParser,
}

impl ScalaAnalyzer {
    pub fn new() -> Self {
        Self {
            parser: ScalaParser::new(),
        }
    }

    /// Build the command to execute.
    ///
    /// Strategy: if the subcommand starts with a known Scala-capable tool
    /// (`scalac`/`scala`/`sbt`/`scala-cli`/`gradle`/`gradlew`/`mvn`), use it as
    /// the program and pass the remaining tokens as arguments. Otherwise treat
    /// the whole subcommand as arguments to `scalac` (e.g. `src/App.scala -d out`).
    fn create_command_builder(&self, options: &AnalyzeOptions) -> CommandBuilder {
        let command_str = options
            .subcommand
            .as_ref()
            .map(|s| s.as_str().trim())
            .unwrap_or("");

        if command_str.is_empty() {
            return CommandBuilder::new("scalac");
        }

        let mut tokens = command_str.split_whitespace();
        let first = tokens.next().unwrap_or("scalac");

        if SCALA_TOOL_PROGRAMS.contains(&first) {
            let mut builder = CommandBuilder::new(first);
            for arg in tokens {
                builder = builder.arg(arg);
            }
            builder
        } else {
            let mut builder = CommandBuilder::new("scalac");
            for arg in command_str.split_whitespace() {
                builder = builder.arg(arg);
            }
            builder
        }
    }
}

impl Default for ScalaAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl BuildAnalyzer for ScalaAnalyzer {
    fn tech_stack(&self) -> TechStack {
        TechStack::Scala
    }

    fn supported_commands(&self) -> Vec<&str> {
        vec!["scala", "scalac", "sbt", "scala-cli"]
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
    fn test_scala_analyzer_name() {
        let analyzer = ScalaAnalyzer::new();
        assert_eq!(analyzer.name(), "scala");
    }

    #[test]
    fn test_supported_commands() {
        let analyzer = ScalaAnalyzer::new();
        let commands = analyzer.supported_commands();
        assert!(commands.contains(&"scala"));
        assert!(commands.contains(&"scalac"));
        assert!(commands.contains(&"sbt"));
        assert!(commands.contains(&"scala-cli"));
    }

    #[test]
    fn test_default_program_is_scalac() {
        let analyzer = ScalaAnalyzer::new();
        let options = AnalyzeOptions {
            subcommand: Some(SubCommand::new("src/App.scala -d out")),
            ..Default::default()
        };
        let builder = analyzer.create_command_builder(&options);
        assert_eq!(builder.command_string(), "scalac src/App.scala -d out");
    }

    #[test]
    fn test_explicit_sbt_program_preserved() {
        let analyzer = ScalaAnalyzer::new();
        let options = AnalyzeOptions {
            subcommand: Some(SubCommand::new("sbt compile")),
            ..Default::default()
        };
        let builder = analyzer.create_command_builder(&options);
        assert_eq!(builder.command_string(), "sbt compile");
    }

    #[test]
    fn test_empty_subcommand_defaults_to_scalac() {
        let analyzer = ScalaAnalyzer::new();
        let builder = analyzer.create_command_builder(&AnalyzeOptions::default());
        assert_eq!(builder.command_string(), "scalac");
    }
}
