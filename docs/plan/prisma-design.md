# Prisma 支持设计方案

> 状态：下一阶段任务（待实现）
> 关联：`rtk-cmds-gap-analysis.md` 第五节
> 生态：JavaScript / TypeScript（Node.js）

## 1. 背景与目标

Prisma CLI（`prisma migrate`、`prisma validate`、`prisma generate`）在 schema
校验、迁移失败时输出特有的错误格式（含 ASCII art 装饰与 `Error: P\d{4}`
错误码）。当前 `npm` 插件未覆盖。目标：新增 Prisma 输出解析，剥离装饰并
提取结构化错误。

优先级：**低**。ORM 相关错误频次较低，且部分可通过 `npm run` script 透传。

## 2. 现状分析

- 复用 `src/plugins/npm/` 的 `NpmAnalyzer` 与 `NpmParser`。
- `NpmParser` 已有 ESLint/tsc/Prettier/audit/Jest/Vitest/next build 的多格式
  自动检测链，新增 Prisma 需插入一条检测分支。
- 需使用 `filter_tui_frame_lines` / `strip_ansi` 处理 ASCII art 边框。

## 3. 输出格式样本

```
Error: P1001

Can't reach database server at `localhost:5432`

Please make sure your database server is running at `localhost:5432`.

Error: P4000

Introspection failed: The database schema is not healthy:

  - The `User` table has a column `email` with a type Prisma does not support.
```

关键特征：
- `Error: P\d{4}` 独占一行，错误码大写 P + 4 位数字。
- 错误码后空行，接着为消息段落（可能多行，含反引号标识符）。
- 可能存在多个错误块。

## 4. 实施方案

### 4.1 解析器扩展（`src/plugins/npm/parser.rs`）

新增 `parse_prisma_errors(&self, lines: &[&str]) -> Vec<Issue>`：

- 扫描每一行，匹配 `^Error:\s*(P\d{4})\s*$`，定位错误块起点。
- 起点后收集连续非空行作为消息（跳过纯装饰行：`─`、`│`、`╭`、`╰` 等，
  复用 `is_tui_border_line`）。
- 消息首行作为 `Issue.message`，后续行拼接到消息体（换行分隔）。
- `code` 设为 `P1001` 等，`IssueLevel::Error`。
- 位置：Prisma 通常无 `file:line`，留空；若消息含 `(file:line)` 形式则提取。
- 在 `parse()` 主循环中，于通用格式之前调用（Prisma 块以 `Error: P` 起始，
  与 ESLint 的 `line:col error` 格式不冲突）。

### 4.2 命令发现规则（`src/discover/rules.rs`）

在 `NODE_RULES` 与 `RULES` 增加：

```text
pattern: r"^(?:prisma|npx prisma)\s+(migrate|validate|generate|db\s+push)"
tech_stack: TechStack::Npm
subcommand_template: "run prisma {1}"
prefixes: &["prisma", "npx"]
```

同时支持 `npx prisma ...` 与 `pnpm prisma ...`（后者由 pnpm 通配规则覆盖）。
`subcommand_template` 采用 `run prisma {1}` 以便 `NpmAnalyzer` 透传生成
`npm run prisma ...`（需项目 script）；或直接 `npx prisma {1}`。方案阶段
推荐后者以保证命令可执行，见 4.3。

### 4.3 分析器命令构建

- 若采用 `npx prisma`：`NpmAnalyzer::build_command` 对以 `prisma` 或
  `npx prisma` 开头的子命令，规范化为 `npx prisma <rest>`，无需项目 script。
- 推荐方案：`analyzer prisma validate` → `npx prisma validate`。
- 若项目使用 pnpm，则 `analyzer prisma validate` 解析为 `TechStack::Pnpm`
  时应生成 `pnpm exec prisma validate`；需在 `NpmAnalyzer` 按 `package_manager`
  分支处理。

### 4.4 ASCII art 装饰处理

- 复用 `OutputPostProcessor` 的 TUI 边框过滤（`strip_tui_frames`）剥离
  `─`、`│`、`╭` 等边框行。
- 对残留的 ASCII art（如箭头、感叹号符号），在 `parse_prisma_errors` 中
  用正则清理非文本符号。

### 4.5 测试

- 单元测试：`Error: P1001` 单错误块解析。
- 单元测试：多错误块 + ASCII art 装饰的解析与清理。
- 单元测试：含 `file:line` 的提示位置提取。
- 发现规则测试：`analyzer rewrite "prisma migrate dev"` 命中。
- 集成测试（可选）：使用含无效 schema 的 Prisma 项目，断言捕获 `P*` 错误。

## 5. 风险与注意事项

- Prisma 错误码语义多样（P1xxx 连接、P2xxx 迁移、P4xxx schema），
  解析层统一按 `P\d{4}` 处理即可，无需逐码建模。
- 迁移输出可能含 SQL 语句与堆栈，消息体较长，注意报告中的截断策略
  不要丢失错误码。
- 与 tsc/ESLint 输出区分：`Error: P` 前缀是强特征，冲突概率低。
- 部分 Prisma 命令会写文件（`prisma generate`），属正常行为，解析器只读输出。

## 6. 验收标准

1. `analyzer rewrite "prisma validate"` 命中规则。
2. Prisma 样本输出的错误码与消息被正确解析，ASCII art 被剥离。
3. 多错误块场景全部捕获。
4. 现有 npm/tsc/ESLint 测试无回归。
