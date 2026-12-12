//! Node.js CLI Tool Integration Tests
//! Verify Playwright and Prisma discovery, command construction and output
//! parsing end-to-end through the npm plugin.

use analyzer::core::{
    BuildAnalyzer, CommandBuilder, IssueLevel, OutputParser, ParsedTestOutput, TechStack,
    TestAnalyzer, TestOptions, TestOutputParser, TestStatus,
};
use analyzer::discover::{classify_command, rewrite_command, Classification};
use analyzer::plugins::npm::parser::NpmParser;
use analyzer::plugins::npm::NpmAnalyzer;

// ===========================================================================
// Playwright - command discovery
// ===========================================================================

#[test]
fn test_rewrite_playwright_test() {
    let result = rewrite_command("playwright test").expect("playwright should match a rule");
    let (stack, subcommand, _) = result;
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run playwright test");
}

#[test]
fn test_rewrite_npx_playwright_test() {
    let (stack, subcommand, _) =
        rewrite_command("npx playwright test --project=chromium").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert!(subcommand.starts_with("run playwright test"));
}

#[test]
fn test_classify_playwright_test() {
    assert!(matches!(
        classify_command("playwright test"),
        Classification::Matched {
            tech_stack: TechStack::Npm,
            ..
        }
    ));
}

// ===========================================================================
// Playwright - command construction
// ===========================================================================

fn test_command_string(builder: &CommandBuilder) -> String {
    // CommandBuilder has no public args accessor; use command_string via the
    // trait surface by re-building through build_test_command. We assert using
    // the debug-free public API: command_string is exposed on CommandBuilder.
    builder.command_string()
}

#[test]
fn test_playwright_build_test_command_npm() {
    let analyzer = NpmAnalyzer::npm();
    let options = TestOptions {
        command: "run playwright test".to_string(),
        ..Default::default()
    };
    let builder = analyzer.build_test_command(&options);
    assert_eq!(
        test_command_string(&builder),
        "npx playwright test --reporter=json"
    );
}

#[test]
fn test_playwright_build_test_command_pnpm() {
    let analyzer = NpmAnalyzer::pnpm();
    let options = TestOptions {
        command: "run playwright test".to_string(),
        ..Default::default()
    };
    let builder = analyzer.build_test_command(&options);
    assert_eq!(
        test_command_string(&builder),
        "pnpm exec playwright test --reporter=json"
    );
}

// ===========================================================================
// Playwright - JSON output parsing
// ===========================================================================

const PLAYWRIGHT_JSON: &str = r#"{
  "config": { "rootDir": "/app" },
  "suites": [{
    "title": "checkout.spec.ts",
    "specs": [{
      "title": "applies coupon",
      "tests": [{ "projectName": "chromium", "results": [{ "status": "passed", "duration": 120 }] }]
    }, {
      "title": "rejects expired coupon",
      "tests": [{ "projectName": "chromium", "results": [{ "status": "failed", "duration": 250, "error": { "message": "expected 10 to be 20" } }] }]
    }]
  }],
  "stats": { "expected": 1, "unexpected": 1, "skipped": 1 }
}"#;

#[test]
fn test_playwright_parse_summary_and_failure_details() {
    let parser = NpmParser::new();
    let parsed: ParsedTestOutput =
        <NpmParser as TestOutputParser>::parse_test_output(&parser, PLAYWRIGHT_JSON);

    let summary = parsed.test_summary.expect("summary should be present");
    assert_eq!(summary.total, 3);
    assert_eq!(summary.passed, 1);
    assert_eq!(summary.failed, 1);
    assert_eq!(summary.ignored, 1);

    assert_eq!(parsed.failed_tests.len(), 1);
    assert!(matches!(parsed.failed_tests[0].status, TestStatus::Failed));
    assert_eq!(
        parsed.failed_tests[0].failure_details.as_deref(),
        Some("expected 10 to be 20")
    );
    assert!(parsed
        .passed_tests
        .iter()
        .any(|t| t.name.contains("applies coupon (chromium)")));
}

