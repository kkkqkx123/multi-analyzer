# Plugins Module

Technology-stack-specific analyzer implementations. Eight ecosystems are
supported through 24 registered analyzer instances (see `plugins.rs`).

## Available Plugins

| Plugin | Directory | Analyzers / Status |
| ------ | --------- | ------------------ |
| Rust / Cargo | `cargo/` | `CargoAnalyzer` + `nextest()` — `check`, `clippy`, `build`, `fmt`, `test`, `nextest` |
| Node.js | `npm/` | `npm`, `pnpm`, `yarn` — any `run <script>` (tool resolved from `package.json` scripts: vite/tsup/tsc/eslint/prettier/vitest/jest/playwright/next/biome/oxlint/webpack/rollup/esbuild/prisma/turbo), `audit`, `test`; direct tool calls normalized to the exec form; parser selected by the resolved tool, also detects ESLint/tsc/Prettier/npm audit/Jest·Vitest·Mocha/Playwright/next build/bundler errors |
| Python | `python/` | `mypy`, `pytest`, `ruff`, `black`, `ty` |
| Go | `go/` | `go` (`build/test/vet/fmt`), `golangci-lint` |
| Java | `java/` | `maven`, `gradle` |
| .NET | `dotnet/` | `dotnet build/test/format` |
| Ruby | `ruby/` | `rubocop`, `rspec` (parser also handles `rake`, Minitest) |
| C/C++ | `cpp/` | `cmake`, `gcc`, `clang`, `clang-check`, `clang-format`, `clang-tidy`, `iwyu`, `msvc`, `meson`, `ninja` |

## Adding a New Plugin

1. Create `src/plugins/<name>/` directory
2. Implement `BuildAnalyzer` in `analyzer.rs`
3. Implement `OutputParser` in `parser.rs`
4. Create `<name>.rs` exporting your types
5. Register the analyzer in `src/plugins.rs`
6. Add classification rules in `src/discover/rules.rs` so `run`/`rewrite` can
   recognize the tool's raw shell commands

## Conventions

- Each plugin has its own `OutputParser` implementation
- Use `BaseParser` for standard `file:line:col:` format parsing
- Keep parsers stateless (no mutable shared state)
- Code, comments, logs and error strings must be in English
