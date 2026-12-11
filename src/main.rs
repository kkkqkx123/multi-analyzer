//! Analyzer - Multilingual Build Tool Error Analyzer
//!
//! Usage: analyzer run "<shell command>" [options]
//!
//! The only analysis entry point is `run`: the raw shell command is either
//! classified automatically by the discover engine, or the tech stack is
//! given explicitly with `--stack` to bypass classification.
//!
//! Examples:
//!   analyzer run "cargo check"
//!   analyzer run "npm run typecheck"
//!   analyzer run --stack cmake "--build build" --log-file /tmp/zlm_build_warn.log

use std::env;
use std::path::Path;

// Reuse the library crate instead of recompiling its modules into the binary.
// Recompiling via `mod` made every `pub` item a private, "dead" symbol inside
// the bin, which produced spurious `never used` warnings.
use analyzer::{
    config,
    core::{
        self, AnalysisResult, AnalyzeOptions, ReporterFactory, SubCommand, TechStack, TestOptions,
        Verbosity,
    },
    discover, plugins,
};

/// Exit code used when the command line itself is malformed (unknown
/// subcommand/tech stack, missing argument, unknown option).
const EXIT_USAGE: i32 = 2;
/// Exit code used when analysis or the underlying tool command failed.
const EXIT_FAILURE: i32 = 1;

fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        show_help();
        std::process::exit(EXIT_USAGE);
    }

    // Management subcommands do not need configuration loading.
    if args[1] == "config" {
        handle_config(&args);
        return;
    }

    if args[1] == "stats" {
        handle_stats(&args);
        return;
    }

    // Global control-flow flags.
    match args[1].as_str() {
        "--help" | "-h" => {
            show_help();
            std::process::exit(0);
        }
        "--version" | "-V" => {
            println!("analyzer {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        _ => {}
    }

    // `run` is the single analysis entry point. Direct `<tech-stack> <command>`
    // invocation has been removed: every analysis goes through the same
    // discovery + parse_arguments pipeline.
    if args[1] != "run" {
        eprintln!(
            "Error: unsupported subcommand '{}'. Direct '<tech-stack> <command>' \
             invocation has been removed.",
            args[1]
        );
        eprintln!("Use: analyzer run \"<shell command>\" [options]");
        eprintln!(
            "Or specify the stack explicitly: analyzer run --stack <stack> \
             \"<command>\" [options]"
        );
        eprintln!("Run 'analyzer --help' for details.");
        std::process::exit(EXIT_USAGE);
    }

    // Load configuration from file (global + project merge)
    let config = config::ConfigLoader::new().load();

    // Normalize `--opt=value` and concatenated short options before extracting
    // the optional --stack override so every downstream stage sees a single
    // canonical representation.
    let args = normalize_cli_args(args);

    match resolve_run_args(&args, &config) {
        Some(resolved) => {
            // Parse arguments (CLI overrides config)
            let (tech_stack, options) = parse_arguments(&resolved, &config);
            run_orchestrator(tech_stack, options, &config);
        }
        // resolve_run_args already reported the reason.
        None => std::process::exit(EXIT_FAILURE),
    }
}

/// Extract the optional `--stack <tech-stack>` override from a `run` argument
/// vector and return the remaining arguments.
///
/// The override must appear before the first positional (the command string).
/// Tokens after `--` are never inspected. Returns an error message when the
/// override is misplaced or lacks a value.
fn extract_stack_override(args: &[String]) -> Result<(Option<String>, Vec<String>), String> {
    let mut stack: Option<String> = None;
    let mut rest = Vec::with_capacity(args.len());
    let mut positional_seen = false;
    let mut passthrough = false;
    let mut i = 0;

    while i < args.len() {
        let arg = args[i].as_str();

        if passthrough {
            rest.push(arg.to_string());
            i += 1;
            continue;
        }
        if arg == "--" {
            passthrough = true;
            rest.push(arg.to_string());
            i += 1;
            continue;
        }

        if arg == "--stack" {
            if positional_seen {
                return Err("--stack must appear before the command".to_string());
            }
            match args.get(i + 1) {
                Some(value) => {
                    stack = Some(value.clone());
                    i += 2;
                    continue;
                }
                None => return Err("--stack requires a tech stack value".to_string()),
            }
        }

        if !arg.starts_with('-') {
            positional_seen = true;
        }
        rest.push(arg.to_string());
        i += 1;
    }

    Ok((stack, rest))
}

/// Resolve `analyzer run ...` into the direct-pipeline argument vector
/// `["analyzer", <tech-stack>, <command>, ...options]` consumed by
/// [`parse_arguments`].
///
/// Without `--stack` the raw command is classified by the discover engine.
/// With `--stack` classification is bypassed and the first positional argument
/// is used as the command string verbatim.
///
/// Returns `None` when resolution fails, after printing the reason to stderr.
fn resolve_run_args(args: &[String], config: &config::AppConfig) -> Option<Vec<String>> {
    let (stack_override, rest) = match extract_stack_override(&args[2..]) {
        Ok(result) => result,
        Err(message) => {
            eprintln!("Error: {}", message);
            std::process::exit(EXIT_USAGE);
        }
    };

    let (tech_stack, command, tail): (TechStack, String, Vec<String>) = match &stack_override {
        Some(raw_stack) => {
            let tech_stack = match raw_stack.parse::<TechStack>() {
                Ok(stack) => stack,
                Err(e) => {
                    eprintln!("Error: {}", e);
                    std::process::exit(EXIT_USAGE);
                }
            };
            // The first positional argument is the command string verbatim.
            // When only flags are given the command stays empty and the stack
            // must provide a default command (checked by parse_arguments).
            match rest.split_first() {
                Some((first, tail)) if !first.starts_with('-') => {
                    (tech_stack, first.clone(), tail.to_vec())
                }
                _ => (tech_stack, String::new(), rest),
            }
        }
        None => {
            let raw_cmd = match rest.first() {
                Some(cmd) if !cmd.starts_with('-') && !cmd.trim().is_empty() => cmd,
                _ => {
                    eprintln!(
                        "Error: 'run' requires a command, e.g. analyzer run \"cargo check\""
                    );
                    std::process::exit(EXIT_USAGE);
                }
            };
            // Expand configured aliases (e.g. `cc = "cargo check"`) on the raw
            // command before classification. Aliases only apply on the
            // auto-classification path; with --stack the command is verbatim.
            let expanded = config.expand_alias(std::slice::from_ref(raw_cmd));
            let raw_cmd = expanded.join(" ");
            let (tech_stack, subcommand, extra_args) = resolve_raw_command(&raw_cmd, config)?;
            // Fold extra rule-provided segments back into one command string.
            let mut command = subcommand;
            for extra in extra_args {
                command.push(' ');
                command.push_str(&extra);
            }
            (tech_stack, command, rest[1..].to_vec())
        }
    };

    // Rebuild the argv as the direct pipeline expects it, then append any
    // analyzer flags that followed the command string.
    let mut resolved = vec![args[0].clone(), tech_stack.as_str().to_string()];
    resolved.push(command);
    resolved.extend(tail.iter().cloned());

    Some(resolved)
}

/// Canonicalize analyzer argument forms before parsing.
///
/// Supports the common GNU-style spellings:
///   `--format=json`  -> `["--format", "json"]`
///   `-DDEBUG`        -> `["-D", "DEBUG"]`
///   `-I/usr/include` -> `["-I", "/usr/include"]`
///
/// Only known value-taking options are split. Unknown `--foo=bar` tokens are
/// left untouched so they can be forwarded to the underlying tool.
fn normalize_cli_args(args: Vec<String>) -> Vec<String> {
    let mut normalized = Vec::with_capacity(args.len());
    let mut passthrough = false;

    for arg in args {
        // Tokens after `--` are forwarded verbatim and must not be rewritten.
        if passthrough {
            normalized.push(arg);
            continue;
        }
        if arg == "--" {
            passthrough = true;
            normalized.push(arg);
            continue;
        }

        if let Some((flag, value)) = arg.split_once('=') {
            if flag.starts_with("--") && flag_takes_value(flag) && is_known_analyzer_flag(flag) {
                normalized.push(flag.to_string());
                normalized.push(value.to_string());
                continue;
            }
        }

        if !arg.starts_with("--") {
            if let Some(rest) = arg.strip_prefix("-D") {
                if !rest.is_empty() {
                    normalized.push("-D".to_string());
                    normalized.push(rest.to_string());
                    continue;
                }
            }
            if let Some(rest) = arg.strip_prefix("-I") {
                if !rest.is_empty() {
                    normalized.push("-I".to_string());
                    normalized.push(rest.to_string());
                    continue;
                }
            }
        }

        normalized.push(arg);
    }

    normalized
}

/// Shared classification step for `run`.
///
/// Only the first segment of a compound command is classified; the remaining
/// segments are reported so the caller knows they were dropped.
fn resolve_raw_command(
    raw_cmd: &str,
    config: &config::AppConfig,
) -> Option<(TechStack, String, Vec<String>)> {
    let segments = discover::lexer::split_on_operators(raw_cmd);
    let first = segments.first().map(String::as_str).unwrap_or(raw_cmd);

    let resolved = discover::rewrite_command_with_config(first, &config.commands);

    if resolved.is_none() {
        eprintln!(
            "Error: no matching rule for command: {}\n\
             Only build tool commands from supported tech stacks are supported \
             (e.g. \"cargo check\", \"npm run lint\", \"go vet ./...\").\n\
             Use 'analyzer run --stack <stack> \"<command>\"' to bypass classification.",
            first.trim()
        );
        return None;
    }

    if segments.len() > 1 {
        eprintln!(
            "Note: only the first segment was used; {} trailing segment(s) ignored.",
            segments.len() - 1
        );
    }

    resolved
}

fn handle_config(args: &[String]) {
    if args.len() < 3 {
        eprintln!("Error: missing config subcommand");
        eprintln!("Usage: analyzer config <show|init>");
        std::process::exit(EXIT_USAGE);
    }
    match args[2].as_str() {
        "show" => {
            if let Err(e) = config::AppConfig::show_config() {
                eprintln!("Error showing config: {}", e);
                std::process::exit(EXIT_FAILURE);
            }
        }
        "init" => {
            match config::AppConfig::create_default() {
                Ok(path) => {
                    println!("Created default config at: {}", path.display());
                }
                Err(e) => {
                    eprintln!("Error creating default config: {}", e);
                    std::process::exit(EXIT_FAILURE);
                }
            }
        }
        other => {
            eprintln!("Error: unknown config subcommand '{}'", other);
            eprintln!("Usage: analyzer config <show|init>");
            std::process::exit(EXIT_USAGE);
        }
    }
}

fn handle_stats(args: &[String]) {
    if args.len() > 2 && args[2] != "--reset" && args[2] != "reset" {
        eprintln!("Error: unknown stats option '{}'", args[2]);
        eprintln!("Usage: analyzer stats [--reset]");
        std::process::exit(EXIT_USAGE);
    }

    let reset = args.len() > 2;
    if reset {
        core::tracking::reset();
        println!("Tracking data reset.");
        return;
    }

    let tracking_summary = core::tracking::stats().summary();
    if tracking_summary.contains("0 total") {
        println!("No analysis runs recorded yet.");
    } else {
        println!("Analysis Tracking Statistics:");
        println!("{}", tracking_summary);
        println!();
        println!("Per-run detail:");
        for (i, r) in core::tracking::records().iter().enumerate() {
            let exit = r
                .exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "?".to_string());
            println!(
                "  [{}] {} | {} | exit={} | {}ms | {} issues | {}",
                i + 1,
                r.tech_stack,
                r.command,
                exit,
                r.duration_ms,
                r.issue_count,
                if r.success { "ok" } else { "FAILED" }
            );
        }
        println!();
        println!("Usage: analyzer stats [--reset]");
    }
}

