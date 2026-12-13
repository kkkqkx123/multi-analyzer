# npm 命令处理设计与实现修复计划

## 1. 概述

### 1.1 背景

对 npm/pnpm/yarn 命令处理链路（discover 分类重写 → npm 插件命令构建 → 脚本解析 → 输出解析）进行设计评审后，确认核心架构（按工具而非脚本名分发解析器、argv 数组执行、保守回退）合理，但存在 6 项实现层面的问题。本文档记录完整问题清单与修改方案，作为实施依据。

### 1.2 范围

- `src/discover/rules.rs`（规则表）
- `src/plugins/npm/analyzer.rs`（命令构建）
- `src/plugins/npm/scripts.rs`（脚本解析）
- `src/plugins/npm/parser.rs`（输出解析，拆分）

### 1.3 原则

- 行为兼容：不改变现有分类/解析结果（新增防护除外）
- 每项修复独立提交粒度，逐项验证
- 遵循项目惯例：代码/注释/日志一律英文；`eprintln!("Found {} issues")` 为全项目统一输出惯例，予以保留

---

## 2. 问题清单

| 编号 | 问题 | 位置 | 严重度 | 类型 |
|------|------|------|--------|------|
| P1 | 规则表双份复制（DRY 违反，漂移风险） | `discover/rules.rs:667-1222` | 高 | 可维护性 |
| P2 | parser.rs 单文件 3171 行，10+ 种格式解析器混杂 | `plugins/npm/parser.rs` | 高 | 可维护性 |
| P3 | 命令构建用 `split_whitespace`，不处理引号参数 | `plugins/npm/analyzer.rs:39,118` | 中 | 正确性 |
| P4 | `NpmTool::from_token` 用 `contains` 匹配，误报风险 | `plugins/npm/scripts.rs:79-84` | 中 | 正确性 |
| P5 | 有远程副作用的内置命令会被真实执行 | `plugins/npm/analyzer.rs:28` | 中 | 安全性 |
| P6 | exec/run 前缀剥离逻辑两处实现不一致 | `analyzer.rs:122` vs `scripts.rs:416` | 低 | 一致性 |

### P1 规则表双份复制

`RULES` 主表（rules.rs:667-1222，72 条）是 `RUST_RULES`/`NODE_RULES`/.../`FALLBACK_RULES` 11 个分组常量（合计 72 条，顺序一致）的手工复制。已逐行验证 Node 部分（683-940 与 95-352）完全相同。

**风险**：任何一方修改都会造成静默漂移；`total_rule_count()`（基于 RULE_SETS）与 `flat_rule_count()`（基于 RULES）可能悄悄分叉。当前恰好相等，全靠人工同步。

### P2 parser.rs 超大文件

eslint（text+JSON）、tsc、prettier、npm audit/error、bundler（vite/tsup/webpack/rollup/esbuild）、Next.js、Prisma、Jest/Vitest/Mocha/Playwright/TAP 等 10+ 种格式解析器全部位于单文件 3171 行。项目其他插件（`python/`、`cpp/`）均按工具拆子模块，npm 是唯一例外。

### P3 引号参数被拆碎

`PackageManager::build_command` 与 `NpmAnalyzer::build_tool_command` 均按空白拆分命令串。`analyzer run 'eslint "src/a b.ts"'` 经 discover 规则归一化为 `run eslint "src/a b.ts"` 后，`"src/a` 与 `b.ts"` 被拆成两个 argv。而 `scripts.rs` 的 `split_shell_segments` 已实现引号感知分段——同一文件内两种处理，不一致。

### P4 from_token contains 匹配过宽

```rust
if lowered.contains("playwright") { return Some(NpmTool::Playwright); }
if lowered.contains("biome") { return Some(NpmTool::Biome); }
```

任意包含 "playwright"/"biome" 字样的 token（如 `my-playwright-utils`）都会误判为对应工具，导致解析器误选 Playwright JSON 等窄格式、丢掉其他诊断输出。本意是支持 scoped 包名 `@playwright/test`、`@biomejs/biome`，用 contains 过度覆盖。

