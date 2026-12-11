# CLI 命令划分与参数设计整改方案

> 基准：`main` 分支（`e55cd5d`）
> 目标：修复命令划分与参数设计分析中确认的正确性、一致性与可维护性问题
> 原则：不引入新运行时依赖；保持 `<tech-stack> <command>` 现有调用方式兼容；所有改动可编译、可单测

## 1. 背景

现有 CLI 的命令划分是合理的（直接模式 + `run`/`rewrite`/`config`/`stats`），但存在以下已确认的问题：

| 编号 | 问题 | 影响 |
| ---- | ---- | ---- |
| P0-1 | analyzer 选项与构建工具选项共享扁平 argv，白名单外参数被静默丢弃 | 参数未生效但分析“成功”，误导 CI |
| P0-2 | `stats` 依赖进程内单例，跨进程永远为空 | 顶层子命令实际不可用 |
| P1-3 | 手写解析不支持 `--flag=value`、`-DNAME`、`--` | 常见命令行写法失效或行为错位 |
| P1-4 | `-v` 同时表示版本、子命令、被丢弃参数 | 语义歧义 |
| P1-5 | `-f` 被定义为输出文件别名，与 `--format` 冲突 | 误把报告写入名为 `json` 的文件 |
| P1-6 | `[commands]` 以整条 command 字符串为 key，`tech_stacks` 用原始串匹配 | 别名经常不生效 |
| P1-7 | `rewrite` 丢失命令后的 analyzer 选项 | 预览与实际不一致 |
| P1-8 | 测试判定 `starts_with("test")` 且未校验测试能力 | Kotlin/Scala `gradle test` 直接报错退出 |
| P1-9 | README / 架构文档 / help 与实现漂移 | 用户按文档操作会失败 |
| P2-10 | 发现规则每次调用重新编译 81 条 regex | 启动与分类性能浪费 |
| P2-11 | `cargo nextest` 规则映射到 `Cargo` 栈 | `run` 与直接模式记录/构建不一致 |
| P2-12 | `filter.ignore_paths` 只有定义、从未生效 | 无效配置项 |
| P2-13 | 退出码契约不统一，help 未列 2 | 脚本难以依赖 |
| P2-14 | `--version` 硬编码版本号 | 升级后漂移 |

## 2. 范围与非目标

### 本次实施

- 批次 A（P0 正确性）：参数透传模型、`--` 分隔、`--flag=value`、`-DNAME`/`-Ipath`、`-v`/`-V`、退出码、`stats` 持久化、测试能力对齐。
- 批次 B（P1 一致性）：`[commands]` 解析、`rewrite` 保真、`-f` 语义、帮助文本、README/架构文档、版本号、按栈参数告警。
- 批次 C（P2 清理）：regex 缓存、nextest 栈映射、`ignore_paths` 生效、单测补充。

### 非目标（需独立设计评审）

- D1 引入 `clap` 替换手写解析：会改变全部 CLI 行为与帮助输出，需单独评估依赖与迁移成本。
- D2 `SubCommand` 从 `String` 改为 `Vec<String>` token 模型：涉及全部 29 个插件与解析器，改动面过大。
- D3 按技术栈拆分参数结构体并强类型校验：属于接口级重构。
- D4 复合命令逐段分析：涉及执行语义与退出码聚合，需单独设计。

上述 D 项在本文档第 6 节给出长期方向，不在本次提交实现。

## 3. 目标 CLI 契约

```text
analyzer [OPTIONS] <tech-stack> <command> [TOOL-ARGS...]
analyzer run "<shell command>" [OPTIONS]
analyzer rewrite "<shell command>" [OPTIONS]
analyzer config <show|init>
analyzer stats [--reset]

analyzer <tech-stack> <command> [ANALYZER-OPTIONS] -- [TOOL-ARGS...]
```

规则：

