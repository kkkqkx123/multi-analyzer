# Node.js 工具链覆盖度修复方案（任务清单）

> 状态：已实施（已基于上游 `45eb34e update npm-tool distribute` 重新合入）
> 关联：`docs/detection-logic-analysis.md`、`docs/plan/rtk-cmds-gap-analysis.md`、
> `docs/plan/playwright-design.md`、`docs/plan/prisma-design.md`
> 生态：Node.js / TypeScript（npm、pnpm、yarn）

## 0. 与上游合入说明

上游 `45eb34e` 引入了 `src/plugins/npm/scripts.rs`（基于 package.json 的脚本
工具解析）并扩充了直调工具规则（vite/tsup/next/webpack/rollup/esbuild/biome/
oxlint/turbo、jest/vitest/mocha），同时已修复 audit 语义。本次合入以**上游
实现为基线**，叠加本方案中上游仍缺失的部分：

| 本方案任务 | 合入结果 |
| ---------- | -------- |
| T1 audit 语义 | 上游已实现（`npm/pnpm/yarn audit` → `audit`），直接采纳 |
| T2 npm 内建命令 | **本次补充**：新增 npm 内建命令白名单规则（上游会让 `npm install` Unmatched） |
| T3 pnpm 参数保留 | **本次补充**：`pnpm` 兜底规则保留 `--filter/-r` 前置参数 |
| T4 yarn 任意脚本/workspace | **本次补充**：`yarn` 兜底规则（上游会让 `yarn build` Unmatched） |
| T5 pnpm exec 工具 | 上游已实现（`pnpm exec <tool>` → `run <tool>` → exec 形式归一化），直接采纳 |
| T6 直接测试运行器 | 上游已支持 jest/vitest/mocha；**本次补充** `node --test` 规则与 `node` 直调分支 |
| T7 ESLint JSON / T8 Prettier 泛化 / T9 TAP / T10 Next 增强 | **本次补充**（上游解析器未覆盖） |
| T11 文档同步 | 双方合并：保留上游工具清单 + 补充本次能力（内建命令、`--filter`、TAP、JSON） |

`src/main.rs` 的测试判定采用上游的 `test_override`（按脚本实际工具判定），
并保留本方案的 `is_test_token` 增强（jest/vitest/mocha、`node --test`）。

## 1. 背景与目标

当前 Node.js 支持集中在 `src/plugins/npm/`，已具备 npm/pnpm/yarn 三个分析器，
以及 tsc/eslint/prettier/playwright/prisma 等工具的输出解析能力。但命令识别层
（`src/discover/rules.rs`）存在若干会改变用户原意的重写问题，导致常见用法不可用
或执行错误命令。

本方案的目标：

1. **正确性优先**：命令重写必须保持用户语义，不能把内建命令改写成脚本命令。
2. **对齐主流用法**：覆盖 monorepo 过滤、任意脚本、workspace、exec、直接测试运行器。
3. **解析补全**：补齐 ESLint JSON、Prettier 扩展名、node:test TAP、Next.js build 常见格式。
4. **可回归**：每一项修改都补充单元测试或集成测试，并更新文档。

## 2. 现状缺口（问题清单）

| 编号 | 优先级 | 问题 | 根因 |
| ---- | ------ | ---- | ---- |
| N1 | P0 | `npm audit` / `yarn audit` 被重写为 `npm run audit` / `yarn run audit` | 规则模板统一 `run {2}`，未区分内建命令与脚本 |
| N2 | P0 | `npm install` / `ci` / `ls` 等被重写为 `npm run install` 等 | 回退规则 `^npm\s+(?:run\s+)?(\S+)` + 模板 `run {1}` |
| N3 | P1 | `pnpm --filter web run lint` 丢失 `--filter web` | `(?:\S+\s+)*` 吞掉前置参数，模板只输出 `{1}` |
| N4 | P1 | `pnpm run build` / `yarn build` 等任意脚本无法识别 | 仅 npm 有回退规则 |
| N5 | P1 | `yarn workspace web lint` 无法识别 | yarn 规则只认固定子命令 |
| N6 | P1 | `pnpm exec eslint/prettier/playwright/prisma` 无法识别 | pnpm 规则只写死 `exec tsc` |
| N7 | P1 | `jest` / `vitest` / `mocha` / `node --test` 无法直调 | 规则表没有对应条目，测试分支也不识别这些 token |
| N8 | P2 | `eslint --format json` 输出无法解析 | 仅支持 stylish/compact 文本格式 |
| N9 | P2 | Prettier 只识别少数扩展名和固定目录前缀 | 判定逻辑硬编码 |
| N10 | P2 | node:test TAP 输出无法解析 | 测试解析器只支持 Jest/Vitest/Mocha/Playwright |
| N11 | P2 | Next.js build 仅支持 `./file` + `Error:` 两行格式 | 解析分支过窄 |
| N12 | P2 | 文档未列出 Playwright/Prisma/Mocha；生态/分析器数量不一致 | 文档滞后 |