#[test]
fn test_playwright_parse_does_not_regress_jest_text() {
    // The pre-existing Jest text parser must still work when no JSON is present.
    let parser = NpmParser::new();
    let jest_output = "PASS src/sum.test.js\n✓ adds numbers (5 ms)\nTests: 1 passed, 1 total\n";
    let parsed = <NpmParser as TestOutputParser>::parse_test_output(&parser, jest_output);
    assert_eq!(parsed.passed_tests.len(), 1);
}

// ===========================================================================
// Prisma - command discovery
// ===========================================================================

#[test]
fn test_rewrite_prisma_validate() {
    let (stack, subcommand, _) = rewrite_command("prisma validate").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run prisma validate");
}

#[test]
fn test_rewrite_prisma_migrate_dev() {
    let (stack, subcommand, extra) = rewrite_command("prisma migrate dev").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run prisma migrate");
    // `dev` is a following argument of the migrate subcommand.
    assert_eq!(extra, vec!["dev"]);
}

#[test]
fn test_rewrite_npx_prisma_db_push() {
    let (stack, subcommand, _) = rewrite_command("npx prisma db push").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run prisma db push");
}

#[test]
fn test_classify_prisma_generate() {
    assert!(matches!(
        classify_command("prisma generate"),
        Classification::Matched {
            tech_stack: TechStack::Npm,
            ..
        }
    ));
}

// ===========================================================================
// Prisma - command construction
// ===========================================================================

#[test]
fn test_prisma_build_command_npm() {
    let analyzer = NpmAnalyzer::npm();
    let options = TestOptions {
        command: "run prisma validate".to_string(),
        ..Default::default()
    };
    let builder = analyzer.build_test_command(&options);
    assert_eq!(test_command_string(&builder), "npx prisma validate");
}

// ===========================================================================
// Prisma - output parsing
// ===========================================================================

#[test]
fn test_prisma_parse_multiple_errors() {
    let parser = NpmParser::new();
    let output = "\
Error: P1001

Can't reach database server at `localhost:5432`

Error: P4000

Introspection failed: The database schema is not healthy.
";
    let issues = parser.parse(output).data_or_default_owned();
    assert_eq!(issues.len(), 2);
    assert!(issues.iter().all(|i| i.level == IssueLevel::Error));
    assert!(issues.iter().any(|i| i.code.as_deref() == Some("P1001")));
    assert!(issues.iter().any(|i| i.code.as_deref() == Some("P4000")));
}

#[test]
fn test_prisma_parse_does_not_regress_eslint() {
    // Existing ESLint parsing must remain intact alongside Prisma detection.
    let parser = NpmParser::new();
    let output = "\
src/index.ts
  4:7   error    'unusedVar' is assigned a value but never used  @typescript-eslint/no-unused-vars
";
    let issues = parser.parse(output).data_or_default_owned();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].location.line_number, Some(4));
}

// ===========================================================================
// Direct CLI tools (tsc / eslint / prettier) - command discovery
// ===========================================================================

#[test]
fn test_rewrite_tsc_direct() {
    let (stack, subcommand, _) = rewrite_command("tsc --noEmit").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run tsc --noEmit");
}

#[test]
fn test_rewrite_npx_tsc() {
    let (stack, subcommand, _) = rewrite_command("npx tsc --noEmit").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run tsc --noEmit");
}

#[test]
fn test_rewrite_tsc_bare() {
    // `tsc` alone (project tsconfig-driven check) is still recognized.
    let (stack, subcommand, _) = rewrite_command("tsc").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand.trim(), "run tsc");
}

#[test]
fn test_rewrite_eslint_direct() {
    let (stack, subcommand, _) = rewrite_command("eslint src --ext .ts").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run eslint src --ext .ts");
}

#[test]
fn test_rewrite_npx_eslint() {
    let (stack, subcommand, _) = rewrite_command("npx eslint .").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run eslint .");
}

#[test]
fn test_rewrite_prettier_check() {
    let (stack, subcommand, _) = rewrite_command("prettier --check .").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run prettier --check .");
}

#[test]
fn test_classify_tsc_eslint_prettier_map_to_npm() {
    let commands = ["tsc", "eslint .", "npx prettier --check ."];
    for cmd in commands {
        assert!(
            matches!(
                classify_command(cmd),
                Classification::Matched {
                    tech_stack: TechStack::Npm,
                    ..
                }
            ),
            "command should classify to the npm stack: {}",
            cmd
        );
    }
}

