# 命令执行链路修复计划（npm 分析结论同步至全部工具链）

日期：2026-12-13
范围：`src/core/command.rs`、`src/plugins/npm/analyzer.rs`、`src/plugins/npm/scripts.rs`、各 parser 注释
状态：已实施（T1–T5 全部落地并补充单测；第三节"不实施项"维持原结论）

## 一、同步分析结论

npm 链路分析发现的问题，逐项核对其他工具链（Cargo / Python / Go / Java /
Kotlin / Scala / .NET / Ruby / C++）后的结论：

### 1.1 执行超时缺失 —— 全局性问题（高）

- 26 个 `BuildAnalyzer::analyze` 实现中，25 个走
  `run_analyzer()` → `CommandBuilder::execute_streaming()`
  （`core/command.rs:337`），该路径**完全没有超时机制**；
  `AnalyzerError::Timeout` 在主路径永远不可能触发。
- 仅 pytest 插件（`plugins/python/pytest/analyzer.rs:56`）走
  `execute()` → `execute_with_status()`（有 5 分钟超时）。
- 测试路径 `TestAnalyzer::run_tests` 走 `execute_with_status`，
  有超时，但**超时后子进程与等待线程不被杀死**（孤儿进程继续运行）。
- 结论：修复点唯一，位于 `core/command.rs`，一次修复覆盖全部工具链。

### 1.2 registry 副作用命令拦截 —— 仅 npm 家族需要补强（中）

各生态的静态规则表是白名单式的，发布类命令不在白名单内即
`Unmatched` 拒绝，天然安全：

| 生态       | 白名单命令                                                     | publish/push 类 | 结论 |
| ---------- | -------------------------------------------------------------- | --------------- | ---- |
| Rust       | check/clippy/test/build/fmt/nextest                            | `cargo publish` 不匹配 | 安全 |
| Go         | go build/test/vet/fmt、gofmt、golangci-lint run                | 不涉及          | 安全 |
| Java       | mvn compile/test/verify/package、gradle compileJava/test/check | 不涉及          | 安全 |
| Kotlin     | kotlinc/kotlin（gradle/mvn 编译驱动）                          | 不涉及          | 安全 |
| Scala      | scalac/scala/sbt/scala-cli                                     | 不涉及          | 安全 |
| .NET       | dotnet build/test/format                                       | `dotnet nuget push` 不匹配 | 安全 |
| Ruby       | rubocop/rspec/rake/rails                                       | `gem push` 不匹配 | 安全 |
| C++        | cmake/gcc/clang/...                                            | 不涉及          | 安全 |
| Node.js    | 41 个 npm builtin 白名单 + pnpm/yarn catch-all                 | 见下            | **需补强** |

npm 家族缺口：

- `npm publish` / `pnpm publish` / `yarn publish`：subcommand 首 token
  为 `publish`，已被 `REMOTE_SIDE_EFFECT_BUILTINS` 拦截。
- `yarn npm publish`（yarn classic 发布命令）：经 yarn catch-all 保留为
  subcommand `"npm publish"`，首 token 是 `npm`，**绕过拦截**。
- `npm login/logout/adduser/access/token`：builtin 白名单放行且未拦截；
  其中 `token create`、`access grant`、`adduser` 均有 registry/凭据副作用。

### 1.3 大小写不一致导致拦截绕过 —— npm 家族（低）

规则以 `(?i)` 编译（`discover/registry.rs:187`），`{1}` 模板捕获组保留
用户输入的原始大小写：`npm PUBLISH` 会产生 subcommand = `"PUBLISH"`，
而 `remote_side_effect_command` 与 `strip_exec_prefixes` 均为大小写敏感
匹配，拦截被绕过（npm 本身命令大小写不敏感，`npm PUBLISH` 会真实发布）。

### 1.4 代码文件中文注释 —— 违反 AGENTS.md（低）

AGENTS.md 强制 "Never use any Chinese in any code files or code block"。
扫描发现 8 个文件共 31 处中文注释：
`cargo/parser.rs`(2)、`core/parser.rs`(1)、`npm/parser/audit.rs`(5)、
`java/maven.rs`(1)、`npm/parser/test_runners.rs`(16)、
`npm/parser/eslint.rs`(3)、`java/maven/parser.rs`(2)、`cargo.rs`(1)。