fn run_orchestrator(tech_stack: TechStack, options: AnalyzeOptions, config: &config::AppConfig) {
    // Creating a plug-in registry
    let registry = plugins::create_registry();

    // Get the corresponding analyzer
    let analyzer = match registry.get(tech_stack) {
        Some(a) => a,
        None => {
            eprintln!("Error: Unknown tech stack '{}'", tech_stack.as_str());
            eprintln!("Supported: {}", registry.list().join(", "));
            std::process::exit(EXIT_FAILURE);
        }
    };

    // Check if analyzer is applicable for this project
    if let Err(e) = registry.check_applicable(tech_stack, Path::new(".")) {
        eprintln!("Warning: {}", e);
    }

    // Print supported commands for this analyzer
    if !options.verbosity.is_minimal() {
        eprintln!(
            "Supported commands: {}",
            analyzer.supported_commands().join(", ")
        );
    }

    // Check if this is a test command
    let is_test_command = is_test_subcommand(&options.subcommand);

    // Print subcommand category if available
    if let Some(ref cmd) = options.subcommand {
        if !options.verbosity.is_minimal() {
            eprintln!("Command category: {:?}", cmd.category());
            if cmd.is_custom() {
                eprintln!("Using custom command: {}", cmd.as_str());
            }
        }
    }

    // A test-looking subcommand does not imply test-analysis support: Gradle
    // `test` under the Kotlin/Scala stacks has no TestAnalyzer. Only take the
    // test path when the analyzer actually supports it, otherwise fall back to
    // build analysis instead of aborting.
    let test_capable = analyzer
        .as_test_analyzer()
        .is_some_and(|ta| ta.supports_test());

    if is_test_command && test_capable {
        // Resolve test framework from config
        let ts_str = tech_stack.as_str();
        if let Some(framework) = config.test_framework_for(ts_str) {
            if !options.verbosity.is_minimal() {
                eprintln!("Test framework: {}", framework);
            }
        }
        // Run test analysis
        run_test_analysis(analyzer, &options);
    } else {
        if is_test_command && !options.verbosity.is_minimal() {
            eprintln!(
                "Note: test analysis is unavailable for {}; falling back to build analysis",
                analyzer.name()
            );
        }
        // Run regular analysis
        run_analysis(analyzer, &options);
    }

    let tracking_summary = core::tracking::stats().summary();
    if !tracking_summary.contains("0 total") && !options.verbosity.is_minimal() {
        eprintln!("\n{}", tracking_summary);
    }
}

/// Analyzer flags that consume the following argument as their value.
///
/// This table and [`SWITCH_FLAGS`] are the single source of truth for CLI flag
/// metadata. Option parsing and positional-argument extraction both consult
/// them, which keeps a flag's value from being mistaken for a tech stack or a
/// build-tool command.
const VALUE_FLAGS: &[&str] = &[
    "--stack",
    "--filter-paths",
    "--ignore-paths",
    "--output",
    "-o",
    "--format",
    "-f",
    "--max-issues",
    "--log-file",
    // Cargo workspace / target / feature selection
    "--package",
    "-p",
    "--exclude",
    "--bin",
    "--test",
    "--example",
    "--bench",
    "--features",
    // C++ build options
    "--source-dir",
    "--build-dir",
    "--cmake-generator",
    "--target",
    "--target-files",
    "-I",
    "--include-path",
    "-D",
    "--define",
    "--cpp-std",
];

/// Analyzer flags that are standalone switches, taking no value argument.
const SWITCH_FLAGS: &[&str] = &[
    "--help",
    "-h",
    "--version",
    "-V",
    "--filter-warnings",
    "--verbose",
    "--quiet",
    "-q",
    "--stdout",
    "--no-short-circuit",
    // Cargo workspace / target / feature selection
    "--workspace",
    "--lib",
    "--bins",
    "--tests",
    "--examples",
    "--benches",
    "--all-targets",
    "--all-features",
    "--no-default-features",
];

