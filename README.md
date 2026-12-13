# Analyzer - Multi-language Build Tool Error Analyzer

A multilingual build tool error analyzer with a plugin-based architecture. It
supports 10 ecosystems through 30 registered analyzer instances: Rust/Cargo,
Node.js, Python, Java, Kotlin, Scala, Go, .NET, Ruby and C/C++.

## Features

- **Multi-language Support**: Analyze errors from various build tools
  - Rust/Cargo: `check`, `clippy`, `build`, `fmt`, `test`, `nextest run/list/archive`
  - Python: `mypy` (incl. `--strict`), `pytest`, `ruff check/format`, `black`, `ty`
- Node.js: `npm`/`pnpm`/`yarn` scripts are run as-is; the tool they invoke is
    resolved from `package.json` (`vite`, `tsup`, `tsc`, `eslint`, `prettier`,
    `vitest`, `jest`, `playwright`, `next`, `biome`, `oxlint`, `webpack`,
    `rollup`, `esbuild`, `prisma`, `turbo`) and drives parser selection. Direct
    tool calls incl. `mocha`/`node --test` (also via `npx`) are normalized to
    the package manager exec form; npm builtins stay builtins, and monorepo
    filters (`pnpm --filter`, `yarn workspace`) are preserved. The parser also
    handles ESLint (stylish/compact/JSON), tsc, Prettier, npm audit,
    Jest/Vitest/Mocha/Playwright, node:test TAP, Next.js and bundler/esbuild
    diagnostics
  - Java: Maven `compile/test/verify/package`, Gradle `compileJava/test/check`
  - Go: `go build/test/vet/fmt`, `gofmt`, `golangci-lint run`
  - .NET: `dotnet build/test/format`
  - Ruby: `rubocop`, `rspec`, `rake`, `rails` (parser also handles Minitest)
  - C/C++: `cmake`, `ctest`, `gcc`/`g++`, `clang`/`clang++`, `clang-check`, `clang-format`, `clang-tidy`, `include-what-you-use`, `msvc`/`cl`, `meson` (incl. `meson test`), `ninja`
- **Plugin-based Architecture**: Easily extendable for new tools
- **Single analysis entry point**: `analyzer run` classifies raw shell commands
  via static rules with config-defined command fallback; no tech-stack
  argument is required
- **Multiple Report Formats**: Markdown, JSON, HTML, Raw, Raw-JSON
- **Flexible Filtering**: Filter by warnings, file paths, regex noise patterns,
  with optional path/URL compression and line truncation
- **Layered Configuration**: global → binary-dir → project → `ANALYZER_*` env
  vars → CLI, with load-time semantic validation

## Installation

### From Source

```bash
cargo build --release
```

The compiled binary will be at `target/release/analyzer`.

### Pre-built

Pre-compiled release packages are provided for Windows users.

## Usage

`run` is the single analysis entry point. The raw shell command is classified
automatically by the discover engine; no tech-stack argument is required.

```bash
analyzer run "<shell command>" [analyzer-options]
```

```bash
# Analyze Rust project
analyzer run "cargo check"
analyzer run "cargo clippy --all-targets"
analyzer run "cargo test"

# Analyze Python project
analyzer run "mypy --show-column-numbers ."
analyzer run "mypy --strict ."
analyzer run "pytest -v --tb=short"

# Analyze Node.js project
analyzer run "npm run lint"
analyzer run "npm run typecheck"
analyzer run "npm audit"
analyzer run "pnpm --filter web run lint"
analyzer run "yarn lint"
analyzer run "tsc --noEmit"
analyzer run "eslint ."
analyzer run "prettier --check ."
analyzer run "jest --ci"
analyzer run "vitest run"
analyzer run "node --test"

# Analyze Java project
analyzer run "mvn compile -q"
analyzer run "gradle test"

# Analyze Go project
analyzer run "go build ./..."
analyzer run "go vet ./..."
analyzer run "go test -v ./..."

# Analyze C++ project
analyzer run "cmake --build build"
analyzer run "ctest --output-on-failure"
analyzer run "gcc -fsyntax-only main.cpp"
analyzer run "clang -fsyntax-only main.cpp"
analyzer run "msvc /Zs main.cpp"
analyzer run "meson setup build"
analyzer run "meson test"
analyzer run "ninja -C build"

# Analyze an existing build log without re-running the command
analyzer run "cmake --build build" --log-file /tmp/zlm_build_warn.log

# Arguments after '--' are forwarded verbatim to the underlying tool
analyzer run "cargo check" -- --release
```

