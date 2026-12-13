//! npm/pnpm/yarn script resolution.
//!
//! npm scripts are arbitrary shell strings: a script named `lint` may run
//! ESLint, Biome or Oxlint, and a script named `build` may run Vite, tsup,
//! webpack or a bespoke command. Dispatching on the script *name* therefore
//! cannot tell which tool actually runs.
//!
//! This module reads the project `package.json`, resolves the script body
//! (following nested `npm run`/`pnpm run`/`yarn run` indirection) and detects
//! the concrete tools it invokes. The analyzer then picks the matching output
//! parser instead of guessing from the script name.
//!
//! Resolution is deliberately conservative: when a script runs several
//! different tools, or a tool it cannot identify, [`ResolvedScript::primary_tool`]
//! returns `None` and the caller falls back to the generic multi-format parser.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Maximum number of parent directories to walk when looking for a manifest.
const MAX_PARENT_WALK: usize = 6;
/// Maximum nested script resolution depth (guards against script cycles).
const MAX_SCRIPT_DEPTH: usize = 8;

/// A concrete Node.js tool detected inside a script body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NpmTool {
    Tsc,
    Eslint,
    Prettier,
    Vitest,
    Jest,
    Mocha,
    Playwright,
    Next,
    Vite,
    Tsup,
    Webpack,
    Rollup,
    Esbuild,
    Biome,
    Oxlint,
    Prisma,
    Turbo,
    Unknown,
}

impl NpmTool {
    pub fn as_str(&self) -> &'static str {
        match self {
            NpmTool::Tsc => "tsc",
            NpmTool::Eslint => "eslint",
            NpmTool::Prettier => "prettier",
            NpmTool::Vitest => "vitest",
            NpmTool::Jest => "jest",
            NpmTool::Mocha => "mocha",
            NpmTool::Playwright => "playwright",
            NpmTool::Next => "next",
            NpmTool::Vite => "vite",
            NpmTool::Tsup => "tsup",
            NpmTool::Webpack => "webpack",
            NpmTool::Rollup => "rollup",
            NpmTool::Esbuild => "esbuild",
            NpmTool::Biome => "biome",
            NpmTool::Oxlint => "oxlint",
            NpmTool::Prisma => "prisma",
            NpmTool::Turbo => "turbo",
            NpmTool::Unknown => "unknown",
        }
    }

    /// Detect a tool from an executable token (with optional path and
    /// platform-specific extension) or a scoped package name.
    ///
    /// Matching is exact: a token like `my-playwright-utils` must not be
    /// misread as the Playwright tool, which would narrow the output parser
    /// and drop unrelated diagnostics.
    pub fn from_token(token: &str) -> Option<Self> {
        let lowered = token.to_ascii_lowercase();

        // Scoped packages such as `@biomejs/biome` or `@playwright/test`
        // expose the tool inside the scope rather than as the leaf name.
        // Match the scope or leaf exactly; other scoped packages (`@vue/cli`,
        // `@types/node`, `@scope/my-playwright-utils`) are not known tools.
        if lowered.starts_with('@') {
            let mut parts = lowered.splitn(3, '/');
            let scope = parts.next().unwrap_or("").trim_start_matches('@');
            let leaf = parts.next().unwrap_or("");
            // A scoped package must have a leaf (`@playwright` alone is
            // malformed and is not a tool).
            if leaf.is_empty() {
                return None;
            }
            return match (scope, leaf) {
                ("playwright", _) | (_, "playwright") => Some(NpmTool::Playwright),
                ("biomejs", _) | (_, "biome") => Some(NpmTool::Biome),
                _ => None,
            };
        }

        let base = basename(&lowered);
        let base = strip_executable_extension(base);

        match base {
            "tsc" => Some(NpmTool::Tsc),
            "eslint" => Some(NpmTool::Eslint),
            "prettier" => Some(NpmTool::Prettier),
            "vitest" => Some(NpmTool::Vitest),
            "jest" => Some(NpmTool::Jest),
            "mocha" => Some(NpmTool::Mocha),
            "playwright" => Some(NpmTool::Playwright),
            "next" => Some(NpmTool::Next),
            "vite" => Some(NpmTool::Vite),
            "tsup" => Some(NpmTool::Tsup),
            "webpack" | "webpack-cli" => Some(NpmTool::Webpack),
            "rollup" => Some(NpmTool::Rollup),
            "esbuild" => Some(NpmTool::Esbuild),
            "biome" => Some(NpmTool::Biome),
            "oxlint" => Some(NpmTool::Oxlint),
            "prisma" => Some(NpmTool::Prisma),
            "turbo" => Some(NpmTool::Turbo),
            _ => None,
        }
    }

    /// Tools that execute tests rather than build/lint the project.
    pub fn is_test_runner(&self) -> bool {
        matches!(
            self,
            NpmTool::Vitest | NpmTool::Jest | NpmTool::Mocha | NpmTool::Playwright
        )
    }

    /// Tools whose failures are reported as bundler/transpiler diagnostics.
    pub fn is_bundler(&self) -> bool {
        matches!(
            self,
            NpmTool::Vite
                | NpmTool::Tsup
                | NpmTool::Webpack
                | NpmTool::Rollup
                | NpmTool::Esbuild
                | NpmTool::Next
        )
    }

    /// Tools that report diagnostics in their own lint/format format.
    pub fn is_lint_or_format(&self) -> bool {
        matches!(
            self,
            NpmTool::Eslint | NpmTool::Prettier | NpmTool::Biome | NpmTool::Oxlint
        )
    }
}