### 1.5 其他工具链确认无同类问题

- 所有插件共用 `run_analyzer` / `CommandBuilder`，无重复实现。
- 命令重写（exec 形式、引号切分）仅存在于 npm 插件。
- `CI=true` 注入仅存在于 npm 插件。

## 二、任务清单与修改方案

### T1（高）`execute_with_status` 超时后杀掉子进程

现状：`rx.recv_timeout` 超时仅返回 `Timeout` 错误；后台线程阻塞在
`cmd.output()`，子进程成为孤儿继续运行。

方案：改为 `spawn()` + 两个读线程（`read_to_end` 收集 stdout/stderr）+
主循环 `recv_timeout(deadline)`。超时时 `child.kill()` + `child.wait()`
回收，返回 `Timeout`。同时把 `Instant` 引入。

### T2（高）`execute_streaming` 增加超时并杀掉子进程

现状：消费 `rx` 的 `for msg in rx` 无限阻塞；stdin 默认 inherit，
交互式提示（如 `prisma migrate dev`）会永久挂起。

方案：
- 用 `Instant` deadline 驱动 `rx.recv_timeout(remaining)` 循环，
  超时 `child.kill()` + `child.wait()`，返回 `AnalyzerError::Timeout`。
- Streaming 模式 spawn 前 `cmd.stdin(Stdio::null())`，交互式工具在
  非 TTY 下要么走默认答案要么直接失败，不再无限等待。
  （Passthrough 模式保持 inherit 不变。）
- 保留现有 stdout/stderr 捕获与失败回退行为。

### T3（中）npm 副作用拦截补强

`plugins/npm/analyzer.rs`：
1. `REMOTE_SIDE_EFFECT_BUILTINS` 扩充：`access`、`adduser`、`login`、
   `logout`、`token`（注释说明粗粒度拦截是保守设计：`npm access list`
   等只读子命令也被拒绝，分析器场景无需使用）。
2. `remote_side_effect_command` 增加嵌套包管理器形式扫描：
   subcommand 形如 `<pm> ... <builtin>`（来自 yarn catch-all 的
   `yarn npm publish`）时，逐 token 扫描；遇到 `run`/`exec` 立即放行
   （项目脚本 / 显式工具调用语义不变），命中副作用 builtin 即拦截。
3. 全部比较改为大小写不敏感（修复 `npm PUBLISH` 绕过）。
4. 同步更新 `test_remote_side_effect_command_matrix` 等单测。

### T4（低）`strip_exec_prefixes` 大小写不敏感

`plugins/npm/scripts.rs:458`：`matches!(...,"run"|"exec")` 改为
`eq_ignore_ascii_case`，与 discover `(?i)` 规则对齐。

### T5（低）清理代码文件中文注释

按 1.4 清单将 31 处注释翻译为英文，行为零改动。

### T6 测试补充

- `execute_with_status`：超时返回 `Timeout` 且进程被杀（`sleep 30` +
  200ms 超时断言耗时）；正常输出与状态码回归。
- `execute_streaming`：超时返回 `Timeout`；stdin 置空不阻塞。
- npm 拦截矩阵：`yarn npm publish`、`npm PUBLISH`、`npm token create`、
  `npm run publish`（放行）、`npm exec publish`（放行）。

## 三、明确不实施项（记录理由）

1. **`CI=true` 提供开关**：现有单测断言 env 注入行为，且 CI=true 对
   禁用交互/watch 有正向收益；加开关属于 API 变更，建议单独评审。
2. **`npx` 加 `--no-install`**：能阻止意外联网下载，但会改变
   "本地未安装工具也能跑" 的现状（部分用户依赖全局/缓存版本），
   且需同步改多个精确匹配 `command_string()` 的测试；建议单独决策。
3. **复合命令多段执行**：`main.rs` 只分析第一段是有意设计（有 Note
   提示），改动涉及生命周期与报告聚合语义，超出本次修复范围。
4. **`cargo publish` 等拦截**：白名单规则表已天然拒绝，无需插件层拦截。
