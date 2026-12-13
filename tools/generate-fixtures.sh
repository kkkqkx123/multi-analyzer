#!/usr/bin/env bash
# Regenerate the git-tracked raw-output fixtures under tests/data/raw_output/.
#
# Why this exists
# ---------------
# Integration tests capture real toolchain output into a runtime directory
# (target/test-artifacts/, see tests/common.rs). They never write to
# tests/data/raw_output/ — that directory holds curated, git-tracked
# fixtures, and a test run on a machine with a missing or broken toolchain
# would otherwise silently replace them with error text.
#
# This script is the only sanctioned way to refresh those fixtures:
#
#   tools/generate-fixtures.sh            # stage previews, review them
#   tools/generate-fixtures.sh --commit   # copy previews into the repo
#
# The default run writes to target/test-artifacts/fixture-preview/ so a
# broken toolchain cannot touch the tracked files. Only the explicit
# `--commit` step overwrites fixtures, after you have reviewed the preview.
#
# Extending: add a new `generate <name> <workdir> <command...>` line to the
# list below, mirroring the command used by the corresponding integration
# test.
set -u

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
FIXTURE_DIR="$ROOT/tests/data/raw_output"
PREVIEW_DIR="$ROOT/target/test-artifacts/fixture-preview"
FIXTURES_SRC="$ROOT/tests/data/fixtures"

commit=no
if [ "${1:-}" = "--commit" ]; then
    commit=yes
fi

mkdir -p "$PREVIEW_DIR"

# generate <fixture-name> <tool> <workdir> <command...>
# Runs the command (stdout+stderr merged, matching tests/common.rs
# run_command) and stages the output. Skips when the tool or the fixture
# project is unavailable instead of staging garbage.
generate() {
    local name="$1" tool="$2" workdir="$3"
    shift 3

    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "SKIP  $name: '$tool' not found in PATH"
        return 0
    fi
    if [ ! -d "$workdir" ]; then
        echo "SKIP  $name: fixture project '$workdir' missing"
        return 0
    fi

    echo "RUN   $name: $* (in ${workdir#$ROOT/})"
    (cd "$workdir" && "$@" >"$PREVIEW_DIR/$name.txt" 2>&1)
    echo "OK    $name -> ${PREVIEW_DIR#$ROOT/}/$name.txt"
}

echo "Staging fixture previews in ${PREVIEW_DIR#$ROOT/}"
echo

# ── Go (tests/go_integration_tests.rs) ────────────────────────────────
GO_PROJECT="$FIXTURES_SRC/go-project"
generate go_build      go "$GO_PROJECT" go build ./...
generate go_vet        go "$GO_PROJECT" go vet ./...
generate go_test       go "$GO_PROJECT" go test -v ./...

# ── npm (tests/npm_integration_tests.rs) ──────────────────────────────
NPM_PROJECT="$FIXTURES_SRC/npm-project"
generate npm_audit     npm "$NPM_PROJECT" npm audit
generate npm_ls        npm "$NPM_PROJECT" npm ls --depth=0
if command -v npm >/dev/null 2>&1 && [ -d "$NPM_PROJECT" ]; then
    if (cd "$NPM_PROJECT" && npx eslint . --ext .ts \
            >"$PREVIEW_DIR/npm_eslint.txt" 2>&1); then
        echo "OK    npm_eslint (npx eslint)"
    elif (cd "$NPM_PROJECT" && npm run lint \
            >"$PREVIEW_DIR/npm_eslint.txt" 2>&1); then
        echo "OK    npm_eslint (npm run lint)"
    else
        # Do not leave a stale preview behind for a skipped fixture.
        rm -f "$PREVIEW_DIR/npm_eslint.txt"
        echo "SKIP  npm_eslint: both npx eslint and npm run lint failed"
    fi
fi

# ── Maven (tests/maven_integration_tests.rs) ──────────────────────────
MAVEN_PROJECT="$FIXTURES_SRC/maven-project"
generate maven_compile mvn "$MAVEN_PROJECT" mvn compile -q
generate maven_test    mvn "$MAVEN_PROJECT" mvn test -q

echo
if [ "$commit" = "yes" ]; then
    staged=$(find "$PREVIEW_DIR" -name '*.txt' | wc -l)
    if [ "$staged" -eq 0 ]; then
        echo "Nothing staged; nothing to commit."
        exit 0
    fi
    echo "Committing $staged fixture(s) to ${FIXTURE_DIR#$ROOT/}:"
    for src in "$PREVIEW_DIR"/*.txt; do
        name="$(basename "$src")"
        cp "$src" "$FIXTURE_DIR/$name"
        echo "  wrote $name"
    done
    echo
    echo "Review the diff with: git diff tests/data/raw_output/"
else
    echo "Previews staged. Review them, then run:"
    echo "  tools/generate-fixtures.sh --commit"
fi