/// A resolved `package.json` script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedScript {
    /// Script name as referenced from `npm run <name>`.
    pub name: String,
    /// Raw script body from `package.json`.
    pub command: String,
    /// Deduplicated tools invoked by the script (including nested scripts).
    pub tools: Vec<NpmTool>,
}

impl ResolvedScript {
    /// Return the tool only when the script resolves to exactly one concrete
    /// tool. Scripts that chain multiple tools return `None` so the caller can
    /// fall back to the generic parser instead of guessing.
    pub fn primary_tool(&self) -> Option<NpmTool> {
        match self.tools.as_slice() {
            [tool] => Some(*tool),
            _ => None,
        }
    }
}

/// Project `package.json` script table with nested-script resolution.
#[derive(Debug, Clone, Default)]
pub struct ScriptResolver {
    scripts: HashMap<String, String>,
    manifest_dir: Option<PathBuf>,
}

impl ScriptResolver {
    /// Load the nearest `package.json`, walking upward from the current
    /// working directory.
    pub fn load() -> Self {
        match std::env::current_dir() {
            Ok(dir) => Self::load_from(&dir),
            Err(_) => Self::default(),
        }
    }

    /// Load the nearest `package.json`, walking upward from `start`.
    pub fn load_from(start: &Path) -> Self {
        for dir in start.ancestors().take(MAX_PARENT_WALK) {
            let manifest = dir.join("package.json");
            if manifest.is_file() {
                return Self::from_manifest(&manifest);
            }
        }
        Self::default()
    }

    /// Parse scripts from a specific `package.json` path.
    pub fn from_manifest(manifest: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(manifest) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Self::default();
        };
        let scripts = value
            .get("scripts")
            .and_then(|v| v.as_object())
            .map(|object| {
                object
                    .iter()
                    .filter_map(|(name, body)| {
                        body.as_str().map(|body| (name.clone(), body.to_string()))
                    })
                    .collect::<HashMap<_, _>>()
            })
            .unwrap_or_default();