/// True when `flag` is an option understood by the analyzer itself, as opposed
/// to an argument destined for the underlying build tool.
fn is_known_analyzer_flag(flag: &str) -> bool {
    SWITCH_FLAGS.contains(&flag) || VALUE_FLAGS.contains(&flag)
}

/// True when `flag` consumes the following argument as its value.
fn flag_takes_value(flag: &str) -> bool {
    VALUE_FLAGS.contains(&flag)
}

/// Split a comma-separated option value, trimming whitespace and dropping
/// empty entries.
fn split_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// Populate `options` from the analyzer flags found in `args[start_index..]`.
///
/// Positional arguments, unknown flags and build-tool arguments are ignored —
/// extracting those is the caller's job. `--help` and `--version` are control
/// flow rather than options and are likewise left to the caller.
///
/// This function never terminates the process: malformed values are reported
/// through the returned list, which keeps it unit-testable.
fn parse_options_from_args(
    args: &[String],
    start_index: usize,
    options: &mut AnalyzeOptions,
) -> Vec<String> {
    let mut errors = Vec::new();
    let mut i = start_index;

    while i < args.len() {
        let arg = args[i].as_str();
        // Only value-taking flags look ahead. A missing value (or a following
        // known flag) is reported instead of silently swallowing the next
        // token, which could otherwise consume the tech stack or the command.
        let value = if flag_takes_value(arg) {
            match args.get(i + 1) {
                Some(v) if !is_known_analyzer_flag(v) => Some(v),
                _ => {
                    errors.push(format!("Option '{}' requires a value", arg));
                    None
                }
            }
        } else {
            None
        };

        match arg {
            // Control flow, handled by the caller.
            "--help" | "-h" | "--version" | "-V" => {}

            // === General Options ===
            "--filter-warnings" => options.filter_warnings = true,
            "--verbose" => options.verbosity = Verbosity::Verbose,
            "--quiet" | "-q" => options.verbosity = Verbosity::Minimal,
            "--stdout" => options.stdout_only = true,
            "--no-short-circuit" => options.success_short_circuit = false,
            "--filter-paths" => {
                if let Some(v) = value {
                    options.filter_paths = split_csv(v);
                }
            }
            "--ignore-paths" => {
                if let Some(v) = value {
                    options.ignore_paths = split_csv(v);
                }
            }
            "--output" | "-o" => {
                if let Some(v) = value {
                    options.output_file = Some(v.clone());
                    // An explicit output path overrides the stdout default,
                    // otherwise the report would only ever reach stdout.
                    options.stdout_only = false;
                }
            }
            "--format" | "-f" => {
                if let Some(v) = value {
                    match v.parse() {
                        Ok(format) => options.report_format = format,
                        Err(e) => errors.push(format!(
                            "Invalid format '{}': {}\nSupported formats: markdown, json, html, raw, raw-json",
                            v, e
                        )),
                    }
                }
            }
            "--max-issues" => {
                if let Some(v) = value {
                    match v.parse::<usize>() {
                        Ok(n) => options.max_issues = Some(n),
                        Err(_) => errors.push(format!(
                            "Invalid value for --max-issues: '{}' (expected a non-negative integer)",
                            v
                        )),
                    }
                }
            }
            "--log-file" => {
                if let Some(v) = value {
                    options.log_file = Some(v.clone());
                }
            }

            // === Cargo Workspace Options ===
            "--workspace" => options.workspace = true,
            "--package" | "-p" => {
                if let Some(v) = value {
                    options.package.push(v.clone());
                }
            }
            "--exclude" => {
                if let Some(v) = value {
                    options.exclude.push(v.clone());
                }
            }

            // === Cargo Target Options ===
            "--lib" => options.lib = true,
            "--bin" => {
                if let Some(v) = value {
                    options.bin.push(v.clone());
                }
            }
            "--bins" => options.bins = true,
            "--test" => {
                if let Some(v) = value {
                    options.test.push(v.clone());
                }
            }
            "--tests" => options.tests = true,
            "--example" => {
                if let Some(v) = value {
                    options.example.push(v.clone());
                }
            }
            "--examples" => options.examples = true,
            "--bench" => {
                if let Some(v) = value {
                    options.bench.push(v.clone());
                }
            }
            "--benches" => options.benches = true,
            "--all-targets" => options.all_targets = true,

            // === Cargo Feature Options ===
            "--features" => {
                if let Some(v) = value {
                    options.features.push(v.clone());
                }
            }
            "--all-features" => options.all_features = true,
            "--no-default-features" => options.no_default_features = true,

            // === C++ Build Options ===
            "--source-dir" => {
                if let Some(v) = value {
                    options.source_dir = Some(v.clone());
                }
            }
            "--build-dir" => {
                if let Some(v) = value {
                    options.build_dir = Some(v.clone());
                }
            }
            "--cmake-generator" => {
                if let Some(v) = value {
                    options.cmake_generator = Some(v.clone());
                }
            }
            "--target" => {
                if let Some(v) = value {
                    options.target = Some(v.clone());
                }
            }
            "--target-files" => {
                if let Some(v) = value {
                    options.target_files = v.split(',').map(|s| s.trim().to_string()).collect();
                }
            }
            "-I" | "--include-path" => {
                if let Some(v) = value {
                    options.include_paths.push(v.clone());
                }
            }
            "-D" | "--define" => {
                if let Some(v) = value {
                    options.defines.push(v.clone());
                }
            }
            "--cpp-std" => {
                if let Some(v) = value {
                    options.cpp_standard = Some(v.clone());
                }
            }

            // Positional arguments and build-tool flags are not our concern.
            _ => {}
        }

        if value.is_some() {
            i += 1;
        }
        i += 1;
    }

    errors
}

