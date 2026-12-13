# Analyzer - 多语言构建工具错误分析器

一款支持多种技术栈的多语言构建工具错误分析器，采用插件化架构，覆盖 10 大生态、30 个已注册分析器：Rust/Cargo、Node.js、Python、Java、Kotlin、Scala、Go、.NET、Ruby 和 C/C++。

## 功能特性

- **多语言支持**：分析来自各种构建工具的错误
  - Rust/Cargo: `check`、`clippy`、`build`、`fmt`、`test`、`nextest run/list/archive`
  - Python: `mypy`（含 `--strict`）、`pytest`、`ruff check/format`、`black`、`ty`
- Node.js: `npm`/`pnpm`/`yarn` 脚本按原样执行，并从 `package.json` 解析脚本实际调用的工具（`vite`、`tsup`、`tsc`、`eslint`、`prettier`、`vitest`、`jest`、`playwright`、`next`、`biome`、`oxlint`、`webpack`、`rollup`、`esbuild`、`prisma`、`turbo`），据此选择解析器；支持直接调用这些工具及 `mocha`/`node --test`（含 `npx` 前缀），自动规范化为对应包管理器的 exec 形式；npm 内建命令保持内建语义，monorepo 过滤参数（`pnpm --filter`、`yarn workspace`）完整保留；解析器还能识别 ESLint（stylish/compact/JSON）、tsc、Prettier、npm audit、Jest/Vitest/Mocha/Playwright、node:test TAP、Next.js 以及打包器/esbuild 输出
  - Java: Maven `compile/test/verify/package`、Gradle `compileJava/test/check`
  - Go: `go build/test/vet/fmt`、`gofmt`、`golangci-lint run`
  - .NET: `dotnet build/test/format`
  - Ruby: `rubocop`、`rspec`、`rake`、`rails`（解析器还支持 Minitest）
  - C/C++: `cmake`、`ctest`、`gcc`/`g++`、`clang`/`clang++`、`clang-check`、`clang-format`、`clang-tidy`、`include-what-you-use`、`msvc`/`cl`、`meson`（含 `meson test`）、`ninja`
- **插件化架构**：可轻松扩展支持新工具
- **单一分析入口**：`analyzer run` 直接运行原始 shell 命令，自动识别技术栈，无需任何技术栈参数
- **多种报告格式**：Markdown、JSON、HTML、Raw (管道分隔)、Raw JSON (JSON Lines)
- **灵活过滤**：按警告或特定文件路径进行过滤
- **已有日志分析**：直接分析已保存的构建日志文件（如 CI 或本地构建的完整输出），无需重新执行命令
- **配置支持**：通过 `.analyzer.toml` 自定义配置

## 安装

### 从源码构建

```bash
cargo build --release
```

编译后的二进制文件位于 `target/release/analyzer`。

### 预构建版本

为 Windows 用户提供预编译的发行版包。

## 使用方法

### 基本用法

`run` 是唯一分析入口。原始 shell 命令由发现引擎自动分类，无需任何技术栈参数：

```bash
analyzer run "<shell command>" [analyzer-options]
```

常用示例：

```bash
# 分析 Rust 项目
analyzer run "cargo check"
analyzer run "cargo clippy"
analyzer run "cargo test"

# 分析 Python 项目
analyzer run "mypy --strict ."
analyzer run "pytest -v"
analyzer run "ruff check ."

# 分析 Node.js 项目
analyzer run "npm run lint"
analyzer run "npm run type-check"
analyzer run "npm audit"
analyzer run "pnpm --filter web run lint"
analyzer run "tsc --noEmit"
analyzer run "eslint ."
analyzer run "prettier --check ."
analyzer run "jest --ci"
analyzer run "vitest run"
analyzer run "node --test"

# 分析 Java 项目
analyzer run "mvn compile"
analyzer run "gradle test"

# 分析 Go 项目
analyzer run "go vet ./..."

# 分析 C++ 项目
analyzer run "cmake --build build"
analyzer run "ctest --output-on-failure"
analyzer run "gcc -fsyntax-only main.cpp"
analyzer run "meson setup build"
analyzer run "meson test"

# 分析已有的构建日志文件（不重新执行命令）
analyzer run "cmake --build build" --log-file /tmp/zlm_build_warn.log

# 与 analyzer 选项同名的工具参数放在 -- 之后
analyzer run "cargo check" -- --release
```