        Self {
            scripts,
            manifest_dir: manifest.parent().map(Path::to_path_buf),
        }
    }

    /// Build a resolver from an explicit script map (used by tests and by
    /// callers that already parsed a manifest).
    pub fn from_scripts(scripts: HashMap<String, String>) -> Self {
        Self {
            scripts,
            manifest_dir: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.scripts.is_empty()
    }

    /// Directory containing the manifest this resolver was loaded from.
    pub fn manifest_dir(&self) -> Option<&Path> {
        self.manifest_dir.as_deref()
    }

    /// Raw script body, if present.
    pub fn script(&self, name: &str) -> Option<&str> {
        self.scripts.get(name).map(String::as_str)
    }

    /// Resolve a script name to its tools, following nested script calls.
    pub fn resolve(&self, script: &str) -> Option<ResolvedScript> {
        let mut visited = Vec::new();
        self.resolve_inner(script, 0, &mut visited)
    }

    fn resolve_inner(
        &self,
        script: &str,
        depth: usize,
        visited: &mut Vec<String>,
    ) -> Option<ResolvedScript> {
        let command = self.scripts.get(script)?.clone();

        if depth >= MAX_SCRIPT_DEPTH || visited.iter().any(|seen| seen == script) {
            return Some(ResolvedScript {
                name: script.to_string(),
                command,
                tools: vec![NpmTool::Unknown],
            });
        }

        visited.push(script.to_string());
        let mut tools = Vec::new();
        for segment in split_shell_segments(&command) {
            self.collect_segment_tools(segment, depth, visited, &mut tools);
        }
        visited.pop();

        dedupe(&mut tools);
        if tools.is_empty() {
            tools.push(NpmTool::Unknown);
        }

        Some(ResolvedScript {
            name: script.to_string(),
            command,
            tools,
        })
    }

    fn collect_segment_tools(
        &self,
        segment: &str,
        depth: usize,
        visited: &mut Vec<String>,
        tools: &mut Vec<NpmTool>,
    ) {
        let tokens: Vec<&str> = segment.split_whitespace().collect();
        let mut i = 0;

        // Skip leading environment assignments (`NODE_ENV=test ...`).
        while i < tokens.len() && is_env_assignment(tokens[i]) {
            i += 1;
        }

        while i < tokens.len() {
            match basename(tokens[i]) {
                "cross-env" | "env" | "dotenv" | "dotenv-cli" => {
                    i += 1;
                    while i < tokens.len()
                        && (is_env_assignment(tokens[i]) || tokens[i].starts_with('-'))
                    {
                        i += 1;
                    }
                }
                "npx" | "bunx" | "pnpx" => {
                    i += 1;
                    while i < tokens.len() && tokens[i].starts_with('-') {
                        i += 1;
                    }
                }
                "npm" | "pnpm" | "yarn" => {
                    self.collect_package_manager_tools(&tokens[i..], depth, visited, tools);
                    return;
                }
                _ => break,
            }
        }

        if i < tokens.len() {
            if let Some(tool) = NpmTool::from_token(tokens[i]) {
                tools.push(tool);
            }
        }
    }

    fn collect_package_manager_tools(
        &self,
        tokens: &[&str],
        depth: usize,
        visited: &mut Vec<String>,
        tools: &mut Vec<NpmTool>,
    ) {
        let mut i = 1;
        while i < tokens.len() && tokens[i].starts_with('-') {
            i += 1;
        }
        if i >= tokens.len() {
            return;
        }

        match tokens[i] {
            "run" | "run-s" | "run-p" => {
                i += 1;
                while i < tokens.len() && tokens[i].starts_with('-') {
                    i += 1;
                }
                if i < tokens.len() {
                    self.push_script_tools(tokens[i], depth, visited, tools);
                }
                return;
            }
            "exec" | "dlx" => {
                i += 1;
                while i < tokens.len() && tokens[i].starts_with('-') {
                    i += 1;
                }
                if i < tokens.len() {
                    match NpmTool::from_token(tokens[i]) {
                        Some(tool) => tools.push(tool),
                        None => tools.push(NpmTool::Unknown),
                    }
                }
                return;
            }
            _ => {}
        }

        // Short form: `pnpm build`, `yarn lint`, `npm tsc`.
        let candidate = tokens[i];
        if NpmTool::from_token(candidate).is_some() || self.scripts.contains_key(candidate) {
            self.push_script_tools(candidate, depth, visited, tools);
        }
        // Built-in subcommands (install/ci/add/…) are intentionally ignored:
        // they are not build/lint/test scripts and have no tool output.
    }

    fn push_script_tools(
        &self,
        script: &str,
        depth: usize,
        visited: &mut Vec<String>,
        tools: &mut Vec<NpmTool>,
    ) {
        match self.resolve_inner(script, depth + 1, visited) {
            Some(resolved) => tools.extend(resolved.tools),
            None => {
                if let Some(tool) = NpmTool::from_token(script) {
                    tools.push(tool);
                } else {
                    tools.push(NpmTool::Unknown);
                }
            }
        }
    }
}

