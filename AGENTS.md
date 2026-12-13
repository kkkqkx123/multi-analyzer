# AGENTS.md - Project Architecture Overview

## Overview

A multilingual build tool error analyzer with a plugin-based architecture. It
classifies raw shell commands, executes the matching build/lint/test tool, parses
its output, and produces filtered reports. Ten language ecosystems are
supported through 30 registered analyzer instances.

## Core Architecture

```
CLI Entry → Config Loader (+ validation) → Core Module → Plugin Module
                       ↓
              Discover Engine (rules + config fallback)
```

### Core Module (core/)

| Component          | Responsibility                                            |
| ------------------ | --------------------------------------------------------- |
| `types.rs`         | Common data types (Issue, Location, AnalysisResult, AnalyzeOptions, TechStack) |
| `parser.rs`        | Output parsing interface                                  |
| `analyzer.rs`      | Unified analyzer interface and `PluginRegistry`           |
| `reporter/*`       | Report generation (Markdown/JSON/Text/HTML/Raw/Raw-JSON)  |
| `command.rs`       | Command construction and execution                        |
| `base_analyzer.rs` | Generic analyzer implementation                           |
| `stream.rs`        | Streaming execution and `PostProcessLineFilter`           |
| `tracking.rs`      | Per-run timing / success-rate statistics                  |
| `utils.rs`         | `OutputPostProcessor` (filtering, truncation, path/URL compression) |

### Discover Module (discover/)

| Component   | Responsibility                                              |
| ----------- | ----------------------------------------------------------- |
| `rules.rs`  | Static command classification rule table (`RULES`, `RULE_SETS`) |
| `lexer.rs`  | Shell tokenization and operator splitting                   |
| `registry.rs` | `classify_command[_with_config]`, `rewrite_command[_with_config]` |

### Config Module (config/)

| Component        | Responsibility                                            |
| ---------------- | --------------------------------------------------------- |
| `global.rs`      | `AppConfig` (report/filter/commands/alias/tech_stacks/tee) + alias expansion |
| `loader.rs`      | Layered load: global → binary-dir → project → env          |
| `env_loader.rs`  | `ANALYZER_*` environment variable overrides                |
| `validator.rs`   | Semantic validation (regexes, tech-stack refs, exec)       |
| `project.rs`     | Project-level partial config discovery                     |
| `modules/*`      | Config section definitions                                 |

### Plugin Module (plugins/)

| Ecosystem | Analyzers | Supported tools / subcommands              | Test analysis |
| --------- | --------- | ------------------------------------------ | ------------- |
| Rust      | `CargoAnalyzer`, `CargoAnalyzer::nextest()` | `check`, `clippy`, `build`, `fmt`, `test`, `nextest run/list/archive` | yes |
| Node.js   | `npm`, `pnpm`, `yarn` analyzers | any `run <script>` (tool resolved from `package.json` scripts: `vite`, `tsup`, `tsc`, `eslint`, `prettier`, `vitest`, `jest`, `playwright`, `next`, `biome`, `oxlint`, `webpack`, `rollup`, `esbuild`, `prisma`, `turbo`), `audit`, `test`, npm builtins, arbitrary scripts (pnpm `--filter`, yarn workspace); direct tool calls incl. `mocha`/`node --test` (also via `npx`, normalized to the npx/pnpm-exec/yarn exec/node form); parser selected by the resolved tool, also detects ESLint (text+JSON), tsc, Prettier, npm audit, Jest/Vitest/Mocha/Playwright, node:test TAP, Next.js and bundler/esbuild diagnostics | yes |
| Python    | `mypy`, `pytest`, `ruff`, `black`, `ty` | `mypy [--strict]`, `pytest`, `ruff check/format`, `black`, `ty` | pytest |
| Java      | `MavenAnalyzer`, `GradleAnalyzer` | `compile/test/verify/package`, `compileJava/test/check` | yes |
| Kotlin    | `KotlinAnalyzer` | `kotlinc`, `kotlin`, `gradle`/`gradlew`, `mvn` (compiler-driven parsing) | — |
| Scala     | `ScalaAnalyzer` | `scalac`, `scala`, `sbt`, `scala-cli`, `gradle`/`gradlew`, `mvn` | — |
| Go        | `GoAnalyzer`, `GolangciLintAnalyzer` | `build/test/vet/fmt`, `gofmt`, `golangci-lint run` | yes |
| .NET      | `DotnetAnalyzer` | `build`, `test`, `format`                  | yes |
| Ruby      | `RubyAnalyzer` (RuboCop), `RubyAnalyzer::rspec` | `rubocop`, `rspec`, `rake`, `rails`; parser also handles Minitest | rspec |
| C++       | `CMake`, `CTest`, `Gcc`, `Clang`, `ClangCheck`, `ClangFormat`, `ClangTidy`, `Iwyu`, `Msvc`, `Meson`, `Ninja` | cmake/gcc/g++/clang/clang++/clang-check/clang-format/clang-tidy/include-what-you-use/cl.exe/ctest/meson (incl. `meson test`)/ninja | ctest, meson test |

Notes:

- `TechStack::Nextest` is a first-class stack; a dedicated analyzer instance
  registered as `Nextest` shares the Cargo parser and command builder.
- `TechStack::CTest` is a first-class stack registered as `CTest`; every
  `ctest` invocation is routed to the test path even without a `test` token.
- C++ analyzers can run with a default command and no subcommand
  (`TechStack::allows_default_command()`).
- All C++/Ruby/Python formatter stacks are registered even where test analysis
  does not apply.

## Data Flow

```
User Input → CLI Parsing (+ alias expansion) → Plugin Selection → Command Execution
→ Output Parsing → Filtering & Statistics → Report Generation
```

For `analyzer run "<raw shell command>"`, the discover engine first classifies
the command with static rules, falling back to config-defined commands, then
continues through the same pipeline. No tech-stack argument is required;
unrecognized commands are rejected with guidance to define the command under
`[commands]` in the analyzer config.

## CLI Contract

- Single analysis entry point: `analyzer run "<shell command>" [analyzer-options] [-- tool-args...]`.
- The tech stack is always resolved by classification (static rules +
  config-defined commands); there is no `--stack` override.
- `--` forwards every following token verbatim to the underlying tool.
- Unknown options after `<command>` are forwarded instead of dropped.
- `--long=value`, `-DNAME`, and `-I/path` are normalized before parsing.
- `-V/--version` prints the program version; `-v` is left for the tool.
- `-o/--output` selects the report file; `-f/--format` selects the format.
- Exit codes: `0` success, `1` execution failure/no rule, `2` usage error.
- `analyzer stats` persists records under the state directory (`ANALYZER_STATE_FILE`
  overrides the path) so it works across processes.

## Extending with New Plugins

1. Create a directory under `plugins/`
2. Implement `BuildAnalyzer` (and `TestAnalyzer` if test output is supported)
3. Implement `OutputParser` (and `TestOutputParser` where applicable)
4. Register the analyzer in `plugins.rs::create_registry`
5. Add classification rules in `discover/rules.rs` for `run`

## Error Types

- `CommandFailed` - Command execution failure
- `ParseError` - Parsing error
- `IoError` - I/O error
- `NotApplicable` - Analyzer not applicable
- `Timeout` - Command exceeded its time limit

## Language

Always use English in code, comments, logging, error info or other string literal. Use Chinese in docs (except code block)
**Never use any Chinese in any code files or code block.**
