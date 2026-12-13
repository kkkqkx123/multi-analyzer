/// Static command rule table for classifying raw shell commands.
///
/// Each rule maps a shell command pattern to a TechStack and subcommand template.
/// The pattern uses regex capture groups; the subcommand_template references
/// captured groups via {1}, {2}, etc.
///
/// Rules are evaluated in order; the first match wins.
///
/// ## Rule Priority
///
/// Lower `priority` values are matched first. Within the same priority,
/// more specific patterns should appear before broad fallback patterns.
use crate::core::TechStack;

/// A single command classification rule
#[derive(Debug, Clone)]
pub struct CommandRule {
    /// Regex pattern for matching raw shell commands (case-insensitive flag applied at match time)
    pub pattern: &'static str,
    /// Target technology stack
    pub tech_stack: TechStack,
    /// Subcommand template with capture group references: {0}=full match, {1}=group 1, ...
    pub subcommand_template: &'static str,
    /// Known command prefixes for display / suggestion purposes
    pub prefixes: &'static [&'static str],
    /// Human-readable category label
    pub category: &'static str,
}

/// A logical group of related rules.
#[derive(Debug, Clone)]
pub struct RuleSet {
    /// Category label shared by all rules in this set
    pub category: &'static str,
    /// Rules in this set, evaluated in order (first match wins)
    pub rules: &'static [CommandRule],
}

impl RuleSet {
    /// Create a new rule set from a category and slice of rules.
    pub const fn new(category: &'static str, rules: &'static [CommandRule]) -> Self {
        Self { category, rules }
    }

    /// Number of rules in this set.
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// True if the set has no rules.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Iterate over all rules in this set.
    pub fn iter(&self) -> std::slice::Iter<'static, CommandRule> {
        self.rules.iter()
    }
}

/// All rule sets, organized by category for selective matching.
pub const RULE_SETS: &[RuleSet] = &[
    RuleSet::new("Rust", RUST_RULES),
    RuleSet::new("Node.js", NODE_RULES),
    RuleSet::new("Python", PYTHON_RULES),
    RuleSet::new("Go", GO_RULES),
    RuleSet::new("Java", JAVA_RULES),
    RuleSet::new("Kotlin", KOTLIN_RULES),
    RuleSet::new("Scala", SCALA_RULES),
    RuleSet::new(".NET", DOTNET_RULES),
    RuleSet::new("Ruby", RUBY_RULES),
    RuleSet::new("C++", CPP_RULES),
    RuleSet::new("Fallback", FALLBACK_RULES),
];

/// Rust toolchain rules
pub const RUST_RULES: &[CommandRule] = &[
    CommandRule {
        pattern: r"^cargo\s+(check|clippy|test|build|fmt)",
        tech_stack: TechStack::Cargo,
        subcommand_template: "{1}",
        prefixes: &["cargo"],
        category: "Rust",
    },
    CommandRule {
        pattern: r"^cargo\s+nextest\s+(run|list|archive)\b",
        tech_stack: TechStack::Nextest,
        subcommand_template: "nextest {1}",
        prefixes: &["cargo"],
        category: "Rust",
    },
];