/// Resolve a command string (as received from the discover engine) to the
/// tools it will actually execute.
///
/// Accepts both the normalized `run <script>` form produced by discover rules
/// and a direct tool invocation such as `vitest run` or `tsc --noEmit`.
pub fn resolve_command_tools(command: &str, resolver: &ScriptResolver) -> Vec<NpmTool> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let all: Vec<&str> = trimmed.split_whitespace().collect();
    let tokens = strip_exec_prefixes(&all);
    let Some(first) = tokens.first() else {
        return Vec::new();
    };

    if all.len() != tokens.len() {
        // `run <script>` / `exec <tool>`: resolve through the manifest; fall
        // back to the tool name itself when no script exists (e.g.
        // `pnpm exec tsc` normalized to `run tsc`).
        if let Some(resolved) = resolver.resolve(first) {
            return resolved.tools;
        }
        if let Some(tool) = NpmTool::from_token(first) {
            return vec![tool];
        }
        return Vec::new();
    }

    if let Some(tool) = NpmTool::from_token(first) {
        return vec![tool];
    }

    resolver
        .resolve(first)
        .map(|resolved| resolved.tools)
        .unwrap_or_default()
}

/// Strip the leading `run`/`exec` normalization prefixes that discover rules
/// (or users) prepend. Matching is case-insensitive because discover rules
/// compile with `(?i)` and may echo captured tokens verbatim. The command
/// builder in `analyzer.rs` applies the same stripping so both agree on the
/// effective first token.
pub fn strip_exec_prefixes<T: AsRef<str>>(tokens: &[T]) -> &[T] {
    let mut start = 0;
    while start < tokens.len()
        && (tokens[start].as_ref().eq_ignore_ascii_case("run")
            || tokens[start].as_ref().eq_ignore_ascii_case("exec"))
    {
        start += 1;
    }
    &tokens[start..]
}

/// Split a command string into argv, respecting single and double quotes.
///
/// Shell semantics: quotes group whitespace but do not become part of the
/// argument (`eslint "src/a b.ts"` yields one `src/a b.ts` argument). A
/// backslash escapes the next character, both inside double quotes and
/// outside quotes.
pub fn split_args(command: &str) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();

    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == '\\' && q == '"' {
                    match chars.peek() {
                        Some(&next) if next == '"' || next == '\\' => {
                            current.push(next);
                            chars.next();
                        }
                        _ => current.push(c),
                    }
                } else if c == q {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            None => match c {
                ' ' | '\t' | '\n' | '\r' => {
                    if has_token {
                        args.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                '\'' | '"' => {
                    quote = Some(c);
                    has_token = true;
                }
                '\\' => {
                    has_token = true;
                    if let Some(&next) = chars.peek() {
                        current.push(next);
                        chars.next();
                    }
                }
                _ => {
                    has_token = true;
                    current.push(c);
                }
            },
        }
    }
    if has_token || !current.is_empty() {
        args.push(current);
    }
    args
}

