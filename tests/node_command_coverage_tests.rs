//! Node.js command coverage regression tests.
//!
//! These tests pin the command semantics fixed in
//! `docs/plan/nodejs-tooling-coverage-remediation.md`: package-manager
//! builtins must not become `run` scripts, pnpm flags must be preserved, and
//! direct test runners must normalize to an exec form.

use analyzer::core::{TechStack, TestAnalyzer, TestOptions};
use analyzer::discover::{classify_command, rewrite_command, Classification};
use analyzer::plugins::npm::NpmAnalyzer;

fn classify(cmd: &str) -> (TechStack, String) {
    match classify_command(cmd) {
        Classification::Matched {
            tech_stack,
            subcommand,
            ..
        } => (tech_stack, subcommand),
        other => panic!("expected a matched rule for `{cmd}`, got {other:?}"),
    }
}

fn assert_subcommand(cmd: &str, stack: TechStack, expected: &str) {
    let (actual_stack, subcommand) = classify(cmd);
    assert_eq!(actual_stack, stack, "wrong tech stack for `{cmd}`");
    assert_eq!(subcommand, expected, "wrong subcommand for `{cmd}`");
}

fn build(analyzer: &NpmAnalyzer, command: &str) -> String {
    let options = TestOptions {
        command: command.to_string(),
        ..Default::default()
    };
    analyzer.build_test_command(&options).command_string()
}

// ===========================================================================
// npm builtins and audit
// ===========================================================================

#[test]
fn npm_audit_is_a_builtin() {
    assert_subcommand("npm audit --production", TechStack::Npm, "audit");
    assert_eq!(build(&NpmAnalyzer::npm(), "audit --production"), "npm audit --production");
}

#[test]
fn npm_run_audit_stays_a_script() {
    assert_subcommand("npm run audit", TechStack::Npm, "run audit");
    assert_eq!(build(&NpmAnalyzer::npm(), "run audit"), "npm run audit");
}

#[test]
fn npm_install_ci_ls_are_builtins() {
    for (cmd, subcommand) in [
        ("npm install", "install"),
        ("npm ci", "ci"),
        ("npm ls", "ls"),
        ("npm view react", "view"),
        ("npm config get registry", "config"),
        ("npm exec eslint .", "exec"),
    ] {
        assert_subcommand(cmd, TechStack::Npm, subcommand);
    }
    assert_eq!(build(&NpmAnalyzer::npm(), "install"), "npm install");
    assert_eq!(build(&NpmAnalyzer::npm(), "ci"), "npm ci");
    assert_eq!(build(&NpmAnalyzer::npm(), "ls"), "npm ls");
}

#[test]
fn npm_run_script_fallback() {
    assert_subcommand("npm run build", TechStack::Npm, "run build");
    assert_eq!(build(&NpmAnalyzer::npm(), "run build"), "npm run build");
}

// ===========================================================================
// pnpm flag preservation and exec
// ===========================================================================

#[test]
fn pnpm_filter_flags_are_preserved() {
    assert_subcommand(
        "pnpm --filter web run lint",
        TechStack::Pnpm,
        "--filter web run lint",
    );
    assert_eq!(
        build(&NpmAnalyzer::pnpm(), "--filter web run lint"),
        "pnpm --filter web run lint"
    );
    assert_subcommand("pnpm -r run build", TechStack::Pnpm, "-r run build");
}

#[test]
fn pnpm_exec_tools_are_supported() {
    // Upstream classification normalizes `pnpm exec <tool>` to `run <tool>`;
    // the analyzer then maps it back to the `pnpm exec` form.
    assert_subcommand("pnpm exec eslint .", TechStack::Pnpm, "run eslint");
    assert_eq!(
        build(&NpmAnalyzer::pnpm(), "run eslint ."),
        "pnpm exec eslint ."
    );

    assert_subcommand(
        "pnpm exec playwright test --project=chromium",
        TechStack::Pnpm,
        "run playwright",
    );
    assert_eq!(
        build(&NpmAnalyzer::pnpm(), "run playwright test --project=chromium"),
        "pnpm exec playwright test --project=chromium --reporter=json"
    );
}

#[test]
fn pnpm_arbitrary_scripts_are_supported() {
    assert_subcommand("pnpm build", TechStack::Pnpm, "build");
    assert_subcommand("pnpm run build", TechStack::Pnpm, "run build");
    assert_eq!(build(&NpmAnalyzer::pnpm(), "build"), "pnpm build");
}

// ===========================================================================
// yarn scripts, workspace, builtins
// ===========================================================================

#[test]
fn yarn_arbitrary_scripts_and_workspace() {
    assert_subcommand("yarn build", TechStack::Yarn, "build");
    assert_eq!(build(&NpmAnalyzer::yarn(), "build"), "yarn build");

    assert_subcommand("yarn workspace web lint", TechStack::Yarn, "workspace web lint");
    assert_eq!(
        build(&NpmAnalyzer::yarn(), "workspace web lint"),
        "yarn workspace web lint"
    );

    assert_subcommand("yarn install", TechStack::Yarn, "install");
    assert_eq!(build(&NpmAnalyzer::yarn(), "install"), "yarn install");
}

#[test]
fn yarn_audit_is_a_builtin() {
    assert_subcommand("yarn audit", TechStack::Yarn, "audit");
    assert_eq!(build(&NpmAnalyzer::yarn(), "audit"), "yarn audit");
}

// ===========================================================================
// Direct test runners
// ===========================================================================

#[test]
fn jest_vitest_mocha_are_directly_runnable() {
    assert_subcommand("jest --ci", TechStack::Npm, "run jest --ci");
    assert_eq!(build(&NpmAnalyzer::npm(), "run jest --ci"), "npx jest --ci");

    assert_subcommand("vitest run", TechStack::Npm, "run vitest run");
    assert_eq!(build(&NpmAnalyzer::npm(), "run vitest run"), "npx vitest run");

    assert_subcommand("mocha test/", TechStack::Npm, "run mocha test/");
    assert_eq!(build(&NpmAnalyzer::npm(), "run mocha test/"), "npx mocha test/");
}

#[test]
fn pnpm_and_yarn_test_runners_use_exec_form() {
    assert_eq!(build(&NpmAnalyzer::pnpm(), "exec jest"), "pnpm exec jest");
    assert_eq!(build(&NpmAnalyzer::yarn(), "vitest run"), "yarn vitest run");
}

#[test]
fn node_test_runs_the_interpreter_directly() {
    assert_subcommand("node --test", TechStack::Npm, "run node --test");
    assert_eq!(build(&NpmAnalyzer::npm(), "run node --test"), "node --test");
    assert_eq!(
        build(&NpmAnalyzer::npm(), "run node --test --test-name-pattern=foo"),
        "node --test --test-name-pattern=foo"
    );
}

// ===========================================================================
// Existing direct tools keep their normalization
// ===========================================================================

#[test]
fn existing_direct_tools_are_unchanged() {
    assert_eq!(build(&NpmAnalyzer::npm(), "run tsc --noEmit"), "npx tsc --noEmit");
    assert_eq!(build(&NpmAnalyzer::npm(), "run eslint ."), "npx eslint .");
    assert_eq!(
        build(&NpmAnalyzer::npm(), "run prettier --check ."),
        "npx prettier --check ."
    );
    assert_eq!(
        rewrite_command("npx prettier --check .").unwrap().1,
        "run prettier --check ."
    );
}