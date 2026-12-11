//! Meson Analyzer
//! Runs Meson commands and parses their output.

use crate::core::{
    run_analyzer, AnalysisResult, AnalyzeOptions, AnalyzerError, BuildAnalyzer, CommandBuilder,
    OutputParser, TechStack, TestAnalyzer, TestOptions, TestOutputParser,
};

use super::parser::{MesonParser, MesonTestParser};

/// Analyzer for the Meson build system.
///
/// `meson setup` generates a build directory (default backend: Ninja), and
/// `meson compile` drives Ninja, which in turn invokes the C/C++ compiler.
/// Diagnostics therefore come from two sources: Meson itself and the backend
/// compiler; both are handled by `MesonParser`. The test runner
/// (`meson test`) is analyzed by `MesonTestParser` through the
/// `TestAnalyzer` path.
pub struct MesonAnalyzer {
    parser: MesonParser,
    test_parser: MesonTestParser,
}

impl MesonAnalyzer {
    pub fn new() -> Self {
        Self {
            parser: MesonParser::new(),
            test_parser: MesonTestParser::new(),
        }
    }

    fn create_command_builder(&self, options: &AnalyzeOptions) -> CommandBuilder {
        let mut builder = CommandBuilder::new("meson");

        // A user-supplied subcommand takes precedence and is passed through
        // verbatim (e.g. `analyzer meson "setup builddir"`).
        if let Some(sub) = options.subcommand.as_ref() {
            let sub = sub.as_str().trim();
            if !sub.is_empty() && sub != "meson" {
                for arg in sub.split_whitespace() {
                    builder = builder.arg(arg);
                }
                return builder;
            }
        }

        // No explicit subcommand: build an existing build directory.
        //   meson compile -C <build_dir> [target]
        let build_dir = options.build_dir.as_deref().unwrap_or("build");
        builder = builder.arg("compile").arg("-C").arg(build_dir);
        if let Some(ref target) = options.target {
            builder = builder.arg(target);
        }
        builder
    }
}

impl Default for MesonAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl BuildAnalyzer for MesonAnalyzer {
    fn tech_stack(&self) -> TechStack {
        TechStack::Meson
    }

    fn supported_commands(&self) -> Vec<&str> {
        vec!["meson", "meson-build"]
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

    fn as_test_analyzer(&self) -> Option<&dyn TestAnalyzer> {
        Some(self)
    }
}

impl TestAnalyzer for MesonAnalyzer {
    fn supports_test(&self) -> bool {
        true
    }

    fn build_test_command(&self, options: &TestOptions) -> CommandBuilder {
        let mut builder = CommandBuilder::new("meson");

        // Default to "test" when the command is empty; otherwise pass the
        // user's argument list through verbatim (e.g. `meson test -C build`).
        let command_str = if options.command.is_empty() {
            "test"
        } else {
            options.command.as_str()
        };
        let args: Vec<&str> = command_str.split_whitespace().collect();

        // Make failure logs available to the parser unless the user already
        // controls verbosity / interactivity explicitly.
        let controls_output = args.iter().any(|a| {
            matches!(*a, "--print-errorlogs" | "-v" | "--verbose" | "--gdb" | "--interactive")
        });

        for arg in args {
            builder = builder.arg(arg);
        }
        if !controls_output {
            builder = builder.arg("--print-errorlogs");
        }

        builder
    }

    fn test_parser(&self) -> Option<&dyn TestOutputParser> {
        Some(&self.test_parser)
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
        assert!(prog.ends_with("meson"), "unexpected program: {}", prog);
        assert_eq!(args, expected_args);
    }

    #[test]
    fn test_subcommand_passthrough() {
        let analyzer = MesonAnalyzer::new();
        let builder = analyzer.create_command_builder(&analyze_options(Some("setup builddir")));
        assert_builder(&builder, &["setup", "builddir"]);
    }

    #[test]
    fn test_subcommand_compile_passthrough() {
        let analyzer = MesonAnalyzer::new();
        let builder = analyzer.create_command_builder(&analyze_options(Some("compile -C out")));
        assert_builder(&builder, &["compile", "-C", "out"]);
    }

    #[test]
    fn test_default_is_compile_mode() {
        let analyzer = MesonAnalyzer::new();
        let builder = analyzer.create_command_builder(&analyze_options(None));
        assert_builder(&builder, &["compile", "-C", "build"]);
    }

    #[test]
    fn test_build_dir_option() {
        let mut options = analyze_options(None);
        options.build_dir = Some("meson-out".to_string());
        let builder = MesonAnalyzer::new().create_command_builder(&options);
        assert_builder(&builder, &["compile", "-C", "meson-out"]);
    }

    #[test]
    fn test_build_target_option() {
        let mut options = analyze_options(None);
        options.build_dir = Some("out".to_string());
        options.target = Some("demo".to_string());
        let builder = MesonAnalyzer::new().create_command_builder(&options);
        assert_builder(&builder, &["compile", "-C", "out", "demo"]);
    }

    #[test]
    fn test_program_name_as_subcommand_falls_back_to_default() {
        let analyzer = MesonAnalyzer::new();
        let builder = analyzer.create_command_builder(&analyze_options(Some("meson")));
        assert_builder(&builder, &["compile", "-C", "build"]);
    }
}
