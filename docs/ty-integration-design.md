# multi-analyzer 集成 ty 类型检查设计方案

## 1. 背景与目标

`ty` 是 Astral（Ruff / uv 团队）开发的新一代 Python 类型检查器，使用 Rust 实现，速度比 mypy / Pyright 快 10–80 倍。当前项目通过插件式架构支持多种构建工具（Cargo、NPM、Mypy、Ruff、Black 等），但 Python 类型检查只覆盖了 mypy，尚未支持 ty。

本方案的目标：

1. 新增 `ty` 技术栈插件，完整复用现有 `BuildAnalyzer` + `OutputParser` 架构。
2. 支持三种使用路径：直接模式（`analyzer ty ...`）、发现模式（`analyzer run "ty check"` / `analyzer rewrite`）、日志分析模式（`--log-file`）。
3. 正确解析 ty 的诊断输出（含规则码、严重级别、文件/行/列），并映射到统一的 `Issue` 模型。
4. 保持项目规范：代码、注释、日志、字符串使用英文；本文档使用中文（代码块除外）。

## 2. 现有架构分析

项目核心链路：`CLI Entry → Core Module → Plugin Module`，相关组件如下。

| 组件 | 位置 | 职责 |
| --- | --- | --- |
| `TechStack` | `src/core/types.rs` | 技术栈枚举，`as_str()` / `FromStr` 提供名称与别名解析 |
| `BuildAnalyzer` | `src/core/analyzer.rs` | 插件 trait：`tech_stack()` / `supported_commands()` / `analyze()` / `parser()` |
| `OutputParser` | `src/core/parser.rs` | 输出解析 trait，`ParseResult` 三级降级（Full / Degraded / Passthrough） |
| `run_analyzer()` | `src/core/stream.rs` | 统一执行入口：命令执行 → 行过滤 → 解析 → 统计；非零退出仍保留诊断 |
| `PluginRegistry` | `src/core/analyzer.rs` | 按 `TechStack` 注册与检索插件 |
| 发现规则 | `src/discover/rules.rs` | 正则规则将原始 shell 命令映射到 `TechStack` + 子命令 |
| CLI | `src/main.rs` | 参数解析、帮助文本、报告输出 |
| 插件族 | `src/plugins/python/` | mypy / ruff / black / pytest 的参考实现 |

新增插件的既有约定（来自 `AGENTS.md` 与代码）：

1. 在 `plugins/` 下创建目录；
2. 实现 `BuildAnalyzer` 与 `OutputParser`；
3. 在 `plugins.rs` 注册。

具体到 Python 插件族，还需在 `src/plugins/python.rs` 中 `pub mod` + `pub use` 导出。

## 3. ty 输出格式实测

在本环境安装 `ty 1.2.0` 后，对含类型错误的样例实测，得到以下输出形态。

### 3.1 concise 格式（推荐作为默认）

命令：`ty check --output-format concise --color never .`

```text
main.py:4:15: error[invalid-assignment] Object of type `int` is not assignable to `str`
main.py:5:11: error[unresolved-reference] Name `undefined_name` used when not defined
main.py:10:7: error[invalid-argument-type] Argument to function `greet` is incorrect: Expected `str`, found `Literal[42]`
utils.py:3:21: error[invalid-assignment] Object of type `list[int]` is not assignable to `list[str]`
Found 4 diagnostics
```

结构：`file:line:column: level[rule-code] message`。

- `level` 支持 `error`、`warning`（通过 `--warn <rule>` 调节）、`info`；
- `rule-code` 为 snake-case 规则名，如 `invalid-assignment`；
- 末尾汇总行 `Found N diagnostics` 需跳过；
- 无问题时输出 `All checks passed!`；
- 发现问题时退出码为 1（由 `run_analyzer` 记录为 `command_failed`，不影响解析）。

### 3.2 full 格式（兼容）

命令：`ty check --color never .`

```text
error[invalid-assignment]: Object of type `int` is not assignable to `str`
 --> main.py:4:15
  |
4 | result: str = add(1, 2)
  |         ---   ^^^^^^^^^ Incompatible value of type `int`
  |         |
  |         Declared type

info: Function defined here
 --> main.py:7:5
```