/// Node.js ecosystem rules
pub const NODE_RULES: &[CommandRule] = &[
    CommandRule {
        // `npm audit` is a built-in command, not a script.
        pattern: r"^npm\s+audit\b",
        tech_stack: TechStack::Npm,
        subcommand_template: "audit",
        prefixes: &["npm"],
        category: "Node.js",
    },
    CommandRule {
        // `npm test` / `npm start` are built-in script aliases.
        pattern: r"^npm\s+(test|start)\b",
        tech_stack: TechStack::Npm,
        subcommand_template: "run {1}",
        prefixes: &["npm"],
        category: "Node.js",
    },
    CommandRule {
        // Any explicitly-run script. The script name is not a dispatch key;
        // the analyzer reads package.json and resolves the tool it invokes.
        pattern: r"^npm\s+run\s+(\S+)",
        tech_stack: TechStack::Npm,
        subcommand_template: "run {1}",
        prefixes: &["npm"],
        category: "Node.js",
    },
    CommandRule {
        // `npm lint` / `npm typecheck` are shorthand for `npm run <script>`.
        pattern: r"^npm\s+(lint|typecheck|type-check)\b",
        tech_stack: TechStack::Npm,
        subcommand_template: "run {1}",
        prefixes: &["npm"],
        category: "Node.js",
    },
    CommandRule {
        // npm builtin commands must stay builtins (`npm install`, `npm ci`,
        // ...): rewriting them to `npm run <builtin>` would require a project
        // script that usually does not exist.
        pattern: concat!(
            r"^npm\s+(access|adduser|bugs|cache|ci|completion|config|create|",
            r"dedupe|deprecate|diff|dist-tag|docs|doctor|edit|exec|explain|explore|",
            r"find-dupes|fund|get|help|hook|init|install|install-ci-test|install-test|",
            r"link|login|logout|ls|list|outdated|owner|pack|ping|pkg|prefix|profile|",
            r"prune|publish|query|rebuild|repo|root|run-script|sbom|search|set|",
            r"shrinkwrap|star|stars|stop|team|token|undeprecate|uninstall|unlink|",
            r"unpublish|unstar|update|version|view|whoami|why|workspace)\b",
        ),
        tech_stack: TechStack::Npm,
        subcommand_template: "{1}",
        prefixes: &["npm"],
        category: "Node.js",
    },
    CommandRule {
        // `pnpm audit` is a built-in command, not a script.
        pattern: r"^pnpm\s+audit\b",
        tech_stack: TechStack::Pnpm,
        subcommand_template: "audit",
        prefixes: &["pnpm"],
        category: "Node.js",
    },
    CommandRule {
        // Any explicitly-run script, resolved through package.json.
        pattern: r"^pnpm\s+run\s+(\S+)",
        tech_stack: TechStack::Pnpm,
        subcommand_template: "run {1}",
        prefixes: &["pnpm"],
        category: "Node.js",
    },
    CommandRule {
        // `pnpm exec <tool>`: the analyzer normalizes the exec form.
        pattern: r"^pnpm\s+exec\s+(\S+)",
        tech_stack: TechStack::Pnpm,
        subcommand_template: "run {1}",
        prefixes: &["pnpm"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^pnpm\s+(test|lint|typecheck|type-check)\b",
        tech_stack: TechStack::Pnpm,
        subcommand_template: "run {1}",
        prefixes: &["pnpm"],
        category: "Node.js",
    },
    CommandRule {
        // Catch-all tail preservation: keeps monorepo filters
        // (`pnpm --filter web run lint`, `pnpm -r run build`), arbitrary
        // scripts and builtin commands intact instead of dropping them.
        // Specific rules above win first; this only fills the gaps.
        pattern: r"^pnpm\s+(.+)$",
        tech_stack: TechStack::Pnpm,
        subcommand_template: "{1}",
        prefixes: &["pnpm"],
        category: "Node.js",
    },
    CommandRule {
        // `yarn audit` is a built-in command, not a script.
        pattern: r"^yarn\s+audit\b",
        tech_stack: TechStack::Yarn,
        subcommand_template: "audit",
        prefixes: &["yarn"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^yarn\s+run\s+(\S+)",
        tech_stack: TechStack::Yarn,
        subcommand_template: "run {1}",
        prefixes: &["yarn"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^yarn\s+(test|lint|typecheck|type-check)\b",
        tech_stack: TechStack::Yarn,
        subcommand_template: "run {1}",
        prefixes: &["yarn"],
        category: "Node.js",
    },
    CommandRule {
        // Catch-all tail preservation: keeps `yarn build`, `yarn install`,
        // `yarn workspace web lint` and `yarn dlx ...` intact. Specific rules
        // above win first; this only fills the gaps.
        pattern: r"^yarn\s+(.+)$",
        tech_stack: TechStack::Yarn,
        subcommand_template: "{1}",
        prefixes: &["yarn"],
        category: "Node.js",
    },
    // Direct tool invocations. The tool is explicit in the command, so no
    // package.json resolution is needed; the analyzer normalizes these to the
    // package manager's exec form.
    CommandRule {
        pattern: r"^(?:playwright|npx playwright)\s+test",
        tech_stack: TechStack::Npm,
        subcommand_template: "run playwright test",
        prefixes: &["playwright", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:prisma|npx prisma)\s+(migrate|validate|generate|db\s+push)",
        tech_stack: TechStack::Npm,
        subcommand_template: "run prisma {1}",
        prefixes: &["prisma", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:tsc|npx tsc)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run tsc {1}",
        prefixes: &["tsc", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:eslint|npx eslint)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run eslint {1}",
        prefixes: &["eslint", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:prettier|npx prettier)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run prettier {1}",
        prefixes: &["prettier", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:vitest|npx vitest)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run vitest {1}",
        prefixes: &["vitest", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:jest|npx jest)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run jest {1}",
        prefixes: &["jest", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:mocha|npx mocha)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run mocha {1}",
        prefixes: &["mocha", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:vite|npx vite)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run vite {1}",
        prefixes: &["vite", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:tsup|npx tsup)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run tsup {1}",
        prefixes: &["tsup", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:next|npx next)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run next {1}",
        prefixes: &["next", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:webpack|npx webpack)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run webpack {1}",
        prefixes: &["webpack", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:rollup|npx rollup)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run rollup {1}",
        prefixes: &["rollup", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:esbuild|npx esbuild)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run esbuild {1}",
        prefixes: &["esbuild", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:biome|npx biome)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run biome {1}",
        prefixes: &["biome", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:oxlint|npx oxlint)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run oxlint {1}",
        prefixes: &["oxlint", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:turbo|npx turbo)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run turbo {1}",
        prefixes: &["turbo", "npx"],
        category: "Node.js",
    },
    CommandRule {
        // Node.js built-in test runner. The analyzer runs `node` directly
        // instead of `npx node`, which could resolve to an unrelated package.
        pattern: r"^(?:node|npx node)\s+--test\b(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run node --test{1}",
        prefixes: &["node", "npx"],
        category: "Node.js",
    },
];

/// Python ecosystem rules
pub const PYTHON_RULES: &[CommandRule] = &[
    CommandRule {
        pattern: r"^mypy\b\s*(.*)$",
        tech_stack: TechStack::Mypy,
        subcommand_template: "{1}",
        prefixes: &["mypy"],
        category: "Python",
    },
    CommandRule {
        pattern: r"^pytest\b\s*(.*)$",
        tech_stack: TechStack::Pytest,
        subcommand_template: "{1}",
        prefixes: &["pytest"],
        category: "Python",
    },
    CommandRule {
        pattern: r"^ruff\s+(check|format)\b",
        tech_stack: TechStack::Ruff,
        subcommand_template: "{1}",
        prefixes: &["ruff"],
        category: "Python",
    },
    CommandRule {
        pattern: r"^black\b\s*(.*)$",
        tech_stack: TechStack::Black,
        subcommand_template: "{1}",
        prefixes: &["black"],
        category: "Python",
    },
    CommandRule {
        pattern: r"^ty\b\s*(.*)$",
        tech_stack: TechStack::Ty,
        subcommand_template: "{1}",
        prefixes: &["ty"],
        category: "Python",
    },
];

/// Go ecosystem rules
pub const GO_RULES: &[CommandRule] = &[
    CommandRule {
        pattern: r"^go\s+(build|test|vet|fmt)",
        tech_stack: TechStack::GoBuild,
        subcommand_template: "{1}",
        prefixes: &["go"],
        category: "Go",
    },
    CommandRule {
        pattern: r"^gofmt\b",
        tech_stack: TechStack::GoBuild,
        subcommand_template: "fmt",
        prefixes: &["gofmt"],
        category: "Go",
    },
    CommandRule {
        pattern: r"^golangci-lint\s+run\b",
        tech_stack: TechStack::GolangciLint,
        subcommand_template: "run",
        prefixes: &["golangci-lint"],
        category: "Go",
    },
];

/// Java ecosystem rules
pub const JAVA_RULES: &[CommandRule] = &[
    CommandRule {
        pattern: r"^mvn\s+(compile|test|verify|package)",
        tech_stack: TechStack::Maven,
        subcommand_template: "{1}",
        prefixes: &["mvn"],
        category: "Java",
    },
    CommandRule {
        pattern: r"^(gradle|gradlew)\s+(compileJava|test|check)",
        tech_stack: TechStack::Gradle,
        subcommand_template: "{2}",
        prefixes: &["gradle", "gradlew"],
        category: "Java",
    },
];

/// Kotlin ecosystem rules
pub const KOTLIN_RULES: &[CommandRule] = &[
    CommandRule {
        pattern: r"^kotlinc\b\s*(.*)$",
        tech_stack: TechStack::Kotlin,
        subcommand_template: "{1}",
        prefixes: &["kotlinc"],
        category: "Kotlin",
    },
    CommandRule {
        pattern: r"^kotlin\b\s+(.*)$",
        tech_stack: TechStack::Kotlin,
        subcommand_template: "{1}",
        prefixes: &["kotlin"],
        category: "Kotlin",
    },
];

/// Scala ecosystem rules
pub const SCALA_RULES: &[CommandRule] = &[
    CommandRule {
        pattern: r"^scalac\b\s*(.*)$",
        tech_stack: TechStack::Scala,
        subcommand_template: "{1}",
        prefixes: &["scalac"],
        category: "Scala",
    },
    CommandRule {
        pattern: r"^scala-cli\b\s*(.*)$",
        tech_stack: TechStack::Scala,
        subcommand_template: "scala-cli {1}",
        prefixes: &["scala-cli"],
        category: "Scala",
    },
    CommandRule {
        pattern: r"^sbt\b\s*(.*)$",
        tech_stack: TechStack::Scala,
        subcommand_template: "{1}",
        prefixes: &["sbt"],
        category: "Scala",
    },
    CommandRule {
        pattern: r"^scala\b\s+(.*)$",
        tech_stack: TechStack::Scala,
        subcommand_template: "scala {1}",
        prefixes: &["scala"],
        category: "Scala",
    },
];

/// .NET ecosystem rules
pub const DOTNET_RULES: &[CommandRule] = &[
    CommandRule {
        pattern: r"^dotnet\s+(restore|build|test|format)",
        tech_stack: TechStack::Dotnet,
        subcommand_template: "{1}",
        prefixes: &["dotnet"],
        category: ".NET",
    },
];

/// Ruby ecosystem rules
pub const RUBY_RULES: &[CommandRule] = &[
    CommandRule {
        pattern: r"^rubocop\b\s*(.*)$",
        tech_stack: TechStack::Rubocop,
        subcommand_template: "{1}",
        prefixes: &["rubocop"],
        category: "Ruby",
    },
    CommandRule {
        pattern: r"^(bundle\s+exec\s+)?rspec\b\s*(.*)$",
        tech_stack: TechStack::Rspec,
        subcommand_template: "{2}",
        prefixes: &["rspec", "bundle"],
        category: "Ruby",
    },
    CommandRule {
        pattern: r"^(bundle\s+exec\s+)?rake\b\s*(.*)$",
        tech_stack: TechStack::Rubocop,
        subcommand_template: "rake {2}",
        prefixes: &["rake", "bundle"],
        category: "Ruby",
    },
    CommandRule {
        pattern: r"^(bundle\s+exec\s+)?rails\b\s*(.*)$",
        tech_stack: TechStack::Rubocop,
        subcommand_template: "rails {2}",
        prefixes: &["rails", "bundle"],
        category: "Ruby",
    },
];

/// C++ ecosystem rules
pub const CPP_RULES: &[CommandRule] = &[
    CommandRule {
        pattern: r"^cmake\s+(--build\b|-S\b)",
        tech_stack: TechStack::CMake,
        subcommand_template: "{1}",
        prefixes: &["cmake"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^ctest\b\s*(.*)$",
        tech_stack: TechStack::CTest,
        subcommand_template: "{1}",
        prefixes: &["ctest"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(gcc|g\+\+)\s+.*(-c\b|-fsyntax-only\b)",
        tech_stack: TechStack::Gcc,
        subcommand_template: "-fsyntax-only",
        prefixes: &["gcc", "g++"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(clang|clang\+\+)\s+.*(-c\b|-fsyntax-only\b)",
        tech_stack: TechStack::Clang,
        subcommand_template: "-fsyntax-only",
        prefixes: &["clang", "clang++"],
        category: "C++",
    },
    CommandRule {
        // Pass the original flags through verbatim: clang-format rejects
        // duplicated flags (e.g. two `--dry-run`), so canonicalizing them
        // would break the common `clang-format --dry-run [--Werror]` checks.
        pattern: r"^clang-format\b\s*(.*)$",
        tech_stack: TechStack::ClangFormat,
        subcommand_template: "{1}",
        prefixes: &["clang-format"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^clang-tidy\b\s*(.*)$",
        tech_stack: TechStack::ClangTidy,
        subcommand_template: "{1}",
        prefixes: &["clang-tidy"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^clang-check\b\s*(.*)$",
        tech_stack: TechStack::ClangCheck,
        subcommand_template: "{1}",
        prefixes: &["clang-check"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(?:include-what-you-use|iwyu)\b\s*(.*)$",
        tech_stack: TechStack::IncludeWhatYouUse,
        subcommand_template: "{1}",
        prefixes: &["include-what-you-use", "iwyu"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(cl\.exe|cl|msvc)\s+",
        tech_stack: TechStack::Msvc,
        subcommand_template: "/Zs",
        prefixes: &["cl", "msvc"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^meson\s+(setup|compile|test|introspect|configure|install|dist)\b",
        tech_stack: TechStack::Meson,
        subcommand_template: "{1}",
        prefixes: &["meson"],
        category: "C++",
    },
    CommandRule {
        // Ninja has no subcommands; forward all flags/targets verbatim.
        pattern: r"^ninja\s+(.*)$",
        tech_stack: TechStack::Ninja,
        subcommand_template: "{1}",
        prefixes: &["ninja"],
        category: "C++",
    },
    // Bare-command rules (option-driven mode): with no subcommand the full
    // command is assembled from analyzer options (--build-dir, --source-dir,
    // --target-files, ...). These stacks all allow a default command.
    CommandRule {
        pattern: r"^cmake\s*$",
        tech_stack: TechStack::CMake,
        subcommand_template: "",
        prefixes: &["cmake"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(gcc|g\+\+)\s*$",
        tech_stack: TechStack::Gcc,
        subcommand_template: "",
        prefixes: &["gcc", "g++"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(clang|clang\+\+)\s*$",
        tech_stack: TechStack::Clang,
        subcommand_template: "",
        prefixes: &["clang", "clang++"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(cl|cl\.exe|msvc)\s*$",
        tech_stack: TechStack::Msvc,
        subcommand_template: "",
        prefixes: &["cl", "msvc"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^meson\s*$",
        tech_stack: TechStack::Meson,
        subcommand_template: "",
        prefixes: &["meson"],
        category: "C++",
    },
];

/// Broad fallback rules evaluated after all specific categories
pub const FALLBACK_RULES: &[CommandRule] = &[
    CommandRule {
        pattern: r"^dotnet\s+(\S+)",
        tech_stack: TechStack::Dotnet,
        subcommand_template: "{1}",
        prefixes: &["dotnet"],
        category: "Fallback",
    },
];

/// Master rule table: all rules flattened in evaluation order.
///
/// Specific rules appear first, fallback rules last.
/// Rules are evaluated in order; the first match wins.
pub const RULES: &[CommandRule] = &[
    // ============ Rust ============
    CommandRule {
        pattern: r"^cargo\s+(check|clippy|test|build|fmt)",
        tech_stack: TechStack::Cargo,
        subcommand_template: "{1}",
        prefixes: &["cargo"],
        category: "Rust",
    },
    CommandRule {
        pattern: r"^cargo\s+nextest\s+(run|list|archive)\b",
        tech_stack: TechStack::Nextest,
        subcommand_template: "nextest {1}",
        prefixes: &["cargo"],
        category: "Rust",
    },
    // ============ Node.js ============
    CommandRule {
        // `npm audit` is a built-in command, not a script.
        pattern: r"^npm\s+audit\b",
        tech_stack: TechStack::Npm,
        subcommand_template: "audit",
        prefixes: &["npm"],
        category: "Node.js",
    },
    CommandRule {
        // `npm test` / `npm start` are built-in script aliases.
        pattern: r"^npm\s+(test|start)\b",
        tech_stack: TechStack::Npm,
        subcommand_template: "run {1}",
        prefixes: &["npm"],
        category: "Node.js",
    },
    CommandRule {
        // Any explicitly-run script. The script name is not a dispatch key;
        // the analyzer reads package.json and resolves the tool it invokes.
        pattern: r"^npm\s+run\s+(\S+)",
        tech_stack: TechStack::Npm,
        subcommand_template: "run {1}",
        prefixes: &["npm"],
        category: "Node.js",
    },
    CommandRule {
        // `npm lint` / `npm typecheck` are shorthand for `npm run <script>`.
        pattern: r"^npm\s+(lint|typecheck|type-check)\b",
        tech_stack: TechStack::Npm,
        subcommand_template: "run {1}",
        prefixes: &["npm"],
        category: "Node.js",
    },
    CommandRule {
        // npm builtin commands must stay builtins (`npm install`, `npm ci`,
        // ...): rewriting them to `npm run <builtin>` would require a project
        // script that usually does not exist.
        pattern: concat!(
            r"^npm\s+(access|adduser|bugs|cache|ci|completion|config|create|",
            r"dedupe|deprecate|diff|dist-tag|docs|doctor|edit|exec|explain|explore|",
            r"find-dupes|fund|get|help|hook|init|install|install-ci-test|install-test|",
            r"link|login|logout|ls|list|outdated|owner|pack|ping|pkg|prefix|profile|",
            r"prune|publish|query|rebuild|repo|root|run-script|sbom|search|set|",
            r"shrinkwrap|star|stars|stop|team|token|undeprecate|uninstall|unlink|",
            r"unpublish|unstar|update|version|view|whoami|why|workspace)\b",
        ),
        tech_stack: TechStack::Npm,
        subcommand_template: "{1}",
        prefixes: &["npm"],
        category: "Node.js",
    },
    CommandRule {
        // `pnpm audit` is a built-in command, not a script.
        pattern: r"^pnpm\s+audit\b",
        tech_stack: TechStack::Pnpm,
        subcommand_template: "audit",
        prefixes: &["pnpm"],
        category: "Node.js",
    },
    CommandRule {
        // Any explicitly-run script, resolved through package.json.
        pattern: r"^pnpm\s+run\s+(\S+)",
        tech_stack: TechStack::Pnpm,
        subcommand_template: "run {1}",
        prefixes: &["pnpm"],
        category: "Node.js",
    },
    CommandRule {
        // `pnpm exec <tool>`: the analyzer normalizes the exec form.
        pattern: r"^pnpm\s+exec\s+(\S+)",
        tech_stack: TechStack::Pnpm,
        subcommand_template: "run {1}",
        prefixes: &["pnpm"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^pnpm\s+(test|lint|typecheck|type-check)\b",
        tech_stack: TechStack::Pnpm,
        subcommand_template: "run {1}",
        prefixes: &["pnpm"],
        category: "Node.js",
    },
    CommandRule {
        // Catch-all tail preservation: keeps monorepo filters
        // (`pnpm --filter web run lint`, `pnpm -r run build`), arbitrary
        // scripts and builtin commands intact instead of dropping them.
        // Specific rules above win first; this only fills the gaps.
        pattern: r"^pnpm\s+(.+)$",
        tech_stack: TechStack::Pnpm,
        subcommand_template: "{1}",
        prefixes: &["pnpm"],
        category: "Node.js",
    },
    CommandRule {
        // `yarn audit` is a built-in command, not a script.
        pattern: r"^yarn\s+audit\b",
        tech_stack: TechStack::Yarn,
        subcommand_template: "audit",
        prefixes: &["yarn"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^yarn\s+run\s+(\S+)",
        tech_stack: TechStack::Yarn,
        subcommand_template: "run {1}",
        prefixes: &["yarn"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^yarn\s+(test|lint|typecheck|type-check)\b",
        tech_stack: TechStack::Yarn,
        subcommand_template: "run {1}",
        prefixes: &["yarn"],
        category: "Node.js",
    },
    CommandRule {
        // Catch-all tail preservation: keeps `yarn build`, `yarn install`,
        // `yarn workspace web lint` and `yarn dlx ...` intact. Specific rules
        // above win first; this only fills the gaps.
        pattern: r"^yarn\s+(.+)$",
        tech_stack: TechStack::Yarn,
        subcommand_template: "{1}",
        prefixes: &["yarn"],
        category: "Node.js",
    },
    // Direct tool invocations. The tool is explicit in the command, so no
    // package.json resolution is needed; the analyzer normalizes these to the
    // package manager's exec form.
    CommandRule {
        pattern: r"^(?:playwright|npx playwright)\s+test",
        tech_stack: TechStack::Npm,
        subcommand_template: "run playwright test",
        prefixes: &["playwright", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:prisma|npx prisma)\s+(migrate|validate|generate|db\s+push)",
        tech_stack: TechStack::Npm,
        subcommand_template: "run prisma {1}",
        prefixes: &["prisma", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:tsc|npx tsc)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run tsc {1}",
        prefixes: &["tsc", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:eslint|npx eslint)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run eslint {1}",
        prefixes: &["eslint", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:prettier|npx prettier)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run prettier {1}",
        prefixes: &["prettier", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:vitest|npx vitest)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run vitest {1}",
        prefixes: &["vitest", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:jest|npx jest)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run jest {1}",
        prefixes: &["jest", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:mocha|npx mocha)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run mocha {1}",
        prefixes: &["mocha", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:vite|npx vite)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run vite {1}",
        prefixes: &["vite", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:tsup|npx tsup)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run tsup {1}",
        prefixes: &["tsup", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:next|npx next)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run next {1}",
        prefixes: &["next", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:webpack|npx webpack)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run webpack {1}",
        prefixes: &["webpack", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:rollup|npx rollup)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run rollup {1}",
        prefixes: &["rollup", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:esbuild|npx esbuild)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run esbuild {1}",
        prefixes: &["esbuild", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:biome|npx biome)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run biome {1}",
        prefixes: &["biome", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:oxlint|npx oxlint)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run oxlint {1}",
        prefixes: &["oxlint", "npx"],
        category: "Node.js",
    },
    CommandRule {
        pattern: r"^(?:turbo|npx turbo)\b\s*(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run turbo {1}",
        prefixes: &["turbo", "npx"],
        category: "Node.js",
    },
    CommandRule {
        // Node.js built-in test runner. The analyzer runs `node` directly
        // instead of `npx node`, which could resolve to an unrelated package.
        pattern: r"^(?:node|npx node)\s+--test\b(.*)$",
        tech_stack: TechStack::Npm,
        subcommand_template: "run node --test{1}",
        prefixes: &["node", "npx"],
        category: "Node.js",
    },
    // ============ Python ============
    CommandRule {
        pattern: r"^mypy\b\s*(.*)$",
        tech_stack: TechStack::Mypy,
        subcommand_template: "{1}",
        prefixes: &["mypy"],
        category: "Python",
    },
    CommandRule {
        pattern: r"^pytest\b\s*(.*)$",
        tech_stack: TechStack::Pytest,
        subcommand_template: "{1}",
        prefixes: &["pytest"],
        category: "Python",
    },
    CommandRule {
        pattern: r"^ruff\s+(check|format)\b",
        tech_stack: TechStack::Ruff,
        subcommand_template: "{1}",
        prefixes: &["ruff"],
        category: "Python",
    },
    CommandRule {
        pattern: r"^black\b\s*(.*)$",
        tech_stack: TechStack::Black,
        subcommand_template: "{1}",
        prefixes: &["black"],
        category: "Python",
    },
    CommandRule {
        pattern: r"^ty\b\s*(.*)$",
        tech_stack: TechStack::Ty,
        subcommand_template: "{1}",
        prefixes: &["ty"],
        category: "Python",
    },
    // ============ Go ============
    CommandRule {
        pattern: r"^go\s+(build|test|vet|fmt)",
        tech_stack: TechStack::GoBuild,
        subcommand_template: "{1}",
        prefixes: &["go"],
        category: "Go",
    },
    CommandRule {
        pattern: r"^gofmt\b",
        tech_stack: TechStack::GoBuild,
        subcommand_template: "fmt",
        prefixes: &["gofmt"],
        category: "Go",
    },
    CommandRule {
        pattern: r"^golangci-lint\s+run\b",
        tech_stack: TechStack::GolangciLint,
        subcommand_template: "run",
        prefixes: &["golangci-lint"],
        category: "Go",
    },
    // ============ Java ============
    CommandRule {
        pattern: r"^mvn\s+(compile|test|verify|package)",
        tech_stack: TechStack::Maven,
        subcommand_template: "{1}",
        prefixes: &["mvn"],
        category: "Java",
    },
    CommandRule {
        pattern: r"^(gradle|gradlew)\s+(compileJava|test|check)",
        tech_stack: TechStack::Gradle,
        subcommand_template: "{2}",
        prefixes: &["gradle", "gradlew"],
        category: "Java",
    },
    // ============ Kotlin ============
    CommandRule {
        pattern: r"^kotlinc\b\s*(.*)$",
        tech_stack: TechStack::Kotlin,
        subcommand_template: "{1}",
        prefixes: &["kotlinc"],
        category: "Kotlin",
    },
    CommandRule {
        pattern: r"^kotlin\b\s+(.*)$",
        tech_stack: TechStack::Kotlin,
        subcommand_template: "{1}",
        prefixes: &["kotlin"],
        category: "Kotlin",
    },
    // ============ Scala ============
    CommandRule {
        pattern: r"^scalac\b\s*(.*)$",
        tech_stack: TechStack::Scala,
        subcommand_template: "{1}",
        prefixes: &["scalac"],
        category: "Scala",
    },
    CommandRule {
        pattern: r"^scala-cli\b\s*(.*)$",
        tech_stack: TechStack::Scala,
        subcommand_template: "scala-cli {1}",
        prefixes: &["scala-cli"],
        category: "Scala",
    },
    CommandRule {
        pattern: r"^sbt\b\s*(.*)$",
        tech_stack: TechStack::Scala,
        subcommand_template: "{1}",
        prefixes: &["sbt"],
        category: "Scala",
    },
    CommandRule {
        pattern: r"^scala\b\s+(.*)$",
        tech_stack: TechStack::Scala,
        subcommand_template: "scala {1}",
        prefixes: &["scala"],
        category: "Scala",
    },
    // ============ .NET ============
    CommandRule {
        pattern: r"^dotnet\s+(restore|build|test|format)",
        tech_stack: TechStack::Dotnet,
        subcommand_template: "{1}",
        prefixes: &["dotnet"],
        category: ".NET",
    },
    // ============ Ruby ============
    CommandRule {
        pattern: r"^rubocop\b\s*(.*)$",
        tech_stack: TechStack::Rubocop,
        subcommand_template: "{1}",
        prefixes: &["rubocop"],
        category: "Ruby",
    },
    CommandRule {
        pattern: r"^(bundle\s+exec\s+)?rspec\b\s*(.*)$",
        tech_stack: TechStack::Rspec,
        subcommand_template: "{2}",
        prefixes: &["rspec", "bundle"],
        category: "Ruby",
    },
    CommandRule {
        pattern: r"^(bundle\s+exec\s+)?rake\b\s*(.*)$",
        tech_stack: TechStack::Rubocop,
        subcommand_template: "rake {2}",
        prefixes: &["rake", "bundle"],
        category: "Ruby",
    },
    CommandRule {
        pattern: r"^(bundle\s+exec\s+)?rails\b\s*(.*)$",
        tech_stack: TechStack::Rubocop,
        subcommand_template: "rails {2}",
        prefixes: &["rails", "bundle"],
        category: "Ruby",
    },
    // ============ C++ ============
    CommandRule {
        pattern: r"^cmake\s+(--build\b|-S\b)",
        tech_stack: TechStack::CMake,
        subcommand_template: "{1}",
        prefixes: &["cmake"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^ctest\b\s*(.*)$",
        tech_stack: TechStack::CTest,
        subcommand_template: "{1}",
        prefixes: &["ctest"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(gcc|g\+\+)\s+.*(-c\b|-fsyntax-only\b)",
        tech_stack: TechStack::Gcc,
        subcommand_template: "-fsyntax-only",
        prefixes: &["gcc", "g++"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(clang|clang\+\+)\s+.*(-c\b|-fsyntax-only\b)",
        tech_stack: TechStack::Clang,
        subcommand_template: "-fsyntax-only",
        prefixes: &["clang", "clang++"],
        category: "C++",
    },
    CommandRule {
        // Pass the original flags through verbatim: clang-format rejects
        // duplicated flags (e.g. two `--dry-run`), so canonicalizing them
        // would break the common `clang-format --dry-run [--Werror]` checks.
        pattern: r"^clang-format\b\s*(.*)$",
        tech_stack: TechStack::ClangFormat,
        subcommand_template: "{1}",
        prefixes: &["clang-format"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^clang-tidy\b\s*(.*)$",
        tech_stack: TechStack::ClangTidy,
        subcommand_template: "{1}",
        prefixes: &["clang-tidy"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^clang-check\b\s*(.*)$",
        tech_stack: TechStack::ClangCheck,
        subcommand_template: "{1}",
        prefixes: &["clang-check"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(?:include-what-you-use|iwyu)\b\s*(.*)$",
        tech_stack: TechStack::IncludeWhatYouUse,
        subcommand_template: "{1}",
        prefixes: &["include-what-you-use", "iwyu"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(cl\.exe|cl|msvc)\s+",
        tech_stack: TechStack::Msvc,
        subcommand_template: "/Zs",
        prefixes: &["cl", "msvc"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^meson\s+(setup|compile|test|introspect|configure|install|dist)\b",
        tech_stack: TechStack::Meson,
        subcommand_template: "{1}",
        prefixes: &["meson"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^ninja\s+(.*)$",
        tech_stack: TechStack::Ninja,
        subcommand_template: "{1}",
        prefixes: &["ninja"],
        category: "C++",
    },
    // Bare-command rules (option-driven mode): with no subcommand the full
    // command is assembled from analyzer options (--build-dir, --source-dir,
    // --target-files, ...). These stacks all allow a default command.
    CommandRule {
        pattern: r"^cmake\s*$",
        tech_stack: TechStack::CMake,
        subcommand_template: "",
        prefixes: &["cmake"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(gcc|g\+\+)\s*$",
        tech_stack: TechStack::Gcc,
        subcommand_template: "",
        prefixes: &["gcc", "g++"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(clang|clang\+\+)\s*$",
        tech_stack: TechStack::Clang,
        subcommand_template: "",
        prefixes: &["clang", "clang++"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^(cl|cl\.exe|msvc)\s*$",
        tech_stack: TechStack::Msvc,
        subcommand_template: "",
        prefixes: &["cl", "msvc"],
        category: "C++",
    },
    CommandRule {
        pattern: r"^meson\s*$",
        tech_stack: TechStack::Meson,
        subcommand_template: "",
        prefixes: &["meson"],
        category: "C++",
    },
    // ============ Broad fallback patterns (lower priority, after specific rules) ============
    // dotnet: any subcommand not covered above
    CommandRule {
        pattern: r"^dotnet\s+(\S+)",
        tech_stack: TechStack::Dotnet,
        subcommand_template: "{1}",
        prefixes: &["dotnet"],
        category: "Fallback",
    },
];

/// Look up a rule by its 0-based index in RULES
pub fn rule_by_index(idx: usize) -> Option<&'static CommandRule> {
    RULES.get(idx)
}

/// Find all rules that match a given base command prefix.
///
/// Returns rules whose `prefixes` includes the given prefix string.
pub fn find_rules_by_prefix(prefix: &str) -> Vec<&'static CommandRule> {
    RULES
        .iter()
        .filter(|r| r.prefixes.contains(&prefix))
        .collect()
}

/// Find all rules belonging to a specific category.
pub fn find_rules_by_category(category: &str) -> Vec<&'static CommandRule> {
    RULES
        .iter()
        .filter(|r| r.category == category)
        .collect()
}

/// Get a `RuleSet` by category name.
pub fn rule_set_by_category(category: &str) -> Option<&'static RuleSet> {
    RULE_SETS
        .iter()
        .find(|rs| rs.category == category)
}

/// Total number of rules across all rule sets.
pub fn total_rule_count() -> usize {
    RULE_SETS.iter().map(|rs| rs.len()).sum()
}

/// Total number of rules in the flat RULES table.
pub fn flat_rule_count() -> usize {
    RULES.len()
}

/// Get all unique categories from the rule sets.
pub fn all_categories() -> Vec<&'static str> {
    RULE_SETS
        .iter()
        .map(|rs| rs.category)
        .collect()
}

/// Check if a command string matches any rule (quick classification check).
pub fn has_matching_rule(cmd: &str) -> bool {
    RULES.iter().any(|rule| {
        regex::Regex::new(&format!("(?i){}", rule.pattern))
            .map(|re| re.is_match(cmd))
            .unwrap_or(false)
    })
}

// ---------------------------------------------------------------------------
// Declarative output-format detection rules
// ---------------------------------------------------------------------------
//
// While `CommandRule` classifies raw shell commands, `FormatDetectionRule`
// classifies *parser output content*: given a set of output lines, it decides
// which tool produced them. Previously each parser hardcoded its own marker
// strings inline; these tables centralize those markers as declarative data so
// detection patterns are discoverable and tunable in one place. Behaviour is
// intentionally identical to the prior inline logic.

/// A single output-format detection rule.
///
/// A line is considered a match when every marker in `all_of` is present AND
/// at least one marker in `any_of` is present. An empty `any_of` list means no
/// positive requirement from that set; an empty `all_of` is always satisfied.
#[derive(Debug, Clone, Copy)]
pub struct FormatDetectionRule {
    /// Stable name of the output format (e.g. `"go-test"`).
    pub format: &'static str,
    /// Markers of which at least one must appear in the line (OR).
    pub any_of: &'static [&'static str],
    /// Markers that must all appear in the line (AND).
    pub all_of: &'static [&'static str],
    /// When true, an `any_of` marker must appear inside a parenthesized token
    /// (e.g. golangci-lint emits linter names as `(errcheck)`).
    #[allow(dead_code)]
    pub parenthesized: bool,
}

/// Test whether a single trimmed line matches a format detection rule.
fn line_matches_rule(line: &str, rule: &FormatDetectionRule) -> bool {
    let any_hit = if rule.any_of.is_empty() {
        true
    } else if rule.parenthesized {
        // Extract the last parenthesized token, mirroring the original parser.
        match (line.rfind('('), line.rfind(')')) {
            (Some(open), Some(close)) if open < close => {
                let token = &line[open + 1..close];
                rule.any_of.iter().any(|m| token.contains(m))
            }
            _ => false,
        }
    } else {
        rule.any_of.iter().any(|m| line.contains(m))
    };
    let all_hit = rule.all_of.iter().all(|m| line.contains(m));
    any_hit && all_hit
}

/// Detect an output format by scanning lines against an ordered rule table.
///
/// Rules are evaluated in order; the first line/rule match wins. This mirrors
/// the previous inline "return on first recognizable line" behaviour.
pub fn detect_format<'a>(
    lines: &[&str],
    rules: &'a [FormatDetectionRule],
) -> Option<&'a str> {
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        for rule in rules {
            if line_matches_rule(trimmed, rule) {
                return Some(rule.format);
            }
        }
    }
    None
}

/// Go output-format detection rules, in priority order.
///
/// `go test` markers are checked first because they are the most specific,
/// followed by `go vet`, `go build`, and golangci-lint linter names.
pub const GO_FORMAT_RULES: &[FormatDetectionRule] = &[
    FormatDetectionRule {
        format: "go-test",
        any_of: &["=== RUN", "--- PASS", "--- FAIL", "--- SKIP"],
        all_of: &[],
        parenthesized: false,
    },
    // golangci-lint must be checked before the broad go-vet "return value /
    // is not checked" rule: a line like "... is not checked (errcheck)" is a
    // golangci-lint issue, but it also satisfies that go-vet predicate. The
    // trailing parenthesized linter name is the more specific signal.
    FormatDetectionRule {
        format: "golangci-lint",
        any_of: &[
            "errcheck",
            "gosimple",
            "govet",
            "ineffassign",
            "staticcheck",
            "unused",
            "deadcode",
            "gofmt",
        ],
        all_of: &[],
        parenthesized: true,
    },
    FormatDetectionRule {
        format: "go-vet",
        any_of: &["Printf format"],
        all_of: &[],
        parenthesized: false,
    },
    FormatDetectionRule {
        format: "go-vet",
        any_of: &[],
        all_of: &["return value", "is not checked"],
        parenthesized: false,
    },
    FormatDetectionRule {
        format: "go-build",
        any_of: &[
            "undefined:",
            "cannot use",
            "not declared",
            "declared but not used",
        ],
        all_of: &[],
        parenthesized: false,
    },
];

/// Cargo nextest output-format detection rules.
pub const CARGO_FORMAT_RULES: &[FormatDetectionRule] = &[
    FormatDetectionRule {
        format: "cargo-nextest",
        any_of: &["PASS [", "FAIL ["],
        all_of: &[],
        parenthesized: false,
    },
];

#[cfg(test)]
mod format_detection_tests {
    use super::*;

    #[test]
    fn test_detect_go_test_format() {
        let lines = ["=== RUN   TestFoo", "--- PASS: TestFoo (0.00s)"];
        assert_eq!(detect_format(&lines, GO_FORMAT_RULES), Some("go-test"));
    }

    #[test]
    fn test_detect_go_vet_and_format() {
        let lines = ["main.go:1:2: return value from foo is not checked"];
        assert_eq!(detect_format(&lines, GO_FORMAT_RULES), Some("go-vet"));
    }

    #[test]
    fn test_detect_golangci_lint_format() {
        let lines = ["main.go:1:2: (errcheck) unchecked error"];
        assert_eq!(
            detect_format(&lines, GO_FORMAT_RULES),
            Some("golangci-lint")
        );
    }

    #[test]
    fn test_detect_golangci_lint_trailing_linter_not_go_vet() {
        // A typical golangci-lint errcheck line also contains the phrases
        // "return value" and "is not checked", which the broad go-vet rule
        // matches. The trailing parenthesized linter name must win.
        let lines = ["main.go:20:3: Error return value of `fmt.Println` is not checked (errcheck)"];
        assert_eq!(
            detect_format(&lines, GO_FORMAT_RULES),
            Some("golangci-lint")
        );
    }

    #[test]
    fn test_detect_cargo_nextest_format() {
        let lines = ["PASS [   0.001s] mycrate::tests test_foo"];
        assert_eq!(
            detect_format(&lines, CARGO_FORMAT_RULES),
            Some("cargo-nextest")
        );
    }

    #[test]
    fn test_detect_format_no_match() {
        let lines = ["some unrelated output"];
        assert_eq!(detect_format(&lines, GO_FORMAT_RULES), None);
    }
}
