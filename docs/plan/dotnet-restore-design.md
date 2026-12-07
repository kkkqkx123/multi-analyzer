# dotnet restore 支持设计方案

> 状态：下一阶段任务（待实现）
> 关联：`rtk-cmds-gap-analysis.md` 第五节
> 生态：.NET

## 1. 背景与目标

`dotnet restore` 负责还原 NuGet 依赖。其错误（包版本冲突、源不可达、
`NU*` 系列诊断）与 `dotnet build` 的 MSBuild 错误格式不同，当前仅
`DotnetAnalyzer` 的 build/test/format 解析被覆盖。目标是在不破坏现有
`dotnet` 插件的前提下，新增 restore 输出解析与命令发现规则。

优先级：**低**。`dotnet build` 已隐式执行 restore 并捕获大部分相关问题，
本方案用于显式 `dotnet restore` 场景的完整覆盖。

## 2. 现状分析

- 分析器：`src/plugins/dotnet/analyzer.rs::DotnetAnalyzer`，`TechStack::Dotnet`。
- 解析器：`src/plugins/dotnet/parser.rs`，当前支持：
  - MSBuild 错误 `file(line,col): error CODE: message [project]`
  - 无列号 MSBuild 错误
  - `dotnet format` 诊断（style/whitespace）
  - `dotnet test` 测试结果
- 发现规则：`DOTNET_RULES` 与 `RULES` 中 `^dotnet\s+(build|test|format)`，
  以及 fallback `^dotnet\s+(\S+)`。
- `NU*` 诊断（如 `NU1101 Unable to find package`）当前未被专门解析。

## 3. 输出格式样本

```
Determining packages to restore from "/app/App.csproj"...
/app/App.csproj : error NU1101: Unable to find package Foo. No packages exist with this id in source(s): nuget.org
/app/App.csproj : warning NU1603: Bar 1.0.0 depends on Baz >= 2.0.0 but Baz 1.0.0 was resolved.
Failed to restore /app/App.csproj (in 1.2 sec).
```

关键特征：
- 严重级别为 `error`/`warning`，代码为 `NU\d{4}`。
- 位置形如 `path(:line,col)? :`，部分行无行列号。
- 消息为冒号后的自然语言，可能含 `(s): nuget.org` 等后缀。

## 4. 实施方案

### 4.1 解析器扩展（`src/plugins/dotnet/parser.rs`）

新增 `parse_nuget_diagnostic(&self, line: &str) -> Option<Issue>`：

- 正则：`^(.+?)(?:\((\d+)(?:,(\d+))?\))?\s*:\s*(error|warning)\s+(NU\d{4})\s*:\s*(.+?)\s*$`
- 严重级别：`error` → `IssueLevel::Error`，`warning` → `IssueLevel::Warning`。
- `code`：`NU1101` 等。
- 位置：有行列号则填 `Location`，无则仅填 `file`，行列号留空。
- 消息：捕获组 6，去掉尾部空白。
- 在 `parse_line` 分发链中，于 MSBuild 解析之后、format 解析之前调用，
  避免与 `file(line,col): error CODE:` 通用格式冲突（NU 代码作为二次尝试即可）。

### 4.2 发现规则（`src/discover/rules.rs`）

在 `DOTNET_RULES` 与 `RULES` 的 dotnet 规则中增加 `restore`：

```text
pattern: r"^dotnet\s+(restore|build|test|format)"
subcommand_template: "{1}"
```

由于当前 fallback `^dotnet\s+(\S+)` 已能匹配 `restore`，此步主要是显式化
并避免未来规则收紧时遗漏。

### 4.3 分析器行为

`DotnetAnalyzer::create_command_builder` 已将 `subcommand` 原样透传给
`dotnet`，因此 `analyzer dotnet restore` 无需改动即可执行 `dotnet restore`。
需在 `name()`/`supported_commands()` 中确认 `restore` 已被声明：
当前 `supported_commands()` 为 `["dotnet","msbuild","csharp"]`，无需列出
子命令；restore 作为 `dotnet` 的子命令按上述规则处理。

### 4.4 测试

- 单元测试：`parse_nuget_diagnostic` 覆盖有/无行列号、error/warning、多源后缀。
- 集成测试：`tests/dotnet_integration_tests.rs` 增加 `dotnet restore` 用例
  （使用含不存在包的临时项目，断言捕获 `NU1101`）。
- 发现规则测试：`analyzer rewrite "dotnet restore --force"` 输出
  `analyzer dotnet "restore" --force`。

## 5. 风险与注意事项

- NuGet 输出可能含 ANSI 颜色码，依赖现有 `OutputPostProcessor` 的 ANSI 剥离。
- 与 MSBuild 通用错误格式存在重叠：必须以 `NU\d{4}` 代码作为区分条件，
  避免把普通编译错误误判为 NuGet 诊断。
- 无项目文件环境下 `dotnet restore` 会报 `MSB1003`，属于 MSBuild 错误，
  由现有解析器处理即可。

## 6. 验收标准

1. `analyzer rewrite "dotnet restore"` 命中规则并输出正确命令。
2. `analyzer dotnet restore` 能解析 `NU*` 诊断并计入报告。
3. 现有 `dotnet build/test/format` 测试全部通过，无回归。