## 3. 任务清单与修改方案

### T1（P0）修正 audit 语义

**目标命令行为**

| 输入 | 期望 subcommand | 最终执行 |
| ---- | --------------- | -------- |
| `npm audit` | `audit` | `npm audit` |
| `npm audit --json` | `audit` | `npm audit --json` |
| `npm run audit` | `run audit` | `npm run audit` |
| `yarn audit` | `audit` | `yarn audit` |
| `yarn run audit` | `run audit` | `yarn run audit` |
| `pnpm audit` | `audit` | `pnpm audit` |

**实现**：在 `NODE_RULES` 与 `RULES` 中拆分 npm/yarn 规则：

- `^npm\s+run\s+(lint|typecheck|type-check|audit|test)\b` → `run {1}`
- `^npm\s+audit\b` → `audit`（并入内建命令规则，见 T2）
- `^yarn\s+run\s+(lint|typecheck|type-check|audit|test)\b` → `run {1}`
- `^yarn\s+audit\b` → `audit`
- `^yarn\s+(lint|typecheck|type-check|test)\b` → `run {1}`

### T2（P0）npm 内建命令不被包成脚本

**目标**：`npm install/ci/ls/view/config/publish/...` 保持内建语义。

**实现**：在 npm 专用规则之后、回退规则之前新增内建命令规则：

```text
^npm\s+(access|adduser|audit|bugs|cache|ci|completion|config|create|dedupe|
        deprecate|diff|dist-tag|docs|doctor|edit|exec|explain|explore|
        find-dupes|fund|get|help|hook|init|install|install-ci-test|
        install-test|link|login|logout|ls|list|outdated|owner|pack|ping|
        pkg|prefix|profile|prune|publish|query|rebuild|repo|root|sbom|
        search|set|shrinkwrap|star|stars|team|token|undeprecate|uninstall|
        unlink|unpublish|unstar|update|version|view|whoami|why|workspace)\b
```

模板 `{1}`，保留剩余参数作为 `extra_args`。

**回退规则收紧**：npm 回退仅处理显式脚本 `^npm\s+run\s+(\S+)` → `run {1}`，
不再把 `npm <任意词>` 猜测为脚本。

### T3（P1）pnpm 参数完整保留

**目标**：

| 输入 | 最终执行 |
| ---- | -------- |
| `pnpm lint` | `pnpm lint` |
| `pnpm run lint` | `pnpm run lint` |
| `pnpm --filter web run lint` | `pnpm --filter web run lint` |
| `pnpm -r run build` | `pnpm -r run build` |
| `pnpm exec eslint .` | `pnpm exec eslint .` |

**实现**：pnpm 使用单条“保留全部参数”的规则：

```text
pattern: ^pnpm\s+(.+)$
template: {1}
```

好处：前置 flag、`exec`、任意脚本、内建命令全部原样保留，无需维护子命令白名单。

### T4（P1）yarn 任意脚本 / workspace / install

**实现**：

- 先保留已有的 `yarn lint/typecheck/test` 归一化为 `run <script>`。
- 新增 `^yarn\s+audit\b` → `audit`。
- 新增兜底 `^yarn\s+(.+)$` → `{1}`，覆盖 `yarn build`、`yarn install`、
  `yarn workspace web lint`、`yarn dlx ...`。

### T5（P1）pnpm exec 通用工具

**实现**：pnpm 兜底规则已保留 `exec <tool>`。同时在
`NpmAnalyzer::build_tool_command` 中识别可选的 `exec` 前导词，使
`pnpm exec playwright test` 也能获得 `--reporter=json` 规范化。

### T6（P1）直接测试运行器

**实现**：

- 新增 `jest` / `vitest` / `mocha` 直调规则（含 `npx` 前缀），模板 `run <tool> {1}`。
- `EXEC_TOOLS` 增加 `jest`、`vitest`、`mocha`，按包管理器归一化为
  `npx jest` / `pnpm exec jest` / `yarn jest`。
- 新增 `node --test` 规则，命令构造直接使用 `node`，避免 `npx node` 的歧义。
- `is_test_token` 增加 `jest`、`vitest`、`mocha`、`--test`，确保进入测试解析路径。

### T7（P2）ESLint JSON 输出

**实现**：在 `NpmParser::parse` 入口检测 ESLint JSON 数组
（元素含 `filePath` / `messages`），映射：