1. `--` 之后的全部 token 原样传给底层工具，不再被 analyzer 解析。
2. 未知的 `-` 开头参数在 `command` 已确定时透传给工具；在 `command` 未确定时报用法错误（退出码 2）。
3. `command` 之后的非选项 token 追加到命令字符串，而不是丢弃。
4. `--long=value` 等价于 `--long value`（仅对 analyzer 已知的取值选项生效）。
5. `-DNAME`、`-I/path` 等价于 `-D NAME`、`-I /path`。
6. `-V`/`--version` 输出程序版本；`-v` 不再表示版本，而是透传给工具。
7. `-o`/`--output` 指定输出文件；`-f`/`--format` 指定报告格式。
8. 退出码：`0` 成功；`1` 分析/执行失败或无匹配规则；`2` 用法错误（未知子命令、未知技术栈、缺参数、未知选项）。

## 4. 任务清单

### 批次 A：P0 正确性

| ID | 任务 | 修改文件 | 验收 |
| -- | ---- | -------- | ---- |
| A1 | 新增参数规范化：拆分 `--k=v`、`-DVAL`、`-IVAL` | `src/main.rs` | 单测覆盖三种形式 |
| A2 | 实现 `--` 透传与未知选项/多余位置参数透传 | `src/main.rs` | `cargo check --release` 不再丢失 `--release` |
| A3 | 统一退出码常量与用法错误为 2 | `src/main.rs` | 无参数、未知栈、缺命令均返回 2 |
| A4 | `stats` 持久化到状态目录并在启动时加载 | `src/core/tracking.rs` | 两次独立进程执行后可读到历史记录 |
| A5 | 收紧测试子命令判定，并仅在分析器支持测试时走测试分支 | `src/main.rs` | `analyzer kotlin "gradle test"` 回退到构建分析而非报错 |

### 批次 B：P1 一致性

| ID | 任务 | 修改文件 | 验收 |
| -- | ---- | -------- | ---- |
| B1 | `[commands]` 改为首 token 匹配，保留尾随参数，`tech_stacks` 按解析后的栈名匹配 | `src/main.rs`、`src/config/global.rs` | `type-check` 与 `run type-check` 均命中 |
| B2 | `rewrite` 输出携带命令后的 analyzer 选项并对参数做 shell 引号处理 | `src/main.rs` | `rewrite "cargo check" --format json` 输出包含 `--format json` |
| B3 | `-f` 改为 `--format` 短选项，移除 `--file` 输出别名 | `src/main.rs` | `-f json` 生效，`-f out.md` 报格式错误 |
| B4 | 重写帮助文本：补全 3 个技术栈、退出码 2、`-V`、`--`、默认输出行为 | `src/main.rs` | help 与实现一致 |
| B5 | 版本号改用 `env!("CARGO_PKG_VERSION")` | `src/main.rs` | 与 `Cargo.toml` 同源 |
| B6 | 按栈参数适用性告警（Cargo/C++ 专属参数用于其他栈时提示） | `src/main.rs` | 不静默接受无意义参数 |
| B7 | 修正 README 配置示例、默认输出、`cpp` 用法、选项表 | `README_zh.md` | 文档示例可直接运行 |
| B8 | 更新架构文档 CLI 章节为真实契约 | `docs/architecture-design.md` | 不再出现 `--full`/`--minimal`/`-f format` |
| B9 | 文档化三层别名优先级 | `README_zh.md`、本文档 | 用户可预期解析顺序 |

### 批次 C：P2 清理

| ID | 任务 | 修改文件 | 验收 |
| -- | ---- | -------- | ---- |
| C1 | 缓存发现规则 regex（`OnceLock`） | `src/discover/registry.rs` | 分类不再重复 `Regex::new` |
| C2 | `cargo nextest` 规则映射到 `Nextest` 栈 | `src/discover/rules.rs` | `run "cargo nextest run"` 记录为 `cargo-nextest` |
| C3 | `ignore_paths` 接入结果过滤并新增 CLI 选项 | `src/core/types.rs`、`src/main.rs`、`src/config/modules/filter.rs` | 配置与 CLI 均生效 |
| C4 | 补充解析器单测 | `src/main.rs`、`src/discover/registry.rs` | 新增用例全部通过 |
| C5 | 更新 AGENTS.md 中的技术栈统计与 CLI 说明 | `AGENTS.md` | 29 个栈、命令契约准确 |

