---
name: analyzer-usage
description: "Analyzes build tool errors from Cargo, NPM, PNPM, Yarn, Mypy, Pytest, Ruff, Black, Maven, Gradle, Go, golangci-lint, .NET, Ruby (Rubocop/RSpec), and C++ (CMake/GCC/Clang/MSVC/ClangFormat). Invoke when user asks to analyze build errors, check code quality issues, or use the analyzer CLI tool."
---

# Analyzer - Multi-language Build Tool Error Analyzer

This skill provides guidance on using the analyzer binary to analyze errors from various build tools.

## Quick Start

```bash
# Auto-detect tech stack from raw shell command (primary usage)
analyzer run "<raw_shell_command>" [options]

# Bypass auto-classification and select the tech stack explicitly
analyzer run --stack <tech-stack> "<command>" [options]

# Analyze an existing build log file without executing the command
analyzer run --stack <tech-stack> "<subcommand>" --log-file <path>
```

Results are printed to **stdout** by default (like standard CLI tools).
Use `-o <file>` to write results to a file instead.

## Subcommands

| Subcommand | Description |
| ---------- | ----------- |
| `run` | Classify a raw shell command (or use `--stack`) and analyze it |
| `config` | Show or initialize configuration file |
| `stats` | Show analysis tracking statistics |

`run` is the only analysis entry point. Direct `<tech-stack> <command>`
invocation is not supported; wrap the command in `analyzer run "..."` instead.

## Supported Tech Stacks (`--stack` values)

| Tech Stack | Description | Aliases |
| ---------- | ----------- | ------- |
| Cargo (Rust) | Rust/Cargo build analyzer | `cargo`, `rust` |
| cargo-nextest | Rust nextest test framework | `cargo-nextest`, `nextest` |
| NPM (Node.js) | Node.js package manager analyzer | `npm`, `node` |
| PNPM (Node.js) | PNPM package manager analyzer | `pnpm` |
| Yarn (Node.js) | Yarn package manager analyzer | `yarn` |
| Mypy (Python) | Python type checker analyzer | `mypy` |
| Pytest (Python) | Python test framework analyzer | `pytest`, `py.test` |
| Ruff (Python) | Python linter analyzer | `ruff`, `python-lint` |
| Black (Python) | Python code formatter analyzer | `black` |
| Maven (Java) | Java Maven build analyzer | `maven`, `mvn` |
| Gradle (Java) | Java Gradle build analyzer | `gradle`, `gradlew` |
| Go | Go build and test analyzer | `go`, `golang` |
| golangci-lint | Go linter analyzer | `golangci-lint` |
| .NET | .NET / C# / MSBuild analyzer | `dotnet`, `msbuild`, `csharp` |
| Ruby (Rubocop) | Ruby Rubocop linter analyzer | `rubocop`, `ruby`, `rails` |
| Ruby (RSpec) | Ruby RSpec test analyzer | `rspec` |
| C++ (CMake) | C++ CMake build analyzer | `cmake`, `cmake-build` |
| C++ (GCC) | C++ GCC compiler analyzer | `gcc`, `g++` |
| C++ (Clang) | C++ Clang compiler analyzer | `clang`, `clang++` |
| C++ (MSVC) | C++ MSVC compiler analyzer | `msvc`, `cl` |
| C++ (ClangFormat) | C++ ClangFormat code formatter analyzer | `clang-format` |

## Common Usage Examples

### Auto-Classified Run Mode (preferred)

```bash
# Rust/Cargo
analyzer run "cargo check"
analyzer run "cargo clippy --all-targets"
analyzer run "cargo test"
analyzer run "cargo build --release"

# Python/Mypy
analyzer run "mypy --show-column-numbers ."
analyzer run "mypy --strict ."

# Python/Pytest
analyzer run "pytest -v"
analyzer run "pytest -v --tb=short"

# Python/Ruff
analyzer run "ruff check ."
analyzer run "ruff format --check ."

# Python/Black
analyzer run "black --check ."

# Node.js/NPM
analyzer run "npm run lint"
analyzer run "npm run typecheck"
analyzer run "npm audit"

# Node.js/PNPM
analyzer run "pnpm lint"
analyzer run "pnpm typecheck"

# Node.js/Yarn
analyzer run "yarn lint"

# Java/Maven
analyzer run "mvn compile -q"
analyzer run "mvn test"

# Java/Gradle
analyzer run "gradle compileJava --quiet"
analyzer run "gradle test"

# Go
analyzer run "go build ./..."
analyzer run "go vet ./..."
analyzer run "go test -v ./..."

# golangci-lint
analyzer run "golangci-lint run ./..."

# .NET
analyzer run "dotnet build"
analyzer run "dotnet test"

# Ruby/Rubocop
analyzer run "rubocop ."

# Ruby/RSpec
analyzer run "rspec spec/"

# C++/CMake
analyzer run "cmake --build build"

# C++/GCC
analyzer run "gcc -fsyntax-only main.cpp"

# C++/Clang
analyzer run "clang -fsyntax-only main.cpp"

# C++/MSVC
analyzer run "msvc /Zs main.cpp"

# C++/ClangFormat
analyzer run "clang-format --dry-run --Werror main.cpp"
```

