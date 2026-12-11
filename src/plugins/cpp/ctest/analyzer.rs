//! CTest Analyzer
//! Runs CTest (the CMake test-driver) and parses its output.

use crate::core::{
    run_analyzer, AnalysisResult, AnalyzeOptions, AnalyzerError, BuildAnalyzer, CommandBuilder,
    OutputParser, TechStack, TestAnalyzer, TestOptions, TestOutputParser,
};

use super::parser::CTestParser;

/// Analyzer for CTest, the CMake test-driver program.
///
/// `ctest` executes the tests registered by a CMake project via
/// `enable_testing()` / `add_test()`. The stack is test-only: every
/// invocation is treated as a test command (see `TechStack::CTest`).
pub struct CTestAnalyzer {
    parser: CTestParser,
}

impl CTestAnalyzer {
    pub fn new() -> Self {
        Self {
            parser: CTestParser::new(),
        }
    }

    /// True when the argument list already controls result verbosity, so
    /// `--output-on-failure` must not be appended a second time.
    fn has_failure_output_flag(args: &[&str]) -> bool {
        args.iter()
            .any(|a| matches!(*a, "--output-on-failure" | "--output-log" | "-N" | "-Q" | "--quiet"))
    }

    fn create_command_builder(&self, options: &AnalyzeOptions) -> CommandBuilder {
        let mut builder = CommandBuilder::new("ctest");

        // A user-supplied argument list takes precedence and is passed through
        // verbatim (e.g. `analyzer run "ctest -R unit"`).
        if let Some(sub) = options.subcommand.as_ref() {
            for arg in sub.as_str().split_whitespace() {
                builder = builder.arg(arg);
            }
            return builder;
        }

        // Default mode: run the whole suite from the build directory and echo
        // failed test logs so compiler diagnostics can be recovered.
        builder = builder.arg("--output-on-failure");
        if let Some(dir) = options.build_dir.as_deref() {
            if dir != "." {
                builder = builder.arg("--test-dir").arg(dir);
            }
        }
        builder
    }
}

impl Default for CTestAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl BuildAnalyzer for CTestAnalyzer {
    fn tech_stack(&self) -> TechStack {
        TechStack::CTest
    }

    fn supported_commands(&self) -> Vec<&str> {
        vec!["ctest"]
    }

    fn name(&self) -> &'static str {
        "ctest"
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

impl TestAnalyzer for CTestAnalyzer {
    fn supports_test(&self) -> bool {
        true
    }

    fn build_test_command(&self, options: &TestOptions) -> CommandBuilder {
        let mut builder = CommandBuilder::new("ctest");

        let args: Vec<&str> = options.command.split_whitespace().collect();
        let needs_failure_flag = !Self::has_failure_output_flag(&args);

        for arg in args {
            builder = builder.arg(arg);
        }

        if needs_failure_flag {
            builder = builder.arg("--output-on-failure");
        }

        builder
    }

    fn test_parser(&self) -> Option<&dyn TestOutputParser> {
        Some(&self.parser)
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

    #[test]
    fn test_default_command() {
        let builder = CTestAnalyzer::new().create_command_builder(&analyze_options(None));
        let (prog, args) = cmd_args(&builder);
        assert!(prog.ends_with("ctest"), "unexpected program: {}", prog);
        assert_eq!(args, vec!["--output-on-failure".to_string()]);
    }

    #[test]
    fn test_args_passthrough() {
        let builder =
            CTestAnalyzer::new().create_command_builder(&analyze_options(Some("-R unit -V")));
        let (_, args) = cmd_args(&builder);
        assert_eq!(args, vec!["-R".to_string(), "unit".to_string(), "-V".to_string()]);
    }

    #[test]
    fn test_build_dir_adds_test_dir() {
        let mut options = analyze_options(None);
        options.build_dir = Some("cmake-out".to_string());
        let builder = CTestAnalyzer::new().create_command_builder(&options);
        let (_, args) = cmd_args(&builder);
        assert_eq!(
            args,
            vec![
                "--output-on-failure".to_string(),
                "--test-dir".to_string(),
                "cmake-out".to_string()
            ]
        );
    }

    #[test]
    fn test_test_command_default() {
        let options = TestOptions::default();
        let builder = CTestAnalyzer::new().build_test_command(&options);
        let (_, args) = cmd_args(&builder);
        assert_eq!(args, vec!["--output-on-failure".to_string()]);
    }

    #[test]
    fn test_test_command_appends_output_on_failure() {
        let mut options = TestOptions::default();
        options.command = "-R unit".to_string();
        let builder = CTestAnalyzer::new().build_test_command(&options);
        let (_, args) = cmd_args(&builder);
        assert_eq!(
            args,
            vec!["-R".to_string(), "unit".to_string(), "--output-on-failure".to_string()]
        );
    }

    #[test]
    fn test_test_command_respects_explicit_flag() {
        let mut options = TestOptions::default();
        options.command = "--output-on-failure -R unit".to_string();
        let builder = CTestAnalyzer::new().build_test_command(&options);
        let (_, args) = cmd_args(&builder);
        let count = args
            .iter()
            .filter(|a| a.as_str() == "--output-on-failure")
            .count();
        assert_eq!(count, 1, "flag must not be appended twice");
    }

    #[test]
    fn test_tech_stack() {
        assert_eq!(CTestAnalyzer::new().tech_stack(), TechStack::CTest);
        assert!(CTestAnalyzer::new().supports_test());
    }
}
