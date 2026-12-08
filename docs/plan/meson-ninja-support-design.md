# Meson / Ninja 支持设计方案

## 1. 背景与目标

`analyzer` 当前通过插件架构支持 8 大生态、20+ 个分析器实例。C/C++ 生态已覆盖
`cmake`、`gcc`、`clang`、`clang-check`、`clang-format`、`clang-tidy`、`iwyu`、`msvc`，
但**尚未覆盖 Meson 构建系统与 Ninja 构建执行器**。全仓库对 `meson` / `ninja`
关键字的检索命中为 0，`TechStack` 枚举、插件注册表、命令分类规则中均无对应条目。

本方案目标：

- 新增 `Meson` 与 `Ninja` 两个技术栈（`TechStack`），并提供对应的 `BuildAnalyzer`。
- 复用现有 C++ 编译器诊断解析器（`CppParser`），把后端编译器（gcc/clang/msvc）产生
  的错误/警告纳入统一报告。
- 解析 Meson 自身（`meson.build:LINE:COL: ERROR|WARNING:`）与 Ninja 自身
  （`ninja: error|fatal|warning:`、`FAILED:` 块）的诊断。
- 令 `analyzer run "<raw cmd>"` 能自动识别 `meson ...` / `ninja ...` 命令。
- 全部解析规则以**真实工具链输出**为基准固化为 e2e fixtures，确保单测/集成测试
  反映真实情况。

## 2. 现状分析（为什么当前不支持）

| 接入点 | 位置 | 现状 |
| --- | --- | --- |
| `TechStack` 枚举 | `src/core/types.rs` | 无 `Meson` / `Ninja` |
| `as_str()` / `FromStr` | `src/core/types.rs` | 无对应映射，传入即报 Unknown tech stack |
| `allows_default_command()` | `src/core/types.rs` | 仅 CMake/gcc/clang 系列 |
| 插件注册 | `src/plugins.rs::create_registry` | 无 meson/ninja analyzer |
| 命令分类规则 | `src/discover/rules.rs`（`CPP_RULES` 与扁平 `RULES`） | 无对应规则 |
| 项目适用性探测 | `src/core/analyzer.rs::check_applicable` | 无 `meson.build` / `build.ninja` 探测 |
| CLI 帮助 | `src/main.rs::show_help` | 无 meson/ninja 行 |

## 3. Meson 与 Ninja 的关系与解析分层

- **Meson** 是“元构建系统”：`meson setup` 生成构建目录（默认后端为 Ninja），
  `meson compile` 实际调用 `ninja -C <builddir>`；编译由后端调用 gcc/clang/msvc 完成。
- **Ninja** 是“构建执行器”：直接读取 `build.ninja` 执行编译/链接命令。

因此诊断输出分为两类：

1. **构建系统自身诊断**（Meson/Ninja 产生）
   - Meson：`meson.build:2:0: ERROR: File src/missing.cpp does not exist.`
     （大写 `ERROR`/`WARNING`，格式 `file:line:col: LEVEL: message`）
   - Ninja：`ninja: error: loading 'build.ninja': No such file or directory`、
     `FAILED: [code=1] demo.p/src_main.cpp.o`、`ninja: build stopped: subcommand failed.`
2. **编译器诊断**（后端 gcc/clang/msvc 产生，标准 `file:line:col: error|warning: msg`）

解析策略：**Meson/Ninja 自身诊断由各自的解析器处理；编译器诊断复用 `CppParser`**
（与 `CMakeParser` 现有做法完全一致，见 `src/plugins/cpp/cmake/parser.rs`）。

> 大小写是天然的判别边界：Meson 自身使用大写 `ERROR`/`WARNING`，编译器使用小写
> `error`/`warning`，二者不会相互误吞。

## 4. 命令映射设计

| TechStack | program | 有子命令 | 无子命令（默认命令） |
| --- | --- | --- | --- |
| `Meson` | `meson` | 原样透传，如 `analyzer meson "compile -C build"` / `"setup builddir"` | `meson compile -C <build-dir> [target]` |
| `Ninja` | `ninja` | 原样透传，如 `analyzer ninja "-C build"` | `ninja -C <build-dir> [target]` |

- `<build-dir>` 复用现有 `--build-dir`（默认 `build`），`[target]` 复用 `--target`。
- 两个技术栈都实现 `allows_default_command() == true`，与 C++ 系列一致，允许纯选项驱动。
- 当 `subcommand` 为空或等于程序名本身（`meson` / `ninja`）时走默认命令，避免
  `analyzer run "ninja"` 之类的边界把程序名误当成参数。

## 5. 解析器设计

### 5.1 MesonParser

- 自身诊断正则（区分大小写）：
  `^\s*(?P<file>.+?):(?P<line>\d+)(?::(?P<col>\d+))?:\s*(?P<sev>ERROR|WARNING):\s*(?P<msg>.*)$`
  - `ERROR` → `IssueLevel::Error`，code `"Meson Error"`
  - `WARNING` → `IssueLevel::Warning`，code `"Meson Warning"`
  - `col` 可选（兼容 `meson.build:1: WARNING: ...`）
- 编译器诊断：`CppParser::detect_compiler_type(output)` 后复用 `CppParser::parse`。
- 忽略 `INFO:`、版本头、`The Meson build system`、`ninja: build stopped` 等噪声行。

### 5.2 NinjaParser

- 自身诊断正则：
  `^\s*ninja:\s*(?P<sev>error|fatal|warning):\s*(?P<msg>.*)$`
  - `error`/`fatal` → `IssueLevel::Error`，code `"Ninja Error"`
  - `warning` → `IssueLevel::Warning`，code `"Ninja Warning"`
  - 位置统一记为 `ninja`（`Location::new("ninja")`），因为 Ninja 自身诊断通常不带源码行号。