结构：首行 `level[rule]: message`，下一行 `--> file:line:column` 给出位置，`info:` 为辅助诊断。为了让用户显式传入 `--output-format full` 时仍能工作，解析器同时兼容此格式。

## 4. 设计方案

### 4.1 新增文件

| 文件 | 说明 |
| --- | --- |
| `src/plugins/python/ty.rs` | 插件模块入口，导出 `TyAnalyzer` |
| `src/plugins/python/ty/analyzer.rs` | 实现 `BuildAnalyzer` |
| `src/plugins/python/ty/parser.rs` | 实现 `OutputParser`，含单元测试 |
| `test-projects/ty-python/` | e2e 验证用的 Python 样例项目 |

### 4.2 修改文件

| 文件 | 修改内容 |
| --- | --- |
| `src/core/types.rs` | `TechStack` 增加 `Ty` 变体、`as_str()` 返回 `"ty"`、`FromStr` 增加 `"ty"` / `"python-type-check"` 别名，补充单元测试 |
| `src/plugins/python.rs` | `pub mod ty;` + `pub use ty::TyAnalyzer;` |
| `src/plugins.rs` | 注册 `TyAnalyzer` |
| `src/discover/rules.rs` | 在 `PYTHON_RULES` 与 master `RULES` 表增加 `^ty\b` 规则 |
| `src/main.rs` | 帮助文本增加 ty 条目与示例 |

### 4.3 命令构造策略

与 mypy/ruff 插件一致，命令由 `options.subcommand` 决定：

- 默认：`ty check --output-format concise --color never .`
- 用户提供子命令时（如 `check --warn invalid-assignment .`）：`ty <subcommand>`，并在未显式指定 `--output-format` 时追加 `--output-format concise`，保证解析稳定。

`--color never` 避免 ANSI 干扰；即便用户使用 full 格式，解析器也能处理。

### 4.4 解析器设计

`TyParser` 同时支持 concise（主）与 full（兼容）两种格式：

1. **concise 行**：`file:line:col: error[rule] message`
   - 通过从右向左切分定位 `file:line:col`（兼容 Windows 盘符路径）；
   - `level` 映射：`error → Error`、`warning → Warning`、`info/note → Info`；
   - 规则码 `"invalid-assignment"` 以裸值存入 `Issue.code`（reporter 负责再加方括号，避免 `[[...]]`）；
   - 消息中 `: Expected ...` 的补充说明保留在 `message` 中。
2. **full 块**：`level[rule]: message` 搭配下一行 `--> file:line:col`；`info:` 辅助行解析为 `Info` 级别。
3. **跳过行**：`Found N diagnostics`、`All checks passed!`、空行、纯代码/波浪线装饰行。
4. **降级策略**：若存在无法识别的非空行但已解析出部分诊断，返回 `ParseResult::Degraded(issues, warnings)`；全部无法识别时返回 `Passthrough`。

### 4.5 严重级别与统计

- 规则码进入 `issues_by_code` / `issues_by_type`，可在报告中按规则聚合；
- warning 级别通过 ty 的 `--warn` / `--error` 选项由用户控制，插件不擅自改写；
- `--filter-warnings`、`--filter-paths`、`--max-issues` 由统一流水线（`filter_by_options`）处理，插件无需重复实现。

## 5. 测试方案

1. **单元测试**：覆盖 concise / full 解析、error / warning / info 映射、规则码提取、汇总行跳过、格式降级。
2. **TechStack 测试**：`"ty"` / `"python-type-check"` 别名与大小写不敏感解析。
3. **发现规则测试**：`analyzer rewrite "ty check ."` 能归类为 ty。
4. **e2e 测试**：在 `test-projects/ty-python` 上运行 `analyzer ty "check --color never ."`，验证报告中的诊断数量、规则码、文件位置；并验证与 `analyzer run "ty check ."`、`--log-file` 的一致性。

## 6. 风险与约束

- ty 目前处于 Beta，输出格式可能变化；解析器同时兼容 concise 与 full，并检查汇总行变体以降低脆弱性。
- `ty` 默认命令使用 `--output-format concise`，若未来 ty 改变该选项名称，需要同步更新 analyzer 默认值。
- 遵守 `AGENTS.md`：所有新增 Rust 代码的注释、字符串、日志均为英文。