### P5 有副作用的内置命令被真实执行

discover 白名单将 `npm publish`/`unpublish`/`deprecate`/`star`/`access`/`token` 等远程副作用命令原样保留（`subcommand_template: "{1}"`），`analyzer run "npm publish"` 会真实执行发布。本地无副作用命令（`install`/`ci`/`rebuild`）属于正常工作流应放行；远程写操作与工具定位（错误分析）不符，不符合最小意外原则。

### P6 exec 前缀剥离不一致

- `build_tool_command`（analyzer.rs:122）：`while` 循环剥离多个 `run`/`exec` 前缀
- `resolve_command_tools`（scripts.rs:416）：仅处理单个 `run`

`run run lint` 等极端输入在两处行为不同，可能导致"构建走 A 命令、解析器按 B 工具选择"的组合错位。

---

## 3. 修改方案

### F1（对应 P1）：RULES 改为从 RULE_SETS 派生

删除 rules.rs:667-1222 的手工复制体，改为运行期一次性派生：

```rust
use std::sync::LazyLock;

/// Master rule table: all rules flattened in evaluation order.
///
/// Derived from `RULE_SETS` so each rule exists exactly once in the source.
/// New rules go into the per-category `*_RULES` table; do not duplicate them here.
pub static RULES: LazyLock<Vec<CommandRule>> = LazyLock::new(|| {
    RULE_SETS
        .iter()
        .flat_map(|rs| rs.rules.iter().cloned())
        .collect()
});
```

- `CommandRule` 已 `derive(Clone)`，字段全为 `&'static str`/`&'static [&'static str]`，clone 零成本拷贝引用
- 现有使用点全部兼容：`RULES.len()`、`RULES.iter()`、`RULES.get(idx)`、`&RULES[index]`（经 `Deref` 到 `Vec`）
- 评估顺序不变（RULE_SETS 顺序 == 原 RULES 顺序，已验证）
- `rule_by_index` 返回 `'static` 生命周期不受影响（`RULES` 为 `static`）

**验证**：`flat_rule_count() == total_rule_count()`（72 == 72）；discover 全部既有测试通过；新增一致性单测 `rules_derive_matches_rule_sets`。

### F2（对应 P2）：parser.rs 拆分为子模块

`src/plugins/npm/parser.rs` → `src/plugins/npm/parser/` 目录，按输出格式拆分：

| 模块 | 内容 |
|------|------|
| `mod.rs` | `NpmParser` 结构体、`for_tool` 分发、`parse` 主循环、`OutputParser`/`TestOutputParser` impl |
| `eslint.rs` | `parse_eslint_format`、`parse_eslint_json` 及测试 |
| `typescript.rs` | `parse_typescript_format` 及测试 |
| `prettier.rs` | `parse_prettier_line_with_context` 及测试 |
| `audit.rs` | `parse_npm_error`、`parse_npm_missing_dep`、`parse_npm_audit_vulnerability` 及测试 |
| `bundler.rs` | `parse_bundler_error`、`parse_colon_error`、`parse_next_build_pair` 及测试 |
| `prisma.rs` | `parse_prisma_errors` 及测试 |
| `test_runners.rs` | Jest/Vitest/Mocha/TAP/Playwright JSON 解析及测试 |

- Rust 允许同 crate 内多模块 `impl NpmParser`；跨模块方法改 `pub(super)`
- 纯移动重构：不改任何解析逻辑，既有测试原样搬运并跟随所在模块
- `npm.rs` 的 `pub mod parser` 声明不变

**验证**：`cargo test` npm 全部用例通过；`wc -l` 确认单文件 < 800 行。

### F3（对应 P3）：引号感知的 argv 拆分

在 `scripts.rs` 新增 `split_args(command: &str) -> Vec<String>`：按空白分词、尊重单双引号、剥除包裹引号（shell 语义：引号不进入 argv）。`build_tool_command` 与 `PackageManager::build_command` 改用之。

```text
`eslint "src/a b.ts" --fix` → ["eslint", "src/a b.ts", "--fix"]
```