## 5. 实施方案要点

### 5.1 参数规范化（A1）

在解析前对 argv 做一次纯函数规范化：

```rust
fn normalize_cli_args(args: Vec<String>) -> Vec<String> {
    // "--format=json" -> ["--format", "json"]（仅已知取值长选项）
    // "-DDEBUG"      -> ["-D", "DEBUG"]
    // "-I/usr/include" -> ["-I", "/usr/include"]
}
```

未知的 `--foo=bar` 保持原样，交由透传逻辑处理。

### 5.2 透传（A2）

`parse_arguments` 第二阶段维护 `tool_args: Vec<String>`：

- 遇到 `--`：其后的全部 token 进入 `tool_args`，停止解析。
- 未知 `-` 选项：`command` 已存在则进入 `tool_args`；否则返回用法错误。
- 非选项 token：第一个是技术栈，第二个是命令；之后全部进入 `tool_args`。
- 最终命令字符串 = `command` + 以空格连接的 `tool_args`。
- analyzer 已知选项仍由第一阶段消费，因此 `--test` 等同名参数保持 analyzer 语义；文档明确“与工具同名参数请放在 `--` 之后”。

### 5.3 `stats` 持久化（A4）

- 存储路径：`$ANALYZER_STATE_FILE`（测试/覆盖）或 `dirs::state_dir()/analyzer/stats.json`，无状态目录时回退 `data_dir`。
- `Tracker::new` 时加载；`record`/`reset` 后 best-effort 落盘。
- 记录仍受 `MAX_RECORDS` 环形上限约束。
- 写入失败不 panic，仅 stderr 告警一次。

### 5.4 测试分支（A5）

```rust
let test_capable = analyzer.as_test_analyzer().is_some_and(|ta| ta.supports_test());
if is_test_command && test_capable {
    run_test_analysis(analyzer, &options);
} else {
    if is_test_command {
        eprintln!("Note: test analysis is unavailable for {}; falling back to build analysis", analyzer.name());
    }
    run_analysis(analyzer, &options);
}
```

### 5.5 别名解析顺序（B1/B9）

1. 内置技术栈别名（`rust`、`mvn`、`g++` 等，见 `TechStack::FromStr`）。
2. `[alias]`：首 token 整串替换，递归上限 8。
3. `[commands]`：首 token 匹配 `key`，用 `exec` 替换该 token 并保留其余参数；`tech_stacks` 与解析后的栈名或原始栈名匹配。

优先级冲突时，先命中的层生效；`--` 之后不参与任何别名解析。

## 6. 长期方向（不实施）

- 使用 `clap` derive 生成类型化 CLI、帮助与补全，彻底消除手写解析与文档漂移。
- 将 `SubCommand` 升级为 `Vec<String>`，在插件侧直接接收 token，避免字符串重建导致的引号丢失。
- 按技术栈定义独立 Options 结构体，在编译期阻止跨栈参数误用。
- 复合命令支持逐段分类与结果聚合，明确退出码合并规则。

## 7. 验证计划

1. `cargo build`、`cargo test` 全量通过。
2. 新增单测：参数规范化、透传、`[commands]` 首 token 匹配、`is_test_subcommand` 边界。
3. 手工冒烟：
   - `analyzer cargo check --release`
   - `analyzer cargo check -- --release`
   - `analyzer cargo check --format=json`
   - `analyzer cargo check -DDEBUG`（用于 C++ 时）
   - `analyzer kotlin "gradle test"`
   - `analyzer stats` 两次独立进程
   - `analyzer rewrite "cargo check" --format json`