fn parse_arguments(args: &[String], config: &config::AppConfig) -> (TechStack, AnalyzeOptions) {
    let mut tech_stack_str = String::new();
    let mut command_str = String::new();
    let mut tool_args: Vec<String> = Vec::new();
    // Seed options from configuration file, then let CLI args override
    let mut options = AnalyzeOptions::from_config(config);

    // Phase 1: analyzer options. Pure and unit-testable; never exits.
    let errors = parse_options_from_args(args, 1, &mut options);
    if !errors.is_empty() {
        for err in &errors {
            eprintln!("Error: {}", err);
        }
        std::process::exit(EXIT_USAGE);
    }

    // Phase 2: control-flow flags and positional arguments.
    //
    // Anything after `--` is forwarded verbatim to the underlying tool. An
    // unknown option after the command is forwarded as well, which fixes the
    // previous behavior of silently dropping tool arguments such as
    // `cargo check --release`.
    let mut i = 1;
    let mut passthrough = false;
    while i < args.len() {
        let arg = args[i].as_str();

        if passthrough {
            tool_args.push(arg.to_string());
            i += 1;
            continue;
        }

        if arg == "--" {
            passthrough = true;
            i += 1;
            continue;
        }

        match arg {
            "--help" | "-h" => {
                show_help();
                std::process::exit(0);
            }
            "--version" | "-V" if tech_stack_str.is_empty() => {
                println!("analyzer {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            _ => {}
        }

        if is_known_analyzer_flag(arg) {
            // Consumed in phase 1; skip the flag together with its value so the
            // value is never mistaken for a tech stack or a command.
            if flag_takes_value(arg) {
                i += 1;
            }
        } else if !arg.starts_with('-') {
            if tech_stack_str.is_empty() {
                tech_stack_str = arg.to_string();
            } else if command_str.is_empty() {
                // Collect the full command string
                command_str = arg.to_string();
            } else {
                // Extra positional arguments belong to the tool command.
                tool_args.push(arg.to_string());
            }
        } else if tech_stack_str.is_empty() {
            eprintln!("Error: unknown option '{}' before the tech stack", arg);
            eprintln!("Run 'analyzer --help' to see supported options.");
            std::process::exit(EXIT_USAGE);
        } else if command_str.is_empty() {
            // Unknown flag after tech stack → treat as command.
            // This handles: analyzer mypy --strict, analyzer pytest -v
            command_str = arg.to_string();
        } else {
            // Unknown flag after the command is forwarded to the tool.
            tool_args.push(arg.to_string());
        }

        i += 1;
    }

    if tech_stack_str.is_empty() {
        eprintln!("Error: No tech stack specified");
        show_help();
        std::process::exit(EXIT_USAGE);
    }

    // Parse tech stack
    let tech_stack: TechStack = tech_stack_str.parse().unwrap_or_else(|e| {
        eprintln!("Error: {}", e);
        std::process::exit(EXIT_USAGE);
    });

    if !tool_args.is_empty() {
        if command_str.is_empty() {
            command_str = tool_args.join(" ");
        } else {
            command_str.push(' ');
            command_str.push_str(&tool_args.join(" "));
        }
    }

    // C++ analyzers have a sensible default command and can be driven purely
    // by options (e.g. `analyzer cmake --build-dir out`, `analyzer gcc
    // --target-files src/main.cpp`). Every other stack requires an explicit
    // subcommand.
    if command_str.is_empty() && !tech_stack.allows_default_command() {
        eprintln!("Error: No command specified");
        show_help();
        std::process::exit(EXIT_USAGE);
    }

    // Keep the raw tech stack string (as typed, e.g. "rails"/"ruby") so
    // plugins can reconstruct full tool commands from aliases.
    options.raw_tech_stack = Some(tech_stack_str.clone());

    apply_configured_commands(&mut command_str, &tech_stack, &tech_stack_str, config);
    apply_configured_script(&mut command_str, &tech_stack_str, config);

    if !command_str.is_empty() {
        options.subcommand = Some(SubCommand::new(command_str));
    }

    warn_inapplicable_options(tech_stack, &options);

    (tech_stack, options)
}

/// Replace the leading command token with a `[commands]` entry when it
/// matches. Trailing arguments are preserved so `type-check --foo` keeps
/// `--foo`, and `tech_stacks` is compared against both the resolved stack name
/// and the raw alias typed by the user.
fn apply_configured_commands(
    command_str: &mut String,
    tech_stack: &TechStack,
    raw_stack: &str,
    config: &config::AppConfig,
) {
    if config.commands.is_empty() || command_str.is_empty() {
        return;
    }

    let head = command_str
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    if head.is_empty() {
        return;
    }

    let entry = config
        .commands
        .get(&head)
        .or_else(|| config.commands.get(&head.to_lowercase()));
    let Some(cmd_config) = entry else {
        return;
    };

    let stack_matches = cmd_config.tech_stacks.is_empty()
        || cmd_config.tech_stacks.iter().any(|name| {
            name.eq_ignore_ascii_case(tech_stack.as_str()) || name.eq_ignore_ascii_case(raw_stack)
        });
    if !cmd_config.enabled || !stack_matches {
        return;
    }

    let rest = command_str
        .strip_prefix(&head)
        .unwrap_or("")
        .trim()
        .to_string();
    eprintln!(
        "Using configured command '{}' for alias '{}'",
        cmd_config.exec, head
    );
    *command_str = if rest.is_empty() {
        cmd_config.exec.clone()
    } else {
        format!("{} {}", cmd_config.exec, rest)
    };
}

/// Resolve the leading command token through `[tech_stacks].scripts`.
fn apply_configured_script(
    command_str: &mut String,
    raw_stack: &str,
    config: &config::AppConfig,
) {
    if command_str.is_empty() {
        return;
    }
    let head = command_str
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    let Some(resolved) = config.resolve_script(raw_stack, &head) else {
        return;
    };
    let rest = command_str
        .strip_prefix(&head)
        .unwrap_or("")
        .trim()
        .to_string();
    eprintln!(
        "Resolved script '{}' to framework '{}' via tech_stacks.{}",
        head, resolved, raw_stack
    );
    *command_str = if rest.is_empty() {
        resolved
    } else {
        format!("{} {}", resolved, rest)
    };
}

fn is_cpp_stack(stack: TechStack) -> bool {
    matches!(
        stack,
        TechStack::CMake
            | TechStack::Gcc
            | TechStack::Clang
            | TechStack::ClangCheck
            | TechStack::ClangFormat
            | TechStack::ClangTidy
            | TechStack::IncludeWhatYouUse
            | TechStack::Msvc
            | TechStack::Meson
            | TechStack::Ninja
    )
}

/// Emit a warning when Cargo/C++-specific options are supplied for a stack
/// that cannot consume them. This replaces the previous silent ignore.
fn warn_inapplicable_options(stack: TechStack, options: &AnalyzeOptions) {
    let cargo_specific = options.workspace
        || !options.package.is_empty()
        || !options.exclude.is_empty()
        || options.lib
        || !options.bin.is_empty()
        || options.bins
        || !options.test.is_empty()
        || options.tests
        || !options.example.is_empty()
        || options.examples
        || !options.bench.is_empty()
        || options.benches
        || options.all_targets
        || !options.features.is_empty()
        || options.all_features
        || options.no_default_features;

    if cargo_specific && !matches!(stack, TechStack::Cargo | TechStack::Nextest) {
        eprintln!(
            "Warning: Cargo-specific options were supplied for '{}' and will be ignored",
            stack.as_str()
        );
    }

    let cpp_specific = options.source_dir.is_some()
        || options.build_dir.is_some()
        || options.cmake_generator.is_some()
        || options.target.is_some()
        || !options.target_files.is_empty()
        || !options.include_paths.is_empty()
        || !options.defines.is_empty()
        || options.cpp_standard.is_some();

    if cpp_specific && !is_cpp_stack(stack) {
        eprintln!(
            "Warning: C++-specific options were supplied for '{}' and will be ignored",
            stack.as_str()
        );
    }
}

/// Convert AnalyzeOptions to ReportOptions
fn to_report_options(
    options: &AnalyzeOptions,
    tech_stack: &TechStack,
    subcommand: Option<&SubCommand>,
) -> core::reporter::ReportOptions {
    let tech_stack_name = match subcommand {
        Some(cmd) => format!("{} {}", tech_stack.as_str(), cmd.as_str()),
        None => tech_stack.as_str().to_string(),
    };
    core::reporter::ReportOptions {
        verbose: options.verbosity,
        success_short_circuit: options.success_short_circuit,
        tech_stack: Some(tech_stack_name),
    }
}

/// Determine whether a subcommand is a test command.
///
/// Detection is token-based: exact `test`/`tests`/`nextest`, pytest-style
/// `tests/` targets, and Gradle-style task names such as `testDebugUnitTest`.
/// File names (`fmt_test.cpp`) and assignments are rejected so they are not
/// mistaken for test invocations.
fn is_test_subcommand(subcommand: &Option<SubCommand>) -> bool {
    subcommand
        .as_ref()
        .is_some_and(|cmd| cmd.as_str().split_whitespace().any(is_test_token))
}

fn is_test_token(token: &str) -> bool {
    let lower = token.to_lowercase();
    if matches!(lower.as_str(), "test" | "tests" | "nextest") {
        return true;
    }
    if lower.starts_with("tests/") || lower.starts_with("./tests/") {
        return true;
    }
    // Paths, file names, and assignments are never test subcommands.
    if lower.contains('.')
        || lower.contains('_')
        || lower.contains('=')
        || lower.contains('/')
        || lower.starts_with('-')
    {
        return false;
    }
    lower.starts_with("test") || lower.contains("nextest")
}

fn run_analysis(analyzer: &dyn core::BuildAnalyzer, options: &AnalyzeOptions) {
    let subcommand_name = options
        .subcommand
        .as_ref()
        .map(|s| s.as_str())
        .unwrap_or("default");
    if !options.verbosity.is_minimal() {
        eprintln!(
            "Analyzing project with {} {}...",
            analyzer.name(),
            subcommand_name
        );

        // Use the parser method to demonstrate it's being used
        let _parser = analyzer.parser();
        eprintln!("Using parser: {}", std::any::type_name_of_val(_parser));
    } else {
        let _parser = analyzer.parser();
    }

    // The OutputParser trait is implemented by various parsers
    // and provides line-by-line parsing capabilities via template method pattern

    let result = if let Some(log_path) = &options.log_file {
        analyze_log(analyzer, log_path, options)
    } else {
        analyzer.analyze(options)
    };

    match result {
        Ok(analysis) => emit_report(analysis, analyzer, options),
        Err(e) => {
            eprintln!("Analysis failed: {}", e);
            std::process::exit(EXIT_FAILURE);
        }
    }
}

/// Analyze an existing build-log file instead of executing the command.
///
/// The command string is synthesized as "<tech-stack> <subcommand>" so that
/// command-level TOML filters (e.g. turbo.toml) resolve identically to the
/// executing pipeline (which uses `CommandBuilder::command_string()`).
fn analyze_log(
    analyzer: &dyn core::BuildAnalyzer,
    log_path: &str,
    options: &AnalyzeOptions,
) -> Result<core::AnalysisResult, core::AnalyzerError> {
    let command_str = options
        .subcommand
        .as_ref()
        .map(|s| format!("{} {}", analyzer.name(), s.as_str()))
        .unwrap_or_else(|| analyzer.name().to_string());

    if !options.verbosity.is_minimal() {
        eprintln!("Analyzing log source '{}' ({})...", log_path, command_str);
    }

    let source = core::LogSource::from_spec(log_path);
    core::analyze_log_source(&source, &command_str, analyzer.parser(), options)
}

/// Generate and emit the report for an analysis result.
/// Shared by the executing path and the log-analysis path.
fn emit_report(
    result: core::AnalysisResult,
    analyzer: &dyn core::BuildAnalyzer,
    options: &AnalyzeOptions,
) {
    if !options.verbosity.is_minimal() {
        eprintln!("\nAnalysis complete!");
        eprintln!("Total issues: {}", result.total_issues);
    }

    // Generating reports
    let reporter = ReporterFactory::create(options.report_format);
    let report_options =
        to_report_options(options, &analyzer.tech_stack(), options.subcommand.as_ref());
    let report = match reporter.generate_with_options(&result, report_options) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Failed to generate report: {}", e);
            std::process::exit(EXIT_FAILURE);
        }
    };

    if options.stdout_only {
        // Output to stdout only
        println!("{}", report);
    } else {
        // output report
        let default_name = format!("analysis_report.{}", options.report_format.extension());
        let output_path = options.output_file.as_deref().unwrap_or(&default_name);

        if let Err(e) = reporter.write_to_file(&report, Path::new(output_path)) {
            eprintln!("Failed to write report: {}", e);
            std::process::exit(EXIT_FAILURE);
        }

        eprintln!("Report written to: {}", output_path);
    }

    // Print summary
    print_summary(&result, options.verbosity);

    // Propagate the underlying command failure so CI can rely on the exit
    // status (e.g. `dotnet build` / `dotnet format` return non-zero).
    if result.command_failed {
        std::process::exit(EXIT_FAILURE);
    }
}