### Explicit Stack Mode (--stack)

Use `--stack` when auto-classification cannot recognize the command or when
the intent should be explicit. The command string is passed to the selected
analyzer verbatim:

```bash
analyzer run --stack cargo "check" --all-targets
analyzer run --stack mypy "--strict ." --format json
analyzer run --stack npm "run lint" --format raw
```

**Constraints:**
- Only build tool commands from supported tech stacks are supported on the
  auto-classification path
- Shell builtins (`cd`, `ls`, `echo`, etc.) and general commands (`git`,
  `curl`, etc.) are **not** supported (exit code 1) — use `--stack` for those
  cases where an analyzer still applies
- Compound commands (`&&`, `||`, `;`, `|`, `&`) — only the first segment is used
- Environment variable prefixes (`ENV=val cmd`) are stripped automatically

### Log File Analysis Mode

Analyze a pre-existing build log (e.g. a saved CI or local build output) **without executing any command**:

```bash
# Analyze a saved CMake build log — cmake is never run
analyzer run --stack cmake "build" --log-file /tmp/zlm_build_warn.log

# Works with any report format, filters, and output options
analyzer run --stack cargo "check" --log-file cargo_check.log --filter-warnings --format json -o report.json
```

- `--stack` plus the command string are **not executed**; the command string is only used to synthesize the command string `<tech-stack> <subcommand>` so command-level TOML filters (e.g. `turbo.toml`) apply identically to the executing pipeline.
- Log mode never reports a failed command: `exit_code` stays unset and `command_failed` stays `false`.
- Files are read as UTF-8 and capped at 64 MiB (larger logs are truncated before analysis).
- Reports are identical to executing-mode reports for the same text.

## Common Options

| Option | Description |
| ------ | ----------- |
| `-h, --help` | Show help message |
| `-V, --version` | Show version |
| `--stack <tech-stack>` | Bypass auto-classification and select the tech stack (must precede the command) |
| `--filter-warnings` | Filter out all warnings, only show errors |
| `--filter-paths <paths>` | Filter errors by file paths (comma-separated) |
| `--ignore-paths <paths>` | Drop issues from these path prefixes (comma-separated) |
| `--verbose` | Show detailed progress information on stderr |
| `-q, --quiet` | Suppress all informational messages (stderr) |
| `-o, --output <file>` | Write report to file instead of stdout |
| `-f, --format <format>` | Report format: `markdown`, `json`, `html`, `raw`, `raw-json` (default: markdown) |
| `--no-short-circuit` | Disable success short-circuit (always show full report) |
| `--max-issues <N>` | Limit analysis to the first N issues |
| `--log-file <path>` | Analyze an existing build log file instead of executing the command (no external process is run) |

## Report Formats

| Format | Description | Extension |
| ------ | ----------- | --------- |
| `markdown` | Human-readable Markdown report | `.md` |
| `json` | Structured JSON report | `.json` |
| `html` | HTML report for CI/browser viewing | `.html` |
| `raw` | Pipe-delimited: `LEVEL\|CODE\|FILE:LINE:COL\|MESSAGE` | `.txt` |
| `raw-json` | JSON lines (one object per line), streaming-friendly | `.jsonl` |

## Configuration Quick Start

Create `.analyzer.toml` in your project root for per-project settings:

```toml
version = "1.0"

[report]
format = "json"
verbosity = "verbose"

[filter]
noise_patterns = ["warning: unused import"]

[commands.lint]
exec = "eslint src/"
description = "Run ESLint on source"

[tech_stacks.pnpm]
test_framework = "vitest"
```

> **For detailed reference** on all options (Cargo workspace/target/feature flags, C++ build options, test analysis, full configuration sections, command aliases, script resolution, and the command discovery engine), see the [Analyzer Reference](references/analyzer-reference.md) document.
