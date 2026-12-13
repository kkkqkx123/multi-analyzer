//! NPM/Node.js Analyzer
//! Run the npm/pnpm/yarn command and parse the output

use crate::core::{
    run_analyzer, AnalysisResult, AnalyzeOptions, AnalyzerError, BuildAnalyzer, CommandBuilder,
    OutputParser, TechStack, TestAnalyzer, TestOptions, TestOutputParser,
};

use super::parser::NpmParser;
use super::scripts::{resolve_primary_tool, NpmTool, ScriptResolver};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManager {
    Npm,
    Pnpm,
    Yarn,
}

impl PackageManager {
    fn as_str(&self) -> &str {
        match self {
            PackageManager::Npm => "npm",
            PackageManager::Pnpm => "pnpm",
            PackageManager::Yarn => "yarn",
        }
    }

    fn build_command(&self, options: &AnalyzeOptions) -> CommandBuilder {
        let command_str = options
            .subcommand
            .as_ref()
            .map(|s| s.as_str())
            .unwrap_or("");

        // Build command directly from the command string
        let mut builder = CommandBuilder::new(self.as_str());

        // Split the command string and add as arguments
        for arg in command_str.split_whitespace() {
            builder = builder.arg(arg);
        }

        // Set CI=true to disable turbo TUI mode and get plain text output
        builder.env("CI", "true")
    }
}

pub struct NpmAnalyzer {
    parser: NpmParser,
    package_manager: PackageManager,
    resolver: ScriptResolver,
}

impl NpmAnalyzer {
    pub fn new(package_manager: PackageManager) -> Self {
        Self {
            parser: NpmParser::new(),
            package_manager,
            resolver: ScriptResolver::load(),
        }
    }

    /// Replace the script resolver, e.g. with one built from an explicit
    /// `package.json` (tests) or a manifest outside the current directory.
    pub fn with_resolver(mut self, resolver: ScriptResolver) -> Self {
        self.resolver = resolver;
        self
    }

    /// Resolve the command to the single tool it will actually run.
    ///
    /// Accepts the normalized `run <script>` form as well as a direct tool
    /// invocation. Returns `None` when the command runs several tools (or an
    /// unknown one), in which case the generic parser is used.
    pub fn resolve_tool(&self, command_str: &str) -> Option<NpmTool> {
        resolve_primary_tool(command_str, &self.resolver)
    }

    pub fn npm() -> Self {
        Self::new(PackageManager::Npm)
    }

    pub fn pnpm() -> Self {
        Self::new(PackageManager::Pnpm)
    }

    pub fn yarn() -> Self {
        Self::new(PackageManager::Yarn)
    }

    /// Build a directly-executable command for CLI tools that are discovered
    /// through the npm tech stack but are not npm scripts (Playwright, Prisma,
    /// tsc, ESLint, Prettier).
    ///
    /// The discover rules normalize such commands to `run playwright test ...`,
    /// `run prisma <action> ...`, `run tsc ...`, `run eslint ...` or
    /// `run prettier ...`. Those would become `npm run playwright ...` and
    /// require a matching project script. Instead, translate them into the
    /// package manager's exec form so the tool runs without a script:
    ///
    /// - npm:   `npx playwright test ...` / `npx prisma <action> ...` / `npx tsc ...` /
    ///          `npx eslint ...` / `npx prettier ...`
    /// - pnpm:  `pnpm exec <tool> ...`
    /// - yarn:  `yarn <tool> ...`
    ///
    /// Playwright always receives `--reporter=json` (unless the user already
    /// supplied one) so the JSON parser gets structured output. tsc, ESLint
    /// and Prettier arguments are forwarded verbatim: their plain-text output
    /// formats (TypeScript diagnostics, ESLint stylish, Prettier
    /// `[warn]`/`[error]` lines) are already handled by the parser. A
    /// `CI=true` environment is set to keep runners in non-interactive mode.
    fn build_tool_command(&self, command_str: &str) -> Option<CommandBuilder> {
        let trimmed = command_str.trim();
        if trimmed.is_empty() {
            return None;
        }

        let mut tokens: Vec<&str> = trimmed.split_whitespace().collect();
        // The discover rules may prepend `run` (script form) or `exec`
        // (package-manager exec form); users may also type the tool name
        // directly. Accept all three.
        while matches!(tokens.first(), Some(&"run") | Some(&"exec")) {
            tokens.remove(0);
        }

        let tool = *tokens.first()?;
        // `node --test` must run the interpreter directly: routing it through
        // `npx node` could resolve to an unrelated package.
        if tool == "node" {
            let mut builder = CommandBuilder::new("node");
            for arg in tokens.iter().skip(1) {
                builder = builder.arg(*arg);
            }
            return Some(builder.env("CI", "true"));
        }
        // Only tool invocations are rewritten to the exec form. Script names
        // (e.g. `run lint`) are left to the package manager.
        NpmTool::from_token(tool)?;
        let is_playwright = tool == "playwright";

        let mut builder = match self.package_manager {
            PackageManager::Npm => CommandBuilder::new("npx"),
            PackageManager::Pnpm => {
                CommandBuilder::new("pnpm").arg("exec")
            }
            PackageManager::Yarn => CommandBuilder::new("yarn"),
        };
        builder = builder.arg(tool);
        for arg in tokens.iter().skip(1) {
            builder = builder.arg(*arg);
        }

        if is_playwright
            && !tokens.iter().any(|a| a.contains("--reporter=json") || *a == "--reporter")
        {
            builder = builder.arg("--reporter=json");
        }

        Some(builder.env("CI", "true"))
    }
}