fn run_test_analysis(analyzer: &dyn core::BuildAnalyzer, options: &AnalyzeOptions) {
    // Try to get TestAnalyzer from BuildAnalyzer
    let test_analyzer = match analyzer.as_test_analyzer() {
        Some(ta) => ta,
        None => {
            eprintln!("Error: Test analysis not supported for {}", analyzer.name());
            std::process::exit(EXIT_FAILURE);
        }
    };

    if !test_analyzer.supports_test() {
        eprintln!("Error: Test analysis not supported for {}", analyzer.name());
        std::process::exit(EXIT_FAILURE);
    }

    let test_parser = match test_analyzer.test_parser() {
        Some(parser) => parser,
        None => {
            eprintln!("Error: Test output parser not available for {}", analyzer.name());
            std::process::exit(EXIT_FAILURE);
        }
    };

    // Convert AnalyzeOptions to TestOptions
    let test_options = TestOptions::from(options);

    // Log mode must never execute the test command: read the captured output
    // and run it through the test parser instead. This also prevents a
    // missing/failed command from being reported as "All Passed".
    let test_output = if let Some(log_path) = &options.log_file {
        if !options.verbosity.is_minimal() {
            eprintln!("Analyzing test log source '{}'...", log_path);
        }

        let source = core::LogSource::from_spec(log_path);
        let raw = match source.read() {
            Ok(raw) => raw,
            Err(e) => {
                eprintln!("Test analysis failed: {}", e);
                std::process::exit(EXIT_FAILURE);
            }
        };
        let clean = core::strip_ansi(&raw);
        let mut parsed = test_parser.parse_test_output(&clean);
        parsed.exit_code = None;
        parsed.command_failed = false;
        parsed
    } else {
        eprintln!("Running tests for {}...", analyzer.name());
        match test_analyzer.run_tests(&test_options) {
            Ok(output) => output,
            Err(e) => {
                eprintln!("Test analysis failed: {}", e);
                std::process::exit(EXIT_FAILURE);
            }
        }
    };

    eprintln!("\nTest analysis complete!");
    eprintln!("Compile issues: {}", test_output.compile_issues.len());

    if let Some(ref summary) = test_output.test_summary {
        eprintln!(
            "Tests: {} total, {} passed, {} failed, {} ignored",
            summary.total, summary.passed, summary.failed, summary.ignored
        );
    }

    let test_result: core::TestAnalysisResult = test_output.into();

    // Generate test report
    let reporter = ReporterFactory::create(options.report_format);
    let report_options =
        to_report_options(options, &analyzer.tech_stack(), options.subcommand.as_ref());
    let report = match reporter
        .generate_test_report_with_options(&test_result, report_options)
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Failed to generate report: {}", e);
            std::process::exit(EXIT_FAILURE);
        }
    };

    if options.stdout_only {
        // Output to stdout only
        println!("{}", report);
    } else {
        let default_name = format!("test_report.{}", options.report_format.extension());
        let output_path = options.output_file.as_deref().unwrap_or(&default_name);

        if let Err(e) = reporter.write_to_file(&report, Path::new(output_path)) {
            eprintln!("Failed to write report: {}", e);
            std::process::exit(EXIT_FAILURE);
        }

        eprintln!("Test report written to: {}", output_path);
    }

    // A failing test run or a failed command must be visible to CI.
    if !test_result.all_passed() {
        std::process::exit(EXIT_FAILURE);
    }
}