// ===========================================================================
// Direct CLI tools (tsc / eslint / prettier) - command construction
// ===========================================================================

#[test]
fn test_tsc_build_test_command_npm() {
    let analyzer = NpmAnalyzer::npm();
    let options = TestOptions {
        command: "run tsc --noEmit".to_string(),
        ..Default::default()
    };
    let builder = analyzer.build_test_command(&options);
    assert_eq!(test_command_string(&builder), "npx tsc --noEmit");
}

#[test]
fn test_eslint_build_test_command_pnpm() {
    let analyzer = NpmAnalyzer::pnpm();
    let options = TestOptions {
        command: "run eslint .".to_string(),
        ..Default::default()
    };
    let builder = analyzer.build_test_command(&options);
    assert_eq!(test_command_string(&builder), "pnpm exec eslint .");
}

// ===========================================================================
// Plugin registration
// ===========================================================================

#[test]
fn test_npm_analyzers_registered_for_node_tools() {
    let stacks: Vec<&str> = [NpmAnalyzer::npm(), NpmAnalyzer::pnpm(), NpmAnalyzer::yarn()]
        .iter()
        .map(|a| {
            assert!(a.supports_test());
            a.tech_stack().as_str()
        })
        .collect();
    assert_eq!(stacks, vec!["npm", "pnpm", "yarn"]);
}

// ===========================================================================
// Bundler / test-runner tools (vite, tsup, vitest, next, biome)
// ===========================================================================

#[test]
fn test_rewrite_vite_build() {
    let (stack, subcommand, _) = rewrite_command("vite build").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run vite build");
}

#[test]
fn test_rewrite_npx_tsup() {
    let (stack, subcommand, _) = rewrite_command("npx tsup src/index.ts").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run tsup src/index.ts");
}

#[test]
fn test_rewrite_vitest_run() {
    let (stack, subcommand, _) = rewrite_command("vitest run").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run vitest run");
}

#[test]
fn test_rewrite_next_build() {
    let (stack, subcommand, _) = rewrite_command("next build").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run next build");
}

#[test]
fn test_rewrite_biome_check() {
    let (stack, subcommand, _) = rewrite_command("biome check .").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run biome check .");
}

#[test]
fn test_rewrite_npm_run_arbitrary_script() {
    // The script name is not a dispatch key: any `npm run <script>` is routed
    // to the npm analyzer, which resolves the tool from package.json.
    let (stack, subcommand, _) = rewrite_command("npm run deploy:prod").unwrap();
    assert_eq!(stack, TechStack::Npm);
    assert_eq!(subcommand, "run deploy:prod");
}

#[test]
fn test_build_tool_command_vitest_pnpm() {
    let analyzer = NpmAnalyzer::pnpm();
    let options = TestOptions {
        command: "run vitest run".to_string(),
        ..Default::default()
    };
    let builder = analyzer.build_test_command(&options);
    assert_eq!(builder.command_string(), "pnpm exec vitest run");
}

#[test]
fn test_build_tool_command_vite_yarn() {
    let analyzer = NpmAnalyzer::yarn();
    let options = TestOptions {
        command: "run vite build".to_string(),
        ..Default::default()
    };
    let builder = analyzer.build_test_command(&options);
    assert_eq!(builder.command_string(), "yarn vite build");
}

#[test]
fn test_npm_script_tool_resolution() {
    use analyzer::plugins::npm::{NpmTool, ScriptResolver};
    use std::collections::HashMap;

    let scripts = HashMap::from([
        ("build".to_string(), "tsup src/index.ts".to_string()),
        ("test".to_string(), "jest --runInBand".to_string()),
        ("e2e".to_string(), "playwright test".to_string()),
    ]);
    let analyzer = NpmAnalyzer::npm().with_resolver(ScriptResolver::from_scripts(scripts));

    // Tools come from the script body, not the script name.
    assert_eq!(analyzer.resolve_tool("run build"), Some(NpmTool::Tsup));
    assert_eq!(analyzer.resolve_tool("run e2e"), Some(NpmTool::Playwright));
    assert_eq!(analyzer.resolve_tool("run test"), Some(NpmTool::Jest));
    assert_eq!(analyzer.resolve_tool("run missing"), None);
}
