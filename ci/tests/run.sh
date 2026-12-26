#!/usr/bin/env bash
# Test suite for the fallow GitLab CI template and bash helpers
# Run: bash ci/tests/run.sh

set -o pipefail
# A Git hook sets these variables. The Git commands of the fixtures would then
# change the repository of the caller.
# shellcheck disable=SC2046
unset $(git rev-parse --local-env-vars)

DIR="$(cd "$(dirname "$0")" && pwd)"
FIXTURES="$DIR/fixtures"
PASSED=0
FAILED=0
ERRORS=()

# --- Helpers ---

pass() { PASSED=$((PASSED + 1)); echo "  ✓ $1"; }
fail() { FAILED=$((FAILED + 1)); ERRORS+=("$1: $2"); echo "  x $1: $2"; }

assert_contains() {
  local output="$1" expected="$2" name="$3"
  if [[ "$output" == *"$expected"* ]]; then
    pass "$name"
  else
    fail "$name" "expected to contain: $expected"
  fi
}

assert_not_contains() {
  local output="$1" unexpected="$2" name="$3"
  if [[ "$output" == *"$unexpected"* ]]; then
    fail "$name" "should NOT contain: $unexpected"
  else
    pass "$name"
  fi
}

assert_json_length() {
  local output="$1" expected="$2" name="$3"
  local actual
  actual=$(echo "$output" | jq 'length' 2>/dev/null)
  if [ "$actual" = "$expected" ]; then
    pass "$name"
  else
    fail "$name" "expected length $expected, got $actual"
  fi
}

assert_valid_json() {
  local output="$1" name="$2"
  if echo "$output" | jq -e '.' > /dev/null 2>&1; then
    pass "$name"
  else
    fail "$name" "invalid JSON output"
  fi
}

assert_valid_markdown() {
  local output="$1" name="$2"
  if [ -n "$output" ]; then
    pass "$name"
  else
    fail "$name" "empty markdown output"
  fi
}

# =========================================================================
# GitLab-specific install path tests
# =========================================================================

echo ""
echo "=== GitLab install path ==="

gitlab_before_script_block() {
  local start="$1"
  local end="$2"
  awk -v start="$start" -v end="$end" '
    index($0, start) { seen=1; next }
    seen && /^[[:space:]]*-[[:space:]]*\|[[:space:]]*$/ { in_block=1; next }
    in_block && index($0, end) { exit }
    in_block {
      sub(/^      /, "")
      print
    }
  ' "$DIR/../gitlab-ci.yml" | sed "s|/tmp/fallow-|$INSTALL_TMP/fallow-|g"
}

gitlab_install_script() {
  gitlab_before_script_block "# Validate and install fallow" "# Prepare bash scripts"
}

# Keep each copy of the runner and its scripts in this test directory.
INSTALL_TMP=$(mktemp -d /tmp/fallow-gitlab.XXXXXXXX) || exit 1
GITLAB_INSTALL_SCRIPT="$(gitlab_install_script)"
GITLAB_SCRIPT_PREP_SCRIPT="$(gitlab_before_script_block "# Prepare bash scripts for MR integration" "# Write the analysis script")"
GITLAB_RUN_WRITER_SCRIPT="$(gitlab_before_script_block "# Write the analysis script" "  script:")"
trap 'rm -rf "$INSTALL_TMP"' EXIT
mkdir -p "$INSTALL_TMP/pinned" "$INSTALL_TMP/range" "$INSTALL_TMP/unsafe" "$INSTALL_TMP/empty"

cat > "$INSTALL_TMP/pinned/package.json" <<'JSON'
{"devDependencies":{"fallow":"2.7.3"}}
JSON
cat > "$INSTALL_TMP/range/package.json" <<'JSON'
{"dependencies":{"fallow":"^2.52.0"}}
JSON
cat > "$INSTALL_TMP/unsafe/package.json" <<'JSON'
{"devDependencies":{"fallow":"workspace:*"}}
JSON

run_gitlab_install() {
  local root="$1"
  local version="$2"
  FALLOW_ROOT="$root" FALLOW_VERSION="$version" FALLOW_INSTALL_DRY_RUN=true /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1
}

assert_contains "$GITLAB_INSTALL_SCRIPT" "bash -eo pipefail <<'FALLOW_INSTALL_EOF'" \
  "install: wrapper invokes bash with pipefail"
assert_contains "$GITLAB_SCRIPT_PREP_SCRIPT" "bash -eo pipefail <<'FALLOW_SCRIPT_PREP_EOF'" \
  "script prep: wrapper invokes bash with pipefail"
assert_contains "$GITLAB_RUN_WRITER_SCRIPT" "bash -eo pipefail <<'FALLOW_RUN_WRITER_EOF'" \
  "run writer: wrapper invokes bash with pipefail"


OUT=$(run_gitlab_install "$INSTALL_TMP/pinned" "")
assert_contains "$OUT" "fallow@^4" "install: default ignores the project version"

