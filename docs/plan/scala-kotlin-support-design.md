# Scala / Kotlin（JVM 系语言）支持设计方案

> 目标项目：`multi-analyzer`（Rust 实现的多语言构建/检查错误分析器）
> 文档状态：设计定稿 + 已实现（见文末「实施记录」）

---

## 1. 背景与问题

`multi-analyzer` 通过「命令分类 → 执行构建工具 → 解析输出 → 生成报告」的流水线，为多种语言生态提供统一的错误分析能力。当前已支持 Rust、Node.js、Python、Java、Go、.NET、Ruby、C++ 共 8 个生态、24 个分析器实例（见 `AGENTS.md`）。

其中 JVM 生态目前**只有 Java**：

- `MavenAnalyzer`（`mvn`），解析 `[ERROR] /path/File.java:[10,5] error: ...`
- `GradleAnalyzer`（`gradle`/`gradlew`），解析 `/path/File.java:10: error: ...`

但 JVM 平台上的**主流语言其实是 Kotlin 和 Scala**（Android、后端服务、大数据等大量使用）。当前分析器对它们的支持是**间接且不完整**的：

1. Gradle 的 parser 虽然把 `.kt`/`.scala` 也当作源文件识别（`gradle/parser.rs::is_source_file`），但只是「顺带」解析路径，Kotlin/Scala 编译器特有的诊断格式无法被正确归一化。
2. Maven 的 parser 只按 Java 的 `[line,col]` 形式解析，无法处理 Kotlin Maven 插件 / Scala Maven 插件输出的诊断。
3. `kotlinc`、`scalac`、`sbt`、`scala-cli` 这些「编译器 / 原生构建工具直驱」的命令**完全没有对应的技术栈与分类规则**，`analyzer run "sbt compile"` 会直接报「no matching rule」。

因此本方案要补充 **Kotlin** 与 **Scala** 两个一等公民技术栈。

---

## 2. 现状分析（与实现强相关的事实）

### 2.1 插件扩展点（`AGENTS.md`「Extending with New Plugins」）

新增一个语言生态需要四处改动：

1. `src/core/types.rs`：在 `TechStack` 枚举增加变体，并在 `as_str()` / `FromStr` 中登记。
2. `src/plugins/<lang>/`：实现 `BuildAnalyzer`（必要时 `TestAnalyzer`）与 `OutputParser`。
3. `src/plugins.rs::create_registry()`：注册分析器实例。
4. `src/discover/rules.rs`：新增命令分类规则（同时登记到 `RULE_SETS` 与扁平 `RULES` 表）。

此外 `src/main.rs::show_help()` 需要补充帮助信息。

### 2.2 关键 trait 契约

- `BuildAnalyzer`（`core/analyzer.rs`）
  - `tech_stack() -> TechStack`、`supported_commands() -> Vec<&str>`、`name()`（默认取 `tech_stack().as_str()`）
  - `analyze(&self, options: &AnalyzeOptions) -> Result<AnalysisResult, AnalyzerError>`：内部通常 `run_analyzer(&builder, &parser, options)`
  - `parser() -> &dyn OutputParser`、`as_any()`
  - `as_test_analyzer() -> Option<&dyn TestAnalyzer>`（可选）
- `OutputParser`（`core/parser.rs`）：`parse(&self, output: &str) -> ParseResult<Vec<Issue>>`，返回值用 `ParseResult::Full(issues)` 表示结构化解析成功。
- `PluginRegistry::check_applicable`（`core/analyzer.rs`）对未显式列出的栈默认 `Ok`，因此**不需要**为新栈添加文件存在性检查（保持宽松，符合 Python 等栈的做法）。
- `run_analyzer`（`core/stream.rs`）统一负责：命令执行（流式）、ANSI 剥离、tee、`parse_and_analyze`、`command_failed` 兜底。

### 2.3 命令分类引擎（`discover/`）

- `classify_command_inner`（`discover/registry.rs`）遍历扁平 `rules::RULES`，对每条规则用 `(?i)` 编译正则，命中第一条即返回 `(tech_stack, subcommand, extra_args)`；`subcommand_template` 通过 `{1}`、`{2}` 引用捕获组。
- 规则同时存在于两处：`RULE_SETS`（按 category 分组，供 `classify_by_category` 使用）与扁平 `RULES`（供默认分类使用）。**两处必须保持同步**，否则分类行为不一致。
- `main.rs` 中 `run`/`rewrite` 子命令即调用 `rewrite_command_with_config`。

### 2.4 现有 parser 的可复用范式