fn show_help() {
    println!("analyzer - Multi-language build tool error analyzer");
    println!();
    println!("Usage:");
    println!("  analyzer run \"<shell command>\" [analyzer-options]");
    println!("  analyzer run --stack <tech-stack> \"<command>\" [analyzer-options]");
    println!("  analyzer config <show|init>");
    println!("  analyzer stats [--reset]");
    println!();
    println!("'run' is the only analysis entry point. The shell command is classified");
    println!("automatically by the discover engine; pass --stack to bypass");
    println!("classification and select the tech stack explicitly.");
    println!("Arguments after '--' are forwarded verbatim to the underlying tool.");
    println!("Unknown options after <command> are also forwarded, but a quoted command");
    println!("string is recommended when it contains spaces.");
    println!();
    println!("Subcommands:");
    println!("  run        Classify a raw shell command (or use --stack) and analyze it");
    println!("  config     Show or initialize configuration");
    println!("  stats      Show persisted analysis tracking statistics");
    println!();
    println!("Exit codes:");
    println!("  0  Success");
    println!("  1  Execution failed / no matching rule");
    println!("  2  Usage error (unknown subcommand, missing argument, unknown option)");
    println!();
    println!("Tech Stacks (--stack values):");
    println!("  cargo         Rust/Cargo projects            (aliases: rust)");
    println!("  cargo-nextest Rust nextest test framework    (aliases: nextest)");
    println!("  mypy          Python/Mypy projects");
    println!("  pytest        Python/Pytest projects         (aliases: py.test)");
    println!("  ruff          Python linter                  (aliases: python-lint)");
    println!("  black         Python code formatter");
    println!("  ty            Python type checker (Astral)   (aliases: python-type-check)");
    println!("  npm           Node.js/npm projects           (aliases: node)");
    println!("  pnpm          Node.js/pnpm projects");
    println!("  yarn          Node.js/yarn projects");
    println!("  go            Go projects                    (aliases: golang)");
    println!("  golangci-lint Go linter");
    println!("  dotnet        .NET / C# / MSBuild projects   (aliases: msbuild, csharp)");
    println!("  rubocop       Ruby Rubocop linter            (aliases: ruby, rails)");
    println!("  rspec         Ruby RSpec test framework");
    println!("  maven         Java/Maven projects            (aliases: mvn)");
    println!("  gradle        Java/Gradle projects           (aliases: gradlew)");
    println!("  kotlin        Kotlin projects                (tools: kotlinc, gradle, mvn)");
    println!("  scala         Scala projects                 (tools: scalac, sbt, scala-cli)");
    println!("  cmake         C++/CMake projects             (aliases: cmake-build)");
    println!("  gcc           C++/GCC projects               (aliases: g++)");
    println!("  clang         C++/Clang projects             (aliases: clang++)");
    println!("  clang-check   C++/Clang static analyzer      (aliases: clangcheck)");
    println!("  clang-format  C++/ClangFormat formatter      (aliases: cpp-format)");
    println!("  clang-tidy    C++/ClangTidy linter           (aliases: clangtidy, tidy)");
    println!("  include-what-you-use  C++/IWYU analyzer      (aliases: iwyu)");
    println!("  msvc          C++/MSVC projects              (aliases: cl)");
    println!("  meson         C++/Meson build system         (aliases: meson-build)");
    println!("  ninja         C++/Ninja build executor       (aliases: ninja-build)");
    println!();
    println!("Global Options:");
    println!("  -h, --help              Show this help message");
    println!("  -V, --version           Show version");
    println!("  --stack <tech-stack>    Bypass command classification and select the");
    println!("                          tech stack explicitly (must precede the command)");
    println!("  --filter-warnings       Filter out warnings, show only errors");
    println!("  --filter-paths <paths>  Include only paths matching these prefixes (comma-separated)");
    println!("  --ignore-paths <paths>  Drop issues from these path prefixes (comma-separated)");
    println!("  --verbose               Show all issues without truncation");
    println!("  -q, --quiet             Minimal output (summary only)");
    println!("  -o, --output <file>     Write the report to a file instead of stdout");
    println!("  -f, --format <format>   Report format: markdown, json, html, raw, raw-json (default: markdown)");
    println!("  --stdout                Write to stdout (the default; kept for compatibility)");
    println!("  --no-short-circuit      Disable success short-circuit (always show full report)");
    println!("  --max-issues <N>        Limit analysis to the first N issues (default: unlimited)");
    println!("  --log-file <source>     Analyze an existing log instead of executing the command.");
    println!("                          <source> may be a path, '-' for stdin, or 'env:VAR'");
    println!();
    println!("Examples:");
    println!("  analyzer run \"cargo check\"");
    println!("  analyzer run \"cargo clippy --all-targets\"");
    println!("  analyzer run \"cargo test\" --filter-warnings");
    println!("  analyzer run \"npm run lint\"");
    println!("  analyzer run \"npm run typecheck\"");
    println!("  analyzer run \"pnpm exec tsc --noEmit\"");
    println!("  analyzer run \"yarn audit\"");
    println!("  analyzer run \"mypy --strict .\"");
    println!("  analyzer run \"ty check .\"");
    println!("  analyzer run \"pytest -v\"");
    println!("  analyzer run \"go vet ./...\"");
    println!("  analyzer run \"mvn compile\"");
    println!("  analyzer run \"gradle test\"");
    println!("  analyzer run \"kotlinc src/main/kotlin/Main.kt -d build/classes\"");
    println!("  analyzer run \"scalac src/main/scala/App.scala -d build/classes\"");
    println!("  analyzer run \"sbt compile\"");
    println!("  analyzer run \"meson setup builddir\"");
    println!("  analyzer run \"ninja -C builddir\"");
    println!("  analyzer run --stack mypy \"--strict .\" --format json");
    println!("  analyzer run --stack cmake --build-dir build --log-file build.log");
    println!();
    println!("Cargo Workspace Options:");
    println!("  --workspace             Analyze all workspace members");
    println!("  -p, --package <SPEC>    Analyze specific package (can be used multiple times)");
    println!("  --exclude <SPEC>        Exclude specific package from analysis");
    println!();
    println!("Cargo Target Options:");
    println!("  --lib                   Analyze only the library target");
    println!("  --bin <NAME>            Analyze specific binary target");
    println!("  --bins                  Analyze all binary targets");
    println!("  --test <NAME>           Analyze specific test target");
    println!("  --tests                 Analyze all test targets");
    println!("  --example <NAME>        Analyze specific example target");
    println!("  --examples              Analyze all example targets");
    println!("  --bench <NAME>          Analyze specific benchmark target");
    println!("  --benches               Analyze all benchmark targets");
    println!("  --all-targets           Analyze all targets");
    println!();
    println!("Cargo Feature Options:");
    println!("  --features <FEATURES>   Space-separated list of features to enable");
    println!("  --all-features          Enable all available features");
    println!("  --no-default-features   Do not enable the default feature");
    println!();
    println!("Cargo Examples:");
    println!("  analyzer run \"cargo check --workspace\"");
    println!("  analyzer run \"cargo check --package my-crate\"");
    println!("  analyzer run \"cargo check --lib\"");
    println!("  analyzer run \"cargo check --bin my-app\"");
    println!("  analyzer run --stack cargo \"check\" --tests --all-features");
    println!("  analyzer run \"cargo clippy --workspace --all-targets\"");
    println!();
    println!("C++ Build Options:");
    println!("  --source-dir <DIR>      CMake configure source dir; GCC/Clang working dir");
    println!("  --build-dir <DIR>       CMake build directory (default: build)");
    println!("  --cmake-generator <GEN> CMake generator (e.g. \"Ninja\", \"Unix Makefiles\")");
    println!("  --target <NAME>         Build target name");
    println!("  --target-files <FILES>  Comma-separated target source files");
    println!("  -I, --include-path <DIR>  Add include search path (repeatable)");
    println!("  -D, --define <MACRO>      Add preprocessor define (repeatable)");
    println!("  --cpp-std <STANDARD>    C++ standard (e.g. c++17, c++20)");
}

