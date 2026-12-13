//! NPM/Node.js Analyzer
//! Run the npm/pnpm/yarn command and parse the output

use crate::core::{
    run_analyzer, AnalysisResult, AnalyzeOptions, AnalyzerError, BuildAnalyzer, CommandBuilder,
    OutputParser, TechStack, TestAnalyzer, TestOptions, TestOutputParser,
};

use super::parser::NpmParser;
use super::scripts::{resolve_primary_tool, split_args, strip_exec_prefixes, NpmTool, ScriptResolver};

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

        // Quote-aware argv split: quoted arguments with spaces stay whole.
        for arg in split_args(command_str) {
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
    /// Builtins with remote (registry/credentials) side effects. Local
    /// builtins such as `install`/`ci`/`rebuild` are part of normal workflows
    /// and stay allowed. The list is deliberately coarse: read-only
    /// subcommands of these builtins (e.g. `npm access list`, `npm token ls`)
    /// are also refused, which is acceptable for an analyzer that exists to
    /// run build/lint/test commands.
    const REMOTE_SIDE_EFFECT_BUILTINS: [&str; 10] = [
        "publish",
        "unpublish",
        "deprecate",
        "star",
        "unstar",
        "access",
        "adduser",
        "login",
        "logout",
        "token",
    ];

    /// Return the registry-mutating builtin `command_str` invokes, if any.
    ///
    /// Comparison is case-insensitive because discover rules compile with
    /// `(?i)` while keeping captured tokens verbatim: `npm PUBLISH` yields
    /// subcommand `PUBLISH`, and npm itself accepts that spelling.
    ///
    /// Only the bare builtin form (`npm publish`) and the nested
    /// package-manager form (`yarn npm publish` normalized to the subcommand
    /// `npm publish`) are intercepted. A `run`/`exec` token stops the scan:
    /// the normalized `run <script>` / `exec <tool>` forms address project
    /// scripts (possibly named "publish") or explicit tool invocations and
    /// stay allowed.
    fn remote_side_effect_command(command_str: &str) -> Option<String> {
        let tokens: Vec<&str> = command_str.trim().split_whitespace().collect();
        let first = *tokens.first()?;

        let is_side_effect = |token: &str| {
            Self::REMOTE_SIDE_EFFECT_BUILTINS
                .iter()
                .any(|b| token.eq_ignore_ascii_case(b))
        };

        if first.eq_ignore_ascii_case("run") || first.eq_ignore_ascii_case("exec") {
            return None;
        }
        if is_side_effect(first) {
            return Some(first.to_ascii_lowercase());
        }

        // Nested package-manager form, e.g. `yarn npm publish` → subcommand
        // `npm publish`: the builtin token is not the first token, so scan
        // the remaining tokens one level deep. `run`/`exec` switches back to
        // project-script/tool semantics and is always allowed.
        if matches!(first.to_ascii_lowercase().as_str(), "npm" | "pnpm" | "yarn") {
            for token in tokens.iter().skip(1) {
                if token.eq_ignore_ascii_case("run") || token.eq_ignore_ascii_case("exec") {
                    return None;
                }
                if is_side_effect(token) {
                    return Some(token.to_ascii_lowercase());
                }
            }
        }

        None
    }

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

        // Quote-aware argv split; discover rules may prepend `run` (script
        // form) or `exec` (package-manager exec form) and users may also type
        // the tool name directly. Strip all of those prefixes — the same
        // stripping drives `resolve_command_tools`, keeping the command that
        // runs and the parser hint in agreement.
        let raw_tokens = split_args(trimmed);
        let tokens = strip_exec_prefixes(&raw_tokens);
        let tool = tokens.first()?;

        // `node --test` must run the interpreter directly: routing it through
        // `npx node` could resolve to an unrelated package.
        if tool == "node" {
            let mut builder = CommandBuilder::new("node");
            for arg in tokens.iter().skip(1) {
                builder = builder.arg(arg);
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
            builder = builder.arg(arg);
        }

        if is_playwright
            && !tokens
                .iter()
                .any(|a| a.contains("--reporter=json") || a.as_str() == "--reporter")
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
        // The analyzer exists to run build/lint/test commands and parse
        // diagnostics. Registry-mutating builtins (`npm publish` & co.) have
        // remote side effects and no diagnostic output; refuse them instead
        // of executing them as a surprise. Project scripts (`run publish`)
        // stay allowed: they are explicit user-defined automation.
        if let Some(builtin) = Self::remote_side_effect_command(command_str) {
            return Err(AnalyzerError::CommandFailed(format!(
                "refusing to execute '{} {}': this npm builtin mutates the \
                 registry; run it directly instead of through the analyzer",
                self.package_manager.as_str(),
                builtin
            )));
        }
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

        // Quote-aware argv split: quoted arguments with spaces stay whole.
        for arg in split_args(command_str) {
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
    fn test_build_tool_command_keeps_quoted_args_whole() {
        let analyzer = NpmAnalyzer::npm();
        let builder = analyzer
            .build_tool_command(r#"run eslint "src/a b.ts" --fix"#)
            .expect("eslint should be normalized");
        let command = builder.command_string();
        // Quotes are stripped (they do not reach argv) and the quoted path
        // stays a single argument, i.e. the shell-splitting fragments
        // (`"src/a`, `b.ts"`) must not appear.
        assert_eq!(command, "npx eslint src/a b.ts --fix");
    }

    #[test]
    fn test_build_tool_command_strips_repeated_prefixes() {
        let analyzer = NpmAnalyzer::npm();
        let builder = analyzer
            .build_tool_command("run run tsc --noEmit")
            .expect("tsc should be normalized");
        assert_eq!(builder.command_string(), "npx tsc --noEmit");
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

    #[test]
    fn test_analyze_refuses_registry_mutating_builtins() {
        use crate::core::SubCommand;

        let analyzer = NpmAnalyzer::npm();
        let options = AnalyzeOptions {
            subcommand: Some(SubCommand::new("publish")),
            ..Default::default()
        };
        let err = analyzer.analyze(&options).unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains("publish") && message.contains("registry"),
            "refusal must name the command and the reason: {message}"
        );
    }

    #[test]
    fn test_remote_side_effect_command_matrix() {
        // Bare registry-mutating builtins are intercepted.
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("publish"),
            Some("publish".to_string())
        );
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("unpublish"),
            Some("unpublish".to_string())
        );
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("deprecate foo@1.0.0"),
            Some("deprecate".to_string())
        );
        // Credential/registry builtins added to the list are intercepted too.
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("token create"),
            Some("token".to_string())
        );
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("access list packages"),
            Some("access".to_string())
        );
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("login"),
            Some("login".to_string())
        );
        // Local builtins stay allowed.
        assert_eq!(NpmAnalyzer::remote_side_effect_command("install"), None);
        assert_eq!(NpmAnalyzer::remote_side_effect_command("ci"), None);
        assert_eq!(NpmAnalyzer::remote_side_effect_command("whoami"), None);
        // Project scripts stay allowed, even when named like a builtin.
        assert_eq!(NpmAnalyzer::remote_side_effect_command("run publish"), None);
        // Tool invocations stay allowed, including via exec.
        assert_eq!(NpmAnalyzer::remote_side_effect_command("run eslint ."), None);
        assert_eq!(NpmAnalyzer::remote_side_effect_command("exec publish"), None);
        // Nested package-manager form (yarn catch-all keeps `npm publish`).
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("npm publish"),
            Some("publish".to_string())
        );
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("yarn npm publish"),
            Some("publish".to_string())
        );
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("yarn npm run publish"),
            None
        );
        // Token equality is exact: lookalike names are not builtins.
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("install my-publish-tool"),
            None
        );
        // Matching is case-insensitive (rules keep captured tokens verbatim).
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("npm PUBLISH"),
            Some("publish".to_string())
        );
        assert_eq!(
            NpmAnalyzer::remote_side_effect_command("Publish"),
            Some("publish".to_string())
        );
        // Token equality is exact: words merely containing a builtin are not
        // builtins.
        assert_eq!(NpmAnalyzer::remote_side_effect_command("publishing"), None);
        // Empty command has nothing to intercept.
        assert_eq!(NpmAnalyzer::remote_side_effect_command(""), None);
    }
}