`MavenParser` / `GradleParser` 已经示范了「逐行扫描 + 去重 + 跳过样板行 + 续行归并」的成熟写法（`HashSet` 精确去重、跳过 `symbol:`/`location:` 续行、剔除 `BUILD FAILED` 噪声等）。新 parser 应沿用同一范式，保证风格一致、避免误报。

---

## 3. 真实诊断输出格式（实测）

为保证 parser 贴合真实输出，本节记录在本仓库实测得到的格式（工具链安装方式见第 8 节）。

### 3.1 Kotlin —— `kotlinc`

```
src/Main.kt:6:18: error: initializer type mismatch: expected 'kotlin.Int', actual 'kotlin.String'.
    val n: Int = "not an int"
                 ^^^^^^^^^^^^
src/Main.kt:7:19: error: argument type mismatch: actual type is 'kotlin.Int', but 'kotlin.String' was expected.
    println(greet(42))
                  ^^
```

```
src/Warn.kt:5:13: warning: 'fun oldGreet(s: String): String' is deprecated. use newGreet instead.
    println(oldGreet("x"))
            ^^^^^^^^
```

要点：

- 单行诊断格式：`<file>:<line>:<col>: error|warning: <message>`
- 紧随其后的「源码行」「`^^^` 插入符行」属于上一条诊断的上下文，需**跳过**，不能重复计入。
- `kotlinc` 退出码：有错误 → 非 0（实测 1）。
- **Gradle Kotlin 插件（KGP）** 在 Gradle 日志里可能输出 `e: file:///path/Main.kt:6:18 <message>` 或旧版 `e: /path/Main.kt: (6, 18): <message>`、warning 用 `w:` 前缀。为增强鲁棒性，KotlinParser 也兼容该变体（见 5.2）。

### 3.2 Scala —— `scalac`（2.13.x）

```
src/main/scala/App.scala:5: error: type mismatch;
 found   : String("not an int")
 required: Int
    val n: Int = "not an int"
                 ^
src/main/scala/App.scala:6: error: type mismatch;
 found   : Int(42)
 required: String
    println(greet(42))
                  ^
2 errors
```

要点：

- 单行诊断格式：`<file>:<line>: error|warning: <message>`（注意：**scalac 2.13 只给行号，不给列号**）。
- 后续 ` found :`、` required:`、源码行、`^` 行均为续行，需归并/跳过。
- 结束行 `N errors` / `N warnings` 是汇总行，不是诊断。
- `scalac` 退出码：有错误 → 非 0（实测 1）。
- **sbt** 会把 scalac 的原始输出逐行加 `[error]` / `[warn]` 前缀，例如 `[error] /path/App.scala:5: type mismatch;`。ScalaParser 需剥离此前缀后按同一逻辑解析。

---

## 4. 总体方案

### 4.1 定位：两条分析路径并存

| 路径 | 适用场景 | 使用技术栈 | Parser |
| ---- | -------- | ---------- | ------ |
| **编译器直驱**（本方案新增） | 快速检查 / CI 单文件或纯源码目录；无 Gradle/sbt 依赖 | `Kotlin`（`kotlinc`）、`Scala`（`scalac` / `scala-cli` / `sbt`） | `KotlinParser` / `ScalaParser` |
| **构建工具驱动**（已有） | 完整工程构建（含依赖、插件） | `Gradle` / `Maven` | 现有 `GradleParser` / `MavenParser`（已识别 `.kt`/`.scala` 路径） |

两条路径互补：新增技术栈专注「编译器 / 原生 JVM 构建工具」直驱，构建工具驱动的工程仍走原有 Gradle/Maven 栈。

### 4.2 新增两套插件

- `src/plugins/kotlin.rs` + `kotlin/{analyzer.rs, parser.rs}`
- `src/plugins/scala.rs` + `scala/{analyzer.rs, parser.rs}`

### 4.3 命令程序选择策略（自适应）

Kotlin/Scala 的真实工具链不止一个可执行程序。`create_command_builder` 采用「首 token 自适应」策略：

- Kotlin 默认程序 `kotlinc`；若 `subcommand` 首 token 为 `kotlin` / `kotlinc` / `gradle` / `gradlew` / `mvn`，则以该 token 作为程序。
- Scala 默认程序 `scalac`；若首 token 为 `scala` / `scalac` / `sbt` / `scala-cli` / `gradle` / `gradlew` / `mvn`，则以该 token 作为程序。

这样 `analyzer kotlin "src/Main.kt -d out"`（默认 kotlinc）与 `analyzer scala "sbt compile"`（自动切到 sbt）都能工作，无需拆多个技术栈。

### 4.4 测试分析（TestAnalyzer）