- `FAILED:` 行仅作为“目标失败标记”，**不单独产出 issue**（真实诊断紧随其后由编译器
  诊断给出），避免与编译器错误重复计数；若构建失败但无任何可解析诊断，
  `run_analyzer` 的命令失败兜底机制会把原始输出作为一条 error issue 呈现。
- 编译器诊断：同样复用 `CppParser`。
- 忽略 `ninja: Entering directory ...`、`[n/m] ...` 进度行。

### 5.3 复用 CppParser 的可行性

真实输出验证（g++ 12.3.1）：

```
../src/main.cpp:7:34: error: ‘undefined_var’ was not declared in this scope
../src/util.cpp:4:9: warning: unused variable ‘unused’ [-Wunused-variable]
```

均为标准 GCC 风格，`CppParser`（`CompilerType::Gcc`）可直接解析。

## 6. 数据流与集成点（改动清单）

1. `src/core/types.rs`
   - `TechStack` 新增 `Meson`、`Ninja`
   - `as_str()`：`"meson"`、`"ninja"`
   - `FromStr`：`"meson" | "meson-build"`、`"ninja" | "ninja-build"`
   - `allows_default_command()`：加入 `Meson`、`Ninja`
2. `src/plugins/cpp/meson.rs` + `meson/{analyzer,parser}.rs`
3. `src/plugins/cpp/ninja.rs` + `ninja/{analyzer,parser}.rs`
4. `src/plugins/cpp.rs`：`pub mod meson; pub mod ninja;` 并 re-export 分析器
5. `src/plugins.rs::create_registry`：注册 `MesonAnalyzer`、`NinjaAnalyzer`
6. `src/discover/rules.rs`：`CPP_RULES` 与扁平 `RULES` **两处**新增规则
   - meson：`^meson\s+(setup|compile|test|introspect|configure|install|dist)\b`
   - ninja：`^ninja\s+(.*)$`
7. `src/core/analyzer.rs::check_applicable`：
   - `Meson => meson.build` 存在
   - `Ninja => build.ninja` 存在
8. `src/main.rs::show_help`：新增 Tech Stacks 与 Examples 条目

## 7. 测试与真实验证

所有 fixture 均来自**真实工具链运行**（meson 1.12.1 / ninja 1.13.2 / g++ 12.3.1）：

| 场景 | 真实输出文件 | 期望解析 |
| --- | --- | --- |
| `meson compile` 编译错误 | `tests/data/raw_output/meson_build_error.txt` | 1 error（`undefined_var`，`../src/main.cpp:7:34`） |
| `meson compile` 仅警告 | `tests/data/raw_output/meson_build_warning.txt` | 1 warning（`unused variable`） |
| `meson setup` 缺源文件 | `tests/data/raw_output/meson_setup_error_missing.txt` | 1 error（Meson Error，`meson.build:2:0`） |
| `meson setup` 未知函数 | `tests/data/raw_output/meson_setup_error_syntax.txt` | 1 error（Meson Error，`meson.build:2:0`） |
| `ninja -C build` 编译错误 | `tests/data/raw_output/ninja_build_error.txt` | ≥1 error（`undefined_var`） |

- 单元测试：`meson/{parser,analyzer}.rs`、`ninja/{parser,analyzer}.rs` 内部 `#[cfg(test)]`。
- 集成测试：`tests/meson_ninja_integration_tests.rs`
  - 基于上述 fixtures 的纯解析断言；
  - 可选的真实执行测试（环境存在 meson/ninja 时）：使用
    `tests/data/fixtures/meson-project/` 现场 `meson setup` + `meson compile`/`ninja`
    生成输出、剥离 ANSI 后解析并断言，`save_raw_output` 落盘。

## 8. 扩展“其他相关工具”（muon / samu 等）

Meson/Ninja 生态存在若干兼容实现：

- **muon**：Meson 的 C 语言重实现，命令为 `muon`，`meson.build` 语义兼容。
- **samu**：Ninja 的 C 语言重实现，命令为 `samu`，读取 `build.ninja`。

由于它们的输出格式与 Meson/Ninja 基本一致，**无需新增解析器**，只需：

1. 在 `TechStack` 的 `FromStr` 中为对应技术栈追加命令别名（如 `"muon" => Meson`、
   `"samu" => Ninja`，若希望作为独立栈也可新增枚举）；
2. 在 `discover/rules.rs` 追加前缀规则；
3. 在对应 analyzer 的 `supported_commands()` 中声明该名称。

本方案已预留该扩展路径，但**当前实现范围为 Meson 与 Ninja 本体**，muon/samu 作为
后续可选增量。

## 9. 风险与取舍

- **重复计数**：`FAILED:` 行不作为 issue，依赖编译器诊断，避免与 CppParser 重复。
- **颜色码**：真实运行会带 ANSI 颜色（`-fdiagnostics-color=always`）。运行管线在
  `OutputPostProcessor` 的 Stage 1 已 `strip_ansi`；测试中显式剥离后再解析。
- **`meson test` / 测试分析**：Meson 的 `meson test` 走单元测试语义，本方案聚焦
  **构建/诊断解析**（与 CMake 当前定位一致，CMake 也未实现 TestAnalyzer）。
  若 `analyzer meson "test"` 被识别为测试命令，会得到明确的
  “Test analysis not supported” 提示，而非崩溃。
- **Windows 路径**：Meson 自身 `file:line:col:` 正则未专门处理盘符冒号，当前以
  Linux CI 为准，Windows 后续可增强。

## 10. 验证命令

```bash
cargo build
cargo test --test meson_ninja_integration_tests
cargo test
```