/// Return the single concrete tool a command resolves to, if any.
pub fn resolve_primary_tool(command: &str, resolver: &ScriptResolver) -> Option<NpmTool> {
    match resolve_command_tools(command, resolver).as_slice() {
        [tool] => Some(*tool),
        _ => None,
    }
}

/// Whether the command is a test invocation according to the tools it runs.
///
/// Returns `None` when the command cannot be resolved to a concrete tool so
/// the caller can fall back to name-based detection.
pub fn test_override(command: &str) -> Option<bool> {
    test_override_with(command, &ScriptResolver::load())
}

/// [`test_override`] with an explicit resolver (used by tests and callers
/// that already loaded a manifest).
pub fn test_override_with(command: &str, resolver: &ScriptResolver) -> Option<bool> {
    match resolve_command_tools(command, resolver).as_slice() {
        [tool] => Some(tool.is_test_runner()),
        _ => None,
    }
}

fn basename(token: &str) -> &str {
    token.rsplit(['/', '\\']).next().unwrap_or(token)
}

fn strip_executable_extension(token: &str) -> &str {
    for suffix in [".cmd", ".exe", ".js", ".mjs", ".cjs"] {
        if let Some(stripped) = token.strip_suffix(suffix) {
            return stripped;
        }
    }
    token
}