编译器直驱（`kotlinc`/`scalac`）不执行测试，因此 `KotlinAnalyzer`/`ScalaAnalyzer` **不实现** `TestAnalyzer`（`as_test_analyzer()` 返回 `None`）。涉及 `test` 子命令的场景（`sbt test`、`gradle test`）建议走现有 `Gradle`/`Maven` 栈（其测试输出解析已成熟）。若后续需要直驱场景的测试分析，可再扩展 `TestOutputParser`（非本次范围）。

---

## 5. Parser 设计

设计原则与现有 Java parser 一致：**逐行扫描、状态机归并续行、精确去重、剔除汇总/样板行**，只产出真实诊断，避免噪声。

### 5.1 数据落点

- 每条诊断 → `Issue { level, message, location{file_path, line, column}, code? }`
- `IssueLevel::Error` / `Warning`。

### 5.2 `KotlinParser`

解析两类行：

1. **kotlinc 标准格式**：`^(?P<file>[^:]+\.kt):(?P<line>\d+):(?P<col>\d+):\s*(?P<level>error|warning):\s*(?P<msg>.*)$`
   - `file` 形如 `src/Main.kt`（相对路径）。
2. **Gradle KGP 前缀格式（兼容）**：
   - `e: file:///abs/Main.kt:6:18 <message>`（新）
   - `e: /abs/Main.kt: (6, 18): <message>`（旧）
   - `w:` 前缀表示 warning。

跳过：紧随诊断的源码行、`^^^` caret 行、空行、`info:` 行（版本信息）。精确去重：`(level, file, line, col, message)` 相同者只保留一条。

### 5.3 `ScalaParser`

1. **scalac 格式**：`^(?P<file>[^:]+\.scala):(?P<line>\d+):\s*(?P<level>error|warning):\s*(?P<msg>.*)$`
   - 可选尾部 `:col` 也兼容（`file:line:col: error:`）。
2. **sbt 前缀格式（兼容）**：先剥离行首 `[error] ` / `[warn] ` / `[warning] `，再按 scalac 逻辑解析；若剥离后非诊断行（如 `[error] (compile:compileIncremental) Compilation failed`）则跳过。
3. 续行（` found :`、` required:`、源码行、`^` 行）归并进上一条诊断的 `message` 或直接跳过；`N errors` / `N warnings` 汇总行跳过。

两套 parser 都提供 `#[cfg(test)]` 单元测试，覆盖「正常诊断 / 续行不重复 / 去重 / 汇总行忽略 / 前缀兼容」。

---

## 6. 命令分类规则（`discover/rules.rs`）

新增两个 category 的 `RuleSet`：`Scala`、`Kotlin`，并同步追加到扁平 `RULES`。

### 6.1 Kotlin

```text
^kotlinc\b\s*(.*)$                       -> TechStack::Kotlin, subcommand "{1}"
^kotlin\b\s+(?!(?:-version|-help))       -> TechStack::Kotlin, subcommand 余下参数
```

> `kotlin`（运行器）与 `kotlinc`（编译器）都映射到同一栈。`kotlinc -version`/`-help` 这类控制命令不作为分析目标（正则负向预查排除）。

### 6.2 Scala

```text
^scalac\b\s*(.*)$                        -> TechStack::Scala, subcommand "{1}"
^scala-cli\b\s*(.*)$                     -> TechStack::Scala, subcommand "scala-cli {1}"（自适应程序识别）
^(?:scala)\b\s+(.*\.scala.*)$            -> TechStack::Scala（scala 运行脚本/单文件）
^(?:sbt)\b\s*(.*)$                       -> TechStack::Scala, subcommand 余下参数
```

规则顺序：放在 `JAVA_RULES` 之后、`.NET` 之前，保证 `gradle`/`mvn` 原规则优先（Gradle/Maven 驱动的工程仍走原栈）。

---

## 7. 变更清单（文件级）

