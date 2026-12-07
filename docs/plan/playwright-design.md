# Playwright 支持设计方案

> 状态：下一阶段任务（待实现）
> 关联：`rtk-cmds-gap-analysis.md` 第五节
> 生态：JavaScript / TypeScript（Node.js）

## 1. 背景与目标

Playwright 是主流 E2E 测试框架，其 JSON reporter 输出已标准化。当前
`npm` 插件通过格式自动检测支持 Jest/Vitest，但 Playwright 的 JSON 结构
（`suites`/`specs`/`tests`/`results`）与 Jest 不同，尚未覆盖。目标：新增
Playwright JSON 输出解析，并作为 `TestAnalyzer` 的一部分提供测试报告。

优先级：**低**。E2E 执行成本高、频次低于单元测试。

## 2. 现状分析

- 复用 `src/plugins/npm/` 的 `NpmAnalyzer`（npm/pnpm/yarn 三个实例），
  其 `as_test_analyzer()` 已返回 `Some(self)`，`TestAnalyzer` 已实现。
- `TestOutputParser` trait 定义于 `src/core/test_analyzer.rs`，方法
  `parse_test_output(&self, output: &str) -> Option<ParsedTestOutput>`。
- `ParsedTestOutput` 含 `TestSummary`（passed/failed/skipped）与
  `Vec<TestCase>`（名称、状态、耗时、失败消息）。
- `NpmParser`（`src/plugins/npm/parser.rs`）已实现 Jest/Vitest 测试输出检测，
  需在其之上扩展 Playwright JSON 格式识别。

## 3. 输出格式样本（JSON reporter）

```json
{
  "config": { "rootDir": "/app" },
  "suites": [{
    "title": "checkout.spec.ts",
    "specs": [{
      "title": "applies coupon",
      "tests": [{
        "projectName": "chromium",
        "results": [{ "status": "passed", "duration": 120 }]
      }]
    }]
  }],
  "stats": { "expected": 5, "unexpected": 1, "skipped": 2 }
}
```

失败结果包含 `error.message` 与 `error.stack`，用于 `TestCase` 的失败详情。

## 4. 实施方案

### 4.1 依赖与数据结构

在 `src/plugins/npm/parser.rs` 内用 `serde_json::Value` 解析（依赖已存在），
避免引入新 crate。定义私有辅助结构或直接按 `Value` 索引遍历。

### 4.2 JSON 检测与解析

新增 `parse_playwright_json(&self, text: &str) -> Option<ParsedTestOutput>`：

- 检测条件：`serde_json::from_str::<Value>(text)` 成功，且顶层同时含
  `suites`（数组）与 `stats`（含 `expected`/`unexpected`/`skipped`）字段。
- 遍历 `suites[].title` → `specs[].title` → `tests[]`，测试名拼接为
  `suite › spec (projectName)`。
- 状态映射：`passed` → `TestStatus::Passed`，`failed`/`timedOut` →
  `TestStatus::Failed`，`skipped` → `TestStatus::Skipped`。
- 失败消息取自 `results[].error.message`，耗时取 `results[].duration`（毫秒）。
- 汇总优先使用 `stats`：`passed = expected`、`failed = unexpected`、
  `skipped = skipped`。
- 在 `TestOutputParser::parse_test_output` 中，于 Jest/Vitest 检测之前调用
  Playwright JSON 检测（JSON 输入不会被文本解析器误判）。

### 4.3 命令发现规则（`src/discover/rules.rs`）

在 `NODE_RULES` 与 `RULES` 增加：

```text
pattern: r"^(?:playwright|npx playwright)\s+test"
tech_stack: TechStack::Npm
subcommand_template: "run playwright test"
```

同时支持 `npm run test:e2e` 等 script 形式（由现有 fallback 规则覆盖）。
`prefixes` 增加 `"playwright"`。

### 4.4 分析器命令构建

`NpmAnalyzer::build_test_command` 当前默认拼 `npm test`。当用户通过发现规则
得到子命令 `run playwright test` 时，透传即可生成 `npm run playwright test`
（需项目 script 中存在），或 `npx playwright test`。方案阶段需确认采用哪种
调用方式：
- 方案 A（推荐）：`analyzer playwright test` → `npx playwright test --reporter=json`，
  在 `build_command` 中对 `playwright` 前缀追加 `--reporter=json`。
- 方案 B：依赖项目 script `test:e2e`，不强制 reporter。

采用方案 A，保证拿到稳定 JSON 输出。

### 4.5 测试

- 单元测试：最小 Playwright JSON 样本（含 passed/failed/skipped）解析正确性。
- 单元测试：`error.message` 提取与项目名拼接。
- 发现规则测试：`analyzer rewrite "playwright test"` 命中。
- 集成测试（可选，环境允许时）：在带 Playwright 的项目上运行，断言测试报告。

## 5. 风险与注意事项

- JSON reporter 需通过 `--reporter=json` 显式指定，否则输出为文本，无法解析。
- 大项目 JSON 可能很大，注意 `OutputPostProcessor` 的 `max_lines`/
  `max_line_length` 不要截断 JSON（测试模式下应绕过行截断）。
- 与 Jest JSON 结构区分：Jest 顶层含 `testResults`，Playwright 含 `suites`+
  `stats`，检测条件互斥。
- Playwright 报告可能含 ANSI 进度条，走 JSON reporter 时通常无，但仍经
  ANSI 剥离处理。

## 6. 验收标准

1. `analyzer rewrite "playwright test"` 命中规则。
2. Playwright JSON 样本能解析出正确测试汇总与失败详情。
3. 现有 Jest/Vitest 测试报告测试无回归。