fn is_env_assignment(token: &str) -> bool {
    let Some((key, _)) = token.split_once('=') else {
        return false;
    };
    if key.is_empty() {
        return false;
    }
    let mut chars = key.chars();
    let first = chars.next().unwrap_or('0');
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn dedupe(tools: &mut Vec<NpmTool>) {
    let mut seen = Vec::new();
    tools.retain(|tool| {
        if seen.contains(tool) {
            false
        } else {
            seen.push(*tool);
            true
        }
    });
}

/// Split a shell command on `&&`, `||`, `;`, `|` and `&` while respecting
/// single and double quotes.
fn split_shell_segments(command: &str) -> Vec<&str> {
    let bytes = command.as_bytes();
    let mut segments = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        let byte = bytes[i];
        if let Some(q) = quote {
            if byte == b'\\' && q == b'"' {
                i += 2;
                continue;
            }
            if byte == q {
                quote = None;
            }
            i += 1;
            continue;
        }

        match byte {
            b'\'' | b'"' => {
                quote = Some(byte);
                i += 1;
            }
            b'&' if i + 1 < bytes.len() && bytes[i + 1] == b'&' => {
                segments.push(command[start..i].trim());
                i += 2;
                start = i;
            }
            b'|' if i + 1 < bytes.len() && bytes[i + 1] == b'|' => {
                segments.push(command[start..i].trim());
                i += 2;
                start = i;
            }
            b';' | b'|' | b'&' => {
                segments.push(command[start..i].trim());
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }

    segments.push(command[start..].trim());
    segments
        .into_iter()
        .filter(|segment| !segment.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolver(entries: &[(&str, &str)]) -> ScriptResolver {
        ScriptResolver::from_scripts(
            entries
                .iter()
                .map(|(name, body)| (name.to_string(), body.to_string()))
                .collect(),
        )
    }

    #[test]
    fn test_from_token_direct_and_paths() {
        assert_eq!(NpmTool::from_token("tsc"), Some(NpmTool::Tsc));
        assert_eq!(
            NpmTool::from_token("./node_modules/.bin/eslint"),
            Some(NpmTool::Eslint)
        );
        assert_eq!(NpmTool::from_token("eslint.cmd"), Some(NpmTool::Eslint));
        assert_eq!(NpmTool::from_token("@biomejs/biome"), Some(NpmTool::Biome));
        assert_eq!(
            NpmTool::from_token("@playwright/test"),
            Some(NpmTool::Playwright)
        );
        assert_eq!(NpmTool::from_token("node"), None);
    }

    #[test]
    fn test_from_token_rejects_lookalike_tokens() {
        // Tokens that merely contain a tool name must not resolve to that
        // tool: a false positive narrows the output parser and drops other
        // diagnostics.
        assert_eq!(NpmTool::from_token("my-playwright-utils"), None);
        assert_eq!(NpmTool::from_token("@scope/my-playwright-utils"), None);
        assert_eq!(NpmTool::from_token("playwright-report"), None);
        assert_eq!(NpmTool::from_token("@types/node"), None);
        assert_eq!(NpmTool::from_token("@vue/cli"), None);
        // Scoped packages without a slash (malformed) are not tools either.
        assert_eq!(NpmTool::from_token("@playwright"), None);
    }

    #[test]
    fn test_split_shell_segments_respects_quotes() {
        assert_eq!(
            split_shell_segments(r#"eslint . && prettier --check "src/a b.ts""#),
            vec!["eslint .", r#"prettier --check "src/a b.ts""#]
        );
        assert_eq!(split_shell_segments(""), Vec::<&str>::new());
    }

    #[test]
    fn test_resolve_single_tool() {
        let scripts = resolver(&[("lint", "eslint . --ext .ts")]);
        let resolved = scripts.resolve("lint").expect("script should resolve");
        assert_eq!(resolved.tools, vec![NpmTool::Eslint]);
        assert_eq!(resolved.primary_tool(), Some(NpmTool::Eslint));
    }

    #[test]
    fn test_resolve_wrappers_and_env() {
        let scripts = resolver(&[
            ("build", "cross-env NODE_ENV=production vite build"),
            ("typecheck", "npx tsc --noEmit"),
        ]);

        assert_eq!(
            scripts.resolve("build").unwrap().primary_tool(),
            Some(NpmTool::Vite)
        );
        assert_eq!(
            scripts.resolve("typecheck").unwrap().primary_tool(),
            Some(NpmTool::Tsc)
        );
    }

    #[test]
    fn test_resolve_nested_scripts_and_bundlers() {
        let scripts = resolver(&[
            ("build", "pnpm run build:app && pnpm run build:lib"),
            ("build:app", "tsup src/app.ts"),
            ("build:lib", "rollup -c"),
            ("test", "vitest run"),
        ]);

        // Two different tools -> no primary tool, fall back to generic parser.
        assert_eq!(scripts.resolve("build").unwrap().primary_tool(), None);
        assert_eq!(
            scripts.resolve("test").unwrap().primary_tool(),
            Some(NpmTool::Vitest)
        );
    }

    #[test]
    fn test_resolve_detects_test_runner_for_spec_script() {
        let scripts = resolver(&[("spec", "jest --runInBand"), ("e2e", "playwright test")]);
        assert_eq!(
            scripts.resolve("spec").unwrap().primary_tool(),
            Some(NpmTool::Jest)
        );
        assert_eq!(
            scripts.resolve("e2e").unwrap().primary_tool(),
            Some(NpmTool::Playwright)
        );
    }

    #[test]
    fn test_resolve_monorepo_turbo_is_not_a_single_tool() {
        let scripts = resolver(&[("lint", "turbo run lint")]);
        assert_eq!(
            scripts.resolve("lint").unwrap().primary_tool(),
            Some(NpmTool::Turbo)
        );
    }

    #[test]
    fn test_resolve_cycle_is_bounded() {
        let scripts = resolver(&[("a", "npm run b"), ("b", "npm run a")]);
        let resolved = scripts.resolve("a").expect("cycle should resolve");
        assert_eq!(resolved.tools, vec![NpmTool::Unknown]);
    }

    #[test]
    fn test_resolve_command_tools_direct_and_run_forms() {
        let scripts = resolver(&[("build", "webpack --mode production")]);

        assert_eq!(
            resolve_command_tools("run build", &scripts),
            vec![NpmTool::Webpack]
        );
        assert_eq!(
            resolve_command_tools("vitest run", &scripts),
            vec![NpmTool::Vitest]
        );
        assert_eq!(
            resolve_primary_tool("run build", &scripts),
            Some(NpmTool::Webpack)
        );
        // `run <tool>` without a matching script (e.g. `pnpm exec tsc`) falls
        // back to the tool name.
        assert_eq!(
            resolve_command_tools("run tsc", &scripts),
            vec![NpmTool::Tsc]
        );
    }

    #[test]
    fn test_override_follows_tool_not_script_name() {
        let scripts = resolver(&[("test", "eslint ."), ("spec", "vitest run")]);

        // A script named `test` that runs a linter is not a test invocation.
        assert_eq!(test_override_with("run test", &scripts), Some(false));
        // A non-test-sounding script that runs a test runner is one.
        assert_eq!(test_override_with("run spec", &scripts), Some(true));
        // Unresolvable scripts keep the name-based fallback.
        assert_eq!(test_override_with("run missing", &scripts), None);
        // Direct tool invocations are resolved without a script body.
        assert_eq!(test_override_with("playwright test", &scripts), Some(true));
        assert_eq!(test_override_with("tsc --noEmit", &scripts), Some(false));
    }

    #[test]
    fn test_resolve_repeated_exec_prefixes() {
        let scripts = resolver(&[("lint", "eslint .")]);

        // Repeated normalization prefixes are stripped, mirroring the
        // command builder.
        assert_eq!(
            resolve_command_tools("run run lint", &scripts),
            vec![NpmTool::Eslint]
        );
        // `exec` is stripped the same way.
        assert_eq!(resolve_command_tools("exec tsc", &scripts), vec![NpmTool::Tsc]);
        // A bare prefix with nothing after it resolves to nothing.
        assert_eq!(resolve_command_tools("run", &scripts), Vec::new());
    }

    #[test]
    fn test_strip_exec_prefixes() {
        assert_eq!(strip_exec_prefixes(&["run", "lint"]), ["lint"]);
        assert_eq!(strip_exec_prefixes(&["exec", "run", "tsc"]), ["tsc"]);
        assert_eq!(strip_exec_prefixes(&["vitest", "run"]), ["vitest", "run"]);
        let empty: Vec<&str> = Vec::new();
        assert_eq!(strip_exec_prefixes(&empty), Vec::<&str>::new());
    }

    #[test]
    fn test_split_args_respects_quotes() {
        assert_eq!(
            split_args(r#"eslint "src/a b.ts" --fix"#),
            vec!["eslint", "src/a b.ts", "--fix"]
        );
        assert_eq!(
            split_args("vitest run 'tests/e2e suite.spec.ts'"),
            vec!["vitest", "run", "tests/e2e suite.spec.ts"]
        );
        // Escaped quotes survive inside double quotes; single quotes do not
        // interpret backslashes.
        assert_eq!(
            split_args(r#"prettier --write "say \"hi\".md""#),
            vec!["prettier", "--write", r#"say "hi".md"#]
        );
        // Single quotes group whitespace but keep backslashes literal.
        assert_eq!(
            split_args(r"echo 'keep \backslash'"),
            vec!["echo", r"keep \backslash"]
        );
        // Quotes that never open (stray) are still grouped correctly.
        assert_eq!(split_args("eslint ."), vec!["eslint", "."]);
        assert_eq!(split_args("   "), Vec::<String>::new());
        assert_eq!(split_args(""), Vec::<String>::new());
    }

    #[test]
    fn test_from_manifest_reads_scripts() {
        let dir = std::env::temp_dir().join(format!("analyzer-scripts-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let manifest = dir.join("package.json");
        std::fs::write(
            &manifest,
            r#"{ "scripts": { "lint": "biome check .", "test": "vitest run" } }"#,
        )
        .unwrap();

        let loaded = ScriptResolver::from_manifest(&manifest);
        assert_eq!(
            loaded.resolve("lint").unwrap().primary_tool(),
            Some(NpmTool::Biome)
        );
        assert_eq!(
            loaded.resolve("test").unwrap().primary_tool(),
            Some(NpmTool::Vitest)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