Playwright `--reporter` 检测随之更准确（token 不再携带引号碎片）。

**验证**：新增单测覆盖带空格路径、单引号、转义引号；既有 `command_string()` 断言更新为含引号场景。

### F4（对应 P4）：from_token 改为精确匹配

移除 `contains`，改为：

```rust
// Scoped packages: `@scope/leaf` — match the known tool scopes/leaves exactly.
if lowered.starts_with('@') {
    // "@playwright/test" → scope playwright; "@biomejs/biome" → leaf biome
    match scope_and_leaf(&lowered) { ... }
}
// Then exact basename match (existing arms unchanged)
```

- `@` 开头：scope 或 leaf 精确等于 `playwright`/`biome`（或 scope 为 `biomejs`）→ 对应工具；其余 scoped 包返回 `None`
- 非 `@` 开头：仅 basename（剥扩展名）精确匹配既有 17 个工具名
- `my-playwright-utils` → `None`（误报消除）

**验证**：`test_from_token_direct_and_paths` 更新 + 新增负例单测。

### F5（对应 P5）：拦截远程副作用内置命令

在 `PackageManager::build_command` 入口检查首个 token：

```rust
/// Builtins with remote (registry) side effects. The analyzer exists to run
/// build/lint/test commands and parse diagnostics; publishing or mutating
/// registry state from an analysis pass violates least surprise.
const REMOTE_SIDE_EFFECT_BUILTINS: &[&str] = &[
    "publish", "unpublish", "deprecate", "star", "unstar",
];
```

- 命中 → 返回 `Err(AnalyzerError::CommandFailed("refusing to run '<cmd>': ... registry-mutating command; run it directly instead"))`，错误信息引导用户直接执行
- 本地命令（install/ci/rebuild/pack 等）放行，不影响正常工作流
- npm/pnpm/yarn 三个包管理器统一生效（pnpm/yarn 经 catch-all 规则同样落到此处）

**验证**：新增单测断言 `npm publish` 被拒、`npm install` 放行。

### F6（对应 P6）：统一 exec 前缀剥离

- `scripts.rs::resolve_command_tools` 的 `first == "run"` 单次剥离改为与 `build_tool_command` 相同的 `while` 循环语义（剥离连续的 `run`/`exec`）
- 剥离逻辑收敛为 `scripts.rs` 中的单一函数 `strip_exec_prefixes(tokens) -> Vec<&str>`，`analyzer.rs::build_tool_command` 复用，消除两份实现

**验证**：新增 `run run lint` 单测；既有 `resolve_command_tools_direct_and_run_forms` 不回归。

---

## 4. 实施顺序

1. F1 规则表派生（独立，先行验证 discover 行为不变）
2. F6 + F3（scripts.rs/analyzer.rs 协同修改）
3. F4 from_token 精确匹配
4. F5 副作用拦截
5. F2 parser 拆分（最大改动，置于功能修改之后，避免合并冲突）
6. 全量 `cargo build + cargo test`

## 5. 兼容性影响

| 项 | 影响面 |
|----|--------|
| F1 | 无（等价派生，顺序不变） |
| F2 | 无（纯移动；`pub mod parser` 路径不变） |
| F3 | 正向修正：带引号参数不再被拆碎 |
| F4 | 正向修正：误报消除；依赖 contains 行为的调用方不存在（已核查调用点均在 npm 插件内） |
| F5 | 行为变化：`npm/pnpm/yarn publish` 等远程写命令被拒绝执行——这是防护性变化，错误信息明示原因 |
| F6 | 无（极端输入行为对齐，正常输入不变） |

---

## 6. 实施记录（2026-12-13）

全部 6 项修复已完成并验证通过。

