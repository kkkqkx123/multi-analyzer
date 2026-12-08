//! Ninja Analyzer
//! Runs Ninja commands and parses their output.

use crate::core::{
    run_analyzer, AnalysisResult, AnalyzeOptions, AnalyzerError, BuildAnalyzer, CommandBuilder,
    OutputParser, TechStack,
};

use super::parser::NinjaParser;

/// Analyzer for the Ninja build executor.
///
/// Ninja reads `build.ninja` and invokes the C/C++ compiler directly, so its
/// output contains the standard compiler diagnostics plus Ninja's own
/// `ninja: error:` lines and `FAILED:` target blocks.
pub struct NinjaAnalyzer {
    parser: NinjaParser,
}

impl NinjaAnalyzer {
    pub fn new() -> Self {
        Self {
            parser: NinjaParser::new(),
        }
    }

    fn create_command_builder(&self, options: &AnalyzeOptions) -> CommandBuilder {
        let mut builder = CommandBuilder::new("ninja");

        // A user-supplied subcommand/flags string is passed through verbatim
        // (e.g. `analyzer ninja "-C build"`).
        if let Some(sub) = options.subcommand.as_ref() {
            let sub = sub.as_str().trim();
            if !sub.is_empty() && sub != "ninja" {
                for arg in sub.split_whitespace() {
                    builder = builder.arg(arg);
                }
                return builder;
            }
        }

        // No explicit command: build an existing build directory.
        //   ninja -C <build_dir> [target]
        let build_dir = options.build_dir.as_deref().unwrap_or("build");
        builder = builder.arg("-C").arg(build_dir);
        if let Some(ref target) = options.target {
            builder = builder.arg(target);
        }
        builder
    }
}

impl Default for NinjaAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl BuildAnalyzer for NinjaAnalyzer {
    fn tech_stack(&self) -> TechStack {
        TechStack::Ninja
    }

    fn supported_commands(&self) -> Vec<&str> {
        vec!["ninja", "ninja-build"]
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

    fn analyze_options(subcommand: Option<&str>) -> AnalyzeOptions {
        let mut o = AnalyzeOptions::default();
        if let Some(s) = subcommand {
            o.subcommand = Some(SubCommand::new(s.to_string()));
        }
        o
    }

    fn cmd_args(builder: &CommandBuilder) -> (String, Vec<String>) {
        let cmd = builder.build();
        (
            cmd.get_program().to_string_lossy().to_string(),
            cmd.get_args()
                .map(|a| a.to_string_lossy().to_string())
                .collect(),
        )
    }

    fn assert_builder(builder: &CommandBuilder, expected_args: &[&str]) {
        let (prog, args) = cmd_args(builder);
        assert!(prog.ends_with("ninja"), "unexpected program: {}", prog);
        assert_eq!(args, expected_args);
    }

    #[test]
    fn test_subcommand_passthrough() {
        let analyzer = NinjaAnalyzer::new();
        let builder = analyzer.create_command_builder(&analyze_options(Some("-C out demo")));
        assert_builder(&builder, &["-C", "out", "demo"]);
    }

    #[test]
    fn test_default_build_dir() {
        let analyzer = NinjaAnalyzer::new();
        let builder = analyzer.create_command_builder(&analyze_options(None));
        assert_builder(&builder, &["-C", "build"]);
    }

    #[test]
    fn test_build_dir_option() {
        let mut options = analyze_options(None);
        options.build_dir = Some("ninja-out".to_string());
        let builder = NinjaAnalyzer::new().create_command_builder(&options);
        assert_builder(&builder, &["-C", "ninja-out"]);
    }

    #[test]
    fn test_build_target_option() {
        let mut options = analyze_options(None);
        options.build_dir = Some("out".to_string());
        options.target = Some("demo".to_string());
        let builder = NinjaAnalyzer::new().create_command_builder(&options);
        assert_builder(&builder, &["-C", "out", "demo"]);
    }

    #[test]
    fn test_program_name_as_subcommand_falls_back_to_default() {
        let analyzer = NinjaAnalyzer::new();
        let builder = analyzer.create_command_builder(&analyze_options(Some("ninja")));
        assert_builder(&builder, &["-C", "build"]);
    }
}