### Options

- `--filter-warnings`: Filter out all warnings, only show errors
- `--filter-paths <paths>`: Filter errors by file paths (comma-separated)
- `--ignore-paths <paths>`: Drop issues from these path prefixes (comma-separated)
- `-o, --output <file>`: Specify output file path (default: stdout)
- `-f, --format <format>`: Report format: markdown, json, html, raw, raw-json
- `--log-file <source>`: Analyze an existing log (path, `-` for stdin, or
  `env:VAR`) instead of executing the command
- `--`: Forward all following arguments verbatim to the underlying tool

## Configuration

Create `.analyzer.toml` in your project root to customize behavior:

```toml
version = "1.0"

[report]
format = "markdown"
verbosity = "normal"
success_short_circuit = true

[filter]
strip_ansi = true
path_keep_segments = 2   # > 0 shortens absolute paths to last N segments
shorten_urls = true
filter_paths = ["src"]

# Short aliases: `analyzer run "cc"` behaves like `analyzer run "cargo check"`
# (applies on the auto-classification path only)
[alias]
cc = "cargo check"

[commands.typecheck]
exec = "npm run typecheck"
description = "Run TypeScript type checker"
tech_stacks = ["npm", "pnpm", "yarn"]

[tech_stacks.npm]
test_framework = "jest"
```

Configuration is layered as **global → binary-dir → project → environment
variables → CLI** (later layers override earlier ones). The binary-dir layer is
`<exe_dir>/analyzer.toml`, allowing organization defaults to ship alongside the
binary. Config is semantically validated at load time; problems are reported as
warnings on stderr.

## Report Output

The tool generates comprehensive reports in multiple formats:

- **Markdown**: Human-readable reports with statistics and categorization
- **JSON**: Machine-readable format for CI/CD integration
- **HTML**: Styled HTML reports for web viewing

Reports include:

- Summary statistics
- Error and warning type breakdown
- Top files with issues
- Detailed categorization with examples
- Line numbers and descriptions for each error

## Architecture

```
CLI Entry → Config Loader (+ validation) → Core Module → Plugin Module
                       ↓
              Discover Engine (rules + config fallback)
```

### Core Module (core/)

| Component          | Description                                         |
| ------------------ | --------------------------------------------------- |
| `types.rs`         | Common data types (Issue, Location, AnalysisResult, TechStack) |
| `parser.rs`        | Output parsing interface                            |
| `analyzer.rs`      | Unified analyzer interface and `PluginRegistry`     |
| `reporter/*`       | Report generation (Markdown/JSON/HTML/Raw/Raw-JSON) |
| `command.rs`       | Command construction and execution                  |
| `stream.rs`        | Streaming execution and line filtering              |
| `tracking.rs`      | Per-run timing / success-rate statistics            |
| `utils.rs`         | `OutputPostProcessor` (filtering, truncation, path/URL compression) |

### Discover Module (discover/)

| Component    | Description                                           |
| ------------ | ----------------------------------------------------- |
| `rules.rs`   | Static command classification rules                   |
| `lexer.rs`   | Shell tokenization and operator splitting             |
| `registry.rs`| `classify_command` / `rewrite_command` (+ config fallback) |

### Plugin Module (plugins/)

| Ecosystem | Analyzers |
| --------- | --------- |
| Rust      | Cargo, Cargo(nextest) |
| Node.js   | npm, pnpm, yarn |
| Python    | mypy, pytest, ruff, black, ty |
| Java      | Maven, Gradle |
| Go        | go, golangci-lint |
| .NET      | dotnet |
| Ruby      | RuboCop, RSpec |
| C/C++     | CMake, CTest, GCC, Clang, ClangCheck, ClangFormat, ClangTidy, Iwyu, MSVC, Meson, Ninja |

## Use Cases

- **Code Quality Assessment**: Identify recurring error patterns across your codebase
- **Refactoring Planning**: Focus on files with the most errors/warnings
- **CI/CD Integration**: Automated error reporting in build pipelines
- **Team Onboarding**: Share common error patterns with team members

## License

This project is licensed under the MIT License.