| 修复 | 实际改动 | 新增测试 |
|------|----------|----------|
| F1 | `rules.rs` 的 `RULES`（556 行复制体）改为 `LazyLock<Vec<CommandRule>>` 派生自 `RULE_SETS` | `test_flat_table_matches_rule_sets`、`test_flat_table_preserves_rule_set_order`、`test_rule_by_index_round_trip` |
| F2 | `parser.rs`（3171 行）拆分为 `parser/` 目录 8 个模块：`mod.rs`(925) / `test_runners.rs` / `bundler.rs` / `eslint.rs` / `prisma.rs` / `prettier.rs` / `audit.rs` / `typescript.rs`；方法可见性 `pub(super)`，测试随模块搬运 | 既有测试全部保留（纯移动） |
| F3 | `scripts.rs` 新增 `split_args()`（quote-aware argv 拆分，剥除外层引号、支持 `\` 转义）；`analyzer.rs` 三处命令构建点（`build_command`、`build_tool_command`、`build_test_command`）全部改用 | `test_split_args_respects_quotes`、`test_build_tool_command_keeps_quoted_args_whole` |
| F4 | `from_token` 移除 `contains` 匹配：`@` 开头按 scope/leaf 精确匹配（要求 leaf 非空），其余仅 basename 精确匹配 | `test_from_token_rejects_lookalike_tokens` |
| F5 | `NpmAnalyzer::analyze` 入口拦截裸内置形式：`REMOTE_SIDE_EFFECT_BUILTINS = [publish, unpublish, deprecate, star, unstar]`，返回 `AnalyzerError::CommandFailed` 并说明原因；`run <script>` 形式与本地内置（install/ci）放行 | `test_analyze_refuses_registry_mutating_builtins`、`test_remote_side_effect_command_matrix` |
| F6 | `scripts.rs` 新增泛型 `strip_exec_prefixes()`；`resolve_command_tools` 与 `build_tool_command` 共用同一剥离语义（连续 `run`/`exec` 前缀） | `test_resolve_repeated_exec_prefixes`、`test_strip_exec_prefixes`、`test_build_tool_command_strips_repeated_prefixes` |

**验证结果**：`cargo check` 零警告；全量 `cargo test` 通过（lib 765 + bin 52 + 各集成测试组，0 失败）；npm 插件测试由 76 → 84（+8 项）。

## 7. 遗留发现与修复记录

**P7 测试污染共享 fixture（已于 2026-12-13 修复）**：`tests/common.rs` 原先的 `raw_output_dir()`/`reports_dir()` 指向 git 跟踪的 `tests/data/raw_output/`、`tests/data/reports/`，集成测试执行真实命令时会把命令输出静默覆盖到这些 fixture（在缺少对应工具链的环境中尤为严重，如错误输出 `Picked up JAVA_TOOL_OPTIONS: ...` 覆盖原始 `maven_compile.txt`）。

修复方案（运行时产物与受控 fixture 分离）：

1. **运行时产物改道**：`tests/common.rs` 新增 `artifacts_dir()`，`raw_output_dir()`/`reports_dir()` 改指向 `target/test-artifacts/`（git 忽略）。所有集成测试调用点无需改动；产物不再触碰 fixture。
2. **显式再生成脚本**：新增 `tools/generate-fixtures.sh`——fixture 只能通过该脚本刷新：
   - 默认运行把各工具链（go/npm/maven）输出暂存到 `target/test-artifacts/fixture-preview/`，工具或 fixture 项目缺失时 SKIP（不产出垃圾文件）；
   - 人工 review 后执行 `tools/generate-fixtures.sh --commit` 才复制进 `tests/data/raw_output/`，杜绝静默覆盖。

**验证**：maven/npm/node_tool/turbo 集成测试与 lib 全量测试通过；测试运行与脚本运行后 `git status tests/data/` 均为零改动；preview 中暂存的 405/JAVA_TOOL_OPTIONS 垃圾输出被人工 review 环节拦截，未进入 fixture。

**容器恢复记录**：容器重启曾丢失 276 个 git 跟踪文件（test-projects 等）与本地 Rust 工具链。丢失文件已通过 `git ls-files -d | xargs git checkout --` 从 HEAD 精确恢复（保留工作区中的修改）；旧 `parser.rs` 因恢复操作重现后已再次删除；Rust 工具链重装（1.100.1）。