impl Default for NpmAnalyzer {
    fn default() -> Self {
        Self::new(PackageManager::Npm)
    }
}

impl BuildAnalyzer for NpmAnalyzer {
    fn tech_stack(&self) -> TechStack {
        match self.package_manager {
            PackageManager::Npm => TechStack::Npm,
            PackageManager::Pnpm => TechStack::Pnpm,
            PackageManager::Yarn => TechStack::Yarn,
        }
    }

    fn supported_commands(&self) -> Vec<&str> {
        vec![self.package_manager.as_str(), "node"]
    }

    fn analyze(&self, options: &AnalyzeOptions) -> Result<AnalysisResult, AnalyzerError> {
        let command_str = options
            .subcommand
            .as_ref()
            .map(|s| s.as_str())
            .unwrap_or("");
        let builder = self
            .build_tool_command(command_str)
            .unwrap_or_else(|| self.package_manager.build_command(options));
        // Pick the parser from the tool the command actually runs. When the
        // script chains several tools (or runs an unknown one), keep the
        // generic multi-format parser.
        let parser = match self.resolve_tool(command_str) {
            Some(tool) => NpmParser::for_tool(tool),
            None => NpmParser::new(),
        };
        let result = run_analyzer(&builder, &parser, options)?;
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

impl TestAnalyzer for NpmAnalyzer {
    fn supports_test(&self) -> bool {
        true
    }

    fn build_test_command(&self, options: &TestOptions) -> CommandBuilder {
        // Playwright/Prisma are not npm scripts; normalize them to an exec form.
        if let Some(builder) = self.build_tool_command(&options.command) {
            return builder;
        }

        let mut builder = CommandBuilder::new(self.package_manager.as_str());

        // Default to "test" if no command specified
        let command_str = if options.command.is_empty() {
            "test"
        } else {
            &options.command
        };

        for arg in command_str.split_whitespace() {
            builder = builder.arg(arg);
        }

        // Adding test filters (test name mode)
        if let Some(ref filter) = options.filter {
            builder = builder.arg(filter);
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

    #[test]
    fn test_build_tool_command_playwright_npm() {
        let analyzer = NpmAnalyzer::npm();
        let builder = analyzer
            .build_tool_command("run playwright test")
            .expect("playwright should be normalized");
        assert_eq!(
            builder.command_string(),
            "npx playwright test --reporter=json"
        );
    }

    #[test]
    fn test_build_tool_command_playwright_direct() {
        let analyzer = NpmAnalyzer::npm();
        let builder = analyzer
            .build_tool_command("playwright test --project=chromium")
            .expect("playwright should be normalized");
        assert_eq!(
            builder.command_string(),
            "npx playwright test --project=chromium --reporter=json"
        );
    }

    #[test]
    fn test_build_tool_command_playwright_keeps_explicit_reporter() {
        let analyzer = NpmAnalyzer::npm();
        let builder = analyzer
            .build_tool_command("run playwright test --reporter=json")
            .expect("playwright should be normalized");
        assert_eq!(
            builder.command_string(),
            "npx playwright test --reporter=json"
        );
    }

    #[test]
    fn test_build_tool_command_playwright_pnpm() {
        let analyzer = NpmAnalyzer::pnpm();
        let builder = analyzer
            .build_tool_command("run playwright test")
            .expect("playwright should be normalized");
        assert_eq!(
            builder.command_string(),
            "pnpm exec playwright test --reporter=json"
        );
    }

    #[test]
    fn test_build_tool_command_playwright_yarn() {
        let analyzer = NpmAnalyzer::yarn();
        let builder = analyzer
            .build_tool_command("run playwright test")
            .expect("playwright should be normalized");
        assert_eq!(
            builder.command_string(),
            "yarn playwright test --reporter=json"
        );
    }

    #[test]
    fn test_build_tool_command_prisma_npm() {
        let analyzer = NpmAnalyzer::npm();
        let builder = analyzer
            .build_tool_command("run prisma validate")
            .expect("prisma should be normalized");
        assert_eq!(builder.command_string(), "npx prisma validate");
    }

    #[test]
    fn test_build_tool_command_prisma_db_push() {
        let analyzer = NpmAnalyzer::npm();
        let builder = analyzer
            .build_tool_command("run prisma db push")
            .expect("prisma should be normalized");
        assert_eq!(builder.command_string(), "npx prisma db push");
    }

    #[test]
    fn test_build_tool_command_prisma_direct() {
        let analyzer = NpmAnalyzer::npm();
        let builder = analyzer
            .build_tool_command("prisma migrate dev")
            .expect("prisma should be normalized");
        assert_eq!(builder.command_string(), "npx prisma migrate dev");
    }

    #[test]
    fn test_build_tool_command_ignores_ordinary_script() {
        let analyzer = NpmAnalyzer::npm();
        assert!(analyzer.build_tool_command("run lint").is_none());
        assert!(analyzer.build_tool_command("test").is_none());
        assert!(analyzer.build_tool_command("").is_none());
    }

    #[test]
    fn test_build_tool_command_tsc_npm() {
        let analyzer = NpmAnalyzer::npm();
        let builder = analyzer
            .build_tool_command("run tsc --noEmit")
            .expect("tsc should be normalized");
        assert_eq!(builder.command_string(), "npx tsc --noEmit");
    }

    #[test]
    fn test_build_tool_command_tsc_direct() {
        let analyzer = NpmAnalyzer::npm();
        let builder = analyzer
            .build_tool_command("tsc --noEmit --strict")
            .expect("tsc should be normalized");
        assert_eq!(builder.command_string(), "npx tsc --noEmit --strict");
    }

    #[test]
    fn test_build_tool_command_eslint_pnpm() {
        let analyzer = NpmAnalyzer::pnpm();
        let builder = analyzer
            .build_tool_command("run eslint src --ext .ts")
            .expect("eslint should be normalized");
        assert_eq!(builder.command_string(), "pnpm exec eslint src --ext .ts");
    }

    #[test]
    fn test_build_tool_command_prettier_yarn() {
        let analyzer = NpmAnalyzer::yarn();
        let builder = analyzer
            .build_tool_command("run prettier --check .")
            .expect("prettier should be normalized");
        assert_eq!(builder.command_string(), "yarn prettier --check .");
    }

    #[test]
    fn test_resolve_tool_from_package_script() {
        use std::collections::HashMap;

        let scripts = HashMap::from([
            ("build".to_string(), "vite build".to_string()),
            ("spec".to_string(), "vitest run".to_string()),
            ("lint".to_string(), "eslint .".to_string()),
            ("both".to_string(), "eslint . && prettier --check .".to_string()),
        ]);
        let analyzer = NpmAnalyzer::npm().with_resolver(ScriptResolver::from_scripts(scripts));

        // Script names are not dispatch keys: the tool comes from the body.
        assert_eq!(analyzer.resolve_tool("run build"), Some(NpmTool::Vite));
        assert_eq!(analyzer.resolve_tool("run spec"), Some(NpmTool::Vitest));
        assert_eq!(analyzer.resolve_tool("run lint"), Some(NpmTool::Eslint));
        // Multiple tools -> no single hint, generic parser is used.
        assert_eq!(analyzer.resolve_tool("run both"), None);
        // Unknown scripts also fall back.
        assert_eq!(analyzer.resolve_tool("run missing"), None);

        // Direct tool invocations resolve without the manifest.
        assert_eq!(analyzer.resolve_tool("tsc --noEmit"), Some(NpmTool::Tsc));
        assert_eq!(analyzer.resolve_tool("vite build"), Some(NpmTool::Vite));
    }
}