### `analyzer run` — 唯一分析入口

无需手动指定技术栈，`run` 子命令会自动识别 shell 命令并调度到正确的分析器：

```bash
# 直接传递 shell 命令
analyzer run "cargo check --all-targets"
analyzer run "npm run lint"
analyzer run "pytest -v tests/"
analyzer run "go vet ./..."
analyzer run "mvn test -pl core"

# 支持环境变量前缀
analyzer run "RUST_BACKTRACE=1 cargo test"
```

退出码：
- 0 — 成功识别并执行
- 1 — 无匹配规则或执行失败
- 2 — 用法错误（未知子命令、缺参数、未知选项）

### 选项

- `--filter-warnings`：过滤所有警告，仅显示错误
- `--filter-paths <paths>`：只保留路径匹配这些前缀的问题（逗号分隔）
- `--ignore-paths <paths>`：丢弃路径匹配这些前缀的问题（逗号分隔，优先于 `--filter-paths`）
- `-o, --output <file>`：指定输出文件；不指定时默认输出到 stdout
- `-f, --format <format>`：指定报告格式：`markdown`、`json`、`html`、`raw`、`raw-json`
- `--stdout`：显式输出到 stdout（默认行为，保留以兼容旧脚本）
- `--verbose`：输出完整问题列表；`-q, --quiet`：仅输出摘要
- `--max-issues <N>`：只保留前 N 个问题
- `--log-file <path>`：分析已存在的构建日志文件（如 `/tmp/zlm_build_warn.log`），不执行任何命令；需配合命令字符串使用，command 用于匹配命令级过滤规则（如 turbo.toml）
- `--`：其后的参数原样传给底层构建工具，不再被 analyzer 解析（例如 `analyzer run "cargo check" -- --release`）

`-V, --version` 输出版本号；`-v` 不再表示版本，会作为工具参数处理（例如 `analyzer run "pytest -v"`）。

### 破坏性变更

- `<tech-stack> <command>` 直连调用方式已移除，统一使用 `analyzer run`；
- `analyzer rewrite` 子命令已移除；
- `[alias]` 仅在 `run` 自动分类路径中生效（命令字符串首 token 展开）。

### 环境变量

除配置文件外，可用以下 `ANALYZER_*` 环境变量覆盖配置（优先级高于配置文件、低于 CLI）：

| 变量 | 作用 |
| ---- | ---- |
| `ANALYZER_FORMAT` / `ANALYZER_VERBOSITY` / `ANALYZER_VERBOSE` | 报告格式与详细级别 |
| `ANALYZER_STRIP_ANSI` / `ANALYZER_MAX_LINES` / `ANALYZER_MAX_LINE_LENGTH` | 输出过滤 |
| `ANALYZER_FILTER_PATHS` | 逗号分隔的路径过滤列表 |
| `ANALYZER_SUCCESS_SHORT_CIRCUIT` | 是否启用成功短路输出 |
| `ANALYZER_TEE` / `ANALYZER_TEE_DIR` / `ANALYZER_TEE_MODE` | Tee 输出保存 |
| `ANALYZER_MAX_FILES` / `ANALYZER_MAX_FILE_SIZE` | Tee 文件数量与大小上限 |

### 报告格式

| 格式       | 说明                                       | 文件扩展名 |
| ---------- | ------------------------------------------ | ---------- |
| `markdown` | 人类可读的统计和分类报告（默认）            | `.md`      |
| `json`     | 机器可读格式，适合 CI/CD 集成               | `.json`    |
| `html`     | 用于网页查看的样式化 HTML 报告               | `.html`    |
| `raw`      | 管道分隔纯文本，适合脚本处理                 | `.txt`     |
| `raw-json` | JSON Lines 格式，每行一个 JSON 对象          | `.jsonl`   |

Raw 格式输出示例：
```
error|E0308|src/main.rs:42:10|mismatched types
warning|unused|src/lib.rs:15:5|unused variable: x
```

Raw JSON 格式输出示例：
```json
{"level":"error","code":"E0308","file":"src/main.rs","line":42,"column":10,"message":"mismatched types"}
{"level":"warning","code":"unused","file":"src/lib.rs","line":15,"column":5,"message":"unused variable: x"}
```

## 配置

在项目根目录创建 `.analyzer.toml` 来自定义行为：