4. 文档示例逐条执行。

## 8. 风险与回滚

| 风险 | 缓解 |
| ---- | ---- |
| `-f` 语义变更影响既有脚本 | 在 README 标注 breaking change；错误信息明确指出 `-f` 现在表示格式 |
| 未知参数改为透传后，工具报错提前暴露 | 属于预期行为；`--` 语义清晰 |
| `stats` 写盘失败 | best-effort，仅告警，不影响分析 |
| `[commands]` 首 token 匹配扩大命中范围 | `tech_stacks` 与 `enabled` 仍做约束；补充单测 |

回滚方式：按任务 ID 单独回退对应提交；批次 A/B/C 之间无强耦合（B 依赖 A 的参数规范化函数，回退需同时回退）。

## 9. 实施记录

实施日期：2026-12-11。批次 A/B/C 已完成，D 项按计划不实施。

| ID | 状态 | 落地内容 |
| -- | ---- | -------- |
| A1 | 完成 | `normalize_cli_args` 支持 `--k=v`、`-DVAL`、`-IVAL` |
| A2 | 完成 | `--` 透传；命令后未知选项与多余位置参数透传 |
| A3 | 完成 | 统一 `EXIT_USAGE=2` / `EXIT_FAILURE=1`，help 同步 |
| A4 | 完成 | `tracking` 落盘到 state 目录，支持 `ANALYZER_STATE_FILE` |
| A5 | 完成 | 测试判定收紧；无 TestAnalyzer 时回退构建分析 |
| B1 | 完成 | `[commands]` 首 token 匹配、保留尾随参数、栈名双匹配 |
| B2 | 完成 | `rewrite` 保留 analyzer 选项并做 shell 引号处理 |
| B3 | 完成 | `-f` 改为 `--format` 短选项，移除 `--file` |
| B4 | 完成 | help 补全技术栈、退出码、`--`、输出默认行为 |
| B5 | 完成 | 版本号改用 `env!("CARGO_PKG_VERSION")` |
| B6 | 完成 | Cargo/C++ 专属选项跨栈使用时告警 |
| B7 | 完成 | README 示例、选项表、配置字段与别名顺序修正 |
| B8 | 完成 | 架构文档 CLI 章节更新为真实契约 |
| B9 | 完成 | 别名优先级写入 README 与本文档 |
| C1 | 完成 | 静态规则 regex 通过 `OnceLock` 缓存 |
| C2 | 完成 | `cargo nextest` 规则映射到 `TechStack::Nextest` |
| C3 | 完成 | `ignore_paths` 接入配置、CLI 与结果过滤 |
| C4 | 完成 | 新增解析、别名、测试判定、忽略路径单测 |
| C5 | 完成 | AGENTS.md 更新为 29 个分析器并补充 CLI 契约 |

### 验证结果

- `cargo build`：通过。
- `cargo test`：全部套件通过（库、bin、全部集成测试）。
- 手工冒烟通过：
  - 无参数退出码为 2；
  - `analyzer cargo check --release --log-file ...` 生成的命令为 `cargo check --release`；
  - `--format=json` 输出 JSON；
  - `-- --release` 正确透传；
  - `analyzer kotlin "gradle test"` 输出回退提示而非报错；
  - `analyzer stats` 在独立进程中读到前一次真实分析的记录；
  - `analyzer rewrite "cargo check" --format json` 保留选项。
- `cargo clippy`：工具链未安装 clippy 组件，本次未运行。

### 已知限制

- `SubCommand` 仍以字符串保存，含空格的工具参数在插件侧按空白切分；相关修复属于 D2。
- `--target` 同时是 C++ analyzer 选项与 Cargo 工具选项，Cargo 场景请使用 `-- --target ...`。
- 本次未提交 git；如需推送请显式授权。