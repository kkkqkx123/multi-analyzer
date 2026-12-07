# RTK 命令覆盖差距分析

> 更新日期: 2026-06-25（本轮同步至当前代码状态）
> 基准: `ref/rtk-develop/src/cmds/` vs 当前 `src/plugins/`
> 前置文档: `docs/ref/rtk-cmds-analysis.md`

---

## 一、现状概述

项目现已覆盖 8 个生态、24 个已注册分析器。相比本文档初稿（当时仅
Cargo/NPM/Mypy 三个插件，15 个分析器），下列此前标记"缺失"的命令均已落地：

| 命令 | 初稿状态 | 当前状态 | 实现位置 |
| ---- | -------- | -------- | -------- |
| `cargo nextest` | 缺失 | **已实现** | `plugins/cargo/analyzer.rs::nextest()` + `TechStack::Nextest` 注册 |
| `ruff` | 缺失 | **已实现** | `plugins/python/ruff/` |
| `prettier` | 缺失 | **已实现** | `plugins/npm/parser.rs::parse_prettier_line_with_context` |
| `next build` | 缺失 | **已实现** | `plugins/npm/parser.rs::parse_next_build_pair` |
| `dotnet format` | 缺失 | **已实现** | `plugins/dotnet/parser.rs` + `DOTNET_RULES` |

RTK `cmds/` 中 `system/`、`cloud/`、`git/` 三个生态（~25 命令）属于 CLI
输出压缩场景，超出"构建错误分析"范畴，不引入。

---

## 二、命令覆盖对照表

### Rust

| RTK 命令 | 当前项目 | 状态 |
| -------- | -------- | ---- |
| `cargo build` / `check` / `clippy` | `cargo` 插件 | 已覆盖 |
| `cargo test` / `nextest` | `cargo` 插件 + 独立 `Nextest` 分析器 | 已覆盖 |
| `cargo install` | -- | 非构建错误分析范畴 |

### Go

| RTK 命令 | 当前项目 | 状态 |
| -------- | -------- | ---- |
| `go build` / `test` / `vet` / `fmt` | `go` 插件 | 已覆盖 |
| `gofmt` | `go` 插件（自动检测） | 已覆盖 |
| `golangci-lint` | `go` 插件（自动检测） | 已覆盖 |

### .NET

| RTK 命令 | 当前项目 | 状态 |
| -------- | -------- | ---- |
| `dotnet build` / `test` | `dotnet` 插件 | 已覆盖 |
| `dotnet format` | `dotnet` 插件 | 已覆盖 |
| `dotnet restore` | -- | **待补充（见第五节）** |

### Ruby

| RTK 命令 | 当前项目 | 状态 |
| -------- | -------- | ---- |
| `rspec` / `rubocop` / `rake` / `rails` | `ruby` 插件 | 已覆盖 |

### JavaScript / TypeScript

| RTK 命令 | 当前项目 | 状态 |
| -------- | -------- | ---- |
| `tsc` / `eslint` / `jest` / `vitest` | `npm` 插件（格式自动检测） | 已覆盖 |
| `npm` / `pnpm` / `yarn` | `npm` 插件 | 已覆盖 |
| `prettier` / `next build` | `npm` 插件 | 已覆盖 |
| `playwright` | -- | **待补充（见第五节）** |
| `prisma` | -- | **待补充（见第五节）** |

### Python

| RTK 命令 | 当前项目 | 状态 |
| -------- | -------- | ---- |
| `mypy` / `pytest` / `ruff` | 各自插件 | 已覆盖 |
| `black` / `ty` | 各自插件 | 已覆盖（超出 RTK 基线） |
| `pip` | -- | 非构建错误分析范畴 |

### JVM

| RTK 命令 | 当前项目 | 状态 |
| -------- | -------- | ---- |
| `gradlew` / `mvn` | `gradle` / `maven` 插件 | 已覆盖 |

---

## 三、核心架构增强状态

| 增强项 | 位置 | 状态 |
| ------ | ---- | ---- |
| ParseResult 三态降级 | `core/parser.rs` | 已实现 |
| 配置系统 | `config/` | 已实现（本轮补全校验/别名/二进制层/环境变量） |
| CommandBuilder | `core/command.rs` | 已实现 |
| 流式过滤与执行 | `core/stream.rs` | 已实现（本轮接入路径/URL 压缩） |
| Tee 系统 | `config/tee_writer.rs` | 已实现 |
| Verbosity 三级 | `core/types.rs` | 已实现 |
| 指标跟踪 tracking | `core/tracking.rs` | 已实现并接入 CLI（`stats` 子命令） |
| 声明式规则系统 | `discover/rules.rs` | 部分实现：静态规则表数据化；parser 内仍有格式检测 |
| 输入源抽象 (LogProvider) | `--log-file` | 部分实现：仅本地日志文件，无 CI/远程日志源 |
| 输出压缩 | `core/utils.rs` | 部分实现：ANSI/TUI + 本轮新增路径/URL 缩短 |

---

## 四、本轮已修复的不一致项

| 问题 | 修复 |
| ---- | ---- |
| Ruby 声明支持 `rake`/`rails` 但发现规则缺失 | `discover/rules.rs` 增加 rake/rails 规则 |
| MSVC 规则匹配 `cl.exe` 但别名写 `cl` | 规则 pattern 兼容裸 `cl` |
| `npm type-check` 与 `typecheck` 命名不一致 | 规则表同时接受两种写法 |
| `TechStack::Nextest` 无独立分析器 | 注册 `CargoAnalyzer::nextest()` 实例 |

---

## 五、待补充命令与下一阶段任务

以下三个命令仍有真实需求，已分别产出独立设计方案，作为下一阶段任务：

| 命令 | 生态 | 方案文档 | 优先级 |
| ---- | ---- | -------- | ------ |
| `dotnet restore` | .NET | `docs/plan/dotnet-restore-design.md` | 低 |
| `playwright` | JS/TS | `docs/plan/playwright-design.md` | 低 |
| `prisma` | JS/TS | `docs/plan/prisma-design.md` | 低 |

RTK 的 `system/`、`cloud/`、`git/` 生态整体不属于本项目范畴，持续排除。