```toml
version = "1.0"

[report]
format = "markdown"
verbosity = "normal"
success_short_circuit = true

# 命令别名：analyzer run "cc" 等价于 analyzer run "cargo check"
[alias]
cc = "cargo check"

[commands.type-check]
exec = "npm run typecheck"
description = "运行 TypeScript 类型检查器"
tech_stacks = ["npm", "pnpm", "yarn"]

[filter]
path_keep_segments = 2          # 大于 0 时，将绝对路径缩短为末 N 段
shorten_urls = true             # 将长 URL 缩短为 scheme://host/.../末段
filter_paths = ["src"]          # 只保留这些路径前缀的问题
ignore_paths = ["target", "vendor"]  # 丢弃这些路径前缀的问题

[tech_stacks.npm]
test_framework = "jest"
```

配置按 **全局 → 二进制目录 → 项目 → 环境变量 → CLI** 的优先级逐层覆盖。
二进制目录配置层为 `<可执行文件目录>/analyzer.toml`，便于随二进制分发组织级默认配置。
加载时会进行语义校验（正则合法性、命令引用等），问题以告警形式输出到 stderr。

命令别名的解析顺序为：

1. 内置技术栈别名（`rust`、`mvn`、`g++`、`cl` 等，供分类规则匹配使用）；
2. `[alias]`：在 `run` 自动分类路径中，对命令字符串的首 token 做整串替换，递归上限 8 层；
3. `[commands]`：首 token 匹配 `key`，用 `exec` 替换并保留其余参数，`tech_stacks` 同时接受解析后的栈名与原始栈名。

`--` 之后的参数不参与任何别名解析。

## 报告输出

该工具支持多种格式的综合报告：

- **Markdown**：人类可读的统计和分类报告
- **JSON**：机器可读格式，适合 CI/CD 集成
- **HTML**：用于网页查看的样式化 HTML 报告
- **Raw**：管道分隔的纯文本，适合脚本处理和管道操作
- **Raw JSON (JSON Lines)**：每行一个 JSON 对象，便于逐行解析

报告包含：

- 摘要统计
- 错误和警告类型分解
- 问题文件排名
- 详细分类和示例
- 每个错误的行号和描述

## 架构设计

```
CLI 入口 → 核心模块 → 插件模块
```

### 核心模块 (core/)

| 组件               | 描述                                            |
| ------------------ | ----------------------------------------------- |
| `types.rs`         | 通用数据类型（Issue、Location、AnalysisResult） |
| `parser.rs`        | 输出解析接口                                    |
| `analyzer.rs`      | 统一分析器接口                                  |
| `reporter/*`       | 报告生成（Markdown/JSON/HTML/Raw）              |
| `command.rs`       | 命令构建和执行                                  |
| `base_analyzer.rs` | 通用分析器实现                                  |
| `discover/*`       | 命令发现与重写引擎（rules/lexer/registry）      |

### 插件模块 (plugins/)

| 生态 | 分析器 | 支持的工具/命令 |
| ---- | ------ | --------------- |
| Rust | Cargo、Cargo(nextest) | `check`、`clippy`、`build`、`fmt`、`test`、`nextest` |
| Node.js | npm、pnpm、yarn | `lint`、`typecheck`/`type-check`、`audit`、`test`（+ 直调 tsc/eslint/prettier，含 npx 前缀；+ ESLint/tsc/Prettier/Jest/Vitest/next build 解析） |
| Python | mypy、pytest、ruff、black、ty | `mypy`、`pytest`、`ruff`、`black`、`ty` |
| Java | Maven、Gradle | `compile/test/verify/package`、`compileJava/test/check` |
| Go | go、golangci-lint | `build/test/vet/fmt`、`golangci-lint run` |
| .NET | dotnet | `build`、`test`、`format` |
| Ruby | RuboCop、RSpec | `rubocop`、`rspec`、`rake`、`rails` |
| C/C++ | CMake、CTest、GCC、Clang、ClangCheck、ClangFormat、ClangTidy、Iwyu、MSVC、Meson、Ninja | 各类编译/静态检查/格式化/测试工具（`ctest`、`meson test` 支持测试分析） |

## 使用场景

- **代码质量评估**：识别代码库中的重复错误模式
- **重构规划**：重点关注错误/警告最多的文件
- **CI/CD 集成**：构建管道中的自动错误报告
- **团队培训**：与团队成员分享常见错误模式

## 许可证

该项目采用 MIT 许可证。
