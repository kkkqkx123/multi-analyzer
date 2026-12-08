# Analyzer - Multi-language Build Tool Error Analyzer

A multilingual build tool error analyzer with a plugin-based architecture. It
supports 8 ecosystems through 24 registered analyzer instances: Rust/Cargo,
Node.js, Python, Java, Go, .NET, Ruby and C/C++.

## Features

- **Multi-language Support**: Analyze errors from various build tools
  - Rust/Cargo: `check`, `clippy`, `build`, `fmt`, `test`, `nextest run/list/archive`
  - Python: `mypy` (incl. `--strict`), `pytest`, `ruff check/format`, `black`, `ty`
  - Node.js: `npm`/`pnpm`/`yarn` `lint`, `typecheck` (also `type-check`), `audit`, `test`; parser also detects ESLint, tsc, Prettier, npm audit, Jest/Vitest and Next.js build
  - Java: Maven `compile/test/verify/package`, Gradle `compileJava/test/check`
  - Go: `go build/test/vet/fmt`, `gofmt`, `golangci-lint run`
  - .NET: `dotnet build/test/format`
  - Ruby: `rubocop`, `rspec`, `rake`, `rails` (parser also handles Minitest)
  - C/C++: `cmake`, `gcc`/`g++`, `clang`/`clang++`, `clang-check`, `clang-format`, `clang-tidy`, `include-what-you-use`, `msvc`/`cl`, `meson`, `ninja`
- **Plugin-based Architecture**: Easily extendable for new tools
- **Command auto-detection**: `analyzer run` classifies raw shell commands via
  static rules with config-defined command fallback
- **Command aliases**: expand short aliases (e.g. `cc = "cargo check"`) before parsing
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

```bash
# Basic usage - free-form commands
analyzer <tech-stack> "<full command>"

# Analyze Rust project
analyzer cargo "check"
analyzer cargo "clippy --all-targets"
analyzer cargo "test"

# Analyze Python/Mypy project
analyzer mypy "--show-column-numbers ."
analyzer mypy "--strict ."

# Analyze Python/Pytest
analyzer pytest "-v"
analyzer pytest "-v --tb=short"

# Analyze Node.js project
analyzer npm "run lint"
analyzer npm "run typecheck"
analyzer npm "audit"
analyzer pnpm "run lint"
analyzer pnpm "run typecheck"
analyzer yarn "run lint"

# Analyze Java/Maven project
analyzer maven "compile -q"
analyzer maven "test"

# Analyze Java/Gradle project
analyzer gradle "compileJava --quiet"
analyzer gradle "test"

# Analyze Go project
analyzer go "build ./..."
analyzer go "vet ./..."
analyzer go "test -v ./..."

# Analyze C++ project with CMake
analyzer cmake "--build build"

# Analyze C++ project with GCC
analyzer gcc "-fsyntax-only main.cpp"

# Analyze C++ project with Clang
analyzer clang "-fsyntax-only main.cpp"

# Analyze C++ project with MSVC
analyzer msvc "/Zs main.cpp"

# Analyze C++ project with Meson
analyzer meson "setup build"
analyzer meson "compile -C build"

# Analyze C++ project with Ninja
analyzer ninja "-C build"
```

### Options

- `--filter-warnings`: Filter out all warnings, only show errors
- `--filter-paths <paths>`: Filter errors by file paths (comma-separated)
- `--output <file>`: Specify output file path (default: analysis_report.md)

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

# Short aliases: `analyzer cc` behaves like `analyzer cargo check`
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
| C/C++     | CMake, GCC, Clang, ClangCheck, ClangFormat, ClangTidy, Iwyu, MSVC, Meson, Ninja |

## Use Cases

- **Code Quality Assessment**: Identify recurring error patterns across your codebase
- **Refactoring Planning**: Focus on files with the most errors/warnings
- **CI/CD Integration**: Automated error reporting in build pipelines
- **Team Onboarding**: Share common error patterns with team members

## License

This project is licensed under the MIT License.