fn print_summary(result: &AnalysisResult, verbosity: core::Verbosity) {
    eprintln!("\nTotal issues: {}", result.total_issues);

    if verbosity.is_minimal() {
        return;
    }

    // Use error_count() and warning_count() methods
    eprintln!("  Errors: {}", result.error_count());
    eprintln!("  Warnings: {}", result.warning_count());

    // Use errors() and warnings() methods for detailed counts
    let errors = result.errors();
    let warnings = result.warnings();
    eprintln!("  (via errors() method: {})", errors.len());
    eprintln!("  (via warnings() method: {})", warnings.len());

    for (level, count) in &result.issues_by_level {
        eprintln!("  {}s: {}", level, count);
    }

    if !result.issues_by_file.is_empty() {
        eprintln!("\nTop files with issues:");
        let mut files: Vec<_> = result.issues_by_file.iter().collect();
        files.sort_by_key(|b| std::cmp::Reverse(b.1.len()));

        for (file, issues) in files.iter().take(5) {
            eprintln!("  {}: {} issues", file, issues.len());
        }
    }

    // Print first few errors if any
    if !errors.is_empty() {
        eprintln!("\nFirst {} error(s):", std::cmp::min(3, errors.len()));
        for error in errors.iter().take(3) {
            eprintln!("  - [{}] {}", error.location.file_path, error.message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── is_known_analyzer_flag ──────────────────────────────────────

    #[test]
    fn test_is_known_analyzer_flag_help() {
        assert!(is_known_analyzer_flag("--help"));
        assert!(is_known_analyzer_flag("-h"));
    }

    #[test]
    fn test_is_known_analyzer_flag_version() {
        assert!(is_known_analyzer_flag("--version"));
        assert!(is_known_analyzer_flag("-V"));
        // `-v` is reserved for the underlying tool (e.g. `pytest -v`).
        assert!(!is_known_analyzer_flag("-v"));
    }

    #[test]
    fn test_is_known_analyzer_flag_filter_warnings() {
        assert!(is_known_analyzer_flag("--filter-warnings"));
    }

    #[test]
    fn test_is_known_analyzer_flag_verbose() {
        assert!(is_known_analyzer_flag("--verbose"));
    }

    #[test]
    fn test_is_known_analyzer_flag_quiet() {
        assert!(is_known_analyzer_flag("--quiet"));
        assert!(is_known_analyzer_flag("-q"));
    }

    #[test]
    fn test_is_known_analyzer_flag_stdout() {
        assert!(is_known_analyzer_flag("--stdout"));
    }

    #[test]
    fn test_is_known_analyzer_flag_filter_paths() {
        assert!(is_known_analyzer_flag("--filter-paths"));
    }

    #[test]
    fn test_is_known_analyzer_flag_output() {
        assert!(is_known_analyzer_flag("--output"));
        assert!(is_known_analyzer_flag("-o"));
    }

    #[test]
    fn test_is_known_analyzer_flag_format() {
        assert!(is_known_analyzer_flag("--format"));
    }

    #[test]
    fn test_is_known_analyzer_flag_workspace() {
        assert!(is_known_analyzer_flag("--workspace"));
    }

    #[test]
    fn test_is_known_analyzer_flag_package() {
        assert!(is_known_analyzer_flag("--package"));
        assert!(is_known_analyzer_flag("-p"));
    }

    #[test]
    fn test_is_known_analyzer_flag_exclude() {
        assert!(is_known_analyzer_flag("--exclude"));
    }

    #[test]
    fn test_is_known_analyzer_flag_target_options() {
        assert!(is_known_analyzer_flag("--lib"));
        assert!(is_known_analyzer_flag("--bin"));
        assert!(is_known_analyzer_flag("--bins"));
        assert!(is_known_analyzer_flag("--test"));
        assert!(is_known_analyzer_flag("--tests"));
        assert!(is_known_analyzer_flag("--example"));
        assert!(is_known_analyzer_flag("--examples"));
        assert!(is_known_analyzer_flag("--bench"));
        assert!(is_known_analyzer_flag("--benches"));
        assert!(is_known_analyzer_flag("--all-targets"));
        assert!(is_known_analyzer_flag("--features"));
        assert!(is_known_analyzer_flag("--all-features"));
        assert!(is_known_analyzer_flag("--no-default-features"));
    }

    #[test]
    fn test_is_known_analyzer_flag_cpp_options() {
        assert!(is_known_analyzer_flag("--source-dir"));
        assert!(is_known_analyzer_flag("--build-dir"));
        assert!(is_known_analyzer_flag("--cmake-generator"));
        assert!(is_known_analyzer_flag("--target"));
        assert!(is_known_analyzer_flag("--target-files"));
        assert!(is_known_analyzer_flag("-I"));
        assert!(is_known_analyzer_flag("--include-path"));
        assert!(is_known_analyzer_flag("-D"));
        assert!(is_known_analyzer_flag("--define"));
        assert!(is_known_analyzer_flag("--cpp-std"));
    }

    #[test]
    fn test_is_known_analyzer_flag_other_known() {
        assert!(is_known_analyzer_flag("--no-short-circuit"));
        assert!(is_known_analyzer_flag("--max-issues"));
    }

    #[test]
    fn test_is_known_analyzer_flag_not_known() {
        assert!(!is_known_analyzer_flag("cargo"));
        assert!(!is_known_analyzer_flag("check"));
        assert!(!is_known_analyzer_flag("src/main.rs"));
        assert!(!is_known_analyzer_flag("--unknown-flag"));
    }

    // ── is_test_subcommand ──────────────────────────────────────────

    #[test]
    fn test_is_test_subcommand_test() {
        assert!(is_test_subcommand(&Some(SubCommand::new("test"))));
    }

    #[test]
    fn test_is_test_subcommand_test_with_args() {
        assert!(is_test_subcommand(&Some(SubCommand::new("test --features ci"))));
    }

    #[test]
    fn test_is_test_subcommand_nextest() {
        assert!(is_test_subcommand(&Some(SubCommand::new("nextest run"))));
    }

    #[test]
    fn test_is_test_subcommand_pytest_target() {
        // pytest subcommand passes test targets as arguments
        assert!(is_test_subcommand(&Some(SubCommand::new("-v -x tests/"))));
    }

    #[test]
    fn test_is_test_subcommand_compiler_flag_with_test_in_path() {
        // A "test" substring inside a file path must NOT trigger test analysis
        // (regression: clang-format --dry-run --Werror /tmp/fmt_test.cpp)
        assert!(!is_test_subcommand(&Some(SubCommand::new(
            "--dry-run --Werror /tmp/fmt_test.cpp"
        ))));
        assert!(!is_test_subcommand(&Some(SubCommand::new(
            "-fsyntax-only src/fmt_test.cpp"
        ))));
    }

    #[test]
    fn test_is_test_subcommand_not_test() {
        assert!(!is_test_subcommand(&Some(SubCommand::new("check"))));
        assert!(!is_test_subcommand(&Some(SubCommand::new("build"))));
    }

    #[test]
    fn test_is_test_subcommand_none() {
        assert!(!is_test_subcommand(&None));
    }

    // ── parse_options_from_args ─────────────────────────────────────

    #[test]
    fn test_parse_options_from_args_filter_warnings() {
        let args = vec!["--filter-warnings".to_string(), "cargo".to_string()];
        let mut opts = AnalyzeOptions::default();
        parse_options_from_args(&args, 0, &mut opts);
        assert!(opts.filter_warnings);
    }

    #[test]
    fn test_parse_options_from_args_verbose() {
        let args = vec!["--verbose".to_string()];
        let mut opts = AnalyzeOptions::default();
        parse_options_from_args(&args, 0, &mut opts);
        assert_eq!(opts.verbosity, Verbosity::Verbose);
    }

    #[test]
    fn test_parse_options_from_args_quiet() {
        let args = vec!["--quiet".to_string()];
        let mut opts = AnalyzeOptions::default();
        parse_options_from_args(&args, 0, &mut opts);
        assert_eq!(opts.verbosity, Verbosity::Minimal);
    }

    #[test]
    fn test_parse_options_from_args_stdout() {
        let args = vec!["--stdout".to_string()];
        let mut opts = AnalyzeOptions::default();
        parse_options_from_args(&args, 0, &mut opts);
        assert!(opts.stdout_only);
    }

    #[test]
    fn test_parse_options_from_args_filter_paths() {
        let args = vec!["--filter-paths".to_string(), "src,tests".to_string()];
        let mut opts = AnalyzeOptions::default();
        parse_options_from_args(&args, 0, &mut opts);
        assert_eq!(opts.filter_paths.len(), 2);
        assert!(opts.filter_paths.contains(&"src".to_string()));
        assert!(opts.filter_paths.contains(&"tests".to_string()));
    }

    #[test]
    fn test_parse_options_from_args_filter_paths_missing_arg() {
        // No next arg for --filter-paths → should not panic, just skip
        let args = vec!["--filter-paths".to_string()];
        let mut opts = AnalyzeOptions::default();
        parse_options_from_args(&args, 0, &mut opts);
        assert!(opts.filter_paths.is_empty());
    }

    #[test]
    fn test_parse_options_from_args_max_issues() {
        let args = vec!["--max-issues".to_string(), "10".to_string()];
        let mut opts = AnalyzeOptions::default();
        parse_options_from_args(&args, 0, &mut opts);
        assert_eq!(opts.max_issues, Some(10));
    }

    #[test]
    fn test_parse_options_from_args_no_short_circuit() {
        let args = vec!["--no-short-circuit".to_string()];
        let mut opts = AnalyzeOptions {
            success_short_circuit: true,
            ..Default::default()
        };
        parse_options_from_args(&args, 0, &mut opts);
        assert!(!opts.success_short_circuit);
    }

    #[test]
    fn test_parse_options_from_args_unknown_flag() {
        let args = vec!["--unknown-flag".to_string()];
        let mut opts = AnalyzeOptions::default();
        // Should not panic, just skip unknown flags
        parse_options_from_args(&args, 0, &mut opts);
        // Options should remain default
        assert!(!opts.filter_warnings);
        assert_eq!(opts.verbosity, Verbosity::Normal);
    }

    // ── normalize_cli_args ──────────────────────────────────────────

    #[test]
    fn test_normalize_long_option_equals_form() {
        let args = vec![
            "analyzer".to_string(),
            "--format=json".to_string(),
            "cargo".to_string(),
        ];
        assert_eq!(
            normalize_cli_args(args),
            vec!["analyzer", "--format", "json", "cargo"]
        );
    }

    #[test]
    fn test_normalize_unknown_equals_form_unchanged() {
        let args = vec!["--release=true".to_string()];
        assert_eq!(normalize_cli_args(args), vec!["--release=true"]);
    }

    #[test]
    fn test_normalize_concatenated_define_and_include() {
        let args = vec![
            "-DDEBUG".to_string(),
            "-I/usr/include".to_string(),
            "-D".to_string(),
        ];
        assert_eq!(
            normalize_cli_args(args),
            vec!["-D", "DEBUG", "-I", "/usr/include", "-D"]
        );
    }

    #[test]
    fn test_normalize_keeps_attached_double_dash_tokens() {
        let args = vec!["--define=FOO=1".to_string()];
        assert_eq!(
            normalize_cli_args(args),
            vec!["--define", "FOO=1"]
        );
    }

    #[test]
    fn test_normalize_leaves_tokens_after_separator_untouched() {
        let args = vec![
            "--".to_string(),
            "--format=json".to_string(),
            "-DDEBUG".to_string(),
        ];
        assert_eq!(
            normalize_cli_args(args),
            vec!["--", "--format=json", "-DDEBUG"]
        );
    }

    // ── flag metadata ───────────────────────────────────────────────

    #[test]
    fn test_format_flag_uses_short_f() {
        assert!(is_known_analyzer_flag("-f"));
        assert!(flag_takes_value("-f"));
        assert!(!is_known_analyzer_flag("--file"));
    }

    #[test]
    fn test_ignore_paths_flag_is_value_flag() {
        assert!(is_known_analyzer_flag("--ignore-paths"));
        assert!(flag_takes_value("--ignore-paths"));
    }

    #[test]
    fn test_parse_options_from_args_ignore_paths() {
        let args = vec![
            "--ignore-paths".to_string(),
            "target,vendor".to_string(),
        ];
        let mut opts = AnalyzeOptions::default();
        parse_options_from_args(&args, 0, &mut opts);
        assert_eq!(opts.ignore_paths, vec!["target", "vendor"]);
    }

    #[test]
    fn test_parse_options_from_args_missing_value_reports_error() {
        let args = vec!["--format".to_string()];
        let mut opts = AnalyzeOptions::default();
        let errors = parse_options_from_args(&args, 0, &mut opts);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("--format"));
    }

    // ── extract_stack_override ─────────────────────────────────────

    #[test]
    fn test_extract_stack_override_basic() {
        let args = to_strings(&["--stack", "cargo", "check", "--format", "json"]);
        let (stack, rest) = extract_stack_override(&args).unwrap();
        assert_eq!(stack.as_deref(), Some("cargo"));
        assert_eq!(rest, to_strings(&["check", "--format", "json"]));
    }

    #[test]
    fn test_extract_stack_override_none() {
        let args = to_strings(&["cargo", "check"]);
        let (stack, rest) = extract_stack_override(&args).unwrap();
        assert!(stack.is_none());
        assert_eq!(rest, to_strings(&["cargo", "check"]));
    }

    #[test]
    fn test_extract_stack_override_rejects_after_command() {
        let args = to_strings(&["cargo", "check", "--stack", "npm"]);
        assert!(extract_stack_override(&args).is_err());
    }

    #[test]
    fn test_extract_stack_override_missing_value() {
        let args = to_strings(&["--stack"]);
        assert!(extract_stack_override(&args).is_err());
    }

    #[test]
    fn test_extract_stack_override_ignores_tokens_after_separator() {
        let args = to_strings(&["check", "--", "--stack", "npm"]);
        let (stack, rest) = extract_stack_override(&args).unwrap();
        assert!(stack.is_none());
        assert_eq!(rest, to_strings(&["check", "--", "--stack", "npm"]));
    }

    #[test]
    fn test_extract_stack_override_flags_before_command() {
        let args = to_strings(&["--stack", "cmake", "--build-dir", "out"]);
        let (stack, rest) = extract_stack_override(&args).unwrap();
        assert_eq!(stack.as_deref(), Some("cmake"));
        assert_eq!(rest, to_strings(&["--build-dir", "out"]));
    }

    fn to_strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    // ── is_test_token ───────────────────────────────────────────────

    #[test]
    fn test_is_test_token_gradle_task() {
        assert!(is_test_token("testDebugUnitTest"));
        assert!(is_test_token("test-ci"));
    }

    #[test]
    fn test_is_test_token_pytest_target() {
        assert!(is_test_token("tests/"));
        assert!(is_test_token("./tests/unit"));
    }

    #[test]
    fn test_is_test_token_rejects_files_and_flags() {
        assert!(!is_test_token("test_utils.py"));
        assert!(!is_test_token("fmt_test.cpp"));
        assert!(!is_test_token("--test"));
        assert!(!is_test_token("contest"));
    }

    // ── configured commands ─────────────────────────────────────────

    fn command_config(exec: &str, stacks: &[&str], enabled: bool) -> config::modules::CommandConfig {
        config::modules::CommandConfig {
            exec: exec.to_string(),
            description: None,
            tech_stacks: stacks.iter().map(|s| s.to_string()).collect(),
            enabled,
        }
    }

    #[test]
    fn test_apply_configured_commands_matches_head_and_keeps_rest() {
        let mut config = config::AppConfig::default();
        config.commands.insert(
            "type-check".to_string(),
            command_config("npm run typecheck", &["npm"], true),
        );

        let mut command = "type-check --watch".to_string();
        apply_configured_commands(&mut command, &TechStack::Npm, "npm", &config);
        assert_eq!(command, "npm run typecheck --watch");
    }

    #[test]
    fn test_apply_configured_commands_respects_tech_stack() {
        let mut config = config::AppConfig::default();
        config.commands.insert(
            "type-check".to_string(),
            command_config("npm run typecheck", &["cargo"], true),
        );

        let mut command = "type-check".to_string();
        apply_configured_commands(&mut command, &TechStack::Npm, "npm", &config);
        assert_eq!(command, "type-check");
    }

    #[test]
    fn test_apply_configured_commands_skips_disabled() {
        let mut config = config::AppConfig::default();
        config.commands.insert(
            "type-check".to_string(),
            command_config("npm run typecheck", &["npm"], false),
        );

        let mut command = "type-check".to_string();
        apply_configured_commands(&mut command, &TechStack::Npm, "npm", &config);
        assert_eq!(command, "type-check");
    }
}