- `severity == 2` → Error，`severity == 1` → Warning，`0` 忽略。
- `line` / `column` → `Location`。
- `ruleId` → `Issue.code`。
- `message` → `Issue.message`。

### T8（P2）Prettier 识别泛化

**实现**：新增统一的扩展名判定，覆盖
`js/jsx/ts/tsx/mjs/cjs/mts/cts/json/json5/css/scss/sass/less/html/vue/svelte/
astro/md/mdx/yaml/yml/graphql/gql/toml/hbs/handlebars`。
`--check` 独立路径行改为“看起来像文件路径 + 已知扩展名”，不再限制固定目录前缀。
保留“下一行是 ESLint 诊断则跳过”的防误判逻辑。

### T9（P2）node:test TAP 解析

**实现**：在 `parse_test_output` 中新增 TAP 检测：

- `ok N - name` → Passed；`not ok N - name` → Failed。
- `# SKIP` / `# TODO` → Ignored。
- 汇总行 `# tests N` / `# pass N` / `# fail N` / `# skip N` → `TestSummary`。

### T10（P2）Next.js build 增强

**实现**：放宽文件路径判定（`./` 或相对路径 + 源码扩展名），并支持
`Error:`、`Type error:`、`Module not found:`、`Module build failed:` 等后续消息前缀。

### T11（P2）工程化修正

- 复核 `NpmAnalyzer::supported_commands`：实现已按包管理器返回 `[<pm>, "node"]`，
  无需修改（初期分析中的 N12 不成立，已从问题清单移除）。
- 文档同步：README（中英）、`src/plugins/README.md`、`skills/analyzer-usage/SKILL.md`、
  `AGENTS.md` 补充 Playwright/Prisma/Jest/Vitest/Mocha/node:test 能力说明，并修正
  生态与分析器数量为 10 / 30。

### T12 测试与回归

- 新增 `tests/node_command_coverage_tests.rs`，覆盖 T1–T6 的命令分类与构造。
- 在 `src/plugins/npm/parser.rs` 增补 ESLint JSON、Prettier 扩展名、TAP、Next 的单元测试。
- 更新 `tests/discover_integration_tests.rs` 中固化了错误行为的用例：
  `npm install` 不再断言为 `run install`。
- 执行 `cargo fmt`、`cargo clippy`（可选）、`cargo test` 全量回归。

## 4. 验收标准

1. 上述“目标命令行为”表格逐条通过单元测试。
2. `cargo test` 全部通过，且新增测试覆盖 T1–T9。
3. `cargo fmt --check` 通过。
4. 文档中 Node.js 能力清单与实际注册/解析能力一致。

## 5. 风险与取舍

- **`npm run <tool>` 与直调 `<tool>` 统一按工具执行**：沿用项目既有策略
  （tsc/eslint/prettier/playwright/prisma 已如此），因此 `npm run jest` 会归一化为
  `npx jest`，不执行同名脚本。若项目依赖自定义 jest 脚本参数，可通过 `--log-file`
  模式或显式 `npx jest` 规避。
- **pnpm/yarn 使用兜底规则**：识别范围最广，但未知子命令也会被放行执行；
  这与包管理器自身“未知命令即脚本”的行为一致。
- **node --test 直接执行 `node`**：假设 Node.js 已在 PATH 中，符合 Node 项目前提。

## 6. 验证记录

- 工具链：通过 rsproxy 国内镜像安装 Rust 1.100.1（`rustup`/`cargo`/`rustfmt`/`clippy`），
  crates 源配置为 `sparse+https://rsproxy.cn/index/`。
- 基线：`cargo test --lib` 726 passed；node 相关集成测试 124 passed。
- 重新合入上游 `45eb34e` 后：`cargo test` 全量通过（库测试 754 passed，集成测试
  共 1120 passed、0 failed）；`cargo clippy --all-targets` 剩余告警均为上游/仓库既有。
- 新增 `tests/node_command_coverage_tests.rs` 13 个用例全部通过，覆盖 T2–T6
  与上游融合后的分类/构造语义。
- CLI 端到端冒烟（`--log-file` 模式验证命令重写，基于融合后代码）：
  `npm audit` → `npm "audit"`，`npm install` → `npm "install"`，
  `npm run build` → `npm "run build"`，`pnpm --filter web run lint` 完整保留，
  `yarn build` → `yarn "build"`，`yarn workspace web lint` 完整保留，
  `jest --ci`/`vitest run`/`node --test` 正确归一化，
  `pnpm exec eslint .` → `pnpm "run eslint ."`（最终仍以 exec 形式执行）。
- 真实执行链路：在临时项目运行 `analyzer run "node --test"`，成功执行
  `node --test` 并解析 TAP，报告统计为 2 total / 1 passed / 1 failed。