| 文件 | 变更 |
| ---- | ---- |
| `src/core/types.rs` | `TechStack` 新增 `Kotlin`、`Scala`；`as_str()`；`FromStr`（别名 `kotlin`/`kotlinc`、`scala`/`scalac`/`sbt`/`scala-cli`） |
| `src/plugins.rs` | `pub mod kotlin; pub mod scala;`，注册 `KotlinAnalyzer::new()`、`ScalaAnalyzer::new()` |
| `src/plugins/kotlin.rs` | 模块导出 |
| `src/plugins/kotlin/analyzer.rs` | `KotlinAnalyzer` 实现 `BuildAnalyzer` |
| `src/plugins/kotlin/parser.rs` | `KotlinParser` 实现 `OutputParser`（+ 单测） |
| `src/plugins/scala.rs` | 模块导出 |
| `src/plugins/scala/analyzer.rs` | `ScalaAnalyzer` 实现 `BuildAnalyzer` |
| `src/plugins/scala/parser.rs` | `ScalaParser` 实现 `OutputParser`（+ 单测） |
| `src/discover/rules.rs` | 新增 `KOTLIN_RULES`、`SCALA_RULES`；加入 `RULE_SETS` 与扁平 `RULES` |
| `src/main.rs` | `show_help()` 增加 kotlin/scala 说明与示例 |
| `AGENTS.md` | 插件表补充 Kotlin / Scala 两行 |
| `tests/data/fixtures/kotlin-project/` | 真实 Kotlin 工程 fixture（含 `Broken.kt`） |
| `tests/data/fixtures/scala-project/` | 真实 Scala 工程 fixture（含 `Broken.scala`） |
| `tests/kotlin_integration_tests.rs` | 分类 + 解析 + e2e（真实调用 kotlinc） |
| `tests/scala_integration_tests.rs` | 分类 + 解析 + e2e（真实调用 scalac） |

---

## 8. 工具链与 e2e 验证

### 8.1 工具链安装（本环境实测）

- JDK：已存在 `openjdk 17.0.1`（`/opt/cloud/devTools/java/jdk-17`）。
- Rust：`rustc/cargo 1.100.1`（通过 `rustup` + 中科大 `RUSTUP_DIST_SERVER` 安装）。
- Maven：`apache-maven-3.9.9`（已存在），并配置华为云镜像 `~/.m2/settings.xml`。
- Kotlin 编译器：`kotlin-compiler-embeddable 2.0.21` + `kotlin-stdlib`、`kotlin-reflect`、`kotlin-script-runtime`、`kotlin-daemon-embeddable`、`kotlinx-coroutines-core-jvm 1.8.1`、`trove4j 1.0.20200330`、`annotations 24.1.0`，封装为 `/usr/local/bin/kotlinc`。
- Scala 编译器：`scala-compiler/library/reflect 2.13.14`，封装为 `/usr/local/bin/scalac`。
- 组件均来自华为云 Maven 镜像（`https://repo.huaweicloud.com/repository/maven/`）。

### 8.2 e2e 测试策略（真实数据）

沿用现有 `tests/gradle_integration_tests.rs` 的范式：

1. `is_command_available("kotlinc"/"scalac")` 检测工具链，缺失则 **skip**（打印 Skip 原因），保证在无工具链环境不失败。
2. 对 fixture 中故意含错的源文件执行真实编译，捕获**真实输出**。
3. 用 parser 解析，断言：错误条数、级别、文件、行/列、关键消息。
4. `save_raw_output(...)` 落盘原始输出到 `tests/data/raw_output/`；`generate_report(...)` 生成 Markdown 报告到 `tests/data/reports/` —— 作为「产生输出」的物证。
5. 额外用 `env!("CARGO_BIN_EXE_analyzer")` 跑一次 **CLI 端到端**（`analyzer kotlin/scala ... --format json`），验证「分类→执行→解析→报告」全链路。

---

## 9. 边界与非目标

- 不实现 Kotlin/Scala 的**测试分析**（TestAnalyzer）；测试场景继续走 Gradle/Maven。
- 不引入新三方 crate（仅用已有的 `regex`）。
- 不改动现有 Gradle/Maven 行为；新规则排在 Java 规则之后，互不干扰。
- 不做 Gradle/sbt 工程级依赖解析；那是 Gradle/Maven 栈的职责。

---

## 10. 验收标准

1. `cargo build` 通过，无新增 warning。
2. `cargo test` 全绿（含 `kotlin_integration_tests`、`scala_integration_tests`，工具链可用时执行真实编译断言）。
3. `analyzer rewrite "kotlinc src/Main.kt"` 输出 `analyzer kotlin "..."`；`rewrite "sbt compile"` 输出 `analyzer scala "..."`。
4. e2e 真实编译含错 fixture，解析出预期错误，raw output 与 report 成功落盘。
5. 生成的 patch 可干净应用到 origin/main。

---

## 11. 实施记录

- [x] 工具链安装（Rust / JDK / kotlinc / scalac / Maven 镜像）
- [x] `TechStack` 增 Kotlin / Scala
- [x] Kotlin 插件（analyzer + parser）
- [x] Scala 插件（analyzer + parser）
- [x] discover 规则（RULE_SETS + RULES）
- [x] CLI 帮助
- [x] fixtures + 集成/e2e 测试
- [x] `cargo build` / `cargo test` 验证
- [x] 生成 patch
