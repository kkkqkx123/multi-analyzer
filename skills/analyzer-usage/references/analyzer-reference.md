# Analyzer Reference

Detailed reference for advanced options and configuration features.
For quick start and common usage, see the main [SKILL.md](../SKILL.md).

## Global Options (Full Reference)

| Option | Description |
| ------ | ----------- |
| `-h, --help` | Show help message |
| `-V, --version` | Show version |
| `--stack <tech-stack>` | Bypass auto-classification and select the tech stack (must precede the command string) |
| `--filter-warnings` | Filter out all warnings, only show errors |
| `--filter-paths <paths>` | Filter errors by file paths (comma-separated) |
| `--ignore-paths <paths>` | Drop issues from these path prefixes (comma-separated) |
| `--verbose` | Show detailed progress information on stderr |
| `-q, --quiet` | Suppress all informational messages (stderr) |
| `-o, --output <file>` | Write report to file instead of stdout |
| `-f, --format <format>` | Report format: `markdown`, `json`, `html`, `raw`, `raw-json` |
| `--no-short-circuit` | Disable success short-circuit (always show full report) |
| `--max-issues <N>` | Limit analysis to the first N issues (default: unlimited) |
| `--log-file <path>` | Analyze an existing build log file instead of executing the command (see [Log File Analysis](#log-file-analysis)) |
| `--stdout` | **No-op** (stdout is the default; kept for backward compatibility) |

## Report Formats (Detail)

| Format | Description | Extension | Use Case |
| ------ | ----------- | --------- | -------- |
| `markdown` | Human-readable Markdown report with issue grouping, severity levels, and statistics | `.md` | General reading, documentation |
| `json` | Structured JSON report with metadata, summary, and issue details | `.json` | Machine consumption, CI pipelines |
| `html` | HTML report with styled output, suitable for CI/browser viewing | `.html` | Browser preview, CI artifacts |
| `raw` | Pipe-delimited: `LEVEL\|CODE\|FILE:LINE:COL\|MESSAGE` | `.txt` | Grep/awk pipelines, terminal display |
| `raw-json` | JSON lines (one JSON object per line), streaming-friendly | `.jsonl` | Stream processing, log aggregation |

## Run Exit Codes

| Code | Meaning |
| ---- | ------- |
| 0 | Success (classified or resolved, and executed successfully) |
| 1 | No matching rule / execution failed |
| 2 | Usage error (unknown subcommand, missing argument, unknown option) |

## Log File Analysis

Analyze a pre-existing build log file (saved CI output, terminal capture, or logs from a machine without the build tools installed) **without executing any command**.

```bash
# Analyze a saved CMake build log — cmake is never run
analyzer run --stack cmake "build" --log-file /tmp/zlm_build_warn.log

# Combined with report formats, filters, and output options
analyzer run --stack clang "-fsyntax-only main.cpp" --log-file clang.log --filter-warnings --format json -o clang_report.json
```

### Behavior

- **No command is executed.** The `<subcommand>` argument is used only to synthesize the command string `<tech-stack> <subcommand>` so command-level TOML filters (e.g. `turbo.toml`) resolve identically to the executing pipeline (which uses `CommandBuilder::command_string()`).
- The file is read as UTF-8 (invalid bytes are replaced lossily) and capped at **64 MiB**; larger logs are truncated before analysis.
- Log mode never marks the analysis as failed: `AnalysisResult.exit_code` remains `None` and `command_failed` stays `false`.
- Post-processing is identical to executing mode — ANSI stripping, TUI frame removal, noise/keep filters, truncation, then parsing and option filtering — so reports for the same text are identical.
- A missing or unreadable log file fails with an I/O error (the analyzer exits with code 1).

## Cargo Crate-Specific Options

### Workspace Options

| Option | Description |
| ------ | ----------- |
| `--workspace` | Analyze all workspace members |
| `-p, --package <SPEC>` | Analyze specific package (can be used multiple times) |
| `--exclude <SPEC>` | Exclude specific package from analysis |

### Target Options

| Option | Description |
| ------ | ----------- |
| `--lib` | Analyze only the library target |
| `--bin <NAME>` | Analyze specific binary target |
| `--bins` | Analyze all binary targets |
| `--test <NAME>` | Analyze specific test target |
| `--tests` | Analyze all test targets |
| `--example <NAME>` | Analyze specific example target |
| `--examples` | Analyze all example targets |
| `--bench <NAME>` | Analyze specific benchmark target |
| `--benches` | Analyze all benchmark targets |
| `--all-targets` | Analyze all targets |

### Feature Options

| Option | Description |
| ------ | ----------- |
| `--features <FEATURES>` | Space-separated list of features to enable |
| `--all-features` | Enable all available features |
| `--no-default-features` | Do not enable the default feature |

### Cargo Examples (Advanced)

```bash
# Workspace analysis
analyzer run --stack cargo "check --workspace"
analyzer run --stack cargo "check --package my-crate"

# Target-specific analysis
analyzer run --stack cargo "check --lib"
analyzer run --stack cargo "check --bin my-app"
analyzer run --stack cargo "check --tests --all-features"
analyzer run --stack cargo "clippy --workspace --all-targets"
analyzer run --stack cargo "check --package foo --features feat1 feat2"

# With output options
analyzer run --stack cargo "test" --filter-warnings
analyzer run --stack cargo "check" --format json -o report.json
```

## C++ Build Options

The C++ tech stacks (`cmake`, `gcc`, `clang`, `msvc`, `clang-format`) accept an empty command: when no command string is given, the command is assembled from the options below. When a command string is present it is passed through verbatim (e.g. `analyzer run --stack cmake "--build build"`).

| Option | Description |
| ------ | ----------- |
| `--source-dir <DIR>` | Source directory. CMake: configure source dir (`-S`, switches to configure mode). GCC/Clang: working directory the compiler runs in (paths are resolved relative to it) |
| `--build-dir <DIR>` | CMake build directory (`--build <DIR>` in build mode, `-B <DIR>` in configure mode). Default: `build` |
| `--cmake-generator <GEN>` | CMake generator (e.g. `Ninja`, `Unix Makefiles`); implies configure mode |
| `--target <NAME>` | CMake build target (`--target <NAME>` in build mode) |
| `--target-files <FILES>` | Comma-separated target source files (GCC/Clang/MSVC) |
| `-I, --include-path <DIR>` | Add include search path, repeatable (GCC/Clang/MSVC) |
| `-D, --define <MACRO>` | Add preprocessor define, repeatable (GCC/Clang/MSVC) |
| `--cpp-std <STANDARD>` | C++ standard, e.g. `c++17`, `c++20` (GCC/Clang/MSVC) |

### CMake option-driven examples

```bash
# Build mode (default): cmake --build build
analyzer run --stack cmake
analyzer run --stack cmake --build-dir out
analyzer run --stack cmake --build-dir out --target myapp

# Configure mode (triggered by --source-dir or --cmake-generator):
# cmake -S . -B build -G "Unix Makefiles"
analyzer run --stack cmake --source-dir . --build-dir build
analyzer run --stack cmake --source-dir . --cmake-generator Ninja
```

### GCC/Clang option-driven examples

```bash
# g++ -Wall -Wextra -Wpedantic -fsyntax-only src/main.cpp
analyzer run --stack gcc --target-files src/main.cpp
analyzer run --stack gcc --target-files src/main.cpp --cpp-std c++17 -I include -DDEBUG
analyzer run --stack clang --source-dir src --target-files main.cpp
```

Note: for GCC/Clang/MSVC, `-I`, `-D`, `--cpp-std` and `--target-files` are always appended to the command, even when a subcommand is given.

## Test Analysis

The analyzer detects test subcommands (commands containing "test") and automatically runs test-specific analysis. When a test command is detected:

1. The test framework is resolved from the configuration (if declared)
2. Test output is parsed for pass/fail/ignore status
3. A combined report is generated showing compile issues + test results

```bash
# Run test analysis with framework detection
analyzer run --stack cargo "test" --verbose

# Run with custom output format
analyzer run "pytest -v" --format json -o test_report.json

# Test analysis with config-defined framework
# (.analyzer.toml: [tech_stacks.pnpm] test_framework = "vitest")
analyzer run --stack pnpm "test" --verbose
```

## Configuration (Full Reference)

### Configuration File Locations

- **Global**: `~/.config/analyzer/config.toml`
- **Project**: `.analyzer.toml` in the project root (overrides global)

### Global Configuration (Default Values)

```toml
version = "1.0"

[report]
format = "markdown"
verbosity = "normal"
success_short_circuit = true

[filter]
strip_ansi = true
strip_tui_frames = true
max_lines = 0
max_line_length = 0
noise_patterns = []
keep_patterns = []

[tee]
enabled = true
mode = "failures"
max_files = 20
max_file_size = 1048576
```

### Project Configuration Example

```toml
version = "1.0"

[report]
format = "json"
verbosity = "verbose"
success_short_circuit = false

[filter]
strip_ansi = false
noise_patterns = ["warning: unused import"]

[commands.typecheck]
exec = "npm run typecheck"
description = "Run TypeScript type checker"
tech_stacks = ["npm", "pnpm", "yarn"]
enabled = true

[tech_stacks.npm]
test_framework = "jest"

[tech_stacks.pnpm]
test_framework = "vitest"

[tech_stacks.npm.scripts]
test = "jest"
lint = "eslint"
```

### Configuration Sections

| Section | Description |
| ------- | ----------- |
| `[report]` | Report format, verbosity, and short-circuit behavior |
| `[filter]` | Output filtering: ANSI stripping, TUI frame stripping, line limits, noise/keep patterns |
| `[commands.<name>]` | Command aliases: exec command, description, restricted tech stacks, enabled flag |
| `[tech_stacks.<name>]` | Tech stack settings: test framework, script-to-framework mapping |
| `[tee]` | Tee output settings: enable/disable, mode (failures/always/never), file limits |

### Command Aliases

Define custom command aliases in `.analyzer.toml`:

```toml
[commands.lint]
exec = "eslint src/"
description = "Run ESLint on source"
tech_stacks = ["npm", "pnpm", "yarn"]
enabled = true

[commands.ci]
exec = "cargo check --workspace --all-targets"
description = "CI check"
tech_stacks = ["cargo"]
```

Then use them directly:

```bash
analyzer run --stack npm "lint"
analyzer run "cargo ci"
```

### Script Resolution

Map npm/pnpm/yarn script names to actual test frameworks:

```toml
[tech_stacks.pnpm]
test_framework = "vitest"

[tech_stacks.pnpm.scripts]
test = "vitest run"
lint = "eslint src/"
```

## Command Discovery Engine

The analyzer includes a built-in discovery engine that maps raw shell commands to tech stacks. This powers the `run` subcommand.

```bash
# Auto-detect and analyze
analyzer run "cargo check --all-targets"
analyzer run "npm run lint"
```

The discovery engine supports:
- Compound command splitting (`&&`, `||`, `;`, `|`, `&`) — only the first segment is analyzed
- Configuration-based command aliases
- Pattern matching against a built-in rules table for all supported tech stacks

### Discovery Constraints

- The input must be a **build tool command** from a supported tech stack (e.g. `cargo check`, `npm run lint`, `mvn test`).
- **Shell builtins** (`cd`, `ls`, `echo`, `cat`, `cp`, `mv`, `rm`, `mkdir`, etc.) are NOT supported and will result in exit code 1.
- **General shell commands** (`git`, `curl`, `wget`, `python`, `node`, etc.) that are not in the supported tech stacks will fail.
- **Compound commands** are handled: only the first segment before `&&`, `||`, `;`, `|`, or `&` is rewritten. A note is printed for any remaining segments.
- **Environment variable prefixes** (`ENV=val cmd`) are stripped automatically.