for report in "$FIXTURES"/*.json; do
  if jq -e '.protocol_version == 1' "$report" >/dev/null; then
    pass "v4 report: $(basename "$report")"
  else
    fail "v4 report" "$report has no protocol_version 1"
  fi
done
for command in security duplication; do
  out=$(FALLOW_COMMAND="$command" FALLOW_TYPE_AWARE_REQUIRE=complete FALLOW_INSTALL_DRY_RUN=true /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
  if [ "$?" = 2 ]; then
    assert_contains "$out" ".fallowrc typeAware.require" "$command rejects the removed FALLOW_TYPE_AWARE_REQUIRE variable"
  else
    fail "$command rejects the removed FALLOW_TYPE_AWARE_REQUIRE variable" "$out"
  fi
  out=$(FALLOW_COMMAND="$command" FALLOW_TYPE_AWARE=true FALLOW_INSTALL_DRY_RUN=true /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
  assert_contains "$out" "DRY RUN: npm install" "$command installs the CLI"
  assert_not_contains "$out" "fallow-type-aware@" "$command skips provisioning"
done

while read -r setting hint; do
  out=$(env "$setting" FALLOW_INSTALL_DRY_RUN=true /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
  if [ "$?" = 2 ] && [[ "$out" == *"$hint"* ]]; then
    pass "migration: $setting"
  else
    fail "migration: $setting" "$out"
  fi
done <<'INPUTS'
FALLOW_DUPES_MODE=false .fallowrc duplication.mode
FALLOW_DUPES_MODE=strict .fallowrc duplication.mode: "exact"
FALLOW_DUPES_MODE=mild .fallowrc duplication.mode: "exact"
FALLOW_DUPES_MODE=weak duplication.normalization.ignoreStringValues: true
FALLOW_DUPES_MODE=semantic duplication.normalization.consistentIdentifiers: false
FALLOW_MIN_TOKENS=false .fallowrc duplication.minTokens
FALLOW_MIN_LINES=false .fallowrc duplication.minLines
FALLOW_THRESHOLD=false .fallowrc duplication.threshold
FALLOW_SKIP_LOCAL=false .fallowrc duplication.skipLocal
FALLOW_CROSS_LANGUAGE=false .fallowrc duplication.crossLanguage
FALLOW_IGNORE_IMPORTS=false .fallowrc duplication.ignoreImports
FALLOW_MAX_CYCLOMATIC=false .fallowrc health.maxCyclomatic
FALLOW_MAX_COGNITIVE=false .fallowrc health.maxCognitive
FALLOW_MAX_CRAP=false .fallowrc health.maxCrap
FALLOW_MAX_FILE_LINES=false .fallowrc health.maxFileLines
FALLOW_TOP=false FALLOW_ARGS --top
FALLOW_SORT=false FALLOW_ARGS --sort
FALLOW_FILE_SCORES=false FALLOW_ARGS --file-scores
FALLOW_HOTSPOTS=false FALLOW_ARGS --hotspots
FALLOW_TARGETS=false FALLOW_ARGS --targets
FALLOW_COMPLEXITY=false FALLOW_ARGS --complexity
FALLOW_SINCE=false FALLOW_ARGS --since
FALLOW_MIN_COMMITS=false FALLOW_ARGS --min-commits
FALLOW_MIN_INVOCATIONS_HOT=false FALLOW_ARGS --min-invocations-hot
FALLOW_MIN_OBSERVATION_VOLUME=false FALLOW_ARGS --min-observation-volume
FALLOW_LOW_TRAFFIC_THRESHOLD=false FALLOW_ARGS --low-traffic-threshold
FALLOW_PRODUCTION_DEAD_CODE=false .fallowrc production.deadCode
FALLOW_AUDIT_DEAD_CODE_BASELINE=false FALLOW_BASELINE
FALLOW_PRODUCTION_HEALTH=false .fallowrc production.health
FALLOW_HEALTH_BASELINE=false FALLOW_BASELINE
FALLOW_AUDIT_HEALTH_BASELINE=false FALLOW_BASELINE
FALLOW_PRODUCTION_DUPES=false .fallowrc production.duplication
FALLOW_DUPES_BASELINE=false FALLOW_BASELINE
FALLOW_AUDIT_DUPES_BASELINE=false FALLOW_BASELINE
FALLOW_INCLUDE_ENTRY_EXPORTS=false .fallowrc includeEntryExports
FALLOW_TYPE_AWARE_PROJECTS=false .fallowrc typeAware.projects
FALLOW_TYPE_AWARE_REQUIRE=false .fallowrc typeAware.require
FALLOW_COMMAND=check FALLOW_COMMAND=dead-code
FALLOW_ISSUE_TYPES=cycles,circular-deps FALLOW_ONLY_RULES=cycles
FALLOW_COMMAND=dupes FALLOW_COMMAND=duplication
FALLOW_ONLY=health FALLOW_ONLY_ANALYSES
FALLOW_SKIP=health FALLOW_SKIP_ANALYSES
FALLOW_FAIL_ON_ISSUES=false FALLOW_FINDINGS_GATE
INPUTS
# FALLOW_SKIP_INSTALL: reuse a fallow already on PATH instead of npm install.
SKIP_BIN="$INSTALL_TMP/skip-bin"
mkdir -p "$SKIP_BIN"
cat > "$SKIP_BIN/fallow" <<'SH'
#!/usr/bin/env bash
echo "fallow 4.9.9"
SH
chmod +x "$SKIP_BIN/fallow"

# FALLOW_INSTALL_DRY_RUN=true stays set so the assertion proves the skip path
# short-circuits before the npm-install dry-run hook ever runs.
rm -f "$INSTALL_TMP/fallow-version-spec"
OUT=$(PATH="$SKIP_BIN:$PATH" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_SKIP_INSTALL=true FALLOW_INSTALL_DRY_RUN=true \
  /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
skip_status=$?
if [ "$skip_status" -eq 0 ]; then
  pass "install: FALLOW_SKIP_INSTALL succeeds when fallow is on PATH"
else
  fail "install: FALLOW_SKIP_INSTALL succeeds when fallow is on PATH" "exit=$skip_status: $OUT"
fi
assert_contains "$OUT" "Using pre-installed fallow 4.9.9" "install: FALLOW_SKIP_INSTALL reuses fallow on PATH"
assert_contains "$(cat "$INSTALL_TMP/fallow-version-source" 2>/dev/null || true)" "PATH (FALLOW_SKIP_INSTALL)" "install: FALLOW_SKIP_INSTALL records PATH as the version source"
assert_not_contains "$OUT" "DRY RUN: npm install" "install: FALLOW_SKIP_INSTALL skips npm install"
# The skip path must record the binary's semver to "$INSTALL_TMP/fallow-version-spec" so the
# MR-integration script-prep block can pin remote scripts (parity with install path).
assert_contains "$(cat "$INSTALL_TMP/fallow-version-spec" 2>/dev/null || true)" "4.9.9" "install: FALLOW_SKIP_INSTALL records binary semver for script-prep parity"

# No fallow on PATH -> clear, early error (controlled PATH keeps this hermetic).
OUT=$(PATH="/usr/bin:/bin" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_SKIP_INSTALL=true FALLOW_INSTALL_DRY_RUN=true \
  /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
skip_status=$?
if [ "$skip_status" -eq 2 ]; then
  pass "install: FALLOW_SKIP_INSTALL fails with exit 2 when fallow is missing"
else
  fail "install: FALLOW_SKIP_INSTALL fails with exit 2 when fallow is missing" "expected exit 2, got $skip_status"
fi
assert_contains "$OUT" "no 'fallow' binary is on PATH" "install: FALLOW_SKIP_INSTALL explains missing binary"
assert_not_contains "$OUT" "DRY RUN: npm install" "install: missing-binary path never reaches npm install"

# A Node that pnpm installs can leave the npm global bin folder off PATH
# (#5242). The install block then finds fallow in that folder and records it
# for the run script. Controlled PATH keeps a host fallow out of the test.
GBIN_TOOLS="$INSTALL_TMP/gbin-tools"
GBIN_PREFIX="$INSTALL_TMP/gbin-prefix"
mkdir -p "$GBIN_TOOLS" "$GBIN_PREFIX/bin"
ln -sf "$(command -v node)" "$GBIN_TOOLS/node"
cat > "$GBIN_TOOLS/npm" <<'SH'
#!/usr/bin/env bash
if [ "$1" = "prefix" ] && [ "$2" = "-g" ]; then
  printf '%s\n' "${STUB_NPM_PREFIX:?}"
fi
exit 0
SH
cat > "$GBIN_PREFIX/bin/fallow" <<'SH'
#!/usr/bin/env bash
echo "fallow 4.9.9"
SH
chmod +x "$GBIN_TOOLS/npm" "$GBIN_PREFIX/bin/fallow"
rm -f "$INSTALL_TMP/fallow-bin-dir"
OUT=$(PATH="$GBIN_TOOLS:/usr/bin:/bin" STUB_NPM_PREFIX="$GBIN_PREFIX" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_VERSION=4.9.9 FALLOW_TYPE_AWARE=false /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
gbin_status=$?
if [ "$gbin_status" -eq 0 ]; then
  pass "install: finds fallow in the npm global bin folder off PATH"
else
  fail "install: finds fallow in the npm global bin folder off PATH" "exit=$gbin_status: $OUT"
fi
assert_contains "$OUT" "Installed fallow 4.9.9" "install: reports the version of fallow from the npm global bin folder"
assert_not_contains "$OUT" "unknown version" "install: never reports an unknown version when npm installed fallow"
assert_contains "$(cat "$INSTALL_TMP/fallow-bin-dir" 2>/dev/null || true)" "$GBIN_PREFIX/bin" "install: records the npm global bin folder for the run script"

rm -f "$GBIN_PREFIX/bin/fallow" "$INSTALL_TMP/fallow-bin-dir"
OUT=$(PATH="$GBIN_TOOLS:/usr/bin:/bin" STUB_NPM_PREFIX="$GBIN_PREFIX" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_VERSION=4.9.9 FALLOW_TYPE_AWARE=false /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
gbin_status=$?
if [ "$gbin_status" -eq 2 ]; then
  pass "install: fails with exit 2 when npm installed no fallow command"
else
  fail "install: fails with exit 2 when npm installed no fallow command" "expected exit 2, got $gbin_status"
fi
assert_contains "$OUT" "does not contain a fallow command" "install: explains the missing fallow command"

# A different fallow earlier on PATH must not run in place of the installed one.
printf '#!/usr/bin/env bash\necho "fallow 4.9.9"\n' > "$GBIN_PREFIX/bin/fallow"
printf '#!/usr/bin/env bash\necho "fallow 1.0.0"\n' > "$GBIN_TOOLS/fallow"
chmod +x "$GBIN_PREFIX/bin/fallow" "$GBIN_TOOLS/fallow"
OUT=$(PATH="$GBIN_TOOLS:/usr/bin:/bin" STUB_NPM_PREFIX="$GBIN_PREFIX" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_VERSION=4.9.9 FALLOW_TYPE_AWARE=false /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
assert_contains "$OUT" "Installed fallow 4.9.9" "install: runs the installed fallow when another fallow is on PATH"
assert_contains "$(cat "$INSTALL_TMP/fallow-bin-dir" 2>/dev/null || true)" "$GBIN_PREFIX/bin" "install: records the npm global bin folder when another fallow is on PATH"

# With the npm global bin folder on PATH, the template records nothing.
OUT=$(PATH="$GBIN_PREFIX/bin:$GBIN_TOOLS:/usr/bin:/bin" STUB_NPM_PREFIX="$GBIN_PREFIX" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_VERSION=4.9.9 FALLOW_TYPE_AWARE=false /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
if [ ! -e "$INSTALL_TMP/fallow-bin-dir" ]; then
  pass "install: records no bin folder when the npm global bin folder is on PATH"
else
  fail "install: records no bin folder when the npm global bin folder is on PATH" "$(cat "$INSTALL_TMP/fallow-bin-dir")"
fi

# A shell executor can keep /tmp between jobs. FALLOW_SKIP_INSTALL must remove
# a bin folder that an earlier job recorded.
printf '%s\n' "$GBIN_PREFIX/bin" > "$INSTALL_TMP/fallow-bin-dir"
PATH="$SKIP_BIN:/usr/bin:/bin" FALLOW_ROOT="$INSTALL_TMP/empty" FALLOW_SKIP_INSTALL=true \
  /bin/sh -c "$GITLAB_INSTALL_SCRIPT" > /dev/null 2>&1
if [ ! -e "$INSTALL_TMP/fallow-bin-dir" ]; then
  pass "install: FALLOW_SKIP_INSTALL removes a bin folder from an earlier job"
else
  fail "install: FALLOW_SKIP_INSTALL removes a bin folder from an earlier job" "$INSTALL_TMP/fallow-bin-dir still exists"
fi

# A version range or `latest` must still let the MR integration download its
# scripts: the install block records the installed exact version, and the
# script prep pins the download to the matching release tag (issue #4841).
# The stubs sit in the bin folder of a fake npm global prefix, as after a real
# `npm install -g`.
RANGE_PREFIX="$INSTALL_TMP/range-prefix"
RANGE_BIN="$RANGE_PREFIX/bin"
RANGE_WORK="$INSTALL_TMP/range-work"
mkdir -p "$RANGE_BIN" "$RANGE_WORK"
cat > "$RANGE_BIN/npm" <<SH
#!/usr/bin/env bash
if [ "\$1" = "prefix" ] && [ "\$2" = "-g" ]; then
  printf '%s\\n' "$RANGE_PREFIX"
fi
if [ "\$1" = "install" ] && [ -n "\${STUB_NPM_LOG:-}" ]; then
  printf '%s\\n' "\$*" >> "\$STUB_NPM_LOG"
fi
exit 0
SH
cat > "$RANGE_BIN/fallow" <<'SH'
#!/usr/bin/env bash
if [ -n "${STUB_FALLOW_RAW_VERSION+set}" ]; then
  printf '%b' "$STUB_FALLOW_RAW_VERSION"
  exit "${STUB_FALLOW_VERSION_EXIT:-0}"
fi
echo "fallow ${STUB_FALLOW_VERSION:-4.44.1}"
if [ -n "${STUB_FALLOW_VERIFIED_LINE:-}" ]; then
  printf '%s\n' "$STUB_FALLOW_VERIFIED_LINE"
fi
exit "${STUB_FALLOW_VERSION_EXIT:-0}"
SH
cat > "$RANGE_BIN/curl" <<'SH'
#!/usr/bin/env bash
out=""
url=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    http*) url="$1"; shift ;;
    *) shift ;;
  esac
done
printf '%s\n' "$url" >> "${STUB_CURL_LOG:?}"
printf '%s\n' '#!/usr/bin/env bash' > "$out"
SH
chmod +x "$RANGE_BIN/npm" "$RANGE_BIN/fallow" "$RANGE_BIN/curl"

run_range_install_and_prep() {
  local root="$1"
  local version="$2"
  rm -f "$INSTALL_TMP/fallow-version-spec" "$INSTALL_TMP/curl.log"
  rm -rf "$INSTALL_TMP/fallow-scripts"
  PATH="$RANGE_BIN:$PATH" FALLOW_ROOT="$root" FALLOW_VERSION="$version" FALLOW_TYPE_AWARE=false \
    /bin/sh -c "$GITLAB_INSTALL_SCRIPT" > /dev/null 2>&1 || return 1
  (cd "$RANGE_WORK" && PATH="$RANGE_BIN:$PATH" STUB_CURL_LOG="$INSTALL_TMP/curl.log" \
    FALLOW_COMMENT=true FALLOW_REVIEW=false FALLOW_MUTATION=false FALLOW_VERSION="$version" FALLOW_SCRIPTS_REF="" \
    /bin/sh -c "$GITLAB_SCRIPT_PREP_SCRIPT" 2>&1)
}

OUT=$(run_range_install_and_prep "$INSTALL_TMP/range" "")
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "script prep: default range with comments succeeds"
else
  fail "script prep: default range with comments succeeds" "exit=$cmd_status: $OUT"
fi
assert_contains "$OUT" "pinned to v4.44.1" "script prep: default range pins scripts to the installed version"
assert_contains "$(cat "$INSTALL_TMP/curl.log" 2>/dev/null || true)" "fallow/v4.44.1/ci/scripts/comment.sh" \
  "script prep: default range downloads scripts of the installed tag"

OUT=$(run_range_install_and_prep "$INSTALL_TMP/empty" "latest")
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "script prep: FALLOW_VERSION=latest with comments succeeds"
else
  fail "script prep: FALLOW_VERSION=latest with comments succeeds" "exit=$cmd_status: $OUT"
fi
assert_contains "$OUT" "pinned to v4.44.1" "script prep: latest pins scripts to the installed version"


for version in 3.9.0 5.0.0; do
  for skip in true false; do
    out=$(PATH="$RANGE_BIN:$PATH" FALLOW_ROOT="$INSTALL_TMP/empty" FALLOW_TYPE_AWARE=false \
      STUB_FALLOW_VERSION="$version" FALLOW_SKIP_INSTALL="$skip" /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
    if [ "$?" = 2 ] && [[ "$out" == *"$version"* ]]; then
      pass "reject $version with skip=$skip"
    else
      fail "reject $version with skip=$skip" "$out"
    fi
  done
done

# Two-line npm launcher --version output (with trailing verified: line) must
# pass for v4 (including prerelease and build suffixes), install the matching
# sidecar, write clean semver to fallow-version-spec, and produce the
# major-version diagnostic for v3 and v5.
for v4_ver in 4.44.1 4.1.2-rc-hotfix.1 4.1.2+ci.7; do
  rm -f "$INSTALL_TMP/npm-sidecar.log"
  OUT=$(STUB_FALLOW_VERSION="$v4_ver" \
    STUB_FALLOW_VERIFIED_LINE="verified: yes (cache hit at /example/.fallow-verified); fallow ${v4_ver} signed" \
    STUB_NPM_LOG="$INSTALL_TMP/npm-sidecar.log" \
    PATH="$RANGE_BIN:$PATH" FALLOW_ROOT="$INSTALL_TMP/range" FALLOW_VERSION="" FALLOW_TYPE_AWARE=true \
    /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
  cmd_status=$?
  if [ "$cmd_status" -eq 0 ] && [ "$(cat "$INSTALL_TMP/fallow-version-spec" 2>/dev/null || true)" = "$v4_ver" ]; then
    pass "install: two-line npm launcher v4 output ($v4_ver) writes clean semver"
  else
    fail "install: two-line npm launcher v4 output ($v4_ver) writes clean semver" "exit=$cmd_status out=$OUT"
  fi
  assert_contains "$(cat "$INSTALL_TMP/npm-sidecar.log" 2>/dev/null || true)" \
    "fallow-type-aware@${v4_ver}" \
    "install: two-line npm launcher v4 output ($v4_ver) installs matching sidecar"
  PREP_OUT=$(cd "$RANGE_WORK" && PATH="$RANGE_BIN:$PATH" STUB_CURL_LOG="$INSTALL_TMP/curl.log" \
    FALLOW_COMMENT=true FALLOW_REVIEW=false FALLOW_MUTATION=false FALLOW_VERSION="" FALLOW_SCRIPTS_REF="" \
    /bin/sh -c "$GITLAB_SCRIPT_PREP_SCRIPT" 2>&1)
  assert_contains "$PREP_OUT" "pinned to v${v4_ver}" "script prep: two-line npm launcher v4 output ($v4_ver) pins scripts"
done

for version in 3.59.1 5.0.0; do
  out=$(PATH="$RANGE_BIN:$PATH" FALLOW_ROOT="$INSTALL_TMP/empty" FALLOW_TYPE_AWARE=false \
    STUB_FALLOW_VERSION="$version" \
    STUB_FALLOW_VERIFIED_LINE="verified: yes (cache hit at /example/.fallow-verified); fallow ${version} signed" \
    /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
  if [ "$?" = 2 ] && [[ "$out" == *"Found fallow ${version}"* ]]; then
    pass "reject two-line npm launcher $version with major-version diagnostic"
  else
    fail "reject two-line npm launcher $version with major-version diagnostic" "$out"
  fi
done

for bad_case in \
  "non-zero-exit|fallow 4.44.1\n|1" \
  "trailing-lf-blank|fallow 4.44.1\n\n|0" \
  "bad-prerelease|fallow 4.1.2-..\n|0" \
  "embedded-cr|fallow 4.44.1\nverified: yes (ok\r::error::x)\n|0" \
  "verified-no|fallow 4.44.1\nverified: no (sig-invalid)\n|0" \
  "bad-annotation|fallow 4.44.1\nverified: yes (sentinel /tmp/s); fallow 4.44.1 tampered\n|0" \
  "extra-line|fallow 4.44.1\nverified: yes (sentinel /tmp/s)\nextra\n|0"
do
  IFS='|' read -r label raw code <<< "$bad_case"
  out=$(PATH="$RANGE_BIN:$PATH" FALLOW_ROOT="$INSTALL_TMP/empty" FALLOW_TYPE_AWARE=false \
    STUB_FALLOW_RAW_VERSION="$raw" STUB_FALLOW_VERSION_EXIT="$code" \
    /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
  if [ "$?" = 2 ] && [[ "$out" == *"Cannot read the installed Fallow version"* ]]; then
    pass "reject malformed --version ($label)"
  else
    fail "reject malformed --version ($label)" "$out"
  fi
done
SCRIPT_PREP_TMP="$INSTALL_TMP/script-prep"
mkdir -p "$SCRIPT_PREP_TMP/ci/scripts"
printf '%s\n' '#!/usr/bin/env bash' 'echo comment' > "$SCRIPT_PREP_TMP/ci/scripts/comment.sh"
printf '%s\n' '#!/usr/bin/env bash' 'echo review' > "$SCRIPT_PREP_TMP/ci/scripts/review.sh"
printf '%s\n' '#!/usr/bin/env bash' 'echo common' > "$SCRIPT_PREP_TMP/ci/scripts/gitlab_common.sh"
rm -rf "$INSTALL_TMP/fallow-scripts"
OUT=$(cd "$SCRIPT_PREP_TMP" && FALLOW_COMMENT=true FALLOW_REVIEW=false /bin/sh -c "$GITLAB_SCRIPT_PREP_SCRIPT" 2>&1)
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "script prep: wrapped block runs under sh"
else
  fail "script prep: wrapped block runs under sh" "$OUT"
fi
if [ -x "$INSTALL_TMP/fallow-scripts/comment.sh" ] && [ -x "$INSTALL_TMP/fallow-scripts/review.sh" ] && [ -x "$INSTALL_TMP/fallow-scripts/gitlab_common.sh" ]; then
  pass "script prep: copies vendored scripts"
else
  fail "script prep: copies vendored scripts" "expected executable scripts in $INSTALL_TMP/fallow-scripts"
fi
assert_contains "$OUT" "WARNING: 2 script(s) are missing" "script prep: counts the vendored scripts that are missing"
for f in mutation.sh mutation_common.sh; do
  printf '%s\n' '#!/usr/bin/env bash' > "$SCRIPT_PREP_TMP/ci/scripts/$f"
done
OUT=$(cd "$SCRIPT_PREP_TMP" && FALLOW_COMMENT=true FALLOW_REVIEW=false /bin/sh -c "$GITLAB_SCRIPT_PREP_SCRIPT" 2>&1)
assert_contains "$OUT" "Scripts ready" "script prep: vendored scripts are ready"
assert_not_contains "$OUT" "ownload" "script prep: vendored scripts report no download"

rm -f "$INSTALL_TMP/fallow-run.sh"
OUT=$(/bin/sh -c "$GITLAB_RUN_WRITER_SCRIPT" 2>&1)
cmd_status=$?
if [ "$cmd_status" -eq 0 ] && [ -x "$INSTALL_TMP/fallow-run.sh" ]; then
  pass "run writer: wrapped block runs under sh"
else
  fail "run writer: wrapped block runs under sh" "$OUT"
fi
if bash -n "$INSTALL_TMP/fallow-run.sh" 2>"$INSTALL_TMP/fallow-run-syntax.err"; then
  pass "run writer: generated analysis script is valid bash"
else
  fail "run writer: generated analysis script is valid bash" "$(cat "$INSTALL_TMP/fallow-run-syntax.err")"
fi
RUN_PATH_TMP="$INSTALL_TMP/run-path"
mkdir -p "$RUN_PATH_TMP"
printf '#!/usr/bin/env bash\necho "fallow 4.9.9"\n' > "$RUN_PATH_TMP/fallow"
chmod +x "$RUN_PATH_TMP/fallow"
printf '%s\n' "$RUN_PATH_TMP" > "$INSTALL_TMP/fallow-bin-dir"
run_path_prologue="$(sed -n '/fallow-bin-dir/,/^fi$/p' "$INSTALL_TMP/fallow-run.sh")"
OUT=$(PATH="/usr/bin:/bin" bash -c "${run_path_prologue}
command -v fallow" 2>&1)
assert_contains "$OUT" "$RUN_PATH_TMP/fallow" "run writer: analysis script puts the recorded npm global bin folder on PATH"
rm -f "$INSTALL_TMP/fallow-bin-dir"

RUNNER_TMP="$INSTALL_TMP/runner"
mkdir -p "$RUNNER_TMP/bin" "$RUNNER_TMP/root"

cat > "$RUNNER_TMP/bin/fallow" <<'SH'
#!/usr/bin/env bash
case "$1" in
  config) echo '{}' ;;
  report)
    if [[ "$*" == *--changed-files* ]]; then exit 1; fi
    echo '[]' ;;
  *)
    printf '%s\n' "$*" > "$PWD/args"
    printf '%s\n' "$@" > "$PWD/argv"
    printf '%s\n' "$FALLOW_CI_FINDINGS" > "$PWD/findings-gate"
    printf '%s\n' "$FALLOW_CI_BASELINE" > "$PWD/ci-baseline"
    printf 'coverage=%s\ncoverage-root=%s\n' "$FALLOW_COVERAGE" "$FALLOW_COVERAGE_ROOT" > "$PWD/coverage-env"
    cat "$MOCK_GATE_ENVELOPE"
    exit 1 ;;
esac
SH
chmod +x "$RUNNER_TMP/bin/fallow"
run_generated_gitlab_fixture() {
  local work=$1
  shift
  local defaults=()
  local name
  while IFS= read -r name; do
    defaults+=("${name}=")
  done < <(grep -oE '\$FALLOW_[A-Z0-9_]+' "$INSTALL_TMP/fallow-run.sh" | tr -d '$' | sort -u)
  (
    cd "$work" || exit 1
    env "${defaults[@]}" \
      PATH="$RUNNER_TMP/bin:$PATH" \
      FALLOW_COMMAND=dead-code \
      FALLOW_ROOT="$RUNNER_TMP/root" \
      FALLOW_DRY_RUN=true \
      FALLOW_MAX_COMMENTS=50 \
      "$@" \
      bash "$INSTALL_TMP/fallow-run.sh" 2>&1
  )
}


# --- Audit in a pipeline without a merge request base ---

AUDIT_WORK="$INSTALL_TMP/audit-event"
mkdir -p "$AUDIT_WORK/bin"
git init -q "$AUDIT_WORK/checkout"
git -C "$AUDIT_WORK/checkout" -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false \
  commit -q --allow-empty -m first
AUDIT_HEAD=$(git -C "$AUDIT_WORK/checkout" rev-parse HEAD)
# The stub records the files that the analysis sees as untracked.
cat > "$AUDIT_WORK/bin/fallow" <<'SH'
#!/usr/bin/env bash
[ "$1" != report ] || { echo '[]'; exit 0; }
git status --porcelain > "$AUDIT_SEEN"
printf '%s\n' "$AUDIT_REPORT"
[ -z "${AUDIT_STDERR:-}" ] || printf '%s\n' "$AUDIT_STDERR" >&2
[ -z "${AUDIT_CRASH:-}" ] || kill -KILL $$
exit "$(jq -r .exit_code <<< "$AUDIT_REPORT")"
SH
chmod +x "$AUDIT_WORK/bin/fallow"
audit_report() {
  jq -nc --arg base "$AUDIT_HEAD" --argjson gates "$1" '{kind: "audit", protocol_version: 1, exit_code: 2,
    verdict: "pass", summary: {total_findings: 0}, base_ref: $base, base_description: "merge-base with origin/main",
    changed_files_count: 0, gate_outcomes: $gates}'
}
run_audit_event() {
  rm -f "$AUDIT_WORK/checkout"/fallow-* "$AUDIT_WORK/checkout"/gl-*
  run_generated_gitlab_fixture "$AUDIT_WORK/checkout" PATH="$AUDIT_WORK/bin:$PATH" FALLOW_ROOT=. \
    CI_COMMIT_BRANCH=main CI_DEFAULT_BRANCH=main FALLOW_COMMAND=audit AUDIT_SEEN="$AUDIT_WORK/seen" AUDIT_REPORT="$AUDIT_REPORT" "$@"
}
SKIPPED_VERDICT='{"audit-verdict":{"status":"skipped","enforced":true}}'
AUDIT_REPORT=$(audit_report "$SKIPPED_VERDICT")
out=$(run_audit_event); status=$?
assert_contains "exit $status, $out" "exit 0, " "audit without a merge request base passes"
assert_contains "$out" "WARNING: Fallow audit checked nothing." "audit without a merge request base says that it checked nothing"
if [ ! -s "$AUDIT_WORK/seen" ] && [ -s "$AUDIT_WORK/checkout/fallow-results.json" ] \
  && [ -f "$AUDIT_WORK/checkout/fallow-stderr.log" ]; then
  pass "audit does not see the output files of the job, and the job publishes them"
else
  fail "audit does not see the output files of the job, and the job publishes them" "seen: $(cat "$AUDIT_WORK/seen")"
fi
# An empty CI_COMMIT_BRANCH is a tag pipeline.
for setting in CI_MERGE_REQUEST_IID=1 FALLOW_CHANGED_SINCE=HEAD CI_COMMIT_BRANCH=feature CI_COMMIT_BRANCH= AUDIT_CRASH=1 \
  AUDIT_STDERR="Error: failed to write report.json for --json-file"; do
  out=$(run_audit_event "$setting"); status=$?
  assert_contains "exit $status, $out" "exit 2, " "audit with $setting keeps exit code 2"
done
AUDIT_REPORT=$(audit_report "${SKIPPED_VERDICT%?},\"stale-baseline\":{\"status\":\"skipped\",\"enforced\":true}}")
out=$(run_audit_event); status=$?
assert_contains "exit $status, $out" "exit 2, " "a second skipped gate keeps exit code 2"

# --- A config change with a dead-code baseline (issue #7328) ---

DRIFT_WORK="$INSTALL_TMP/baseline-drift"
mkdir -p "$DRIFT_WORK/bin" "$DRIFT_WORK/scripts" "$DRIFT_WORK/checkout/pkg/app/src"
cat > "$DRIFT_WORK/bin/fallow" <<'SH'
#!/usr/bin/env bash
case "$1" in
  config)
    if [[ " $* " == *" --resolved "* ]]; then
      root="." cfg=""
      shift
      while [ $# -gt 0 ]; do
        case "$1" in
          --root) root=$2; shift 2 ;;
          --config) cfg=$2; shift 2 ;;
          *) shift ;;
        esac
      done
      target=""
      if [ -n "$cfg" ]; then
        target="$cfg"
      else
        dir=$(cd -P -- "$root" 2>/dev/null && pwd -P)
        while [ -n "$dir" ]; do
          for name in .fallowrc.json .fallowrc.jsonc fallow.toml .fallow.toml; do
            if [ -f "$dir/$name" ]; then target="$dir/$name"; break 2; fi
          done
          [ -e "$dir/.git" ] && break
          parent=$(dirname -- "$dir")
          [ "$parent" = "$dir" ] && break
          dir=$parent
        done
      fi
      if [ -n "$target" ] && [ -f "$target" ]; then
        fp=$(cksum < "$target" | awk '{print $1 ":" $2}')
      elif [ -n "$cfg" ]; then
        exit 2
      else
        fp="default"
      fi
      printf '{"config_fingerprint":"%s"}\n' "$fp"
      exit 0
    fi
    printf '%s\n' "${DRIFT_CONFIG:-{\}}"; exit ;;
  report) echo '[]'; exit ;;
esac
{ printf 'analysis args: %s\n' "$*"; printf 'analysis diff: %s\n' "$FALLOW_DIFF_FILE"; } >> "$DRIFT_SEEN"
echo '{"protocol_version":1,"exit_code":0,"summary":{"total_findings":0}}'
SH
chmod +x "$DRIFT_WORK/bin/fallow"
for name in comment review mutation; do
  printf '#!/usr/bin/env bash\nprintf "%s diff: %%s\\n" "$FALLOW_DIFF_FILE" >> "$DRIFT_SEEN"\n' "$name" \
    > "$DRIFT_WORK/scripts/$name.sh"
  chmod +x "$DRIFT_WORK/scripts/$name.sh"
done
printf '%s\n' "echo '{\"outcome\":\"ok\"}' > fallow-mutation-status.json" >> "$DRIFT_WORK/scripts/mutation.sh"
cp "$DIR/../scripts/mutation_common.sh" "$DRIFT_WORK/scripts/"
drift_git() {
  git -C "$DRIFT_WORK/checkout" -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false \
    -c core.hooksPath=/dev/null "$@"
}
git init -q "$DRIFT_WORK/checkout"
drift_git commit -q --allow-empty -m base
DRIFT_BASE=$(drift_git rev-parse HEAD)
# Arguments: <changed file> <environment of the job...>
run_drift_case() {
  local changed=$1
  shift
  drift_git checkout -q --detach "$DRIFT_BASE"
  mkdir -p "$DRIFT_WORK/checkout/pkg/app/src" "$DRIFT_WORK/checkout/ci"
  echo changed > "$DRIFT_WORK/checkout/$changed"
  drift_git add -- "$changed"
  drift_git commit -qm change
  : > "$DRIFT_WORK/seen"
  rm -rf "$INSTALL_TMP/fallow-scripts"
  cp -R "$DRIFT_WORK/scripts" "$INSTALL_TMP/fallow-scripts"
  run_generated_gitlab_fixture "$DRIFT_WORK/checkout" PATH="$DRIFT_WORK/bin:$PATH" TMPDIR="$DRIFT_WORK" \
    DRIFT_SEEN="$DRIFT_WORK/seen" FALLOW_ROOT=. FALLOW_MUTATION=true FALLOW_COMMENT=true FALLOW_REVIEW=true \
    CI_MERGE_REQUEST_IID=1 CI_MERGE_REQUEST_DIFF_BASE_SHA="$DRIFT_BASE" "$@"
}
DRIFT_DIFF="$DRIFT_WORK/fallow-scope/mr.diff"

# Each line: <whole|scoped> <changed file> <environment of the job...>
while read -r expected changed settings; do
  read -ra drift_env <<< "${settings//+/ }"
  for i in "${!drift_env[@]}"; do drift_env[i]=${drift_env[i]//%/ }; done
  out=$(run_drift_case "$changed" ${drift_env[@]+"${drift_env[@]}"}); status=$?
  label="baseline drift: $changed with ${settings:-no baseline} runs $expected"
  seen=$(cat "$DRIFT_WORK/seen")
  scoped=true
  [[ "$seen" = *"--changed-since $DRIFT_BASE"* && "$seen" = *"analysis diff: $DRIFT_DIFF"* ]] || scoped=false
  warned=false
  [[ "$out" = *"is not limited to the changed files, because the resolved Fallow config changed"* ]] && warned=true
  if [ "$status" = 0 ] && [ "$expected" = scoped ] && [ "$scoped$warned" = truefalse ]; then
    pass "$label"
  elif [ "$status" = 0 ] && [ "$expected" = whole ] && [ "$scoped$warned" = falsetrue ] \
    && [[ "$seen" != *--changed-since* && "$seen" = *$'analysis diff: \n'* ]]; then
    pass "$label"
  else
    fail "$label" "exit $status, $seen"$'\n'"$out"
  fi
done <<'DRIFT_CASES'
whole .fallowrc.json FALLOW_BASELINE=b.json
whole .fallowrc.jsonc FALLOW_BASELINE=b.json FALLOW_COMMAND=
whole fallow.toml FALLOW_BASELINE=b.json FALLOW_COMMAND=architecture
whole .fallow.toml FALLOW_ARGS=--baseline%b.json
whole .fallowrc.json FALLOW_ARGS=--baseline=b.json
whole .fallowrc.json DRIFT_CONFIG={"baselines":{"deadCode":"b.json"}}
whole ci/own.json FALLOW_BASELINE=b.json FALLOW_CONFIG=ci/own.json
whole ci/own.json FALLOW_BASELINE=b.json FALLOW_ARGS=--config%ci/own.json
whole ci/own.json FALLOW_BASELINE=b.json FALLOW_ARGS=-cci/own.json
whole pkg/app/.fallowrc.json FALLOW_BASELINE=b.json FALLOW_ROOT=pkg/app
whole .fallowrc.json FALLOW_BASELINE=b.json FALLOW_ROOT=./pkg/app/
whole .fallowrc.json FALLOW_BASELINE=b.json FALLOW_COMMAND= FALLOW_ONLY_ANALYSES=health,dead-code
whole .fallowrc.json FALLOW_BASELINE=b.json FALLOW_COMMAND= FALLOW_SKIP_ANALYSES=dead-code
scoped .fallowrc.json
scoped .fallowrc.json DRIFT_CONFIG={"baselines":{"health":"b.json"}}
scoped .fallowrc.json DRIFT_CONFIG={"baselines":{"deadCode":"b.json"}} FALLOW_ARGS=--no-baseline
scoped .fallowrc.json DRIFT_CONFIG={"baselines":{"deadCode":"b.json"}} FALLOW_SAVE_BASELINE=new.json
scoped pkg/app/src/a.ts FALLOW_BASELINE=b.json
scoped pkg/app/.fallowrc.json FALLOW_BASELINE=b.json
scoped ci/own.json FALLOW_BASELINE=b.json
scoped .fallowrc.json FALLOW_BASELINE=b.json FALLOW_COMMAND=health
scoped .fallowrc.json FALLOW_BASELINE=b.json FALLOW_COMMAND= FALLOW_ONLY_ANALYSES=health
scoped .fallowrc.json FALLOW_BASELINE=b.json FALLOW_COMMAND= FALLOW_ARGS=--only-analyses%health
scoped .fallowrc.json FALLOW_BASELINE=b.json FALLOW_COMMAND= FALLOW_SKIP_ANALYSES=dead-code FALLOW_ARGS=--skip-analyses=architecture
DRIFT_CASES

run_drift_case .fallowrc.json FALLOW_BASELINE=b.json > /dev/null
seen=$(cat "$DRIFT_WORK/seen")
assert_contains "$seen" "mutation diff: $DRIFT_DIFF" "baseline drift: the mutation run keeps the changed lines"
assert_contains "$seen"$'\n' $'comment diff: \n' "baseline drift: the comment lists the findings outside the diff"
assert_contains "$seen" "review diff: $DRIFT_DIFF" "baseline drift: the review stays on the changed lines"

out=$(run_drift_case .fallowrc.json FALLOW_BASELINE=b.json FALLOW_CHANGED_SINCE="$DRIFT_BASE")
assert_contains "$(cat "$DRIFT_WORK/seen")" "--changed-since $DRIFT_BASE" "baseline drift: an explicit FALLOW_CHANGED_SINCE stays"
assert_contains "$out" "WARNING: the resolved Fallow config changed, but FALLOW_CHANGED_SINCE limits" "baseline drift: an explicit FALLOW_CHANGED_SINCE warns"
printf 'diff --git a/a b/a\n' > "$DRIFT_WORK/own.diff"
out=$(run_drift_case .fallowrc.json FALLOW_BASELINE=b.json FALLOW_DIFF_FILE="$DRIFT_WORK/own.diff")
seen=$(cat "$DRIFT_WORK/seen")
assert_not_contains "$seen" "--changed-since" "baseline drift: an explicit FALLOW_DIFF_FILE removes the automatic changed-since"
assert_contains "$seen" "analysis diff: $DRIFT_WORK/own.diff" "baseline drift: an explicit FALLOW_DIFF_FILE stays"
assert_contains "$out" "WARNING: the resolved Fallow config changed, but FALLOW_DIFF_FILE limits" "baseline drift: an explicit FALLOW_DIFF_FILE warns"
out=$(run_drift_case .fallowrc.json FALLOW_BASELINE=b.json FALLOW_ARGS="--diff-file $DRIFT_WORK/own.diff")
assert_contains "$out" "WARNING: the resolved Fallow config changed, but --diff-file limits" "baseline drift: --diff-file in FALLOW_ARGS warns"
out=$(run_drift_case .fallowrc.json FALLOW_BASELINE=b.json FALLOW_ARGS="--changed-since $DRIFT_BASE")
assert_contains "$out" "WARNING: the resolved Fallow config changed, but --changed-since limits" "baseline drift: --changed-since in FALLOW_ARGS warns"
rm -rf "$INSTALL_TMP/fallow-scripts"

while read -r old replacement; do
  rm -f "$RUNNER_TMP/argv"
  out=$(run_generated_gitlab_fixture "$RUNNER_TMP" FALLOW_COMMAND="$old")
  if [ "$?" = 2 ] && [ ! -e "$RUNNER_TMP/argv" ]; then
    assert_contains "$out" "FALLOW_COMMAND=$replacement" "reject $old before analysis"
  else
    fail "reject $old before analysis" "$out"
  fi
done <<'RETIRED_COMMANDS'
check dead-code
dupes duplication
RETIRED_COMMANDS

for code in 0 1 2 8 invalid; do
  file="$RUNNER_TMP/$code.json"
  if [ "$code" = invalid ]; then
    jq '.protocol_version = 2' "$FIXTURES/duplication.json" > "$file"
    code=2
  else
    jq --argjson code "$code" '.exit_code = $code | .gate_outcomes = {"example":{"status":"fail","enforced":true}}' "$FIXTURES/duplication.json" > "$file"
  fi
  out=$(run_generated_gitlab_fixture "$RUNNER_TMP" FALLOW_COMMAND=architecture FALLOW_REPORT_ONLY=true FALLOW_FAIL_ON_FINDINGS=true FALLOW_ONLY_RULES="cycles, policy-violation" \
    FALLOW_CODEQUALITY=true MOCK_GATE_ENVELOPE="$file")
  status=$?
  if [ "$status" = "$code" ]; then
    pass "report verdict: $(basename "$file")"
  else
    fail "report verdict: $(basename "$file")" "exit $status: $out"
  fi
  assert_contains "$(cat "$RUNNER_TMP/argv")" "--fail-on-findings" "request warning promotion"
  assert_contains "$(cat "$RUNNER_TMP/args")" "--report-only" "request report-only"
  if [ "$code" = 0 ]; then
    assert_contains "$(cat "$RUNNER_TMP/argv")" "--only-rules=cycles, policy-violation" "pass --only-rules as one argument"
    assert_contains "$out" "Fallow reported $(jq .summary.total_findings "$file") finding" "report total"
  fi
done

run_health_gate() {
  local report=$1 command=$2
  shift 2
  rm -f "$gate_output"
  run_generated_gitlab_fixture "$RUNNER_TMP" MOCK_GATE_ENVELOPE="$report" \
    FALLOW_COMMAND="$command" "$@"
}
source "$DIR/../../action/tests/health-gates.sh" FALLOW_ "$RUNNER_TMP/fallow-gates.env" \
  FALLOW_GATES_FAILED FALLOW_GATES_SKIPPED
check_inputs_per_command gitlab "$DIR/../gitlab-ci.yml"
out=$(run_health_gate "$RUNNER_TMP/0.json" health FALLOW_FAIL_ON_REGRESSION=true)
assert_contains "$out" "ERROR: FALLOW_COMMAND=health does not accept FALLOW_FAIL_ON_REGRESSION. Set FALLOW_FAIL_ON_REGRESSION to an empty string for this job, or use it with FALLOW_COMMAND=dead-code or architecture, or an empty FALLOW_COMMAND." \
  "the error names the variable, the commands and the correction"

# Arguments: <block name> <file>
shared_block() {
  sed -n "/^# --- $1: begin ---\$/,/^# --- $1: end ---\$/p" "$2"
}
while read -r file block; do
  if [ -n "$(shared_block "$block" "$INSTALL_TMP/fallow-run.sh")" ] && diff \
    <(shared_block "$block" "$DIR/../../action/scripts/$file") <(shared_block "$block" "$INSTALL_TMP/fallow-run.sh"); then
    pass "the template has the block '$block' of the Action"
  else
    fail "the template has the block '$block' of the Action" "copy the block of action/scripts/$file to ci/gitlab-ci.yml"
  fi
done <<'SHARED_BLOCKS'
input-rules.sh input rules
scope.sh config change
SHARED_BLOCKS

while read -r setting flag value command; do
  rm -f "$RUNNER_TMP/argv"
  out=$(run_generated_gitlab_fixture "$RUNNER_TMP" FALLOW_COMMAND="$command" \
    "FALLOW_$setting=$value" MOCK_GATE_ENVELOPE="$RUNNER_TMP/0.json")
  if [ "$?" = 0 ]; then
    expected="$flag"$'\n'"$value"
    if [ "$flag" = --skip-rules ]; then expected="$flag=$value"; fi
    assert_contains "$(cat "$RUNNER_TMP/argv")" "$expected" "pass $flag as one argument"
  else
    fail "pass $flag as one argument" "$out"
  fi
done <<'SELECTIONS'
SKIP_RULES --skip-rules unused-export,unused-deps dead-code
ONLY_ANALYSES --only-analyses dead-code,duplication
SKIP_ANALYSES --skip-analyses duplication,health audit
SELECTIONS

for args in $'--no-cache\n--fail-on-parse-error' $'--no-cache\r\n\r\n  --fail-on-parse-error' $'\n  --no-cache\n\t--fail-on-parse-error\n'; do
  rm -f "$RUNNER_TMP/argv"
  args="$args *"
  out=$(run_generated_gitlab_fixture "$RUNNER_TMP" FALLOW_ARGS="$args" MOCK_GATE_ENVELOPE="$RUNNER_TMP/0.json")
  if [ "$?" = 0 ]; then
    assert_contains "$(cat "$RUNNER_TMP/argv")" $'--no-cache\n--fail-on-parse-error\n*' "pass each line and keep a literal star"
  else
    fail "pass each line and keep a literal star" "$out"
  fi
done

rm -f "$RUNNER_TMP/argv"
out=$(run_generated_gitlab_fixture "$RUNNER_TMP" FALLOW_ARGS=$'--no-cache\n--summary' MOCK_GATE_ENVELOPE="$RUNNER_TMP/0.json")
if [ "$?" = 2 ] && [ ! -e "$RUNNER_TMP/argv" ]; then
  assert_contains "$out" "Remove --summary." "reject --summary on a later line"
else
  fail "reject --summary before analysis" "$out"
fi

run_fix_preview() {
  rm -f "$RUNNER_TMP/argv"
  run_generated_gitlab_fixture "$RUNNER_TMP" FALLOW_COMMAND=fix FALLOW_DRY_RUN="$1" \
    FALLOW_ARGS="$2" MOCK_GATE_ENVELOPE="$DIR/../../action/tests/fixtures/fix.json"
}
out=$(run_fix_preview true "")
if [ "$?" = 0 ] && grep -qx -- '--dry-run' "$RUNNER_TMP/argv" && ! grep -Eq '^--(yes|force|plan)' "$RUNNER_TMP/argv"; then
  pass "fix requests a preview"
else
  fail "fix requests a preview" "$out"
fi
for option in "" "--yes" $'--no-cache\n--yes' "--force" "--plan preview.json" "--plan=preview.json"; do
  dry_run=true
  [ -n "$option" ] || dry_run=false
  out=$(run_fix_preview "$dry_run" "$option")
  if [ "$?" = 2 ] && [ ! -e "$RUNNER_TMP/argv" ]; then
    assert_contains "$out" "fallow fix --plan <FILE>" "fix rejects ${option:-an apply request} before analysis"
  else
    fail "fix rejects ${option:-an apply request} before analysis" "$out"
  fi
done

# Bash script structure tests
# =========================================================================

echo ""
echo "=== Bash script structure ==="

SCRIPTS_DIR="$DIR/../scripts"
GITLAB_COMMON="$(cat "$SCRIPTS_DIR/gitlab_common.sh")"

echo "  comment.sh:"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "GITLAB_TOKEN" "requires GitLab token"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "CI_JOB_TOKEN is read-only" "explains CI_JOB_TOKEN write limitation"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "fallow-results" "uses fallow-results marker"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "POST_COMMENT_ARGS=(" "builds MR comment post arguments"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" 'fallow "${POST_COMMENT_ARGS[@]}"' "delegates MR comment posting to Rust"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "--provider gitlab" "uses GitLab post provider"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "FALLOW_PR_COMMENT_ENVELOPE_FILE" "comment.sh asks fallow for typed PR comment envelope"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "--envelope" "comment.sh passes typed PR comment envelope when present"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "gitlab_common.sh" "loads shared GitLab API helpers"
assert_contains "$GITLAB_COMMON" "curl_retry" "wraps GitLab API calls with retry"
assert_not_contains "$GITLAB_COMMON" "source fallow-analysis-args" "legacy render fallback does not source workspace shell"
if node "$DIR/gitlab-retry.mjs"; then
  pass "GitLab retries transient HTTP errors and returns the successful response"
else
  fail "GitLab HTTP retry policy" "see the HTTP fixture output"
fi

for job_script in comment.sh review.sh; do
  for job_file in fallow-skip-reason.txt fallow-mr.diff; do
    JOB_LINK_WORK=$(mktemp -d)
    mkdir -p "$JOB_LINK_WORK/job"
    ln -s ../created.txt "$JOB_LINK_WORK/job/$job_file"
    JOB_LINK_STATUS=0
    (
      cd "$JOB_LINK_WORK/job" &&
        GITLAB_TOKEN=token CI_API_V4_URL=https://example.test/api/v4 CI_PROJECT_ID=1 \
          CI_MERGE_REQUEST_IID=1 CI_COMMIT_SHA=a CI_MERGE_REQUEST_DIFF_BASE_SHA=b \
          FALLOW_COMMAND=dead-code bash "$SCRIPTS_DIR/$job_script"
    ) > /dev/null 2>&1 || JOB_LINK_STATUS=$?
    if [ "$JOB_LINK_STATUS" -eq 2 ] && [ ! -e "$JOB_LINK_WORK/created.txt" ]; then
      pass "$job_script refuses a symlink at $job_file"
    else
      fail "$job_script refuses a symlink at $job_file" \
        "exit $JOB_LINK_STATUS, link target created: $([ -e "$JOB_LINK_WORK/created.txt" ] && echo yes || echo no)"
    fi
    rm -rf "$JOB_LINK_WORK"
  done
done

TMP_CLEANUP_WORK=$(mktemp -d)
TMP_CLEANUP_REGISTRY="$TMP_CLEANUP_WORK/registry"
{
  FALLOW_TMP_REGISTRY="$TMP_CLEANUP_REGISTRY" \
    FALLOW_TMP_HELPER="$SCRIPTS_DIR/gitlab_common.sh" \
    bash -c '
      source "$FALLOW_TMP_HELPER"
      curl() {
        printf "%s\n" "${_FALLOW_TMPS[@]}" > "$FALLOW_TMP_REGISTRY"
        kill -TERM "$$"
      }
      curl_retry https://example.test/api
    '
} > /dev/null 2>&1
TMP_CLEANUP_STATUS=$?
if [ "$TMP_CLEANUP_STATUS" -eq 143 ]; then
  pass "curl retry cleanup fixture exits through its TERM path"
else
  fail "curl retry cleanup fixture exits through its TERM path" \
    "expected exit 143, got $TMP_CLEANUP_STATUS"
fi
TMP_FILES_CLEANED=true
while IFS= read -r temp_file; do
  if [ -e "$temp_file" ]; then
    TMP_FILES_CLEANED=false
  fi
done < "$TMP_CLEANUP_REGISTRY"
if [ "$TMP_FILES_CLEANED" = "true" ] && [ "$(wc -l < "$TMP_CLEANUP_REGISTRY" | tr -d ' ')" = "2" ]; then
  pass "curl retry exit trap removes registered temporary files"
else
  fail "curl retry exit trap removes registered temporary files" \
    "registered files remained after TERM or the fixture did not create both files"
fi
rm -rf "$TMP_CLEANUP_WORK"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "Unsupported FALLOW_SUMMARY_SCOPE" "comment.sh warns on invalid summary scope"

echo "  review.sh:"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "review-gitlab" "renders typed GitLab review envelope"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "fallow ci post-review" "delegates GitLab review posting to Rust"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "RESOLUTION_NOUN" "logs and pluralizes reconciliation reply counts"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "THREAD_NOUN" "logs and pluralizes resolved-thread counts"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "--provider gitlab" "uses GitLab post provider"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "suggestion" "adds suggestion blocks"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "fallow-review" "uses fallow-review marker"
assert_contains "$(cat "$DIR/../../crates/connect/src/ci_review_post.rs")" "fingerprint" "Rust review post deduplicates by typed fingerprint"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "gitlab_common.sh" "loads shared GitLab API helpers"
assert_not_contains "$(cat "$SCRIPTS_DIR/review.sh")" "merge-comments" "does not keep legacy jq merge fallback"
assert_not_contains "$(cat "$SCRIPTS_DIR/review.sh")" "FALLOW_SHARED_JQ_DIR" "does not use shared jq fallback scripts"
assert_not_contains "$(cat "$SCRIPTS_DIR/review.sh")" "FALLOW_SUMMARY_SCOPE" "review.sh does not consume summary scope"

# =========================================================================
# Typed GitLab script integration tests
# =========================================================================

echo ""
echo "=== Typed GitLab script integration ==="

CI_TYPED_WORK=$(mktemp -d)
CI_TYPED_BIN="$CI_TYPED_WORK/bin"
CI_TYPED_LOG="$CI_TYPED_WORK/mock.log"
mkdir -p "$CI_TYPED_BIN"

cat > "$CI_TYPED_BIN/fallow" <<'SH'
#!/usr/bin/env bash
printf 'fallow %s\n' "$*" >> "$MOCK_LOG"
printf 'summary_scope=%s\n' "${FALLOW_SUMMARY_SCOPE:-}" >> "$MOCK_LOG"
if [ "${1:-}" = "ci" ]; then
  if [ "${2:-}" = "post-pr-comment" ]; then
    printf '{"action":"update","marker_id":"fallow-results","comment_id":"777","body":"ok"}\n'
  elif [ "${2:-}" = "post-review" ]; then
    if [ -n "${MOCK_CAPTURE_ENVELOPE:-}" ]; then
      previous=""
      for arg in "$@"; do
        if [ "$previous" = "--envelope" ]; then
          cp "$arg" "$MOCK_CAPTURE_ENVELOPE"
        fi
        previous="$arg"
      done
    fi
    case "${MOCK_POST_REVIEW_ERRORS:-}" in
      apply)
        printf '{"action":"post_review","comments_posted":1,"apply_errors":["resolve failed"],"post_errors":[],"apply_hint":"refresh provider state","failed_fingerprints":["a"],"unapplied_fingerprints":["a"]}\n'
        ;;
      post)
        printf '{"action":"post_review","comments_posted":0,"apply_errors":[],"post_errors":["post failed"],"apply_hint":"rerun the job"}\n'
        ;;
      *)
        printf '{"action":"post_review","comments_posted":1,"apply_errors":[],"post_errors":[]}\n'
        ;;
    esac
  else
    printf '{"schema":"fallow-review-reconcile/v1","stale":[]}\n'
  fi
  exit 0
fi
if [ "${MOCK_RENDER_FAILURE:-}" = "1" ]; then
  echo 'saved audit envelope is missing required field `version`' >&2
  exit 2
fi
if [ "${MOCK_SAVED_RENDER_UNSUPPORTED:-}" = "1" ] && [ "${1:-}" = "report" ]; then
  echo 'Error: fallow report supports --format github-annotations, github-summary, codeclimate, or sarif only' >&2
  exit 2
fi
format=""
workspace=""
previous=""
for arg in "$@"; do
  case "$previous" in
    --format) format="$arg" ;;
    --workspace) workspace="$arg" ;;
  esac
  previous="$arg"
done
# Same marker precedence as the CLI: FALLOW_COMMENT_ID, then the
# --workspace suffix, then the plain default.
marker_id="fallow-results"
[ -n "$workspace" ] && marker_id="fallow-results-$workspace"
[ -n "${FALLOW_COMMENT_ID:-}" ] && marker_id="$FALLOW_COMMENT_ID"
case "$format" in
  pr-comment-gitlab)
    # MOCK_BASELINE_ADVISORY mirrors what the real renderer emits for a rotted
    # baseline with the gate armed: the advisory plus the gate inventory in the
    # body's status blockquote, and one decision row per armed gate.
    if [ -n "${FALLOW_PR_DECISION_FILE:-}" ]; then
      if [ "${MOCK_BASELINE_ADVISORY:-}" = "1" ]; then
        printf '{"schema":"fallow-pr-decision/v1","title":"Fallow","conclusion":"success","gates":[{"id":"dead-code","label":"Dead code","status":"success","observed":"0 findings","threshold":null,"scope":"new code"},{"id":"stale-baseline","label":"Stale baseline","status":"failure","observed":"fail","threshold":null,"scope":"this run"}],"annotations":[],"details":{"summary_markdown":"Clean","full_report_path":null,"details_url":null}}\n' > "$FALLOW_PR_DECISION_FILE"
      else
        printf '{"schema":"fallow-pr-decision/v1","title":"Fallow","conclusion":"success","gates":[],"annotations":[],"details":{"summary_markdown":"Clean","full_report_path":null,"details_url":null}}\n' > "$FALLOW_PR_DECISION_FILE"
      fi
    fi
    if [ -n "${FALLOW_PR_DETAILS_FILE:-}" ]; then
      printf '{"schema":"fallow-pr-details/v1","title":"Fallow","sections":[]}\n' > "$FALLOW_PR_DETAILS_FILE"
    fi
    printf '<!-- fallow-id: %s -->\n### Fallow smoke\n\nGenerated by fallow.\n' "$marker_id"
    if [ "${MOCK_BASELINE_ADVISORY:-}" = "1" ]; then
      printf '\n> **Baseline matched nothing.** All 8 saved entries went unmatched. Paths may have changed, or the baseline was saved elsewhere. Re-save it from a whole-project run. Gates: failed stale-baseline.\n'
    fi
    ;;
  review-gitlab)
    if [ "${MOCK_V3_REVIEW:-}" = "1" ]; then
      cat <<'JSON'
{"body":"### Fallow smoke\n\n<!-- fallow-review -->","summary":{"body":"### Fallow smoke\n\n<!-- fallow-review -->","fingerprint":"aaaaaaaaaaaaaaaa"},"comments":[{"body":"**error** `fallow/unused-export`: smoke\n\n<!-- fallow-fingerprint:v4: 0123456789abcdef -->","position":{"base_sha":"base","start_sha":"start","head_sha":"head","position_type":"text","old_path":"src/a.ts","new_path":"src/a.ts","new_line":9},"fingerprint":"0123456789abcdef"}],"marker_regex":"^<!-- fallow-fingerprint:v4: ((?:[a-z]+:)?[0-9a-f]{16}) -->\\s*$","marker_regex_flags":"m","meta":{"schema":"fallow-review-envelope/v3","provider":"gitlab"}}
JSON
      exit 0
    fi
    if [ "${MOCK_ZERO_REVIEW:-}" = "1" ]; then
      cat <<'JSON'
{"body":"### Fallow smoke\n\n<!-- fallow-review -->","comments":[],"meta":{"schema":"fallow-review-envelope/v1","provider":"gitlab"}}
JSON
      exit 0
    fi
    cat <<'JSON'
{"body":"### Fallow smoke\n\n<!-- fallow-review -->","comments":[{"body":"**warn** `fallow/smoke`: smoke\n\n<!-- fallow-fingerprint: abc -->","position":{"base_sha":"base","start_sha":"start","head_sha":"head","position_type":"text","old_path":"src/a.ts","new_path":"src/a.ts","new_line":1},"fingerprint":"abc"}],"meta":{"schema":"fallow-review-envelope/v1","provider":"gitlab"}}
JSON
    ;;
  *)
    printf '{}\n'
    ;;
esac
SH
chmod +x "$CI_TYPED_BIN/fallow"

cat > "$CI_TYPED_BIN/curl" <<'SH'
#!/usr/bin/env bash
printf 'curl %s\n' "$*" >> "$MOCK_LOG"
last=""
for arg in "$@"; do
  last="$arg"
done
case "$last" in
  *"/notes?per_page=100")
    if [ "${MOCK_EXISTING_REVIEW:-}" = "1" ]; then
      printf '[{"id":777,"body":"<!-- fallow-review -->"}]\n'
    else
      printf '[]\n'
    fi
    ;;
  *"/discussions?per_page=100")
    printf '[]\n'
    ;;
  *"/merge_requests/123")
    printf '{"diff_refs":{"base_sha":"base","start_sha":"start","head_sha":"head"}}\n'
    ;;
  *)
    printf '{}\n'
    ;;
esac
SH
chmod +x "$CI_TYPED_BIN/curl"

printf '{"kind":"dead-code","schema_version":9}\n' > "$CI_TYPED_WORK/fallow-results.json"
printf '%s\0' dead-code --format json --root . > "$CI_TYPED_WORK/fallow-analysis-args.bin"
(
  cd "$CI_TYPED_WORK"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_RENDER_PATH_PREFIX_SET="1" \
    FALLOW_RENDER_PATH_PREFIX="custom/base" \
    FALLOW_SUMMARY_SCOPE="diff" \
    bash "$SCRIPTS_DIR/comment.sh" > /dev/null
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    CI_COMMIT_SHA="abcdef1234567890" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_RENDER_PATH_PREFIX_SET="1" \
    FALLOW_RENDER_PATH_PREFIX="custom/base" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    bash "$SCRIPTS_DIR/review.sh" > "$CI_TYPED_WORK/review-clean.out"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    MOCK_ZERO_REVIEW="1" \
    MOCK_EXISTING_REVIEW="1" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    CI_COMMIT_SHA="abcdef1234567890" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    bash "$SCRIPTS_DIR/review.sh" > /dev/null
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    MOCK_V3_REVIEW="1" \
    MOCK_CAPTURE_ENVELOPE="$CI_TYPED_WORK/posted-v3-envelope.json" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    CI_COMMIT_SHA="abcdef1234567890" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    bash "$SCRIPTS_DIR/review.sh" > "$CI_TYPED_WORK/review-v3.out"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    MOCK_POST_REVIEW_ERRORS="apply" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    CI_COMMIT_SHA="abcdef1234567890" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    bash "$SCRIPTS_DIR/review.sh" > "$CI_TYPED_WORK/review-apply-error.out"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    MOCK_POST_REVIEW_ERRORS="post" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    CI_COMMIT_SHA="abcdef1234567890" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    bash "$SCRIPTS_DIR/review.sh" > "$CI_TYPED_WORK/review-post-error.out"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    MOCK_RENDER_FAILURE="1" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    FALLOW_COMMAND="dead-code" \
    bash "$SCRIPTS_DIR/comment.sh" > "$CI_TYPED_WORK/comment-render-failure.out"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    MOCK_RENDER_FAILURE="1" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    CI_COMMIT_SHA="abcdef1234567890" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_DIFF_FILE="$CI_TYPED_WORK/fallow-mr.diff" \
    bash "$SCRIPTS_DIR/review.sh" > "$CI_TYPED_WORK/review-render-failure.out"
)
CI_TYPED_OUT=$(cat "$CI_TYPED_LOG")
assert_contains "$CI_TYPED_OUT" "--format pr-comment-gitlab" "comment.sh invokes typed MR comment format"

# The renderer picks the sticky marker. comment.sh posts with that marker, so
# a job scoped to one workspace gets its own sticky comment.
for case_spec in "app||fallow-results-app" "app|custom-id|custom-id" "||fallow-results"; do
  IFS='|' read -r case_workspace case_comment_id case_marker <<< "$case_spec"
  CI_MARKER_LOG="$CI_TYPED_WORK/marker-${case_marker}.log"
  (
    cd "$CI_TYPED_WORK"
    PATH="$CI_TYPED_BIN:$PATH" \
      MOCK_LOG="$CI_MARKER_LOG" \
      GITLAB_TOKEN="test" \
      CI_API_V4_URL="https://gitlab.example/api/v4" \
      CI_PROJECT_ID="18" \
      CI_MERGE_REQUEST_IID="123" \
      FALLOW_COMMAND="dead-code" \
      FALLOW_WORKSPACE="$case_workspace" \
      FALLOW_COMMENT_ID="$case_comment_id" \
      bash "$SCRIPTS_DIR/comment.sh" > /dev/null
  )
  assert_contains "$(grep 'post-pr-comment' "$CI_MARKER_LOG" | sed 's/$/<end>/' || true)" "--marker-id ${case_marker}<end>" \
    "comment.sh posts marker ${case_marker} (workspace '${case_workspace}', comment-id '${case_comment_id}')"
done
assert_contains "$CI_TYPED_OUT" "--format review-gitlab" "review.sh invokes typed GitLab review format"
assert_contains "$CI_TYPED_OUT" "report --from fallow-results.json" "GitLab renderers reuse the saved analysis envelope"
assert_contains "$CI_TYPED_OUT" "--report-path-prefix custom/base" "GitLab renderers preserve presentation path prefixes"
assert_contains "$CI_TYPED_OUT" "fallow ci post-pr-comment --provider gitlab" "comment.sh invokes GitLab MR comment post command"
assert_contains "$CI_TYPED_OUT" "summary_scope=diff" "comment.sh passes FALLOW_SUMMARY_SCOPE to typed MR comment render"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "FALLOW_PR_DECISION_FILE" "comment.sh asks fallow for typed MR decision sidecar"
assert_contains "$(cat "$SCRIPTS_DIR/comment.sh")" "FALLOW_PR_DETAILS_FILE" "comment.sh asks fallow for typed MR details artifact"

# #2675, mirroring the GitHub assertions: the advisory and the gate row are the
# CLI's render, and the template's job is to carry them to the MR note and to
# the decision sidecar a downstream job reads.
CI_BASELINE_LOG="$CI_TYPED_WORK/baseline-comment.log"
: > "$CI_BASELINE_LOG"
(
  cd "$CI_TYPED_WORK"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_BASELINE_LOG" \
    MOCK_BASELINE_ADVISORY="1" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    FALLOW_COMMAND="dead-code" \
    bash "$SCRIPTS_DIR/comment.sh" > /dev/null
)
CI_BASELINE_BODY=$(cat "$CI_TYPED_WORK/fallow-mr-comment.md")
CI_BASELINE_DECISION=$(cat "$CI_TYPED_WORK/fallow-mr-decision.json")
assert_contains "$CI_BASELINE_BODY" "**Baseline matched nothing.**" \
  "the posted MR note carries the baseline advisory"
assert_contains "$CI_BASELINE_BODY" "Gates: failed stale-baseline." \
  "the posted MR note keeps the gate inventory beside the advisory"
assert_contains "$CI_BASELINE_DECISION" '"id":"stale-baseline"' \
  "the MR decision sidecar carries the stale-baseline gate row"
assert_contains "$(cat "$CI_BASELINE_LOG")" "ci post-pr-comment --provider gitlab" \
  "the note carrying the advisory is the one posted"
assert_contains "$(cat "$DIR/../../ci/gitlab-ci.yml")" "FALLOW_PR_COMMENT_LAYOUT" "GitLab template exposes sticky MR comment layout"
CI_BLANK_SUMMARY_SCOPE_COUNT=$(printf '%s\n' "$CI_TYPED_OUT" | grep -c '^summary_scope=$' || true)
if [ "$CI_BLANK_SUMMARY_SCOPE_COUNT" -ge 1 ]; then
  pass "review.sh does not receive FALLOW_SUMMARY_SCOPE by default"
else
  fail "review.sh does not receive FALLOW_SUMMARY_SCOPE by default" "$CI_TYPED_OUT"
fi
assert_contains "$CI_TYPED_OUT" "fallow ci post-review --provider gitlab" "review.sh invokes GitLab review post command"
CI_V3_POSTED="$CI_TYPED_WORK/posted-v3-envelope.json"
if [ -s "$CI_V3_POSTED" ]; then
  pass "review.sh posts a v3 review envelope"
else
  fail "review.sh posts a v3 review envelope" "$(cat "$CI_TYPED_WORK/review-v3.out")"
fi
assert_contains "$(cat "$CI_V3_POSTED" 2>/dev/null)" "fallow-fingerprint:v4: 0123456789abcdef" \
  "review.sh keeps the v4 marker in the posted comment body"
assert_contains "$(cat "$CI_TYPED_WORK/review-clean.out")" \
  "0 resolution replies posted, 0 threads resolved" \
  "review.sh exposes successful reconciliation counters"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "apply_errors" "review.sh checks reconcile apply errors"
assert_contains "$(cat "$SCRIPTS_DIR/review.sh")" "apply_hint" "review.sh emits reconcile apply hint"
assert_not_contains "$(cat "$CI_TYPED_WORK/review-clean.out")" "WARNING: fallow post-review incomplete" \
  "review.sh stays quiet when reconciliation fully succeeds"
assert_contains "$(cat "$CI_TYPED_WORK/review-apply-error.out")" \
  "WARNING: fallow post-review incomplete: refresh provider state" \
  "review.sh warns when applying reconciliation is incomplete"
assert_contains "$(cat "$CI_TYPED_WORK/review-apply-error.out")" \
  "(unapplied fingerprints: a)" \
  "review.sh names the fingerprints reconciliation did not apply"
assert_contains "$(cat "$CI_TYPED_WORK/review-post-error.out")" \
  "WARNING: fallow post-review incomplete: rerun the job" \
  "review.sh warns when posting review comments is incomplete"
assert_contains "$(cat "$CI_TYPED_WORK/comment-render-failure.out")" \
  'saved audit envelope is missing required field `version`' \
  "comment.sh surfaces saved-render stderr"
assert_contains "$(cat "$CI_TYPED_WORK/review-render-failure.out")" \
  'saved audit envelope is missing required field `version`' \
  "review.sh surfaces saved-render stderr"
rm -rf "$CI_TYPED_WORK"

# =========================================================================
# API failure handling: provider failure policy remains delegated to Rust
# =========================================================================
# Covers the issue #470 behavior after provider pagination moved into the typed
# Rust posting path. The shell wrapper must delegate without recreating lookup,
# deduplication, or 4xx/5xx policy.

echo ""
echo "=== API failure handling (issue #470) ==="

CI_API_FAIL_WORK=$(mktemp -d)
CI_API_FAIL_BIN="$CI_API_FAIL_WORK/bin"
mkdir -p "$CI_API_FAIL_BIN"
SCRIPTS_DIR="$DIR/../scripts"

# Shared fallow + curl mocks. Legacy pagination failure switches remain in the
# curl mock to prove neither review.sh nor comment.sh performs provider lookup
# in shell; both delegate posting to the typed Rust commands.

write_ci_api_fail_mocks() {
  cat > "$CI_API_FAIL_BIN/fallow" <<'SH'
#!/usr/bin/env bash
printf 'fallow %s\n' "$*" >> "$MOCK_LOG"
if [ "${1:-}" = "ci" ] && [ "${MOCK_LOOKUP_FAIL:-}" = "apply" ]; then
  printf '{"error":true,"message":"GitLab request failed: HTTP 403 on create","exit_code":7}\n'
  exit 7
fi
if [ "${1:-}" = "ci" ] && [ -n "${MOCK_LOOKUP_FAIL:-}" ]; then
  printf '{"error":true,"message":"GitLab request failed: HTTP 502","exit_code":7,"code":"FALLOW_CI_DEDUP_LOOKUP_FAILED"}\n'
  exit 7
fi
if [ "${1:-}" = "ci" ]; then
  if [ "${2:-}" = "post-pr-comment" ]; then
    printf '{"action":"update","marker_id":"fallow-results","comment_id":"777","body":"ok"}\n'
  elif [ "${2:-}" = "post-review" ]; then
    printf '{"action":"post_review","comments_posted":1,"apply_errors":[],"post_errors":[]}\n'
  else
    printf '{"schema":"fallow-review-reconcile/v1","stale":[]}\n'
  fi
  exit 0
fi
format=""
previous=""
for arg in "$@"; do
  if [ "$previous" = "--format" ]; then
    format="$arg"; break
  fi
  previous="$arg"
done
case "$format" in
  pr-comment-gitlab)
    cat <<'BODY'
<!-- fallow-id: fallow-results -->
### Fallow smoke

Generated by fallow.
BODY
    ;;
  review-gitlab)
    if [ "${MOCK_ZERO_REVIEW:-}" = "1" ]; then
      cat <<'JSON'
{"body":"### Fallow smoke\n\n<!-- fallow-review -->","comments":[],"meta":{"schema":"fallow-review-envelope/v1","provider":"gitlab"}}
JSON
    else
      cat <<'JSON'
{"body":"### Fallow smoke\n\n<!-- fallow-review -->","comments":[{"body":"**warn** `fallow/smoke`: smoke\n\n<!-- fallow-fingerprint: abc -->","position":{"base_sha":"base","start_sha":"start","head_sha":"head","position_type":"text","old_path":"src/a.ts","new_path":"src/a.ts","new_line":1},"fingerprint":"abc"}],"meta":{"schema":"fallow-review-envelope/v1","provider":"gitlab"}}
JSON
    fi
    ;;
esac
SH
  chmod +x "$CI_API_FAIL_BIN/fallow"

  cat > "$CI_API_FAIL_BIN/curl" <<'SH'
#!/usr/bin/env bash
printf 'curl %s\n' "$*" >> "$MOCK_LOG"
# Find any curl header-output file and the last URL argument.
headers_file=""
last=""
i=1
while [ $i -le $# ]; do
  arg=$(eval echo \"\${$i}\")
  if [ "$arg" = "-D" ]; then
    nexti=$((i + 1))
    headers_file=$(eval echo \"\${$nexti}\")
  fi
  last="$arg"
  i=$((i + 1))
done
case "$last" in
  *"/discussions?per_page=100"|*"/notes?per_page=100")
    if [ "${MOCK_PAGINATE_FAIL:-}" = "5xx" ]; then
      echo "curl: (22) The requested URL returned error: 502 Bad Gateway" >&2
      exit 22
    fi
    if [ "${MOCK_PAGINATE_FAIL:-}" = "4xx" ]; then
      echo "curl: (22) The requested URL returned error: 403 Forbidden" >&2
      exit 22
    fi
    [ -n "$headers_file" ] && : > "$headers_file"
    printf '[]\n'
    ;;
  *"/merge_requests/123")
    [ -n "$headers_file" ] && : > "$headers_file"
    printf '{"diff_refs":{"base_sha":"base","start_sha":"start","head_sha":"head"}}\n'
    ;;
  *)
    [ -n "$headers_file" ] && : > "$headers_file"
    printf '{}\n'
    ;;
esac
exit 0
SH
  chmod +x "$CI_API_FAIL_BIN/curl"
}

ci_api_fail_review_run() {
  local fail_mode=$1
  local exit_status_var=$2
  local stderr_var=$3
  local mock_zero=$4   # "1" for summary-only path
  write_ci_api_fail_mocks
  printf '{"kind":"dead-code","schema_version":9}\n' > "$CI_API_FAIL_WORK/fallow-results.json"
  : > "$CI_API_FAIL_WORK/mock.log"
  rm -f "$CI_API_FAIL_WORK/fallow-skip-reason.txt"
  local _stderr _status
  _stderr=$(cd "$CI_API_FAIL_WORK" \
    && PATH="$CI_API_FAIL_BIN:$PATH" \
    MOCK_LOG="$CI_API_FAIL_WORK/mock.log" \
    MOCK_PAGINATE_FAIL="$fail_mode" \
    MOCK_ZERO_REVIEW="$mock_zero" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    CI_COMMIT_SHA="abcdef1234567890" \
    FALLOW_COMMAND="dead-code" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    FALLOW_API_RETRIES=1 \
    FALLOW_API_RETRY_DELAY=0 \
    bash "$SCRIPTS_DIR/review.sh" 2>&1 1>/dev/null)
  _status=$?
  printf -v "$exit_status_var" '%s' "$_status"
  printf -v "$stderr_var" '%s' "$_stderr"
}

# Test 7: review.sh delegates provider posting and dedup to Rust.
ci_api_fail_review_run "5xx" R7_STATUS R7_STDERR ""
[ "$R7_STATUS" -eq 0 ] \
  && pass "review.sh: Rust-delegated review post exits 0" \
  || fail "review.sh: Rust-delegated review post exits 0" "got $R7_STATUS"
if [ -f "$CI_API_FAIL_WORK/fallow-skip-reason.txt" ] && grep -q '^pagination_failure$' "$CI_API_FAIL_WORK/fallow-skip-reason.txt"; then
  fail "review.sh: leaves skip reason untouched while Rust owns dedup policy" \
    "got: $(cat "$CI_API_FAIL_WORK/fallow-skip-reason.txt" 2>/dev/null || echo absent)"
else
  pass "review.sh: leaves skip reason untouched while Rust owns dedup policy"
fi
assert_contains "$(cat "$CI_API_FAIL_WORK/mock.log")" "fallow ci post-review --provider gitlab" \
  "review.sh: delegates provider review posting to Rust"
if grep -q -- "--request POST" "$CI_API_FAIL_WORK/mock.log"; then
  fail "review.sh: does not call curl POST for review posting" "$(cat "$CI_API_FAIL_WORK/mock.log")"
else
  pass "review.sh: does not call curl POST for review posting"
fi

# Test 7b: summary-only path also delegates provider posting to Rust.
ci_api_fail_review_run "5xx" R7B_STATUS R7B_STDERR "1"
[ "$R7B_STATUS" -eq 0 ] \
  && pass "review.sh: summary-only path delegates and exits 0" \
  || fail "review.sh: summary-only path delegates and exits 0" "got $R7B_STATUS"
if [ -f "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt" ] && grep -q '^true$' "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt"; then
  fail "review.sh: summary-only path leaves dedup marker false while Rust owns dedup policy" \
    "got: $(cat "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt" 2>/dev/null || echo absent)"
else
  pass "review.sh: summary-only path leaves dedup marker false while Rust owns dedup policy"
fi
if [ -f "$CI_API_FAIL_WORK/fallow-skip-reason.txt" ] && grep -q '^none$' "$CI_API_FAIL_WORK/fallow-skip-reason.txt"; then
  pass "review.sh: summary-only path keeps fallow-skip-reason.txt at none"
else
  fail "review.sh: summary-only path keeps fallow-skip-reason.txt at none" \
    "got: $(cat "$CI_API_FAIL_WORK/fallow-skip-reason.txt" 2>/dev/null || echo absent)"
fi

# Test 8: provider 4xx policy now lives in Rust; shell wrapper remains non-fatal.
ci_api_fail_review_run "4xx" R8_STATUS R8_STDERR ""
[ "$R8_STATUS" -eq 0 ] \
  && pass "review.sh: provider policy is delegated for 4xx path" \
  || fail "review.sh: provider policy is delegated for 4xx path" "got $R8_STATUS"

# Test 8b: retry-exhausted 429 behavior now lives in the Rust post-review
# command; the shell wrapper should still delegate and stay non-fatal.
write_ci_api_fail_mocks
# Override the curl mock with one that returns a 429 error string.
cat > "$CI_API_FAIL_BIN/curl" <<'SH'
#!/usr/bin/env bash
printf 'curl %s\n' "$*" >> "$MOCK_LOG"
headers_file=""; last=""
i=1
while [ $i -le $# ]; do
  arg=$(eval echo \"\${$i}\")
  if [ "$arg" = "-D" ]; then
    nexti=$((i + 1)); headers_file=$(eval echo \"\${$nexti}\")
  fi
  last="$arg"; i=$((i + 1))
done
case "$last" in
  *"/discussions?per_page=100")
    echo "curl: (22) The requested URL returned error: 429 Too Many Requests" >&2
    exit 22
    ;;
  *"/merge_requests/123")
    [ -n "$headers_file" ] && : > "$headers_file"
    printf '{"diff_refs":{"base_sha":"base","start_sha":"start","head_sha":"head"}}\n'
    ;;
  *)
    [ -n "$headers_file" ] && : > "$headers_file"
    printf '{}\n'
    ;;
esac
SH
chmod +x "$CI_API_FAIL_BIN/curl"

printf '{"kind":"dead-code","schema_version":9}\n' > "$CI_API_FAIL_WORK/fallow-results.json"
: > "$CI_API_FAIL_WORK/mock.log"
R8B_STDERR=$(cd "$CI_API_FAIL_WORK" \
  && PATH="$CI_API_FAIL_BIN:$PATH" \
  MOCK_LOG="$CI_API_FAIL_WORK/mock.log" \
  GITLAB_TOKEN=test \
  CI_API_V4_URL="https://gitlab.example/api/v4" \
  CI_PROJECT_ID=18 CI_MERGE_REQUEST_IID=123 CI_COMMIT_SHA=abcdef1234567890 \
  FALLOW_COMMAND=dead-code FALLOW_ROOT=. MAX_COMMENTS=5 \
  FALLOW_API_RETRIES=1 FALLOW_API_RETRY_DELAY=0 \
  bash "$SCRIPTS_DIR/review.sh" 2>&1 1>/dev/null)
R8B_STATUS=$?
[ "$R8B_STATUS" -eq 0 ] \
  && pass "review.sh: retry-exhausted 429 remains non-fatal in shell wrapper" \
  || fail "review.sh: retry-exhausted 429 remains non-fatal in shell wrapper" "got $R8B_STATUS"
assert_contains "$(cat "$CI_API_FAIL_WORK/mock.log")" "fallow ci post-review --provider gitlab" \
  "review.sh: 429 path still delegates review posting to Rust"

# Test 9b: review.sh must preserve an existing dedup marker from an earlier
# job step. comment.sh no longer writes this marker, but downstream jobs can
# still create it before review.sh runs.
write_ci_api_fail_mocks
printf '{"kind":"dead-code","schema_version":9}\n' > "$CI_API_FAIL_WORK/fallow-results.json"
: > "$CI_API_FAIL_WORK/mock.log"
printf 'true\n' > "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt"

# Run review.sh against the same working dir with no pagination failure. Its
# init must not reset an existing marker.
(cd "$CI_API_FAIL_WORK" \
  && PATH="$CI_API_FAIL_BIN:$PATH" \
  MOCK_LOG="$CI_API_FAIL_WORK/mock.log" \
  MOCK_PAGINATE_FAIL="" \
  GITLAB_TOKEN=test \
  CI_API_V4_URL="https://gitlab.example/api/v4" \
  CI_PROJECT_ID=18 CI_MERGE_REQUEST_IID=123 CI_COMMIT_SHA=abcdef1234567890 \
  FALLOW_COMMAND=dead-code FALLOW_ROOT=. MAX_COMMENTS=5 \
  FALLOW_API_RETRIES=1 FALLOW_API_RETRY_DELAY=0 \
  bash "$SCRIPTS_DIR/review.sh" >/dev/null 2>&1) || true

if [ -f "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt" ] && grep -q '^true$' "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt"; then
  pass "review.sh: preserves preexisting dedup_lookup_failed=true marker"
else
  fail "review.sh: preserves preexisting dedup_lookup_failed=true marker" \
    "got: $(cat "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt" 2>/dev/null || echo absent) (review.sh clobbered comment.sh's value)"
fi

# Test 9: comment.sh delegates sticky MR posting to Rust and leaves the dedup
# marker false when the Rust post command succeeds.
write_ci_api_fail_mocks
printf '{"kind":"dead-code","schema_version":9}\n' > "$CI_API_FAIL_WORK/fallow-results.json"
: > "$CI_API_FAIL_WORK/mock.log"
rm -f "$CI_API_FAIL_WORK/fallow-skip-reason.txt" "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt"
(cd "$CI_API_FAIL_WORK" \
  && PATH="$CI_API_FAIL_BIN:$PATH" \
  MOCK_LOG="$CI_API_FAIL_WORK/mock.log" \
  GITLAB_TOKEN="test" \
  CI_API_V4_URL="https://gitlab.example/api/v4" \
  CI_PROJECT_ID="18" \
  CI_MERGE_REQUEST_IID="123" \
  FALLOW_COMMAND="dead-code" \
  FALLOW_API_RETRIES=1 \
  FALLOW_API_RETRY_DELAY=0 \
  bash "$SCRIPTS_DIR/comment.sh" >/dev/null)
if grep -q "fallow ci post-pr-comment --provider gitlab" "$CI_API_FAIL_WORK/mock.log"; then
  pass "comment.sh: delegates MR summary posting to Rust"
else
  fail "comment.sh: delegates MR summary posting to Rust" "$(cat "$CI_API_FAIL_WORK/mock.log")"
fi
if [ -f "$CI_API_FAIL_WORK/fallow-skip-reason.txt" ] && grep -q '^none$' "$CI_API_FAIL_WORK/fallow-skip-reason.txt"; then
  pass "comment.sh: leaves fallow-skip-reason.txt at none after Rust update"
else
  fail "comment.sh: leaves fallow-skip-reason.txt at none after Rust update" \
    "got: $(cat "$CI_API_FAIL_WORK/fallow-skip-reason.txt" 2>/dev/null || echo absent)"
fi
if [ -f "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt" ] && grep -q '^false$' "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt"; then
  pass "comment.sh: leaves fallow-dedup-lookup-failed.txt false"
else
  fail "comment.sh: leaves fallow-dedup-lookup-failed.txt false" \
    "got: $(cat "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt" 2>/dev/null || echo absent)"
fi

# Test 10: a failed lookup of the existing notes makes the Rust post command
# exit with the FALLOW_CI_DEDUP_LOOKUP_FAILED code. The scripts then set the
# markers to the degraded values.
write_ci_api_fail_mocks
printf '{"kind":"dead-code","schema_version":9}\n' > "$CI_API_FAIL_WORK/fallow-results.json"
rm -f "$CI_API_FAIL_WORK/fallow-skip-reason.txt" "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt"
for step in comment review; do
  : > "$CI_API_FAIL_WORK/mock.log"
  (cd "$CI_API_FAIL_WORK" \
    && PATH="$CI_API_FAIL_BIN:$PATH" \
    MOCK_LOG="$CI_API_FAIL_WORK/mock.log" \
    MOCK_LOOKUP_FAIL=1 \
    GITLAB_TOKEN=test \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID=18 CI_MERGE_REQUEST_IID=123 CI_COMMIT_SHA=abcdef1234567890 \
    FALLOW_GITLAB_BASE_SHA=base FALLOW_GITLAB_HEAD_SHA=head \
    FALLOW_COMMAND=dead-code FALLOW_ROOT=. MAX_COMMENTS=5 \
    bash "$SCRIPTS_DIR/${step}.sh" > "$CI_API_FAIL_WORK/${step}-lookup.out" 2>&1) || true
  if grep -q '^true$' "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt" 2>/dev/null; then
    pass "${step}.sh: a failed lookup sets fallow-dedup-lookup-failed.txt to true"
  else
    fail "${step}.sh: a failed lookup sets fallow-dedup-lookup-failed.txt to true" \
      "got: $(cat "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt" 2>/dev/null || echo absent); $(cat "$CI_API_FAIL_WORK/${step}-lookup.out")"
  fi
  assert_contains "$(cat "$CI_API_FAIL_WORK/${step}-lookup.out")" "could not read the existing" \
    "${step}.sh: a failed lookup explains the skipped post"
done
if grep -q '^pagination_failure$' "$CI_API_FAIL_WORK/fallow-skip-reason.txt" 2>/dev/null; then
  pass "review.sh: a failed lookup sets fallow-skip-reason.txt to pagination_failure"
else
  fail "review.sh: a failed lookup sets fallow-skip-reason.txt to pagination_failure" \
    "got: $(cat "$CI_API_FAIL_WORK/fallow-skip-reason.txt" 2>/dev/null || echo absent)"
fi

# A post failure without the lookup code keeps the markers and names its
# reason in the job log.
rm -f "$CI_API_FAIL_WORK/fallow-skip-reason.txt" "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt"
for step in comment review; do
  (cd "$CI_API_FAIL_WORK" \
    && PATH="$CI_API_FAIL_BIN:$PATH" \
    MOCK_LOG="$CI_API_FAIL_WORK/mock.log" \
    MOCK_LOOKUP_FAIL=apply \
    GITLAB_TOKEN=test \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID=18 CI_MERGE_REQUEST_IID=123 CI_COMMIT_SHA=abcdef1234567890 \
    FALLOW_GITLAB_BASE_SHA=base FALLOW_GITLAB_HEAD_SHA=head \
    FALLOW_COMMAND=dead-code FALLOW_ROOT=. MAX_COMMENTS=5 \
    bash "$SCRIPTS_DIR/${step}.sh" > "$CI_API_FAIL_WORK/${step}-apply.out" 2>&1) || true
  assert_contains "$(cat "$CI_API_FAIL_WORK/${step}-apply.out")" "HTTP 403 on create" \
    "${step}.sh: a failed post names its reason"
  if grep -q '^false$' "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt" 2>/dev/null; then
    pass "${step}.sh: a failed post without the lookup code keeps the marker false"
  else
    fail "${step}.sh: a failed post without the lookup code keeps the marker false" \
      "got: $(cat "$CI_API_FAIL_WORK/fallow-dedup-lookup-failed.txt" 2>/dev/null || echo absent)"
  fi
done

rm -rf "$CI_API_FAIL_WORK"

# --- Every variable the script reads is declared (issue #2693 review) ---
#
# The generated script runs under `set -euo pipefail`, so a `$FALLOW_X` that is
# not in the template's `variables:` block is unbound and kills the job on the
# first read. The rest of this suite cannot catch that: the fixture runner seeds
# every scraped name to empty, which is exactly the safety net production does
# not have.

echo ""
echo "Variable declarations"

UNDECLARED=""
DECLARED=$(awk '/^variables:/{f=1;next} /^[^ #]/{f=0} f' "$DIR/../gitlab-ci.yml" \
  | grep -oE '^  FALLOW_[A-Z0-9_]+' | tr -d ' ' | sort -u)
while IFS= read -r used; do
  [ -z "$used" ] && continue
  case "$used" in
    # Set by the script itself or by GitLab, never declared as an input.
    FALLOW_EXIT_CODE|FALLOW_RENDER_PATH_PREFIX_SET|FALLOW_SCRIPT_EOF|FALLOW_RUN_WRITER_EOF|FALLOW_TEST_LOG|FALLOW_TEST_ENV_FILE|FALLOW_MUTATION_RESULTS_FILE) continue ;;
  esac
  case "
$DECLARED
" in
    *"
$used
"*) ;;
    *) UNDECLARED="${UNDECLARED:+${UNDECLARED} }${used}" ;;
  esac
done < <(grep -oE '\$FALLOW_[A-Z0-9_]+' "$INSTALL_TMP/fallow-run.sh" | tr -d '$' | sort -u)

if [ -z "$UNDECLARED" ]; then
  pass "every \$FALLOW_* the generated script reads is declared in variables:"
else
  fail "every \$FALLOW_* the generated script reads is declared in variables:" \
    "undeclared, so set -u kills the job: $UNDECLARED"
fi

# --- Job files must be regular files ---

echo ""
echo "Job file symlink refusal"

for job_file in gl-code-quality-report.json fallow-codequality-stderr.log fallow-gates.env; do
  SYM_WORK="$INSTALL_TMP/sym-${job_file}"
  SYM_OUTSIDE="$INSTALL_TMP/outside-${job_file}"
  rm -rf "$SYM_WORK" "$SYM_OUTSIDE"
  mkdir -p "$SYM_WORK"
  printf 'original-outside\n' > "$SYM_OUTSIDE"
  ln -s "$SYM_OUTSIDE" "$SYM_WORK/$job_file"
  sym_rc=0
  SYM_OUT=$(run_generated_gitlab_fixture "$SYM_WORK" \
    PATH="$RUNNER_TMP/bin:$PATH" \
    MOCK_GATE_ENVELOPE="$FIXTURES/duplication.json" \
    FALLOW_ROOT=. \
    FALLOW_COMMAND=dead-code \
    FALLOW_CODEQUALITY=true 2>&1) || sym_rc=$?
  if [ "$sym_rc" -eq 2 ] \
      && [[ "$SYM_OUT" == *"ERROR: ${job_file} must be a regular file, not a symlink or another file type"* ]] \
      && [ "$(cat "$SYM_OUTSIDE")" = "original-outside" ]; then
    pass "template refuses a symlink at $job_file and leaves target unchanged"
  else
    fail "template refuses a symlink at $job_file and leaves target unchanged" \
      "rc=$sym_rc target=$(cat "$SYM_OUTSIDE") out=$SYM_OUT"
  fi
done

# --- Mutation testing ---

# shellcheck source=mutation.sh
source "$DIR/mutation.sh"

# --- Summary ---

echo ""
echo "================================"
echo "  $PASSED passed, $FAILED failed"
echo "================================"

if [ "$FAILED" -gt 0 ]; then
  echo ""
  echo "Failures:"
  for err in "${ERRORS[@]}"; do
    echo "  ✗ $err"
  done
  exit 1
fi
