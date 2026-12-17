#!/usr/bin/env bash
# Test suite for the fallow GitLab CI template and bash helpers
# Run: bash ci/tests/run.sh

set -o pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
SHARED_JQ_DIR="$DIR/../../action/jq"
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
  ' "$DIR/../gitlab-ci.yml"
}

gitlab_install_script() {
  gitlab_before_script_block "# Validate and install fallow" "# Prepare bash scripts"
}

GITLAB_INSTALL_SCRIPT="$(gitlab_install_script)"
GITLAB_SCRIPT_PREP_SCRIPT="$(gitlab_before_script_block "# Prepare bash scripts for MR integration" "# Write the analysis script")"
GITLAB_RUN_WRITER_SCRIPT="$(gitlab_before_script_block "# Write the analysis script" "  script:")"
INSTALL_TMP=$(mktemp -d)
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
assert_contains "$OUT" "Using fallow version from" "install: reads package.json pin"
assert_contains "$OUT" "DRY RUN: npm install -g --ignore-scripts fallow@2.7.3" "install: installs project pin"
assert_contains "$(cat /tmp/fallow-version-source)" "$INSTALL_TMP/pinned/package.json" "install: records package.json as the version source"

OUT=$(run_gitlab_install "$INSTALL_TMP/range" "")
assert_contains "$OUT" "DRY RUN: npm install -g --ignore-scripts fallow@^2.52.0" "install: supports package.json semver range"

OUT=$(run_gitlab_install "$INSTALL_TMP/pinned" "latest")
assert_contains "$OUT" "Using fallow version from FALLOW_VERSION: latest" "install: explicit FALLOW_VERSION wins"
assert_contains "$OUT" "DRY RUN: npm install -g --ignore-scripts fallow" "install: explicit latest installs latest"
assert_not_contains "$OUT" "fallow@" "install: explicit latest bypasses the v3 default"
assert_contains "$(cat /tmp/fallow-version-source)" "FALLOW_VERSION" "install: records FALLOW_VERSION as the version source"

OUT=$(run_gitlab_install "$INSTALL_TMP/unsafe" "")
assert_contains "$OUT" "Ignoring unsupported fallow package.json spec" "install: warns on unsupported package spec"
assert_contains "$OUT" "DRY RUN: npm install -g --ignore-scripts fallow@^3" "install: unsupported package spec selects v3"
assert_contains "$(cat /tmp/fallow-version-source)" "the default v3 range" "install: records the default v3 range for an unsupported package spec"

OUT=$(run_gitlab_install "$INSTALL_TMP/empty" "")
assert_contains "$OUT" "DRY RUN: npm install -g --ignore-scripts fallow@^3" "install: no package spec selects v3"
assert_contains "$(cat /tmp/fallow-version-source)" "the default v3 range" "install: records the default v3 range as the version source"

OUT=$(run_gitlab_install "$INSTALL_TMP/empty" "2.0.0 - 2.5.0")
assert_contains "$OUT" "DRY RUN: npm install -g --ignore-scripts fallow@2.0.0 - 2.5.0" "install: supports npm hyphen ranges"

# `fallow` does not depend on `fallow-type-aware`, so the template installs the
# exact-version companion after `fallow` unless type-aware analysis is off.
OUT=$(run_gitlab_install "$INSTALL_TMP/pinned" "")
assert_contains "$OUT" "DRY RUN: npm install -g --ignore-scripts fallow-type-aware@<installed fallow version>" \
  "install: installs the exact-version type-aware companion"
OUT=$(FALLOW_TYPE_AWARE=false run_gitlab_install "$INSTALL_TMP/pinned" "")
assert_not_contains "$OUT" "fallow-type-aware" "install: FALLOW_TYPE_AWARE=false skips the type-aware companion"

OUT=$(run_gitlab_install "$INSTALL_TMP/empty" "file:../fallow")
cmd_status=$?
if [ "$cmd_status" -ne 0 ]; then
  pass "install: invalid file spec fails"
else
  fail "install: invalid file spec fails" "expected non-zero exit"
fi
assert_contains "$OUT" "Invalid version specifier" "install: invalid file spec explains failure"

OUT=$(run_gitlab_install "$INSTALL_TMP/empty" "2.0.0 -g malicious")
cmd_status=$?
if [ "$cmd_status" -ne 0 ]; then
  pass "install: rejects dash-prefixed extra args in spec"
else
  fail "install: rejects dash-prefixed extra args in spec" "expected non-zero exit"
fi

# FALLOW_SKIP_INSTALL: reuse a fallow already on PATH instead of npm install.
SKIP_BIN="$INSTALL_TMP/skip-bin"
mkdir -p "$SKIP_BIN"
cat > "$SKIP_BIN/fallow" <<'SH'
#!/usr/bin/env bash
echo "fallow 9.9.9"
SH
chmod +x "$SKIP_BIN/fallow"

# FALLOW_INSTALL_DRY_RUN=true stays set so the assertion proves the skip path
# short-circuits before the npm-install dry-run hook ever runs.
rm -f /tmp/fallow-version-spec
OUT=$(PATH="$SKIP_BIN:$PATH" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_SKIP_INSTALL=true FALLOW_INSTALL_DRY_RUN=true \
  /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
skip_status=$?
if [ "$skip_status" -eq 0 ]; then
  pass "install: FALLOW_SKIP_INSTALL succeeds when fallow is on PATH"
else
  fail "install: FALLOW_SKIP_INSTALL succeeds when fallow is on PATH" "exit=$skip_status: $OUT"
fi
assert_contains "$OUT" "using pre-installed fallow 9.9.9" "install: FALLOW_SKIP_INSTALL reuses fallow on PATH"
assert_contains "$(cat /tmp/fallow-version-source 2>/dev/null || true)" "PATH (FALLOW_SKIP_INSTALL)" "install: FALLOW_SKIP_INSTALL records PATH as the version source"
assert_not_contains "$OUT" "DRY RUN: npm install" "install: FALLOW_SKIP_INSTALL skips npm install"
# The skip path must record the binary's semver to /tmp/fallow-version-spec so the
# MR-integration script-prep block can pin remote scripts (parity with install path).
assert_contains "$(cat /tmp/fallow-version-spec 2>/dev/null || true)" "9.9.9" "install: FALLOW_SKIP_INSTALL records binary semver for script-prep parity"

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
echo "fallow 9.9.9"
SH
chmod +x "$GBIN_TOOLS/npm" "$GBIN_PREFIX/bin/fallow"
rm -f /tmp/fallow-bin-dir
OUT=$(PATH="$GBIN_TOOLS:/usr/bin:/bin" STUB_NPM_PREFIX="$GBIN_PREFIX" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_VERSION=9.9.9 FALLOW_TYPE_AWARE=false /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
gbin_status=$?
if [ "$gbin_status" -eq 0 ]; then
  pass "install: finds fallow in the npm global bin folder off PATH"
else
  fail "install: finds fallow in the npm global bin folder off PATH" "exit=$gbin_status: $OUT"
fi
assert_contains "$OUT" "Installed fallow fallow 9.9.9" "install: reports the version of fallow from the npm global bin folder"
assert_not_contains "$OUT" "unknown version" "install: never reports an unknown version when npm installed fallow"
assert_contains "$(cat /tmp/fallow-bin-dir 2>/dev/null || true)" "$GBIN_PREFIX/bin" "install: records the npm global bin folder for the run script"

rm -f "$GBIN_PREFIX/bin/fallow" /tmp/fallow-bin-dir
OUT=$(PATH="$GBIN_TOOLS:/usr/bin:/bin" STUB_NPM_PREFIX="$GBIN_PREFIX" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_VERSION=9.9.9 FALLOW_TYPE_AWARE=false /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
gbin_status=$?
if [ "$gbin_status" -eq 2 ]; then
  pass "install: fails with exit 2 when npm installed no fallow command"
else
  fail "install: fails with exit 2 when npm installed no fallow command" "expected exit 2, got $gbin_status"
fi
assert_contains "$OUT" "does not contain a fallow command" "install: explains the missing fallow command"

# A different fallow earlier on PATH must not run in place of the installed one.
printf '#!/usr/bin/env bash\necho "fallow 9.9.9"\n' > "$GBIN_PREFIX/bin/fallow"
printf '#!/usr/bin/env bash\necho "fallow 1.0.0"\n' > "$GBIN_TOOLS/fallow"
chmod +x "$GBIN_PREFIX/bin/fallow" "$GBIN_TOOLS/fallow"
OUT=$(PATH="$GBIN_TOOLS:/usr/bin:/bin" STUB_NPM_PREFIX="$GBIN_PREFIX" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_VERSION=9.9.9 FALLOW_TYPE_AWARE=false /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
assert_contains "$OUT" "Installed fallow fallow 9.9.9" "install: runs the installed fallow when another fallow is on PATH"
assert_contains "$(cat /tmp/fallow-bin-dir 2>/dev/null || true)" "$GBIN_PREFIX/bin" "install: records the npm global bin folder when another fallow is on PATH"

# With the npm global bin folder on PATH, the template records nothing.
OUT=$(PATH="$GBIN_PREFIX/bin:$GBIN_TOOLS:/usr/bin:/bin" STUB_NPM_PREFIX="$GBIN_PREFIX" FALLOW_ROOT="$INSTALL_TMP/empty" \
  FALLOW_VERSION=9.9.9 FALLOW_TYPE_AWARE=false /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1)
if [ ! -e /tmp/fallow-bin-dir ]; then
  pass "install: records no bin folder when the npm global bin folder is on PATH"
else
  fail "install: records no bin folder when the npm global bin folder is on PATH" "$(cat /tmp/fallow-bin-dir)"
fi

# A shell executor can keep /tmp between jobs. FALLOW_SKIP_INSTALL must remove
# a bin folder that an earlier job recorded.
printf '%s\n' "$GBIN_PREFIX/bin" > /tmp/fallow-bin-dir
PATH="$SKIP_BIN:/usr/bin:/bin" FALLOW_ROOT="$INSTALL_TMP/empty" FALLOW_SKIP_INSTALL=true \
  /bin/sh -c "$GITLAB_INSTALL_SCRIPT" > /dev/null 2>&1
if [ ! -e /tmp/fallow-bin-dir ]; then
  pass "install: FALLOW_SKIP_INSTALL removes a bin folder from an earlier job"
else
  fail "install: FALLOW_SKIP_INSTALL removes a bin folder from an earlier job" "/tmp/fallow-bin-dir still exists"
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
exit 0
SH
cat > "$RANGE_BIN/fallow" <<'SH'
#!/usr/bin/env bash
echo "fallow ${STUB_FALLOW_VERSION:-3.44.1}"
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
  rm -f /tmp/fallow-version-spec "$INSTALL_TMP/curl.log"
  rm -rf /tmp/fallow-scripts
  PATH="$RANGE_BIN:$PATH" FALLOW_ROOT="$root" FALLOW_VERSION="$version" FALLOW_TYPE_AWARE=false \
    /bin/sh -c "$GITLAB_INSTALL_SCRIPT" > /dev/null 2>&1 || return 1
  (cd "$RANGE_WORK" && PATH="$RANGE_BIN:$PATH" STUB_CURL_LOG="$INSTALL_TMP/curl.log" \
    FALLOW_COMMENT=true FALLOW_REVIEW=false FALLOW_MUTATION=false FALLOW_VERSION="$version" FALLOW_SCRIPTS_REF="" \
    /bin/sh -c "$GITLAB_SCRIPT_PREP_SCRIPT" 2>&1)
}

OUT=$(run_range_install_and_prep "$INSTALL_TMP/range" "")
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "script prep: package.json range with comments succeeds"
else
  fail "script prep: package.json range with comments succeeds" "exit=$cmd_status: $OUT"
fi
assert_contains "$OUT" "pinned to v3.44.1" "script prep: package.json range pins scripts to the installed version"
assert_contains "$(cat "$INSTALL_TMP/curl.log" 2>/dev/null || true)" "fallow/v3.44.1/ci/scripts/comment.sh" \
  "script prep: package.json range downloads scripts of the installed tag"

OUT=$(run_range_install_and_prep "$INSTALL_TMP/empty" "latest")
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "script prep: FALLOW_VERSION=latest with comments succeeds"
else
  fail "script prep: FALLOW_VERSION=latest with comments succeeds" "exit=$cmd_status: $OUT"
fi
assert_contains "$OUT" "pinned to v3.44.1" "script prep: latest pins scripts to the installed version"

OUT=$(STUB_FALLOW_VERSION="dev build" run_range_install_and_prep "$INSTALL_TMP/range" "")
cmd_status=$?
if [ "$cmd_status" -eq 2 ]; then
  pass "script prep: unknown installed version fails with exit 2"
else
  fail "script prep: unknown installed version fails with exit 2" "exit=$cmd_status: $OUT"
fi
assert_contains "$OUT" "exact fallow version in package.json" "script prep: error names the package.json fix"
assert_contains "$OUT" "exact FALLOW_VERSION" "script prep: error names the FALLOW_VERSION fix"
assert_contains "$OUT" "fallow ci-template gitlab --vendor" "script prep: error names the vendored template fix"

SCRIPT_PREP_TMP="$INSTALL_TMP/script-prep"
mkdir -p "$SCRIPT_PREP_TMP/ci/scripts"
printf '%s\n' '#!/usr/bin/env bash' 'echo comment' > "$SCRIPT_PREP_TMP/ci/scripts/comment.sh"
printf '%s\n' '#!/usr/bin/env bash' 'echo review' > "$SCRIPT_PREP_TMP/ci/scripts/review.sh"
printf '%s\n' '#!/usr/bin/env bash' 'echo common' > "$SCRIPT_PREP_TMP/ci/scripts/gitlab_common.sh"
rm -rf /tmp/fallow-scripts
OUT=$(cd "$SCRIPT_PREP_TMP" && FALLOW_COMMENT=true FALLOW_REVIEW=false /bin/sh -c "$GITLAB_SCRIPT_PREP_SCRIPT" 2>&1)
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "script prep: wrapped block runs under sh"
else
  fail "script prep: wrapped block runs under sh" "$OUT"
fi
if [ -x /tmp/fallow-scripts/comment.sh ] && [ -x /tmp/fallow-scripts/review.sh ] && [ -x /tmp/fallow-scripts/gitlab_common.sh ]; then
  pass "script prep: copies vendored scripts"
else
  fail "script prep: copies vendored scripts" "expected executable scripts in /tmp/fallow-scripts"
fi

rm -f /tmp/fallow-run.sh
OUT=$(/bin/sh -c "$GITLAB_RUN_WRITER_SCRIPT" 2>&1)
cmd_status=$?
if [ "$cmd_status" -eq 0 ] && [ -x /tmp/fallow-run.sh ]; then
  pass "run writer: wrapped block runs under sh"
else
  fail "run writer: wrapped block runs under sh" "$OUT"
fi
if bash -n /tmp/fallow-run.sh 2>/tmp/fallow-run-syntax.err; then
  pass "run writer: generated analysis script is valid bash"
else
  fail "run writer: generated analysis script is valid bash" "$(cat /tmp/fallow-run-syntax.err)"
fi
RUN_PATH_TMP="$INSTALL_TMP/run-path"
mkdir -p "$RUN_PATH_TMP"
printf '#!/usr/bin/env bash\necho "fallow 9.9.9"\n' > "$RUN_PATH_TMP/fallow"
chmod +x "$RUN_PATH_TMP/fallow"
printf '%s\n' "$RUN_PATH_TMP" > /tmp/fallow-bin-dir
run_path_prologue="$(sed -n '/fallow-bin-dir/,/^fi$/p' /tmp/fallow-run.sh)"
OUT=$(PATH="/usr/bin:/bin" bash -c "${run_path_prologue}
command -v fallow" 2>&1)
assert_contains "$OUT" "$RUN_PATH_TMP/fallow" "run writer: analysis script puts the recorded npm global bin folder on PATH"
rm -f /tmp/fallow-bin-dir

RUNNER_TMP="$INSTALL_TMP/runner"
mkdir -p "$RUNNER_TMP/bin" "$RUNNER_TMP/root"
cat > "$RUNNER_TMP/bin/fallow" <<'SH'
#!/usr/bin/env bash
# `fallow config` prints the merged config. It is no analysis run, so it
# stays out of FALLOW_TEST_LOG. MOCK_CONFIG_JSON is that config,
# and MOCK_CONFIG_FAIL=1 answers like a binary that rejects the config.
if [ "${1:-}" = "config" ]; then
  [ -n "${MOCK_CONFIG_LOG:-}" ] && printf '%s\n' "$*" >> "$MOCK_CONFIG_LOG"
  if [ "${MOCK_CONFIG_FAIL:-}" = "1" ]; then
    printf '{"error":true,"message":"unknown field `baselines`","exit_code":2}\n'
    exit 2
  fi
  printf '%s\n' "${MOCK_CONFIG_JSON:-{\}}"
  exit 0
fi
if [ -n "${FALLOW_TEST_LOG:-}" ]; then
  printf 'fallow %s\n' "$*" >> "$FALLOW_TEST_LOG"
fi
if [ -n "${FALLOW_TEST_ENV_FILE:-}" ]; then
  printf '%s\n' \
    "FALLOW_TYPE_AWARE=${FALLOW_TYPE_AWARE:-}" \
    "FALLOW_TYPE_AWARE_PROJECTS=${FALLOW_TYPE_AWARE_PROJECTS:-}" \
    "FALLOW_TYPE_AWARE_REQUIRE=${FALLOW_TYPE_AWARE_REQUIRE:-}" \
    > "$FALLOW_TEST_ENV_FILE"
fi
if [ "${1:-}" = "--version" ] && [ -n "${MOCK_FALLOW_VERSION:-}" ]; then
  printf 'fallow %s\n' "$MOCK_FALLOW_VERSION"
  exit 0
fi
# MOCK_NO_REPORT mimics a fallow before 3.4.2: no `report` subcommand, and
# `--format codeclimate` on the analysis run. MOCK_NO_CODECLIMATE also
# rejects that format.
if [ "${1:-}" = "report" ] && [ "${MOCK_NO_REPORT:-}" = "1" ]; then
  printf "error: unrecognized subcommand 'report'\n" >&2
  exit 2
fi
if [ "${MOCK_NO_REPORT:-}" = "1" ] && [[ " $* " == *" --format codeclimate "* ]]; then
  if [ "${MOCK_NO_CODECLIMATE:-}" = "1" ]; then
    printf "error: invalid value 'codeclimate' for '--format <FORMAT>'\n" >&2
    exit 2
  fi
  printf '%s\n' '[{"type":"issue","check_name":"fallow/unused-file","description":"Unused file","categories":["Bug Risk"],"severity":"minor","fingerprint":"f1","location":{"path":"src/a.ts","lines":{"begin":1}}}]'
  exit 0
fi
if [ "${1:-}" = "report" ]; then
  printf '[]\n'
  exit 0
fi
if [ -n "${MOCK_GATE_ENVELOPE:-}" ]; then
  cat "$MOCK_GATE_ENVELOPE"
  exit "${MOCK_GATE_EXIT:-0}"
fi
if [ "${MOCK_TYPE_AWARE_HEALTH_INCOMPLETE:-}" = "1" ]; then
  printf '%s\n' '{"kind":"combined","schema_version":15,"version":"test","_meta":{"health":{"type_aware":{"required_completeness":"complete","identity":{"completeness":"partial"},"queries":[]}}}}'
  exit 1
fi
if [ "${MOCK_TYPE_AWARE_INCOMPLETE:-}" = "1" ]; then
  printf '%s\n' '{"kind":"dead-code","schema_version":9,"version":"test","total_issues":0,"_meta":{"type_aware":{"required_completeness":"complete","identity":{"completeness":"partial"},"queries":[]}}}'
  exit 1
fi
if [ "${MOCK_BASELINE_STALENESS:-}" = "1" ]; then
  if [ -n "${FALLOW_TEST_LOG:-}" ] && [ -n "${FALLOW_DIFF_FILE:-}" ]; then
    printf 'diff_file=set\n' >> "$FALLOW_TEST_LOG"
  fi
  # The real binary serializes scope_reasons in its own declaration order,
  # never in argv order, so the mock sorts into that order too.
  REASON_ORDER="diff changed-since package-baselines changed-files workspace changed-workspaces scope file issue-type-filter production include-entry-exports"
  found=""
  for arg in "$@"; do
    case "$arg" in
      --changed-since|--changed-since=*) found="$found changed-since" ;;
      --production) found="$found production" ;;
    esac
  done
  if [ -n "${FALLOW_DIFF_FILE:-}" ]; then
    found="$found diff"
  fi
  # workspaces.changedSince comes from the config, so only the opt-out flag
  # removes it.
  if [ "${MOCK_PACKAGE_MAP:-}" = "1" ]; then
    case " $* " in
      *" --no-package-baselines "*) ;;
      *) found="$found package-baselines" ;;
    esac
  fi
  # A production baseline under a production run: the real binary drops the
  # reason when the run and the file use the same mode.
  if [ "${MOCK_SAVED_PRODUCTION:-}" = "1" ]; then
    found=$(printf '%s' "$found" | sed 's/ production//g')
  fi
  if [ -n "${MOCK_SCOPE_REASONS:-}" ]; then
    found=$(printf '%s' "$MOCK_SCOPE_REASONS" | tr ',' ' ')
  fi
  reasons=""
  for candidate in $REASON_ORDER; do
    case " $found " in
      *" $candidate "*)
        if [ -z "$reasons" ]; then reasons="\"$candidate\""; else reasons="$reasons,\"$candidate\""; fi
        ;;
    esac
  done
  scoped=false
  if [ -n "$reasons" ]; then
    scoped=true
  fi
  # A bare-run envelope with a health or dupes section baseline. The check
  # section carries no staleness, so each section is read on its own.
  if [ "${MOCK_BARE_SECTIONS:-}" = "1" ]; then
    if [ "$scoped" = "true" ]; then
      printf '{"total_issues":0,"health":{"summary":{"baseline_staleness":{"baseline_entries":6,"matched_entries":0,"stale_entries":6,"current_findings":0,"change_scoped":true,"stale":false,"warning":"none","gate_trips":false,"scope_reasons":[%s]}}},"gate_outcomes":{"stale-baseline":{"status":"skipped","enforced":false}}}\n' "$reasons"
    else
      printf '%s\n' '{"total_issues":0,"health":{"summary":{"baseline_staleness":{"baseline_entries":6,"matched_entries":2,"stale_entries":4,"current_findings":2,"change_scoped":false,"stale":true,"warning":"partial","gate_trips":true}}},"gate_outcomes":{"stale-baseline":{"status":"fail","enforced":false}}}'
    fi
    exit 0
  fi
  if [ "${MOCK_BARE_SECTIONS:-}" = "2" ]; then
    printf '%s\n' '{"total_issues":0,"dupes":{"baseline_staleness":{"baseline_entries":0,"matched_entries":0,"stale_entries":0,"current_findings":0,"change_scoped":false,"stale":false,"warning":"none","gate_trips":true,"unrecognised_format":true,"saved_by":"health"}},"gate_outcomes":{"stale-baseline":{"status":"fail","enforced":false}}}'
    exit 0
  fi
  if [ "${MOCK_BARE_SECTIONS:-}" = "4" ]; then
    printf '%s\n' '{"total_issues":0,"health":{"summary":{"baseline_staleness":{"baseline_entries":6,"matched_entries":6,"stale_entries":0,"tightenable_entries":1,"current_findings":6,"change_scoped":false,"stale":false,"warning":"none","gate_trips":true}}},"gate_outcomes":{"stale-baseline":{"status":"fail","enforced":false}}}'
    exit 0
  fi
  if [ "$scoped" = "true" ]; then
    if [ "${MOCK_NO_SCOPE_REASONS:-}" = "1" ]; then
      printf '%s\n' '{"total_issues":0,"baseline_staleness":{"baseline_entries":8,"matched_entries":0,"stale_entries":8,"current_findings":0,"change_scoped":true,"stale":false,"warning":"none","gate_trips":false}}'
    else
      printf '{"total_issues":0,"baseline_staleness":{"baseline_entries":8,"matched_entries":0,"stale_entries":8,"current_findings":0,"change_scoped":true,"stale":false,"warning":"none","gate_trips":false,"scope_reasons":[%s]}}\n' "$reasons"
    fi
    exit 0
  fi
  if [ "${MOCK_GATE_RUN_BROKEN:-}" = "1" ]; then
    printf 'not json at all\n'
    exit 2
  fi
  if [ "${MOCK_AUDIT_BASELINES:-}" = "2" ]; then
    # Every section states its recognition verdict outright, including a
    # literal `false`, which the shared reader keeps distinct from an absent
    # member.
    printf '%s\n' '{"kind":"audit","total_issues":0,"verdict":"pass","dead_code":{"baseline_staleness":{"baseline_entries":12,"matched_entries":4,"stale_entries":8,"current_findings":4,"change_scoped":true,"stale":false,"warning":"none","gate_trips":false,"unrecognised_format":false,"scope_reasons":["changed-since"]}},"complexity":{"summary":{"baseline_staleness":{"baseline_entries":0,"matched_entries":0,"stale_entries":0,"current_findings":0,"change_scoped":true,"stale":false,"warning":"none","gate_trips":true,"unrecognised_format":true,"scope_reasons":["changed-files"]}}},"gate_outcomes":{"stale-baseline":{"status":"skipped","enforced":false},"audit-verdict":{"status":"pass","enforced":true}}}'
    exit 0
  fi
  if [ "${MOCK_AUDIT_BASELINES:-}" = "1" ]; then
    printf '%s\n' '{"kind":"audit","total_issues":0,"verdict":"pass","dead_code":{"baseline_staleness":{"baseline_entries":12,"matched_entries":4,"stale_entries":8,"current_findings":4,"change_scoped":true,"stale":false,"warning":"none","gate_trips":false,"scope_reasons":["changed-since"]}},"duplication":{"baseline_staleness":{"baseline_entries":3,"matched_entries":0,"stale_entries":3,"current_findings":0,"change_scoped":true,"stale":false,"warning":"none","gate_trips":false,"scope_reasons":["changed-files"]}},"complexity":{"summary":{"baseline_staleness":{"baseline_entries":0,"matched_entries":0,"stale_entries":0,"current_findings":0,"change_scoped":true,"stale":false,"warning":"none","gate_trips":false,"unrecognised_format":true,"scope_reasons":["changed-files"]}}},"gate_outcomes":{"stale-baseline":{"status":"skipped","enforced":false},"audit-verdict":{"status":"pass","enforced":true}}}'
    exit 0
  fi
  if [ "${MOCK_UNRECOGNISED_BASELINE:-}" = "3" ]; then
    # The writer member is a literal null, which reads as absent.
    printf '%s\n' '{"total_issues":0,"baseline_staleness":{"baseline_entries":0,"matched_entries":0,"stale_entries":0,"current_findings":0,"change_scoped":false,"stale":false,"warning":"none","gate_trips":true,"unrecognised_format":true,"saved_by":null}}'
    exit 0
  fi
  if [ "${MOCK_UNRECOGNISED_BASELINE:-}" = "2" ]; then
    # The same file, with the writer named in saved_by.
    printf '%s\n' '{"total_issues":0,"baseline_staleness":{"baseline_entries":0,"matched_entries":0,"stale_entries":0,"current_findings":0,"change_scoped":false,"stale":false,"warning":"none","gate_trips":true,"unrecognised_format":true,"saved_by":"health"}}'
    exit 0
  fi
  if [ "${MOCK_AUDIT_BASELINES:-}" = "3" ]; then
    printf '%s\n' '{"kind":"audit","total_issues":0,"verdict":"pass","complexity":{"summary":{"baseline_staleness":{"baseline_entries":0,"matched_entries":0,"stale_entries":0,"current_findings":0,"change_scoped":true,"stale":false,"warning":"none","gate_trips":true,"unrecognised_format":true,"saved_by":"dead-code","scope_reasons":["changed-files"]}}},"gate_outcomes":{"stale-baseline":{"status":"skipped","enforced":false},"audit-verdict":{"status":"pass","enforced":true}}}'
    exit 0
  fi
  if [ "${MOCK_UNRECOGNISED_BASELINE:-}" = "1" ]; then
    # gate_trips travels with the recognition verdict, as the binary reports it:
    # a file this command cannot read as its own suppresses nothing.
    printf '%s\n' '{"total_issues":0,"baseline_staleness":{"baseline_entries":0,"matched_entries":0,"stale_entries":0,"current_findings":0,"change_scoped":false,"stale":false,"warning":"none","gate_trips":true,"unrecognised_format":true}}'
    exit 0
  fi
  if [ "${MOCK_ZERO_ENTRY_BASELINE:-}" = "1" ]; then
    printf '%s\n' '{"total_issues":0,"baseline_staleness":{"baseline_entries":0,"matched_entries":0,"stale_entries":0,"current_findings":0,"change_scoped":false,"stale":false,"warning":"none","gate_trips":false}}'
    exit 0
  fi
  if [ "${MOCK_TIGHTENABLE_ONLY:-}" = "1" ]; then
    printf '%s\n' '{"total_issues":0,"summary":{"baseline_staleness":{"baseline_entries":6,"matched_entries":6,"stale_entries":0,"tightenable_entries":1,"current_findings":6,"change_scoped":false,"stale":false,"warning":"none","gate_trips":true}}}'
    exit 0
  fi
  printf '%s\n' '{"total_issues":0,"baseline_staleness":{"baseline_entries":8,"matched_entries":3,"stale_entries":5,"current_findings":3,"change_scoped":false,"stale":true,"warning":"partial","gate_trips":true}}'
  exit 0
fi
printf '{"total_issues":0}\n'
SH
chmod +x "$RUNNER_TMP/bin/fallow"
OUT=$(cd "$RUNNER_TMP" && env \
  PATH="$RUNNER_TMP/bin:$PATH" \
  FALLOW_COMMAND= \
  FALLOW_ROOT="$RUNNER_TMP/root" \
  FALLOW_CONFIG= \
  FALLOW_PRODUCTION= \
  FALLOW_PRODUCTION_DEAD_CODE= \
  FALLOW_PRODUCTION_HEALTH= \
  FALLOW_PRODUCTION_DUPES= \
  FALLOW_FAIL_ON_ISSUES=false \
  FALLOW_MIN_SEVERITY= \
  FALLOW_INCLUDE_ENTRY_EXPORTS=false \
  FALLOW_ARGS= \
  FALLOW_COMMENT=false \
  FALLOW_REVIEW=false \
  FALLOW_REVIEW_GUIDANCE=false \
  FALLOW_CODEQUALITY=false \
  FALLOW_MAX_COMMENTS=50 \
  FALLOW_COMMENT_ID= \
  FALLOW_SUMMARY_SCOPE=all \
  FALLOW_DIFF_FILTER=added \
  FALLOW_DIFF_FILE= \
  FALLOW_API_RETRIES=3 \
  FALLOW_API_RETRY_DELAY=2 \
  FALLOW_GITLAB_BASE_SHA= \
  FALLOW_GITLAB_START_SHA= \
  FALLOW_GITLAB_HEAD_SHA= \
  FALLOW_CHANGED_SINCE= \
  FALLOW_BASELINE= \
  FALLOW_SAVE_BASELINE= \
  FALLOW_FAIL_ON_STALE_BASELINE=false \
  FALLOW_WORKSPACE= \
  FALLOW_CHANGED_WORKSPACES= \
  FALLOW_ISSUE_TYPES= \
  FALLOW_FAIL_ON_REGRESSION=false \
  FALLOW_TOLERANCE=0 \
  FALLOW_REGRESSION_BASELINE= \
  FALLOW_SAVE_REGRESSION_BASELINE= \
  FALLOW_DUPES_MODE=mild \
  FALLOW_MIN_TOKENS= \
  FALLOW_MIN_LINES= \
  FALLOW_THRESHOLD= \
  FALLOW_SKIP_LOCAL=false \
  FALLOW_CROSS_LANGUAGE=false \
  FALLOW_IGNORE_IMPORTS=false \
  FALLOW_MAX_CYCLOMATIC= \
  FALLOW_MAX_COGNITIVE= \
  FALLOW_MAX_CRAP= \
  FALLOW_MAX_FILE_LINES= \
  FALLOW_COVERAGE=coverage/coverage-final.json \
  FALLOW_PRODUCTION_COVERAGE= \
  FALLOW_COVERAGE_ROOT=/ci/workspace \
  FALLOW_MIN_INVOCATIONS_HOT= \
  FALLOW_MIN_OBSERVATION_VOLUME= \
  FALLOW_LOW_TRAFFIC_THRESHOLD= \
  FALLOW_TOP= \
  FALLOW_SORT= \
  FALLOW_SCORE=false \
  FALLOW_FILE_SCORES=false \
  FALLOW_HOTSPOTS=false \
  FALLOW_TARGETS=false \
  FALLOW_COMPLEXITY=false \
  FALLOW_SINCE= \
  FALLOW_MIN_COMMITS= \
  FALLOW_SAVE_SNAPSHOT= \
  FALLOW_TREND=false \
  FALLOW_AUDIT_GATE= \
  FALLOW_AUDIT_WORSENED= \
  FALLOW_AUDIT_DEAD_CODE_BASELINE= \
  FALLOW_AUDIT_HEALTH_BASELINE= \
  FALLOW_AUDIT_DUPES_BASELINE= \
  FALLOW_SECURITY_GATE= \
  FALLOW_DRY_RUN=true \
  FALLOW_NO_CACHE=false \
  FALLOW_THREADS= \
  FALLOW_TYPE_AWARE=true \
  FALLOW_TYPE_AWARE_PROJECTS=tsconfig.app.json,tsconfig.test.json \
  FALLOW_TYPE_AWARE_REQUIRE=complete \
  FALLOW_TEST_ENV_FILE="$RUNNER_TMP/type-aware-env" \
  FALLOW_ONLY= \
  FALLOW_SKIP= \
  FALLOW_SCRIPTS_REF= \
  bash /tmp/fallow-run.sh 2>&1)
cmd_status=$?
if [ "$cmd_status" -eq 0 ] && [ -s "$RUNNER_TMP/fallow-results.json" ]; then
  pass "run writer: generated analysis script runs with empty extra args"
else
  fail "run writer: generated analysis script runs with empty extra args" "$OUT"
fi
ARGS=""
while IFS= read -r -d '' arg; do
  ARGS+="${arg} "
done < "$RUNNER_TMP/fallow-analysis-args.bin"
assert_contains "$ARGS" "--coverage coverage/coverage-final.json" "run writer: forwards coverage to default combined command"
assert_contains "$ARGS" "--coverage-root /ci/workspace" "run writer: forwards coverage-root to default combined command"
TYPE_AWARE_ENV=$(cat "$RUNNER_TMP/type-aware-env")
assert_contains "$ARGS" "--type-aware" "run writer: enables type-aware CLI mode"
assert_contains "$ARGS" "--type-aware-project tsconfig.app.json" "run writer: forwards first type-aware project separately"
assert_contains "$ARGS" "--type-aware-project tsconfig.test.json" "run writer: forwards second type-aware project separately"
assert_contains "$ARGS" "--type-aware-require complete" "run writer: forwards type-aware completeness policy"
assert_contains "$TYPE_AWARE_ENV" "FALLOW_TYPE_AWARE_PROJECTS=" "run writer: clears project env after CLI translation"
assert_contains "$TYPE_AWARE_ENV" "FALLOW_TYPE_AWARE_REQUIRE=" "run writer: clears require env after CLI translation"

run_generated_gitlab_fixture() {
  local work=$1
  shift
  local defaults=()
  local name
  while IFS= read -r name; do
    defaults+=("${name}=")
  done < <(grep -oE '\$FALLOW_[A-Z0-9_]+' /tmp/fallow-run.sh | tr -d '$' | sort -u)
  (
    cd "$work" || exit 1
    env "${defaults[@]}" \
      PATH="$RUNNER_TMP/bin:$PATH" \
      FALLOW_COMMAND=check \
      FALLOW_ROOT="$RUNNER_TMP/root" \
      FALLOW_FAIL_ON_ISSUES=false \
      FALLOW_DUPES_MODE=mild \
      FALLOW_DRY_RUN=true \
      FALLOW_MAX_COMMENTS=50 \
      "$@" \
      bash /tmp/fallow-run.sh 2>&1
  )
}

# --- Audit forwards FALLOW_ONLY and FALLOW_SKIP (issue #3381) ---

SELECTION_WORK="$RUNNER_TMP/audit-selection"
mkdir -p "$SELECTION_WORK"
run_generated_gitlab_fixture "$SELECTION_WORK" \
  FALLOW_COMMAND=audit \
  FALLOW_SKIP=dead-code,dupes >/dev/null
SELECTION_ARGS=""
while IFS= read -r -d '' arg; do
  SELECTION_ARGS+="${arg} "
done < "$SELECTION_WORK/fallow-analysis-args.bin"
assert_contains "$SELECTION_ARGS" "audit " "audit selection: the command is audit"
assert_contains "$SELECTION_ARGS" "--skip dead-code,dupes" "audit selection: FALLOW_SKIP reaches audit"
rm -rf "$SELECTION_WORK"

# --- Health forwards FALLOW_MAX_FILE_LINES ---

FILE_LINES_WORK="$RUNNER_TMP/health-file-lines"
mkdir -p "$FILE_LINES_WORK"
run_generated_gitlab_fixture "$FILE_LINES_WORK" \
  FALLOW_COMMAND=health \
  FALLOW_MAX_FILE_LINES=800 >/dev/null
FILE_LINES_ARGS=""
while IFS= read -r -d '' arg; do
  FILE_LINES_ARGS+="${arg} "
done < "$FILE_LINES_WORK/fallow-analysis-args.bin"
assert_contains "$FILE_LINES_ARGS" "--max-file-lines 800" "health: FALLOW_MAX_FILE_LINES reaches health"
OUT=$(run_generated_gitlab_fixture "$FILE_LINES_WORK" \
  FALLOW_COMMAND=health \
  FALLOW_MAX_FILE_LINES=lots)
assert_contains "$OUT" "max-file-lines must be a positive integer" "health: a non-numeric FALLOW_MAX_FILE_LINES fails early"
rm -rf "$FILE_LINES_WORK"

# --- Baseline staleness gate (issue #2673) ---

STALE_WORK="$RUNNER_TMP/stale-baseline"
mkdir -p "$STALE_WORK"

OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_BASELINE=baseline.json)
cmd_status=$?
assert_contains "$OUT" "WARNING: baseline is partially stale: 5 of 8 entries" \
  "stale gate: a partially stale baseline warns without the gate"
if [ "$cmd_status" -eq 0 ]; then
  pass "stale gate: the advisory alone does not fail the pipeline"
else
  fail "stale gate: the advisory alone does not fail the pipeline" "exit $cmd_status"
fi

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_BASELINE=baseline.json \
  FALLOW_FAIL_ON_STALE_BASELINE=true)
cmd_status=$?
assert_contains "$OUT" "ERROR: Fallow baseline gate failed: 5 of 8 entries" \
  "stale gate: the gate fails the pipeline"
if [ "$cmd_status" -eq 1 ]; then
  pass "stale gate: a tripped gate exits 1"
else
  fail "stale gate: a tripped gate exits 1" "exit $cmd_status"
fi

# The template's own MR auto-scoping is the shape that made a plain variable
# inert, so the gate re-runs the comparison unscoped.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json \
  FALLOW_SAVE_BASELINE=baseline.json \
  FALLOW_CHANGED_SINCE=abc123 \
  FALLOW_FAIL_ON_STALE_BASELINE=true)
cmd_status=$?
GATE_ARGV=$(sed -n '2p' "$STALE_LOG")
assert_not_contains "$GATE_ARGV" "--changed-since" \
  "stale gate: the unscoped re-run drops --changed-since"
assert_not_contains "$GATE_ARGV" "--save-baseline" \
  "stale gate: the unscoped re-run never rewrites the baseline"
assert_contains "$GATE_ARGV" "--baseline baseline.json" \
  "stale gate: the unscoped re-run still loads the baseline"
assert_contains "$OUT" "ERROR: Fallow baseline gate failed" \
  "stale gate: the re-run's verdict fails the merge-request pipeline"
if [ "$cmd_status" -eq 1 ]; then
  pass "stale gate: the merge-request re-run can fail the pipeline"
else
  fail "stale gate: the merge-request re-run can fail the pipeline" "exit $cmd_status"
fi

# A production baseline under a production run with a base ref has the reason
# changed-since only. The re-read keeps --production, or it comes back in another
# mode and stays inert.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_SAVED_PRODUCTION=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json \
  FALLOW_CHANGED_SINCE=abc123 \
  FALLOW_PRODUCTION=true \
  FALLOW_FAIL_ON_STALE_BASELINE=true)
GATE_ARGV=$(sed -n '2p' "$STALE_LOG")
assert_contains "$GATE_ARGV" "--production" \
  "stale gate: the re-read of a same-mode production run keeps --production"
assert_not_contains "$GATE_ARGV" "--changed-since" \
  "stale gate: the re-read of a same-mode production run drops the base ref"
assert_contains "$OUT" "ERROR: Fallow baseline gate failed" \
  "stale gate: the re-read of a same-mode production run judges the file"

# The advisory is not gated behind the variable: a merge-request pipeline
# re-reads the baseline unscoped so the warning reaches a job that asked for no
# gate.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json \
  FALLOW_CHANGED_SINCE=abc123)
STALE_RUNS=$(grep -c '^fallow ' "$STALE_LOG" || true)
if [ "$STALE_RUNS" = "2" ]; then
  pass "stale gate: a scoped pipeline re-reads the baseline even with the gate off"
else
  fail "stale gate: a scoped pipeline re-reads the baseline even with the gate off" "ran $STALE_RUNS times"
fi
assert_contains "$OUT" "WARNING: baseline is partially stale: 5 of 8 entries" \
  "stale gate: the advisory reaches a merge-request pipeline with no gate"
assert_not_contains "$OUT" "ERROR: Fallow baseline gate failed" \
  "stale gate: with the gate off the advisory never fails the pipeline"

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json)
STALE_RUNS=$(grep -c '^fallow ' "$STALE_LOG" || true)
if [ "$STALE_RUNS" = "1" ]; then
  pass "stale gate: an unscoped pipeline analyzes exactly once"
else
  fail "stale gate: an unscoped pipeline analyzes exactly once" "ran $STALE_RUNS times"
fi

# The stand-down names the channels the run reported, and scoping smuggled
# through FALLOW_ARGS is visible there instead of sending the template into an
# unscoped re-read that comes back narrowed anyway.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_SCOPE_REASONS=production \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json)
STALE_RUNS=$(grep -c '^fallow ' "$STALE_LOG" || true)
if [ "$STALE_RUNS" = "1" ]; then
  pass "stale gate: an unremovable reason skips the re-read even with no matching variable"
else
  fail "stale gate: an unremovable reason skips the re-read even with no matching variable" "ran $STALE_RUNS times"
fi
assert_contains "$OUT" "only part of the project (production)" \
  "stale gate: the stand-down names the smuggled channel"

# Reasons this template can remove still earn the re-read.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_SCOPE_REASONS=changed-files,scope \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json)
STALE_RUNS=$(grep -c '^fallow ' "$STALE_LOG" || true)
if [ "$STALE_RUNS" = "2" ]; then
  pass "stale gate: removable reasons still earn the unscoped re-read"
else
  fail "stale gate: removable reasons still earn the unscoped re-read" "ran $STALE_RUNS times"
fi

# The package map comes from the config. The re-read turns it off with the
# opt-out flag, so it can judge the baseline.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_PACKAGE_MAP=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json)
STALE_RUNS=$(grep -c '^fallow ' "$STALE_LOG" || true)
if [ "$STALE_RUNS" = "2" ]; then
  pass "stale gate: a package-map run earns the re-read"
else
  fail "stale gate: a package-map run earns the re-read" "ran $STALE_RUNS times"
fi
assert_contains "$(sed -n '2p' "$STALE_LOG")" "--no-package-baselines" \
  "stale gate: the re-read turns the package map off"
assert_not_contains "$OUT" "still narrowed" \
  "stale gate: the re-read is not narrowed again by the map"

# A binary that predates the member keeps the variable-based guess.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_NO_SCOPE_REASONS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json \
  FALLOW_CHANGED_SINCE=abc123 \
  FALLOW_PRODUCTION=true)
assert_contains "$OUT" "only part of the project (production mode or workspace scoping)" \
  "stale gate: a binary without the member falls back to the variable-based reason"

# A baseline written by another command suppresses nothing, so the pipeline says
# so and an armed gate fails on it. The branch reads the binary's own verdict,
# not the entry count.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_UNRECOGNISED_BASELINE=1 \
  FALLOW_BASELINE=wrong-kind.json)
assert_contains "$OUT" "WARNING: the baseline at wrong-kind.json has no entries this command recognises" \
  "stale gate: a baseline that recognises nothing is called out"
assert_not_contains "$OUT" "0 of 0 baseline entries matched nothing" \
  "stale gate: the count advisory stands aside for the recognition warning"
assert_not_contains "$OUT" "ERROR: Fallow baseline gate failed" \
  "stale gate: with no gate armed a baseline nothing recognises does not fail the pipeline"

# With the gate armed the pipeline fails, and names the recognition failure
# rather than a count both sides of which are zero.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_UNRECOGNISED_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_UNRECOGNISED_BASELINE=1 \
  FALLOW_BASELINE=wrong-kind.json \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || STALE_UNRECOGNISED_EXIT=$?
assert_contains "$OUT" "ERROR: Fallow baseline gate failed: the baseline wrong-kind.json has no entries this command recognises" \
  "stale gate: the armed gate names the recognition failure"
if [ "$STALE_UNRECOGNISED_EXIT" -eq 1 ]; then
  pass "stale gate: an armed gate fails on a baseline nothing recognises"
else
  fail "stale gate: an armed gate fails on a baseline nothing recognises" "exit $STALE_UNRECOGNISED_EXIT"
fi

# A file that names a known writer: the warning and the gate line name it.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_SAVED_BY_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_UNRECOGNISED_BASELINE=2 \
  FALLOW_BASELINE=wrong-kind.json \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || STALE_SAVED_BY_EXIT=$?
assert_contains "$OUT" 'WARNING: `fallow health` saved the baseline at wrong-kind.json, so this command reads nothing from it' \
  "saved by: the warning names the command that saved the baseline"
assert_contains "$OUT" 'ERROR: Fallow baseline gate failed: `fallow health` saved the baseline wrong-kind.json' \
  "saved by: the gate line names the same command"
if [ "$STALE_SAVED_BY_EXIT" -eq 1 ]; then
  pass "saved by: the armed gate still fails"
else
  fail "saved by: the armed gate still fails" "exit $STALE_SAVED_BY_EXIT"
fi

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_UNRECOGNISED_BASELINE=3 \
  FALLOW_BASELINE=wrong-kind.json)
assert_contains "$OUT" "WARNING: the baseline at wrong-kind.json has no entries this command recognises" \
  "saved by: a null value falls back to the hedged warning"
assert_not_contains "$OUT" "fallow null" \
  "saved by: a null value is never quoted as a command"

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_AUDIT_BASELINES=3 \
  FALLOW_COMMAND=audit \
  FALLOW_AUDIT_HEALTH_BASELINE=audit/he.json)
assert_contains "$OUT" 'WARNING: `fallow dead-code` saved the complexity baseline at audit/he.json' \
  "audit baselines: a section with a known writer names it"

# A baseline passed through FALLOW_ARGS never reaches FALLOW_BASELINE, so the
# line degrades to the subject instead of going missing.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_UNRECOGNISED_BASELINE=1 \
  FALLOW_ARGS="--baseline wrong-kind.json")
assert_contains "$OUT" "WARNING: the loaded baseline has no entries this command recognises" \
  "stale gate: a baseline passed through FALLOW_ARGS is called out without a path"

# A baseline saved on a project with nothing to record carries zero entries and
# is not a mistake, so the documented save-on-green-main workflow stays quiet.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_ZERO_ENTRY_BASELINE=1 \
  FALLOW_BASELINE=own-empty.json)
assert_not_contains "$OUT" "has no entries this command recognises" \
  "stale gate: a baseline this command saved itself is never called the wrong file"

# A populated baseline never earns that warning.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_BASELINE=baseline.json)
assert_not_contains "$OUT" "has no entries this command recognises" \
  "stale gate: a populated baseline says nothing about recognition"

# fallow audit loads up to three baselines and judges none of them, and the
# single-analysis // chain is first-match, so it would report one and hide the
# other two. One line per section instead, naming the command a reader has to
# run rather than the section it sits in.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_AUDIT_BASELINES=1 \
  FALLOW_COMMAND=audit \
  FALLOW_AUDIT_DEAD_CODE_BASELINE=audit/dc.json \
  FALLOW_AUDIT_DUPES_BASELINE=audit/du.json \
  FALLOW_AUDIT_HEALTH_BASELINE=audit/he.json)
assert_contains "$OUT" "NOTICE: the dead-code baseline (audit/dc.json) has 12 entries and was not judged" \
  "audit baselines: the dead-code baseline is reported with its path"
assert_contains "$OUT" "Run 'fallow dupes --baseline audit/du.json' over the whole project" \
  "audit baselines: duplication points at fallow dupes, not at the section name"
assert_contains "$OUT" "WARNING: the complexity baseline at audit/he.json has no entries this command recognises" \
  "audit baselines: an unrecognised audit baseline gets the recognition warning"

# Each section's own recognition verdict decides its line, including a section
# that states `false` outright: the loop reads it through the shared reader,
# whose `has` guard keeps a literal `false` from reading as an absent member.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_AUDIT_BASELINES=2 \
  FALLOW_COMMAND=audit \
  FALLOW_AUDIT_DEAD_CODE_BASELINE=audit/dc.json \
  FALLOW_AUDIT_HEALTH_BASELINE=audit/he.json)
assert_contains "$OUT" "NOTICE: the dead-code baseline (audit/dc.json) has 12 entries and was not judged" \
  "audit baselines: a section that reports recognition false keeps the inert-baseline notice"
assert_contains "$OUT" "WARNING: the complexity baseline at audit/he.json has no entries this command recognises" \
  "audit baselines: and the section beside it still earns the recognition warning"
assert_not_contains "$OUT" "the dead-code baseline at audit/dc.json has no entries" \
  "audit baselines: a recognised baseline is never called the wrong file"

# The gate cannot apply to audit and FALLOW_BASELINE is already rejected for
# it, so the pair is only reachable through FALLOW_ARGS.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
# This suite runs without `set -e`, so the exit code is captured inline rather
# than by toggling it: enabling it here would abort every later case.
STALE_ARGS_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  FALLOW_COMMAND=audit \
  FALLOW_ARGS=--fail-on-stale-baseline 2>&1) || STALE_ARGS_EXIT=$?
if [ "$STALE_ARGS_EXIT" -eq 2 ]; then
  pass "audit baselines: --fail-on-stale-baseline smuggled through FALLOW_ARGS is rejected"
else
  fail "audit baselines: --fail-on-stale-baseline smuggled through FALLOW_ARGS is rejected" "exit $STALE_ARGS_EXIT"
fi
assert_contains "$OUT" "cannot apply to command: audit" \
  "audit baselines: the rejection says why"

# The bare run reads FALLOW_BASELINE as the dead-code baseline only, so it
# forwards FALLOW_HEALTH_BASELINE and FALLOW_DUPES_BASELINE through their own
# flags, and the gate judges each one.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
BARE_SECTION_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_BARE_SECTIONS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_COMMAND= \
  FALLOW_HEALTH_BASELINE=he.json \
  FALLOW_DUPES_BASELINE=du.json \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || BARE_SECTION_EXIT=$?
assert_contains "$(sed -n '1p' "$STALE_LOG")" "--health-baseline he.json" \
  "bare baselines: the bare run forwards FALLOW_HEALTH_BASELINE"
assert_contains "$(sed -n '1p' "$STALE_LOG")" "--dupes-baseline du.json" \
  "bare baselines: the bare run forwards FALLOW_DUPES_BASELINE"
assert_contains "$OUT" "WARNING: the health baseline at he.json is partially stale: 4 of 6 entries" \
  "bare baselines: a stale health baseline warns"
assert_contains "$OUT" "ERROR: Fallow baseline gate failed: 4 of 6 entries in the health baseline at he.json matched nothing this run" \
  "bare baselines: the gate fails on a stale health baseline"
if [ "$BARE_SECTION_EXIT" -eq 1 ]; then
  pass "bare baselines: a tripped section gate exits 1"
else
  fail "bare baselines: a tripped section gate exits 1" "exit $BARE_SECTION_EXIT"
fi

assert_not_contains "$OUT" "has no baseline to judge" \
  "bare baselines: section variables alone are a baseline the gate can judge"

# A baseline that only FALLOW_ARGS passes still counts.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
BARE_SECTION_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_BARE_SECTIONS=1 \
  FALLOW_COMMAND= \
  FALLOW_ARGS="--health-baseline codex-app/health-baseline.json" \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || BARE_SECTION_EXIT=$?
assert_not_contains "$OUT" "has no baseline to judge" \
  "bare baselines: --health-baseline in FALLOW_ARGS is a baseline the gate can judge"
assert_contains "$OUT" "WARNING: the health baseline passed through FALLOW_ARGS is partially stale: 4 of 6 entries" \
  "bare baselines: a health baseline from FALLOW_ARGS gets the staleness warning"
if [ "$BARE_SECTION_EXIT" -eq 1 ]; then
  pass "bare baselines: a health baseline from FALLOW_ARGS fails the pipeline when stale"
else
  fail "bare baselines: a health baseline from FALLOW_ARGS fails the pipeline when stale" "exit $BARE_SECTION_EXIT"
fi

# Tighten-only health baseline in standalone and bare modes warns about tightening
# and names prune instead of reporting "0 of N matched nothing".
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
TIGHTEN_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_TIGHTENABLE_ONLY=1 \
  FALLOW_COMMAND=health \
  FALLOW_BASELINE=health-baseline.json \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || TIGHTEN_EXIT=$?
assert_contains "$OUT" "WARNING: 1 of 6 baseline entries can be tightened to a lower severity" \
  "stale gate: tighten-only health baseline warns about tightening"
assert_contains "$OUT" "fallow baselines prune" \
  "stale gate: tighten-only health warning names prune"
assert_not_contains "$OUT" "matched nothing" \
  "stale gate: tighten-only health baseline never claims matched nothing"
assert_contains "$OUT" "ERROR: Fallow baseline gate failed: 1 of 6 entries in health-baseline.json can be tightened to a lower severity" \
  "stale gate: tighten-only health gate failure explains tightening"
if [ "$TIGHTEN_EXIT" -eq 1 ]; then
  pass "stale gate: tighten-only health gate exits 1"
else
  fail "stale gate: tighten-only health gate exits 1" "exit $TIGHTEN_EXIT"
fi

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
BARE_TIGHTEN_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_BARE_SECTIONS=4 \
  FALLOW_COMMAND= \
  FALLOW_HEALTH_BASELINE=he.json \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || BARE_TIGHTEN_EXIT=$?
assert_contains "$OUT" "WARNING: 1 of 6 entries in the health baseline at he.json can be tightened to a lower severity" \
  "bare baselines: tighten-only health baseline warns about tightening"
assert_contains "$OUT" "fallow baselines prune" \
  "bare baselines: tighten-only health warning names prune"
assert_not_contains "$OUT" "matched nothing" \
  "bare baselines: tighten-only health baseline never claims matched nothing"
assert_contains "$OUT" "ERROR: Fallow baseline gate failed: 1 of 6 entries in the health baseline at he.json can be tightened to a lower severity" \
  "bare baselines: tighten-only health gate failure explains tightening"
if [ "$BARE_TIGHTEN_EXIT" -eq 1 ]; then
  pass "bare baselines: tighten-only health gate exits 1"
else
  fail "bare baselines: tighten-only health gate exits 1" "exit $BARE_TIGHTEN_EXIT"
fi

# Other commands keep ignoring the two variables.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_COMMAND=health \
  FALLOW_BASELINE=baseline.json \
  FALLOW_HEALTH_BASELINE=he.json)
assert_not_contains "$(cat "$STALE_LOG")" "--health-baseline" \
  "bare baselines: FALLOW_COMMAND health does not forward FALLOW_HEALTH_BASELINE"

# On another command a section variable alone is still no baseline to judge.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
BARE_SECTION_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  FALLOW_COMMAND=health \
  FALLOW_HEALTH_BASELINE=he.json \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || BARE_SECTION_EXIT=$?
if [ "$BARE_SECTION_EXIT" -eq 2 ]; then
  pass "bare baselines: FALLOW_COMMAND health with only FALLOW_HEALTH_BASELINE still rejects the gate"
else
  fail "bare baselines: FALLOW_COMMAND health with only FALLOW_HEALTH_BASELINE still rejects the gate" "exit $BARE_SECTION_EXIT"
fi
assert_contains "$OUT" "Set FALLOW_BASELINE or the baselines section of the config, or turn the gate off." \
  "bare baselines: the rejection on other commands names the variable and the config"

# A merge-request pipeline is scoped, so a section baseline alone earns the
# unscoped re-read.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_BARE_SECTIONS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_COMMAND= \
  FALLOW_HEALTH_BASELINE=he.json \
  FALLOW_CHANGED_SINCE=abc123 \
  FALLOW_FAIL_ON_STALE_BASELINE=true)
STALE_RUNS=$(grep -c '^fallow ' "$STALE_LOG" || true)
if [ "$STALE_RUNS" = "2" ]; then
  pass "bare baselines: a scoped pipeline re-reads a health baseline unscoped"
else
  fail "bare baselines: a scoped pipeline re-reads a health baseline unscoped" "ran $STALE_RUNS times"
fi
assert_not_contains "$(sed -n '2p' "$STALE_LOG")" "--changed-since" \
  "bare baselines: the re-read drops --changed-since"
assert_contains "$(sed -n '2p' "$STALE_LOG")" "--health-baseline he.json" \
  "bare baselines: the re-read still loads the health baseline"
assert_contains "$OUT" "ERROR: Fallow baseline gate failed: 4 of 6 entries in the health baseline at he.json" \
  "bare baselines: the re-read verdict fails the merge-request pipeline"

# A baseline another command saved names the variable that reads it.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_BARE_SECTIONS=2 \
  FALLOW_COMMAND= \
  FALLOW_DUPES_BASELINE=du.json)
assert_contains "$OUT" 'WARNING: `fallow health` saved the dupes baseline at du.json, so this run reads nothing from it and it suppresses nothing. Pass that file with FALLOW_HEALTH_BASELINE instead.' \
  "bare baselines: a health baseline in FALLOW_DUPES_BASELINE points at FALLOW_HEALTH_BASELINE"

# On the bare run FALLOW_SAVE_BASELINE writes the dead-code baseline, so
# naming the health baseline file there replaces it.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_BARE_SECTIONS=1 \
  FALLOW_COMMAND= \
  FALLOW_HEALTH_BASELINE=he.json \
  FALLOW_SAVE_BASELINE=he.json)
assert_contains "$OUT" "WARNING: FALLOW_SAVE_BASELINE and FALLOW_HEALTH_BASELINE name the same file (he.json)" \
  "bare baselines: FALLOW_SAVE_BASELINE over the health baseline warns"

# Diff scoping reaches the CLI through FALLOW_DIFF_FILE, not argv.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json \
  FALLOW_DIFF_FILE=/tmp/does-not-matter.diff \
  FALLOW_FAIL_ON_STALE_BASELINE=true)
STALE_DIFF_LINES=$(grep -c '^diff_file=set' "$STALE_LOG" || true)
if [ "$STALE_DIFF_LINES" = "1" ]; then
  pass "stale gate: the unscoped re-read runs with FALLOW_DIFF_FILE cleared"
else
  fail "stale gate: the unscoped re-read runs with FALLOW_DIFF_FILE cleared" \
    "saw $STALE_DIFF_LINES invocations with the variable set"
fi
assert_contains "$OUT" "ERROR: Fallow baseline gate failed" \
  "stale gate: clearing the diff file lets the re-read judge the baseline"

# `--save-snapshot` takes an optional value: the strip must not swallow the flag
# that follows the bare form.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json \
  FALLOW_COMMAND=health \
  FALLOW_CHANGED_SINCE=abc123 \
  FALLOW_SAVE_SNAPSHOT=true \
  FALLOW_TREND=true \
  FALLOW_FAIL_ON_STALE_BASELINE=true)
GATE_ARGV=$(grep '^fallow ' "$STALE_LOG" | sed -n '2p')
assert_not_contains "$GATE_ARGV" "--save-snapshot" \
  "stale gate: the re-read never writes a snapshot"
assert_contains "$GATE_ARGV" "--trend" \
  "stale gate: a bare --save-snapshot does not swallow the next flag"

# A baseline re-saved to the path it is read from can never be stale.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_BASELINE=baseline.json \
  FALLOW_SAVE_BASELINE=baseline.json)
assert_contains "$OUT" "name the same file" \
  "stale gate: a self-healing baseline is called out"

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_BASELINE=baseline.json \
  FALLOW_CHANGED_SINCE=abc123 \
  FALLOW_PRODUCTION=true \
  FALLOW_FAIL_ON_STALE_BASELINE=true)
cmd_status=$?
STALE_RUNS=$(grep -c '^fallow ' "$STALE_LOG" || true)
if [ "$STALE_RUNS" = "1" ]; then
  pass "stale gate: production mode skips the re-run instead of paying for it"
else
  fail "stale gate: production mode skips the re-run instead of paying for it" "ran $STALE_RUNS times"
fi
assert_contains "$OUT" "WARNING: baseline staleness could not be judged" \
  "stale gate: a stand-down is stated, never silent"
assert_contains "$OUT" "FALLOW_FAIL_ON_STALE_BASELINE stood down." \
  "stale gate: the stand-down names the gate when the gate was asked for"
if [ "$cmd_status" -eq 0 ]; then
  pass "stale gate: a stand-down does not fail the pipeline"
else
  fail "stale gate: a stand-down does not fail the pipeline" "exit $cmd_status"
fi

# The same stand-down with no gate asked for is a note, not a warning.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_BASELINE=baseline.json \
  FALLOW_CHANGED_SINCE=abc123 \
  FALLOW_PRODUCTION=true)
assert_contains "$OUT" "NOTE: baseline staleness could not be judged" \
  "stale gate: a stand-down with no gate asked for is a note"
assert_not_contains "$OUT" "WARNING: baseline staleness could not be judged" \
  "stale gate: a pipeline that asked for nothing is not warned at"

# A re-read that produces nothing readable warns and leaves the pipeline green.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_GATE_RUN_BROKEN=1 \
  FALLOW_BASELINE=baseline.json \
  FALLOW_CHANGED_SINCE=abc123 \
  FALLOW_FAIL_ON_STALE_BASELINE=true)
cmd_status=$?
assert_contains "$OUT" "produced no readable result" \
  "stale gate: a broken re-read warns"
if [ "$cmd_status" -eq 0 ]; then
  pass "stale gate: a broken re-read fails open"
else
  fail "stale gate: a broken re-read fails open" "exit $cmd_status"
fi

# A binary older than the envelope field must warn, not fail.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  FALLOW_BASELINE=baseline.json \
  FALLOW_FAIL_ON_STALE_BASELINE=true)
cmd_status=$?
assert_contains "$OUT" "A fallow that predates this feature cannot report it" \
  "stale gate: an old binary warns instead of failing silently"
if [ "$cmd_status" -eq 0 ]; then
  pass "stale gate: an old binary fails open"
else
  fail "stale gate: an old binary fails open" "exit $cmd_status"
fi

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  FALLOW_FAIL_ON_STALE_BASELINE=true)
cmd_status=$?
assert_contains "$OUT" "has no baseline to judge" \
  "stale gate: the gate without a baseline is rejected"
if [ "$cmd_status" -eq 2 ]; then
  pass "stale gate: an invalid combination exits 2"
else
  fail "stale gate: an invalid combination exits 2" "exit $cmd_status"
fi

# The baselines config section names a baseline that every command reads
# without a flag (issue #5726). The checks before the run read it through
# fallow config, and the checks after the run read the envelope.
for config_case in 'check:deadCode' 'dead-code:deadCode' 'health:health' 'dupes:dupes'; do
  config_command=${config_case%%:*}
  config_key=${config_case##*:}
  rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
  CONFIG_EXIT=0
  OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
    MOCK_BASELINE_STALENESS=1 \
    FALLOW_COMMAND="$config_command" \
    FALLOW_ROOT=. \
    MOCK_CONFIG_JSON="{\"baselines\":{\"${config_key}\":\"fallow-baselines/${config_command}.json\"}}" \
    FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || CONFIG_EXIT=$?
  assert_not_contains "$OUT" "has no baseline to judge" \
    "config baselines: ${config_command} counts the config baseline before the run"
  assert_contains "$OUT" "ERROR: Fallow baseline gate failed: 5 of 8 entries in fallow-baselines/${config_command}.json matched nothing this run" \
    "config baselines: ${config_command} judges the config baseline and names its path"
  if [ "$CONFIG_EXIT" -eq 1 ]; then
    pass "config baselines: ${config_command} fails the pipeline on a stale config baseline"
  else
    fail "config baselines: ${config_command} fails the pipeline on a stale config baseline" "exit $CONFIG_EXIT"
  fi
done

# A key of another analysis, an audit key, --no-baseline and a save run give
# the gate nothing to judge.
for config_case in \
  'health key:{"baselines":{"health":"h.json"}}:' \
  'audit key:{"audit":{"deadCodeBaseline":"d.json"}}:' \
  'no-baseline flag:{"baselines":{"deadCode":"d.json"}}:--no-baseline'
do
  config_label=${config_case%%:*}
  config_rest=${config_case#*:}
  config_json=${config_rest%:*}
  config_args=${config_rest##*:}
  rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
  OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
    MOCK_BASELINE_STALENESS=1 \
    FALLOW_COMMAND=check \
    FALLOW_ARGS="$config_args" \
    MOCK_CONFIG_JSON="$config_json" \
    FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1)
  assert_contains "$OUT" "has no baseline to judge" \
    "config baselines: the ${config_label} gives check no baseline"
done
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_COMMAND=check \
  FALLOW_SAVE_BASELINE=new.json \
  MOCK_CONFIG_JSON='{"baselines":{"deadCode":"d.json"}}' \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1)
assert_contains "$OUT" "has no baseline to judge" \
  "config baselines: a save run reads no config baseline"

# A variable wins over the config, and the config is then not read.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
CONFIG_LOG="$STALE_WORK/config.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_BASELINE=baseline.json \
  MOCK_CONFIG_LOG="$CONFIG_LOG" \
  MOCK_CONFIG_JSON='{"baselines":{"deadCode":"d.json"}}' \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1)
assert_contains "$OUT" "entries in baseline.json matched nothing" \
  "config baselines: FALLOW_BASELINE wins over the config"
if [ ! -s "$CONFIG_LOG" ]; then
  pass "config baselines: a pipeline with FALLOW_BASELINE does not read the config"
else
  fail "config baselines: a pipeline with FALLOW_BASELINE does not read the config" "$(cat "$CONFIG_LOG")"
fi

# An MR pipeline is scoped, so a config baseline earns the unscoped re-read.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
STALE_LOG="$STALE_WORK/fallow.log"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_TEST_LOG="$STALE_LOG" \
  FALLOW_CHANGED_SINCE=abc123 \
  FALLOW_ROOT=. \
  MOCK_CONFIG_JSON='{"baselines":{"deadCode":"fallow-baselines/dead-code.json"}}' \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1)
assert_contains "$OUT" "Re-reading the baseline over the whole project" \
  "config baselines: a scoped pipeline re-reads the config baseline unscoped"
assert_contains "$OUT" "ERROR: Fallow baseline gate failed: 5 of 8 entries in fallow-baselines/dead-code.json" \
  "config baselines: the re-read judges the config baseline"

# The bare run reads the health and dupes keys as section baselines.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
CONFIG_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_BARE_SECTIONS=1 \
  FALLOW_COMMAND= \
  FALLOW_ROOT=. \
  MOCK_CONFIG_JSON='{"baselines":{"health":"fallow-baselines/health.json"}}' \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || CONFIG_EXIT=$?
assert_not_contains "$OUT" "has no baseline to judge" \
  "config baselines: the bare run counts the health key"
assert_contains "$OUT" "ERROR: Fallow baseline gate failed: 4 of 6 entries in the health baseline at fallow-baselines/health.json matched nothing this run" \
  "config baselines: the bare run judges the health key"
if [ "$CONFIG_EXIT" -eq 1 ]; then
  pass "config baselines: a stale health key fails the bare run"
else
  fail "config baselines: a stale health key fails the bare run" "exit $CONFIG_EXIT"
fi

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_BARE_SECTIONS=1 \
  FALLOW_COMMAND= \
  FALLOW_CHANGED_SINCE=abc123 \
  MOCK_CONFIG_JSON='{"baselines":{"health":"fallow-baselines/health.json"}}' 2>&1)
assert_contains "$OUT" "Re-reading the baseline over the whole project" \
  "config baselines: a scoped bare run re-reads the health key unscoped"

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
CONFIG_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_BARE_SECTIONS=2 \
  FALLOW_COMMAND= \
  MOCK_CONFIG_JSON='{"baselines":{"dupes":"fallow-baselines/dupes.json"}}' \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || CONFIG_EXIT=$?
assert_not_contains "$OUT" "has no baseline to judge" \
  "config baselines: the bare run counts the dupes key"
if [ "$CONFIG_EXIT" -eq 1 ]; then
  pass "config baselines: a dupes key can fail the bare run"
else
  fail "config baselines: a dupes key can fail the bare run" "exit $CONFIG_EXIT"
fi

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_COMMAND= \
  FALLOW_ROOT=. \
  MOCK_CONFIG_JSON='{"baselines":{"deadCode":"fallow-baselines/dead-code.json"}}' \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1)
assert_contains "$OUT" "ERROR: Fallow baseline gate failed: 5 of 8 entries in fallow-baselines/dead-code.json" \
  "config baselines: the bare run judges the deadCode key"

rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_COMMAND= \
  FALLOW_SKIP=health \
  MOCK_CONFIG_JSON='{"baselines":{"health":"fallow-baselines/health.json"}}' \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1)
assert_contains "$OUT" "has no baseline to judge" \
  "config baselines: a skipped analysis has no config baseline"

# A skip or only flag in FALLOW_ARGS skips the analysis too, and so its
# config baseline.
for skip_args in "--skip health" "--only=dead-code"; do
  rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
  OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
    MOCK_BASELINE_STALENESS=1 \
    FALLOW_COMMAND= \
    FALLOW_ARGS="$skip_args" \
    MOCK_CONFIG_JSON='{"baselines":{"health":"fallow-baselines/health.json"}}' \
    FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1)
  assert_contains "$OUT" "has no baseline to judge" \
    "config baselines: ${skip_args} in FALLOW_ARGS gives a skipped analysis no config baseline"
done

# The analysis splits FALLOW_ARGS on tabs too, so a flag after a tab counts.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  FALLOW_ARGS="$(printf -- '--quiet\t--no-baseline')" \
  MOCK_CONFIG_JSON='{"baselines":{"deadCode":"d.json"}}' \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1)
assert_contains "$OUT" "has no baseline to judge" \
  "config baselines: --no-baseline after a tab turns the config baseline off"

# A control character in a config path fails the pipeline before the run.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
CONFIG_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_CONFIG_JSON='{"baselines":{"deadCode":"b.json\nERROR: injected"}}' 2>&1) || CONFIG_EXIT=$?
assert_contains "$OUT" "ERROR: baselines.deadCode in the config must not contain ASCII control characters" \
  "config baselines: a control character in a config path is rejected"
assert_not_contains "$OUT" "ERROR: injected" \
  "config baselines: a config path cannot forge a log line"
if [ "$CONFIG_EXIT" -eq 2 ]; then
  pass "config baselines: a control character in a config path exits 2"
else
  fail "config baselines: a control character in a config path exits 2" "exit $CONFIG_EXIT"
fi

# An older binary rejects the baselines key. The pipeline fails with its
# error before the run, not with a silent pass.
rm -rf "$STALE_WORK"; mkdir -p "$STALE_WORK"
CONFIG_EXIT=0
OUT=$(run_generated_gitlab_fixture "$STALE_WORK" \
  MOCK_BASELINE_STALENESS=1 \
  MOCK_CONFIG_FAIL=1 \
  FALLOW_FAIL_ON_STALE_BASELINE=true 2>&1) || CONFIG_EXIT=$?
assert_contains "$OUT" "ERROR: FALLOW_FAIL_ON_STALE_BASELINE cannot tell whether the config names a baseline, because fallow config failed: unknown field \`baselines\`" \
  "config baselines: a config that fallow config rejects names the cause"
if [ "$CONFIG_EXIT" -eq 2 ]; then
  pass "config baselines: a rejected config exits 2"
else
  fail "config baselines: a rejected config exits 2" "exit $CONFIG_EXIT"
fi

INCOMPLETE_WORK="$RUNNER_TMP/type-aware-incomplete"
mkdir -p "$INCOMPLETE_WORK"
OUT=$(run_generated_gitlab_fixture "$INCOMPLETE_WORK" \
  MOCK_TYPE_AWARE_INCOMPLETE=1 \
  FALLOW_COMMENT=true \
  FALLOW_REVIEW=true \
  CI_MERGE_REQUEST_IID=123)
cmd_status=$?
if [ "$cmd_status" -eq 1 ]; then
  pass "run writer: required incomplete type-aware analysis still fails closed"
else
  fail "run writer: required incomplete type-aware analysis still fails closed" "expected exit 1, got $cmd_status"
fi
assert_contains "$OUT" "comment" "run writer: required incomplete analysis renders MR comment before failing"
assert_contains "$OUT" "review" "run writer: required incomplete analysis renders MR review before failing"
assert_contains "$OUT" "Type-aware completeness gate failed" "run writer: deferred completeness failure remains explicit"

HEALTH_INCOMPLETE_WORK="$RUNNER_TMP/type-aware-health-incomplete"
mkdir -p "$HEALTH_INCOMPLETE_WORK"
OUT=$(run_generated_gitlab_fixture "$HEALTH_INCOMPLETE_WORK" \
  MOCK_TYPE_AWARE_HEALTH_INCOMPLETE=1)
assert_contains "$OUT" "Type-aware completeness gate failed" "run writer: an incomplete health-only combined run fails the completeness gate"

CODEQUALITY_WORK="$RUNNER_TMP/codequality-prefix"
CODEQUALITY_LOG="$CODEQUALITY_WORK/fallow.log"
mkdir -p "$CODEQUALITY_WORK"
OUT=$(run_generated_gitlab_fixture "$CODEQUALITY_WORK" \
  FALLOW_CODEQUALITY=true \
  FALLOW_ARGS="--report-path-prefix custom/base" \
  FALLOW_TEST_LOG="$CODEQUALITY_LOG")
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "run writer: Code Quality prefix fixture succeeds"
else
  fail "run writer: Code Quality prefix fixture succeeds" "$OUT"
fi
assert_contains "$(cat "$CODEQUALITY_LOG")" \
  "report --from fallow-results.json --root $RUNNER_TMP/root --format codeclimate --quiet --report-path-prefix custom/base" \
  "run writer: Code Quality rendering preserves explicit path prefix"

# A fallow before 3.4.2 has no `report` subcommand (issue #4481). The Code
# Quality step then asks the analysis run for `--format codeclimate`.
rm -rf "$CODEQUALITY_WORK"; mkdir -p "$CODEQUALITY_WORK"
printf 'package.json\n' > /tmp/fallow-version-source
OUT=$(run_generated_gitlab_fixture "$CODEQUALITY_WORK" \
  MOCK_NO_REPORT=1 \
  MOCK_FALLOW_VERSION=2.91.0 \
  FALLOW_CODEQUALITY=true \
  FALLOW_TEST_LOG="$CODEQUALITY_LOG")
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "run writer: Code Quality on a fallow without report does not fail the job"
else
  fail "run writer: Code Quality on a fallow without report does not fail the job" "exit $cmd_status: $OUT"
fi
assert_json_length "$(cat "$CODEQUALITY_WORK/gl-code-quality-report.json" 2> /dev/null)" 1 \
  "run writer: Code Quality on a fallow without report keeps the findings"
assert_contains "$(grep '^fallow check' "$CODEQUALITY_LOG")" "--format codeclimate" \
  "run writer: Code Quality on a fallow without report runs the analysis as codeclimate"
assert_contains "$OUT" "fallow 2.91.0 from package.json" \
  "run writer: Code Quality fallback names the version and its source"
assert_not_contains "$OUT" "unrecognized subcommand" \
  "run writer: Code Quality fallback hides the raw clap error"

# The second analysis run must not write a baseline or a snapshot again,
# but it keeps the scope of the first run.
rm -rf "$CODEQUALITY_WORK"; mkdir -p "$CODEQUALITY_WORK"
run_generated_gitlab_fixture "$CODEQUALITY_WORK" \
  MOCK_NO_REPORT=1 \
  MOCK_FALLOW_VERSION=2.91.0 \
  FALLOW_CODEQUALITY=true \
  FALLOW_COMMAND= \
  FALLOW_CHANGED_SINCE=main \
  FALLOW_SAVE_SNAPSHOT=true \
  FALLOW_SAVE_BASELINE=saved-baseline.json \
  FALLOW_TEST_LOG="$CODEQUALITY_LOG" > /dev/null
CODEQUALITY_RUN=$(grep -e '--format codeclimate' "$CODEQUALITY_LOG" | grep -v '^fallow report' || true)
assert_contains "$(grep -c -e '--save-snapshot' "$CODEQUALITY_LOG")" "1" \
  "run writer: Code Quality fallback saves the snapshot once"
assert_not_contains "$CODEQUALITY_RUN" "--save-snapshot" \
  "run writer: Code Quality fallback run saves no snapshot"
assert_not_contains "$CODEQUALITY_RUN" "--save-baseline" \
  "run writer: Code Quality fallback run saves no baseline"
assert_contains "$CODEQUALITY_RUN" "--changed-since main" \
  "run writer: Code Quality fallback run keeps the changed-files scope"

# A fallow that cannot produce Code Quality at all skips only that step.
rm -rf "$CODEQUALITY_WORK"; mkdir -p "$CODEQUALITY_WORK"
OUT=$(run_generated_gitlab_fixture "$CODEQUALITY_WORK" \
  MOCK_NO_REPORT=1 \
  MOCK_NO_CODECLIMATE=1 \
  MOCK_FALLOW_VERSION=2.0.0 \
  FALLOW_CODEQUALITY=true)
cmd_status=$?
if [ "$cmd_status" -eq 0 ]; then
  pass "run writer: Code Quality skip does not fail the job"
else
  fail "run writer: Code Quality skip does not fail the job" "exit $cmd_status: $OUT"
fi
assert_json_length "$(cat "$CODEQUALITY_WORK/gl-code-quality-report.json" 2> /dev/null)" 0 \
  "run writer: Code Quality skip writes an empty report"
assert_contains "$OUT" "WARNING: Skipped the Code Quality report: fallow 2.0.0 from package.json" \
  "run writer: Code Quality skip names the version and its source"
assert_contains "$OUT" "3.4.2" "run writer: Code Quality skip names the minimum version"
assert_contains "$OUT" "FALLOW_VERSION" "run writer: Code Quality skip names the fix"
rm -f /tmp/fallow-version-source

# =========================================================================
# Behavioral parity between action/scripts/install.sh and ci/gitlab-ci.yml
# =========================================================================
#
# Both implementations must agree on every spec input. Logic drift between
# the two copies is a covert privilege escalation vector specific to one CI
# provider. Catches divergence even when comments or indentation differ.

echo ""
echo "=== Install path parity (action vs gitlab) ==="

ACTION_INSTALL_SH="$DIR/../../action/scripts/install.sh"

# Drive both implementations through their dry-run path with the same matrix
# of inputs and assert each one's exit code and final install_arg agree.
parity_run_action() {
  local root="$1"
  local version="$2"
  INPUT_ROOT="$root" FALLOW_VERSION="$version" FALLOW_INSTALL_DRY_RUN=true \
    bash "$ACTION_INSTALL_SH" 2>&1
}

parity_run_gitlab() {
  local root="$1"
  local version="$2"
  FALLOW_ROOT="$root" FALLOW_VERSION="$version" FALLOW_INSTALL_DRY_RUN=true \
    /bin/sh -c "$GITLAB_INSTALL_SCRIPT" 2>&1
}

extract_install_arg() {
  printf '%s\n' "$1" | grep -Eo 'DRY RUN: npm install -g --ignore-scripts .*' | head -n 1 \
    | sed 's/^DRY RUN: npm install -g --ignore-scripts //'
}

assert_parity() {
  local name="$1" root="$2" version="$3"
  local action_out gitlab_out action_status gitlab_status
  # ci/tests/run.sh does not run under `set -e`, so we can capture the inner
  # exit code directly. Wrapping with `|| true` would mask divergence in the
  # exit-code half of the comparison.
  action_out="$(parity_run_action "$root" "$version")"
  action_status=$?
  gitlab_out="$(parity_run_gitlab "$root" "$version")"
  gitlab_status=$?

  local action_arg gitlab_arg
  action_arg="$(extract_install_arg "$action_out")"
  gitlab_arg="$(extract_install_arg "$gitlab_out")"

  if [ "$action_status" = "$gitlab_status" ] && [ "$action_arg" = "$gitlab_arg" ]; then
    pass "parity: $name"
  else
    fail "parity: $name" \
      "action exit=$action_status arg='$action_arg' / gitlab exit=$gitlab_status arg='$gitlab_arg'"
  fi
}

# Both must agree on the safe inputs.
assert_parity "reads pinned package.json" "$INSTALL_TMP/pinned" ""
assert_parity "reads semver range from package.json" "$INSTALL_TMP/range" ""
assert_parity "explicit FALLOW_VERSION=latest wins" "$INSTALL_TMP/pinned" "latest"
assert_parity "no spec selects v3" "$INSTALL_TMP/empty" ""
assert_parity "explicit semver range is honoured" "$INSTALL_TMP/empty" "^2.52.0"
assert_parity "explicit hyphen range is honoured" "$INSTALL_TMP/empty" "2.0.0 - 2.5.0"
# And on every shape the validator must reject. If the two implementations
# diverge here, one CI provider would silently accept an unsafe spec.
assert_parity "rejects file: scheme" "$INSTALL_TMP/empty" "file:../fallow"
assert_parity "rejects npm: alias" "$INSTALL_TMP/empty" "npm:lodash@1.0.0"
assert_parity "rejects git+ssh URL" "$INSTALL_TMP/empty" "git+ssh://x.example/y.git"
assert_parity "rejects workspace: protocol" "$INSTALL_TMP/empty" "workspace:*"
assert_parity "rejects dash-prefixed extra args" "$INSTALL_TMP/empty" "2.0.0 -g malicious"
assert_parity "rejects semicolon command separator" "$INSTALL_TMP/empty" "2.0.0;rm -rf /"
assert_parity "rejects dollar-paren command sub" "$INSTALL_TMP/empty" '2.0.0$(touch /tmp/x)'
assert_parity "rejects backtick command sub" "$INSTALL_TMP/empty" '2.0.0`touch /tmp/x`'
# Unsupported package.json spec (e.g. workspace:*) must produce the same
# default version in both implementations.
assert_parity "unsupported package.json spec falls back" "$INSTALL_TMP/unsafe" ""

# =========================================================================
# Wrapper trap parity (action vs gitlab)
# =========================================================================
#
# Two trap blocks landed in both action/scripts/analyze.sh and
# ci/gitlab-ci.yml at the same time and must stay in lockstep. If a future
# edit lands in one wrapper but not the other, the two CI providers diverge
# on whether they:
#   1. Reject `--baseline` / `--save-baseline` when command=audit.
#   2. Treat fallow's structured-error JSON envelope as fatal before the
#      issue counter sees null fields and emits issues=0.
# Asserting symmetric presence catches single-side edits without locking
# down indentation or provider-specific env-var prefix differences.

echo ""
echo "=== Wrapper trap parity (action vs gitlab) ==="

ACTION_ANALYZE_SH="$DIR/../../action/scripts/analyze.sh"
CI_TEMPLATE_YAML="$DIR/../gitlab-ci.yml"

# Each trap must be present in each wrapper. A missing trap in one or both
# wrappers is a failure.
assert_wrapper_parity() {
  local desc="$1" action_pattern="$2" gitlab_pattern="$3"
  shift 3
  local missing=""
  grep -qE "$action_pattern" "$@" 2>/dev/null || missing="action"
  grep -qE "$gitlab_pattern" "$CI_TEMPLATE_YAML" 2>/dev/null || missing="${missing:+$missing, }gitlab"
  if [ -z "$missing" ]; then
    pass "parity: $desc"
  else
    fail "parity: $desc" "trap missing in: $missing"
  fi
}

# Audit baseline rejection: both must check command=audit AND a non-empty
# generic baseline / save-baseline before invoking fallow.
assert_wrapper_parity "both wrappers reject generic baseline on audit" \
  'INPUT_COMMAND.*=.*"audit".*INPUT_(SAVE_)?BASELINE' \
  'FALLOW_COMMAND.*=.*"audit".*FALLOW_(SAVE_)?BASELINE' \
  "$ACTION_ANALYZE_SH"

# fix loads and saves no baseline: both must reject the generic inputs.
assert_wrapper_parity "both wrappers reject generic baseline on fix" \
  'INPUT_COMMAND.*=.*"fix".*INPUT_(SAVE_)?BASELINE' \
  'FALLOW_COMMAND.*=.*"fix".*FALLOW_(SAVE_)?BASELINE' \
  "$ACTION_ANALYZE_SH"

# Both must point users at the audit-specific baseline inputs by name.
assert_contains "$(cat "$ACTION_ANALYZE_SH")" "dead-code-baseline" \
  "parity: action error message names dead-code-baseline"
assert_contains "$(cat "$CI_TEMPLATE_YAML")" "FALLOW_AUDIT_DEAD_CODE_BASELINE" \
  "parity: gitlab error message names FALLOW_AUDIT_DEAD_CODE_BASELINE"

# Structured-error trap: both must inspect `.error == true` in the main
# results file BEFORE any `// 0`-defaulted issue extraction.
assert_wrapper_parity "both wrappers trap structured fallow errors before issue extraction" \
  "jq -e '\\.error == true' \"\\\$RESULTS_FILE\"" \
  "jq -e '\\.error == true' fallow-results\\.json" \
  "$ACTION_ANALYZE_SH"

# Verdict-driven threshold for audit: both wrappers must gate on
# `verdict == "fail"` for audit (severity-aware), not on raw issue count.
# Otherwise warn-tier findings fail CI even though the verdict says "warn"
# (the original issue #302 bug).
assert_wrapper_parity "both wrappers gate audit on verdict, not raw count" \
  'VERDICT.*=.*"fail"|VERDICT" = "fail"' \
  'VERDICT.*=.*"fail"|VERDICT" = "fail"' \
  "$ACTION_ANALYZE_SH" "$DIR/../../action.yml"

# Both wrappers must extract verdict + gate from audit JSON before issue count.
assert_wrapper_parity "both wrappers extract verdict from audit JSON" \
  'VERDICT=\$\(jq -r .*\.verdict' \
  'VERDICT=\$\(jq -r .*\.verdict' \
  "$ACTION_ANALYZE_SH"

# Security gate support must stay symmetric across the official wrappers.
assert_contains "$(cat "$ACTION_ANALYZE_SH")" 'INPUT_COMMAND" in' \
  "parity: action validates commands"
assert_contains "$(cat "$ACTION_ANALYZE_SH")" "security-gate must be 'new' or 'newly-reachable'" \
  "parity: action validates security gate values"
assert_contains "$(cat "$ACTION_ANALYZE_SH")" 'INPUT_SECURITY_GATE' \
  "parity: action wires security gate input"
assert_contains "$(cat "$CI_TEMPLATE_YAML")" 'FALLOW_COMMAND" in' \
  "parity: gitlab validates commands"
assert_contains "$(cat "$CI_TEMPLATE_YAML")" "FALLOW_SECURITY_GATE must be 'new' or 'newly-reachable'" \
  "parity: gitlab validates security gate values"
assert_contains "$(cat "$CI_TEMPLATE_YAML")" 'FALLOW_SECURITY_GATE' \
  "parity: gitlab wires security gate variable"
assert_contains "$(cat "$ACTION_ANALYZE_SH")" '.gate.new_count' \
  "parity: action counts security gate new_count"
assert_contains "$(cat "$CI_TEMPLATE_YAML")" '.gate.new_count' \
  "parity: gitlab counts security gate new_count"

# =========================================================================
# Shared summary scripts (reused from action/jq/, should still work)
# =========================================================================

echo ""
echo "=== Shared Summary scripts (from action/jq/) ==="

echo "  summary-dupes.jq:"
OUT=$(jq -r -f "$SHARED_JQ_DIR/summary-dupes.jq" "$FIXTURES/dupes.json" 2>&1)
assert_valid_markdown "$OUT" "produces output"
assert_contains "$OUT" "clone groups" "mentions clone groups"
assert_contains "$OUT" "Duplicated lines" "shows duplication stats"
assert_contains "$OUT" "content-parser.ts:27-50" "shows clone instance line range"

OUT_CLEAN=$(jq -r -f "$SHARED_JQ_DIR/summary-dupes.jq" "$FIXTURES/dupes-clean.json" 2>&1)
assert_contains "$OUT_CLEAN" "No code duplication" "clean: no duplication"

echo "  summary-fix.jq:"
# summary-fix needs fix results, test with combined (may not have fix data)
# Just verify it doesn't crash on missing data
OUT=$(echo '{"fixes":[],"dry_run":true}' | jq -r -f "$SHARED_JQ_DIR/summary-fix.jq" 2>&1)
assert_contains "$OUT" "No fixable issues" "empty fix: no fixable issues"

# =========================================================================
# GitLab CI YAML structure tests
# =========================================================================

echo ""
echo "=== GitLab CI YAML structure ==="

CI_YAML="$DIR/../gitlab-ci.yml"

echo "  gitlab-ci.yml:"
assert_contains "$(cat "$CI_YAML")" 'FALLOW_TYPE_AWARE: ""' "GitLab defaults defer type-aware enablement to repository config"
assert_contains "$(cat "$CI_YAML")" 'FALLOW_TYPE_AWARE_REQUIRE: ""' "GitLab defaults defer completeness policy to repository config"
assert_contains "$(cat "$CI_YAML")" 'unset FALLOW_TYPE_AWARE_PROJECTS FALLOW_TYPE_AWARE_REQUIRE' "GitLab removes empty env overrides before analysis"
assert_contains "$(cat "$CI_YAML")" 'Type-aware completeness gate failed' "GitLab preserves semantic completeness failures from valid JSON"
assert_contains "$(cat "$CI_YAML")" 'FALLOW_RENDER_PATH_PREFIX_SET' "GitLab separates renderer path prefixes from JSON analysis"
assert_contains "$(cat "$CI_YAML")" 'FILTERED_EXTRA_ARGS' "GitLab preserves non-presentation extra arguments"
assert_contains "$(cat "$CI_YAML")" "FALLOW_REVIEW" "has FALLOW_REVIEW variable"
assert_contains "$(cat "$CI_YAML")" "FALLOW_REVIEW_GUIDANCE" "has FALLOW_REVIEW_GUIDANCE variable"
assert_contains "$(cat "$CI_YAML")" "FALLOW_REVIEW_ID" "has FALLOW_REVIEW_ID variable"
assert_contains "$(cat "$CI_YAML")" "FALLOW_MAX_COMMENTS" "has FALLOW_MAX_COMMENTS variable"
assert_contains "$(cat "$CI_YAML")" "FALLOW_COMMENT" "has FALLOW_COMMENT variable"
assert_contains "$(cat "$CI_YAML")" "FALLOW_SUMMARY_SCOPE" "has FALLOW_SUMMARY_SCOPE variable"
assert_contains "$(cat "$CI_YAML")" "FALLOW_CODEQUALITY" "has FALLOW_CODEQUALITY variable"
assert_contains "$(cat "$CI_YAML")" "FALLOW_SECURITY_GATE" "has FALLOW_SECURITY_GATE variable"
assert_contains "$(cat "$CI_YAML")" '((.dupes.clone_groups // []) | length)' "combined issues use actionable dupes groups"
assert_contains "$(cat "$CI_YAML")" "project_fallow_spec" "reads package.json fallow pin"
assert_contains "$(cat "$CI_YAML")" "is_safe_version_spec" "validates fallow install spec"
assert_contains "$(cat "$CI_YAML")" "FALLOW_INSTALL_DRY_RUN" "supports install dry-run testing"
assert_contains "$(cat "$CI_YAML")" "FALLOW_SKIP_INSTALL" "supports skip-install for pre-installed fallow"
assert_contains "$(cat "$CI_YAML")" "GIT_STRATEGY" "overrides shared template git strategy"
assert_contains "$(cat "$CI_YAML")" "GIT_DEPTH" "fetches full history for changed-since"
assert_contains "$(cat "$CI_YAML")" "CI_MERGE_REQUEST_DIFF_BASE_SHA" "auto changed-since uses diff base SHA"
assert_contains "$(cat "$CI_YAML")" "comment.sh" "references comment.sh"
assert_contains "$(cat "$CI_YAML")" "review.sh" "references review.sh"
assert_contains "$(cat "$CI_YAML")" "gitlab_common.sh" "references shared GitLab helper script"
assert_contains "$(cat "$CI_YAML")" "gl-code-quality-report" "generates Code Quality report"
assert_contains "$(cat "$CI_YAML")" 'type == "array"' "preserves valid Code Quality reports from nonzero audit exits"
assert_contains "$(cat "$CI_YAML")" "fallow-mr-comment-envelope.json" "keeps typed MR comment envelope artifact"
assert_contains "$(cat "$CI_YAML")" "fallow-mr-decision.json" "keeps typed MR decision artifact"
assert_contains "$(cat "$CI_YAML")" "fallow-review-post.json" "keeps typed MR review post artifact"
assert_contains "$(cat "$CI_YAML")" '.error == true' "fails on structured fallow error JSON"
assert_contains "$(cat "$CI_YAML")" "does not support FALLOW_BASELINE/FALLOW_SAVE_BASELINE" "audit rejects generic baseline variables"
assert_contains "$(cat "$CI_YAML")" "suggestion" "mentions suggestion blocks in docs"

# =========================================================================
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
assert_contains "$(cat "$DIR/../../crates/cli/src/ci_review_post.rs")" "fingerprint" "Rust review post deduplicates by typed fingerprint"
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
        printf '{"schema":"fallow-pr-decision/v1","title":"Fallow","conclusion":"success","gates":[{"id":"check","label":"Dead code","status":"success","observed":"0 findings","threshold":null,"scope":"new code"},{"id":"stale-baseline","label":"Stale baseline","status":"failure","observed":"fail","threshold":null,"scope":"this run"}],"annotations":[],"details":{"summary_markdown":"Clean","full_report_path":null,"details_url":null}}\n' > "$FALLOW_PR_DECISION_FILE"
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
{"body":"### Fallow smoke\n\n<!-- fallow-review -->","summary":{"body":"### Fallow smoke\n\n<!-- fallow-review -->","fingerprint":"aaaaaaaaaaaaaaaa"},"comments":[{"body":"**error** `fallow/unused-export`: smoke\n\n<!-- fallow-fingerprint:v3: 0123456789abcdef -->","position":{"base_sha":"base","start_sha":"start","head_sha":"head","position_type":"text","old_path":"src/a.ts","new_path":"src/a.ts","new_line":9},"fingerprint":"0123456789abcdef","legacy_fingerprint":"fedcba9876543210"}],"marker_regex":"^<!-- fallow-fingerprint:v[23]: ((?:[a-z]+:)?[0-9a-f]{16}) -->\\s*$","marker_regex_flags":"m","meta":{"schema":"fallow-review-envelope/v3","provider":"gitlab"}}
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
printf '%s\0' check --format json --root . > "$CI_TYPED_WORK/fallow-analysis-args.bin"
(
  cd "$CI_TYPED_WORK"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    FALLOW_COMMAND="check" \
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
    FALLOW_COMMAND="check" \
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
    FALLOW_COMMAND="check" \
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
    FALLOW_COMMAND="check" \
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
    FALLOW_COMMAND="check" \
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
    FALLOW_COMMAND="check" \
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
    FALLOW_COMMAND="check" \
    bash "$SCRIPTS_DIR/comment.sh" > "$CI_TYPED_WORK/comment-render-failure.out"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    MOCK_RENDER_FAILURE="1" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    CI_COMMIT_SHA="abcdef1234567890" \
    FALLOW_COMMAND="check" \
    FALLOW_DIFF_FILE="$CI_TYPED_WORK/fallow-mr.diff" \
    bash "$SCRIPTS_DIR/review.sh" > "$CI_TYPED_WORK/review-render-failure.out"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    MOCK_SAVED_RENDER_UNSUPPORTED="1" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    FALLOW_COMMAND="check" \
    FALLOW_RENDER_PATH_PREFIX_SET="1" \
    FALLOW_RENDER_PATH_PREFIX="legacy/base" \
    bash "$SCRIPTS_DIR/comment.sh" > "$CI_TYPED_WORK/comment-legacy-fallback.out"
  PATH="$CI_TYPED_BIN:$PATH" \
    MOCK_LOG="$CI_TYPED_LOG" \
    MOCK_SAVED_RENDER_UNSUPPORTED="1" \
    GITLAB_TOKEN="test" \
    CI_API_V4_URL="https://gitlab.example/api/v4" \
    CI_PROJECT_ID="18" \
    CI_MERGE_REQUEST_IID="123" \
    CI_COMMIT_SHA="abcdef1234567890" \
    FALLOW_COMMAND="check" \
    FALLOW_ROOT="." \
    MAX_COMMENTS="5" \
    bash "$SCRIPTS_DIR/review.sh" > "$CI_TYPED_WORK/review-legacy-fallback.out"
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
      FALLOW_COMMAND="check" \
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
assert_contains "$CI_TYPED_OUT" "fallow check --format pr-comment-gitlab --root . --report-path-prefix legacy/base" \
  "comment.sh safely falls back to direct rendering for older pinned fallow"
assert_contains "$CI_TYPED_OUT" "fallow check --format review-gitlab --root ." \
  "review.sh safely falls back to direct rendering for older pinned fallow"
assert_contains "$(cat "$CI_TYPED_WORK/comment-legacy-fallback.out")" "compatible direct rendering" \
  "comment.sh discloses older-binary fallback"
assert_contains "$(cat "$CI_TYPED_WORK/review-legacy-fallback.out")" "compatible direct rendering" \
  "review.sh discloses older-binary fallback"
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
    FALLOW_COMMAND="check" \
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
# A v3 envelope: the v3 marker and the legacy fingerprint reach the
# binary unchanged, because the binary matches older v2 threads through it.
CI_V3_POSTED="$CI_TYPED_WORK/posted-v3-envelope.json"
if [ -s "$CI_V3_POSTED" ]; then
  pass "review.sh posts a v3 review envelope"
else
  fail "review.sh posts a v3 review envelope" "$(cat "$CI_TYPED_WORK/review-v3.out")"
fi
CI_V3_LEGACY=$(jq -r '.comments[0].legacy_fingerprint' "$CI_V3_POSTED" 2>/dev/null)
if [ "$CI_V3_LEGACY" = "fedcba9876543210" ]; then
  pass "review.sh keeps legacy_fingerprint for v2 thread matching"
else
  fail "review.sh keeps legacy_fingerprint for v2 thread matching" "got $CI_V3_LEGACY"
fi
assert_contains "$(cat "$CI_V3_POSTED" 2>/dev/null)" "fallow-fingerprint:v3: 0123456789abcdef" \
  "review.sh keeps the v3 marker in the posted comment body"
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
    FALLOW_COMMAND="check" \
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
if /usr/bin/grep -q -- "--request POST" "$CI_API_FAIL_WORK/mock.log"; then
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
  FALLOW_COMMAND=check FALLOW_ROOT=. MAX_COMMENTS=5 \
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
  FALLOW_COMMAND=check FALLOW_ROOT=. MAX_COMMENTS=5 \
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
  FALLOW_COMMAND="check" \
  FALLOW_API_RETRIES=1 \
  FALLOW_API_RETRY_DELAY=0 \
  bash "$SCRIPTS_DIR/comment.sh" >/dev/null)
if /usr/bin/grep -q "fallow ci post-pr-comment --provider gitlab" "$CI_API_FAIL_WORK/mock.log"; then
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
    FALLOW_COMMAND=check FALLOW_ROOT=. MAX_COMMENTS=5 \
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
    FALLOW_COMMAND=check FALLOW_ROOT=. MAX_COMMENTS=5 \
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

# --- IssueKind summary drift guard helpers ---
#
# The GitHub Action suite runs the guard against the action/jq surfaces. The
# GitLab scripts use the typed Rust formats, so this suite checks only the
# helpers of the guard: the schema fallback rows and the key matcher.

echo ""
echo "=== IssueKind summary drift guard helpers ==="

GUARD_DIR="$DIR/../../action/tests"
# shellcheck source=action/tests/issuekind-drift-guard.sh
. "$GUARD_DIR/issuekind-drift-guard.sh"
fallback_rows="$(
  FALLOW_BIN="$INSTALL_TMP/missing-fallow-binary"
  FALLOW_DEAD_CODE_SCHEMA_ROWS_CACHE="__unset__"
  fallow_dead_code_schema_rows
)"
assert_contains "$fallback_rows" $'unused-optional-dependency\tunused_optional_dependencies\ttrue' \
  "issuekind guard: source fallback includes optional dependencies"
assert_contains "$fallback_rows" $'boundary-coverage\tboundary_coverage_violations\ttrue' \
  "issuekind guard: source fallback includes boundary coverage"
assert_contains "$fallback_rows" $'boundary-call-violation\tboundary_call_violations\ttrue' \
  "issuekind guard: source fallback includes boundary call violations"
if issuekind_key_present '# .unused_files' "unused_files"; then
  fail "issuekind guard: comments do not satisfy key coverage" "comment-only jq source matched unused_files"
else
  pass "issuekind guard: comments do not satisfy key coverage"
fi
if issuekind_key_present 'true # .unused_files' "unused_files"; then
  fail "issuekind guard: inline comments do not satisfy key coverage" "inline comment matched unused_files"
else
  pass "issuekind guard: inline comments do not satisfy key coverage"
fi
if issuekind_key_present '["unused_files"] # rendered table row' "unused_files"; then
  pass "issuekind guard: string tokens still satisfy key coverage"
else
  fail "issuekind guard: string tokens still satisfy key coverage" "quoted key token did not match"
fi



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
    FALLOW_EXIT_CODE|FALLOW_RENDER_PATH_PREFIX_SET|FALLOW_SCRIPT_EOF|FALLOW_RUN_WRITER_EOF|FALLOW_TEST_LOG|FALLOW_TEST_ENV_FILE) continue ;;
  esac
  case "
$DECLARED
" in
    *"
$used
"*) ;;
    *) UNDECLARED="${UNDECLARED:+${UNDECLARED} }${used}" ;;
  esac
done < <(grep -oE '\$FALLOW_[A-Z0-9_]+' /tmp/fallow-run.sh | tr -d '$' | sort -u)

if [ -z "$UNDECLARED" ]; then
  pass "every \$FALLOW_* the generated script reads is declared in variables:"
else
  fail "every \$FALLOW_* the generated script reads is declared in variables:" \
    "undeclared, so set -u kills the job: $UNDECLARED"
fi

# --- Gate verdicts (issues #2680, #2681, #2683, #2685, #2686) ---

echo ""
echo "Gate verdicts"

GATE_WORK="$RUNNER_TMP/gate-verdicts"
mkdir -p "$GATE_WORK"

gitlab_gate_envelope() {
  local gates=$1 extra=${2:-} body
  body='"kind":"dead-code","schema_version":9,"version":"3.27.0","total_issues":0,"summary":{"total_issues":0},"unused_files":[],"unused_exports":[]'
  [ -n "$gates" ] && body="${body},\"gate_outcomes\":${gates}"
  [ -n "$extra" ] && body="${body},${extra}"
  printf '{%s}\n' "$body" > "$GATE_WORK/envelope.json"
  printf '%s' "$GATE_WORK/envelope.json"
}

# A loaded health baseline filters the findings, but
# summary.functions_above_threshold still counts the functions it accepts. The
# issue count reads remaining_findings, so a fully baselined run is clean.
BASELINED_EXIT=0
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$FIXTURES/health-baselined.json" \
  FALLOW_COMMAND=health \
  FALLOW_BASELINE=h.json \
  FALLOW_FAIL_ON_ISSUES=true 2>&1) || BASELINED_EXIT=$?
assert_contains "$OUT" "Found 0 issues" \
  "baselined count: FALLOW_COMMAND health counts only the findings the baseline does not accept"
if [ "$BASELINED_EXIT" -eq 0 ]; then
  pass "baselined count: a fully baselined health run passes FALLOW_FAIL_ON_ISSUES"
else
  fail "baselined count: a fully baselined health run passes FALLOW_FAIL_ON_ISSUES" "exit $BASELINED_EXIT"
fi
jq '.summary.baseline_staleness.remaining_findings = 2' "$FIXTURES/health-baselined.json" > "$GATE_WORK/health-two-new.json"
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$GATE_WORK/health-two-new.json" \
  FALLOW_COMMAND=health \
  FALLOW_BASELINE=h.json \
  FALLOW_FAIL_ON_ISSUES=false)
assert_contains "$OUT" "Found 2 issues" \
  "baselined count: new functions above a threshold still count"
BASELINED_EXIT=0
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$FIXTURES/combined-health-baselined.json" \
  FALLOW_COMMAND= \
  FALLOW_HEALTH_BASELINE=h.json \
  FALLOW_FAIL_ON_ISSUES=true 2>&1) || BASELINED_EXIT=$?
assert_contains "$OUT" "Found 0 issues" \
  "baselined count: the bare run counts only the health findings the baseline does not accept"
if [ "$BASELINED_EXIT" -eq 0 ]; then
  pass "baselined count: a fully baselined bare run passes FALLOW_FAIL_ON_ISSUES"
else
  fail "baselined count: a fully baselined bare run passes FALLOW_FAIL_ON_ISSUES" "exit $BASELINED_EXIT"
fi

# Diff-risk findings are introduced by the change, so both gates count them.
for diff_risk_gate in new-only all; do
  printf '{"command":"audit","verdict":"warn","attribution":{"gate":"%s","dead_code_introduced":0,"complexity_introduced":0,"duplication_introduced":0,"diff_risk_introduced":2},"summary":{"dead_code_issues":0,"complexity_findings":0,"duplication_clone_groups":0}}\n' \
    "$diff_risk_gate" > "$GATE_WORK/audit-diff-risk.json"
  OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
    MOCK_GATE_ENVELOPE="$GATE_WORK/audit-diff-risk.json" \
    FALLOW_COMMAND=audit \
    FALLOW_FAIL_ON_ISSUES=false)
  assert_contains "$OUT" "Found 2 issues" \
    "audit count: the $diff_risk_gate gate counts diff-risk findings"
done

# A worsened complexity finding counts under new-only only when the run used
# `--worsened error`. Under `warn` it gives a warn verdict and no count.
for worsened_mode in warn error; do
  if [ "$worsened_mode" = "error" ]; then worsened_verdict=fail; else worsened_verdict=warn; fi
  printf '{"command":"audit","verdict":"%s","attribution":{"gate":"new-only","worsened":"%s","dead_code_introduced":0,"complexity_introduced":0,"complexity_inherited":1,"complexity_worsened":1,"duplication_introduced":0},"summary":{"dead_code_issues":0,"complexity_findings":1,"duplication_clone_groups":0}}\n' \
    "$worsened_verdict" "$worsened_mode" > "$GATE_WORK/audit-worsened.json"
  WORSENED_EXIT=0
  OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
    MOCK_GATE_ENVELOPE="$GATE_WORK/audit-worsened.json" \
    FALLOW_COMMAND=audit \
    FALLOW_FAIL_ON_ISSUES=true 2>&1) || WORSENED_EXIT=$?
  if [ "$worsened_mode" = "error" ]; then
    assert_contains "$OUT" "Fallow audit failed (gate: new-only, 1 finding(s) at error severity" \
      "audit count: worsened error counts the worsened finding in the failure"
    [ "$WORSENED_EXIT" -ne 0 ] && pass "audit count: worsened error fails the pipeline" \
      || fail "audit count: worsened error fails the pipeline" "exit $WORSENED_EXIT"
    OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
      MOCK_GATE_ENVELOPE="$GATE_WORK/audit-worsened.json" \
      FALLOW_COMMAND=audit FALLOW_FAIL_ON_ISSUES=false FALLOW_FAIL_ON_FINDINGS=true 2>&1) || true
    assert_contains "$OUT" "Fallow audit failed" \
      "audit count: explicit FALLOW_FAIL_ON_FINDINGS enforces the verdict"
  else
    assert_contains "$OUT" "Found 0 issues" \
      "audit count: worsened warn does not count the worsened finding"
    [ "$WORSENED_EXIT" -eq 0 ] && pass "audit count: worsened warn passes the pipeline" \
      || fail "audit count: worsened warn passes the pipeline" "exit $WORSENED_EXIT"
  fi
done

# FALLOW_AUDIT_WORSENED reaches audit as --worsened, and a bad value stops the job.
WORSENED_WORK="$RUNNER_TMP/audit-worsened"
mkdir -p "$WORSENED_WORK"
run_generated_gitlab_fixture "$WORSENED_WORK" \
  FALLOW_COMMAND=audit \
  FALLOW_AUDIT_WORSENED=error >/dev/null
WORSENED_ARGS=""
while IFS= read -r -d '' arg; do
  WORSENED_ARGS+="${arg} "
done < "$WORSENED_WORK/fallow-analysis-args.bin"
assert_contains "$WORSENED_ARGS" "--worsened error" "audit worsened: FALLOW_AUDIT_WORSENED reaches audit"
WORSENED_EXIT=0
OUT=$(run_generated_gitlab_fixture "$WORSENED_WORK" \
  FALLOW_COMMAND=audit \
  FALLOW_AUDIT_WORSENED=strict) || WORSENED_EXIT=$?
assert_contains "$OUT" "FALLOW_AUDIT_WORSENED must be 'warn', 'error' or 'off', got: strict" \
  "audit worsened: a bad FALLOW_AUDIT_WORSENED value is rejected"
[ "$WORSENED_EXIT" -eq 2 ] && pass "audit worsened: a bad value exits 2" \
  || fail "audit worsened: a bad value exits 2" "exit $WORSENED_EXIT"
rm -rf "$WORSENED_WORK"

# Styling findings count like the GitHub Action counts them: every styling
# finding under the all gate, and the introduced ones under new-only.
printf '%s\n' '{"command":"audit","verdict":"warn","attribution":{"gate":"all"},"summary":{"dead_code_issues":0,"complexity_findings":0,"duplication_clone_groups":0},"complexity":{"styling_findings":[{"effective_severity":"warn"},{"effective_severity":"warn"},{"effective_severity":"warn"}]}}' \
  > "$GATE_WORK/audit-styling-all.json"
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$GATE_WORK/audit-styling-all.json" \
  FALLOW_COMMAND=audit \
  FALLOW_FAIL_ON_ISSUES=false)
assert_contains "$OUT" "Found 3 issues" \
  "audit count: the all gate counts styling findings"
printf '%s\n' '{"command":"audit","verdict":"warn","attribution":{"gate":"new-only","dead_code_introduced":0,"complexity_introduced":0,"duplication_introduced":0,"styling_introduced":1,"styling_inherited":2},"summary":{"dead_code_issues":0,"complexity_findings":0,"duplication_clone_groups":0},"complexity":{"styling_findings":[{"effective_severity":"warn","introduced":true},{"effective_severity":"warn","introduced":false},{"effective_severity":"warn","introduced":false}]}}' \
  > "$GATE_WORK/audit-styling-new.json"
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$GATE_WORK/audit-styling-new.json" \
  FALLOW_COMMAND=audit \
  FALLOW_FAIL_ON_ISSUES=false)
assert_contains "$OUT" "Found 1 issues" \
  "audit count: the new-only gate counts introduced styling findings"

for prop_command in dead-code ""; do
  for prop_severity in warn error; do
    prop_total=0
    [ "$prop_severity" = error ] && prop_total=1
    if [ "$prop_command" = dead-code ]; then
      prop_envelope=$(gitlab_gate_envelope '' '')
      jq --arg level "$prop_severity" --argjson count "$prop_total" '.total_issues = $count | .summary.total_issues = $count | .prop_drilling_chains = [{prop:"user",depth:3,hops:[{file:"src/Page.tsx",line:4,component:"Page"}],effective_severity:$level}]' "$prop_envelope" > "$GATE_WORK/prop-envelope.json"
    else
      jq --arg level "$prop_severity" --argjson count "$prop_total" '.check.total_issues = $count | .gate_outcomes["error-severity-findings"].observed = $count | .check.prop_drilling_chains = [{prop:"user",depth:3,hops:[{file:"src/Page.tsx",line:4,component:"Page"}],effective_severity:$level}]' "$FIXTURES/combined-health-baselined.json" > "$GATE_WORK/prop-envelope.json"
    fi
    PROP_EXIT=0
    OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/prop-envelope.json" FALLOW_COMMAND="$prop_command" FALLOW_HEALTH_BASELINE=h.json FALLOW_FAIL_ON_ISSUES=true 2>&1) || PROP_EXIT=$?
    assert_contains "$OUT" "Found $prop_total issues" "prop gating: $prop_command $prop_severity preserves issue accounting"
    if [ "$PROP_EXIT" -eq "$prop_total" ]; then
      pass "prop gating: $prop_command $prop_severity strict exit"
    else
      fail "prop gating: $prop_command $prop_severity strict exit" "exit $PROP_EXIT: $OUT"
    fi
  done
done

# The count gate follows rule severity, the same as the CLI exit code. A
# finding whose rule is `warn` stays in the count line, but it does not fail
# the pipeline. The CLI publishes the error count as
# `gate_outcomes["error-severity-findings"].observed`.
SEVERITY_WARN_ONLY='{"error-severity-findings":{"status":"pass","enforced":true,"observed":0.0,"threshold_label":"error"}}'
for severity_command in dead-code check architecture; do
  jq '.total_issues = 2 | .summary.total_issues = 2' "$(gitlab_gate_envelope "$SEVERITY_WARN_ONLY")" > "$GATE_WORK/severity-warn.json"
  SEVERITY_EXIT=0
  OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/severity-warn.json" \
    FALLOW_COMMAND="$severity_command" FALLOW_FAIL_ON_ISSUES=true 2>&1) || SEVERITY_EXIT=$?
  assert_contains "$OUT" "Found 2 issues" "severity count: $severity_command keeps warn findings in the count"
  [ "$SEVERITY_EXIT" -eq 0 ] && pass "severity count: $severity_command with warn-only findings passes" \
    || fail "severity count: $severity_command with warn-only findings passes" "exit $SEVERITY_EXIT: $OUT"
done
jq '.total_issues = 3 | .summary.total_issues = 3' \
  "$(gitlab_gate_envelope '{"error-severity-findings":{"status":"fail","enforced":true,"observed":1.0,"threshold_label":"error"}}')" \
  > "$GATE_WORK/severity-error.json"
SEVERITY_EXIT=0
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/severity-error.json" \
  FALLOW_COMMAND=dead-code FALLOW_FAIL_ON_ISSUES=true 2>&1) || SEVERITY_EXIT=$?
assert_contains "$OUT" "Fallow found 1 unused code issues at error severity (3 in total)" \
  "severity count: the failure counts only the findings at error severity"
[ "$SEVERITY_EXIT" -eq 1 ] && pass "severity count: an error finding fails the pipeline" \
  || fail "severity count: an error finding fails the pipeline" "exit $SEVERITY_EXIT: $OUT"
jq --argjson gates "$SEVERITY_WARN_ONLY" '.check.total_issues = 4 | .gate_outcomes += $gates' \
  "$FIXTURES/combined-health-baselined.json" > "$GATE_WORK/severity-bare.json"
SEVERITY_EXIT=0
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/severity-bare.json" \
  FALLOW_COMMAND= FALLOW_HEALTH_BASELINE=h.json FALLOW_FAIL_ON_ISSUES=true 2>&1) || SEVERITY_EXIT=$?
assert_contains "$OUT" "Found 4 issues" "severity count: the bare run keeps warn findings in the count"
[ "$SEVERITY_EXIT" -eq 0 ] && pass "severity count: a bare run with warn-only dead code passes" \
  || fail "severity count: a bare run with warn-only dead code passes" "exit $SEVERITY_EXIT: $OUT"
# Fallow 3.29.0 to 3.31.x publish the entry without `observed`. A `pass`
# status then means no finding at error severity.
jq '.total_issues = 2 | .summary.total_issues = 2' \
  "$(gitlab_gate_envelope '{"error-severity-findings":{"status":"pass","enforced":true}}')" \
  > "$GATE_WORK/severity-no-observed.json"
SEVERITY_EXIT=0
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/severity-no-observed.json" \
  FALLOW_COMMAND=dead-code FALLOW_FAIL_ON_ISSUES=true 2>&1) || SEVERITY_EXIT=$?
[ "$SEVERITY_EXIT" -eq 0 ] && pass "severity count: a pass entry without observed passes" \
  || fail "severity count: a pass entry without observed passes" "exit $SEVERITY_EXIT: $OUT"
jq '.check.total_issues = 4 | .gate_outcomes += {"error-severity-findings":{"status":"pass","enforced":true}}' \
  "$FIXTURES/combined-health-baselined.json" > "$GATE_WORK/severity-bare-no-observed.json"
SEVERITY_EXIT=0
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/severity-bare-no-observed.json" \
  FALLOW_COMMAND= FALLOW_HEALTH_BASELINE=h.json FALLOW_FAIL_ON_ISSUES=true 2>&1) || SEVERITY_EXIT=$?
[ "$SEVERITY_EXIT" -eq 0 ] && pass "severity count: a bare run with a pass entry without observed passes" \
  || fail "severity count: a bare run with a pass entry without observed passes" "exit $SEVERITY_EXIT: $OUT"
# A `fail` status without `observed` gives no error count, so the full count gates.
jq '.total_issues = 2 | .summary.total_issues = 2' \
  "$(gitlab_gate_envelope '{"error-severity-findings":{"status":"fail","enforced":true}}')" \
  > "$GATE_WORK/severity-fail-no-observed.json"
SEVERITY_EXIT=0
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/severity-fail-no-observed.json" \
  FALLOW_COMMAND=dead-code FALLOW_FAIL_ON_ISSUES=true 2>&1) || SEVERITY_EXIT=$?
[ "$SEVERITY_EXIT" -eq 1 ] && pass "severity count: a fail entry without observed gates on the full count" \
  || fail "severity count: a fail entry without observed gates on the full count" "exit $SEVERITY_EXIT: $OUT"
SEVERITY_EXIT=0
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/severity-fail-no-observed.json" \
  FALLOW_COMMAND=dead-code FALLOW_FAIL_ON_ISSUES=false FALLOW_FAIL_ON_FINDINGS=true 2>&1) || SEVERITY_EXIT=$?
[ "$SEVERITY_EXIT" -eq 1 ] && pass "severity count: FALLOW_FAIL_ON_FINDINGS enables the dead-code gate" \
  || fail "severity count: FALLOW_FAIL_ON_FINDINGS enables the dead-code gate" "exit $SEVERITY_EXIT: $OUT"
# A fallow older than 3.29.0 publishes no gate_outcomes: the full count gates.
jq '.total_issues = 2 | .summary.total_issues = 2' "$(gitlab_gate_envelope '')" > "$GATE_WORK/severity-old.json"
SEVERITY_EXIT=0
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/severity-old.json" \
  FALLOW_COMMAND=dead-code FALLOW_FAIL_ON_ISSUES=true 2>&1) || SEVERITY_EXIT=$?
[ "$SEVERITY_EXIT" -eq 1 ] && pass "severity count: without gate_outcomes the full count gates" \
  || fail "severity count: without gate_outcomes the full count gates" "exit $SEVERITY_EXIT: $OUT"

# An audit that compared no changed file has a pass verdict that checked
# nothing. A pipeline outside a merge request has no base to compare with.
printf '%s\n' '{"command":"audit","verdict":"pass","changed_files_count":0,"base_ref":"main","attribution":{"gate":"new-only"},"summary":{"dead_code_issues":0,"complexity_findings":0,"duplication_clone_groups":0}}' \
  > "$GATE_WORK/audit-empty.json"
EMPTY_AUDIT_EXIT=0
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/audit-empty.json" \
  FALLOW_COMMAND=audit FALLOW_FAIL_ON_ISSUES=true 2>&1) || EMPTY_AUDIT_EXIT=$?
assert_contains "$OUT" "WARNING: Fallow audit compared no changed files against main, so its pass verdict checked nothing." \
  "empty audit: a run with no changed files warns"
assert_contains "$OUT" "This pipeline has no merge request base." \
  "empty audit: a pipeline with no merge request base says so"
[ "$EMPTY_AUDIT_EXIT" -eq 0 ] && pass "empty audit: the warning does not fail the pipeline" \
  || fail "empty audit: the warning does not fail the pipeline" "exit $EMPTY_AUDIT_EXIT: $OUT"
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/audit-empty.json" \
  FALLOW_COMMAND=audit FALLOW_CHANGED_SINCE=abc123 2>&1) || true
assert_contains "$OUT" "WARNING: Fallow audit compared no changed files against main" \
  "empty audit: a run with a base and no changes still warns"
assert_not_contains "$OUT" "This pipeline has no merge request base." \
  "empty audit: a run with a base does not blame a missing base"
printf '%s\n' '{"command":"audit","verdict":"pass","changed_files_count":0,"base_ref":"a\r\nINJECTED","attribution":{"gate":"new-only"},"summary":{"dead_code_issues":0,"complexity_findings":0,"duplication_clone_groups":0}}' \
  > "$GATE_WORK/audit-empty-hostile.json"
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/audit-empty-hostile.json" \
  FALLOW_COMMAND=audit 2>&1) || true
assert_contains "$OUT" "against a  INJECTED, so" \
  "empty audit: a hostile base ref stays on the warning line"
if grep -q '^INJECTED' <<< "$OUT"; then
  fail "empty audit: a hostile base ref starts no line of its own" "$OUT"
else
  pass "empty audit: a hostile base ref starts no line of its own"
fi
printf '%s\n' '{"command":"audit","verdict":"pass","changed_files_count":2,"base_ref":"main","attribution":{"gate":"new-only"},"summary":{"dead_code_issues":0,"complexity_findings":0,"duplication_clone_groups":0}}' \
  > "$GATE_WORK/audit-changed.json"
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" MOCK_GATE_ENVELOPE="$GATE_WORK/audit-changed.json" \
  FALLOW_COMMAND=audit 2>&1) || true
assert_not_contains "$OUT" "compared no changed files" \
  "empty audit: a run with changed files does not warn"

# A gate the variable asked for fails the pipeline even with
# FALLOW_FAIL_ON_ISSUES false, which is the whole point of every issue here.
ENVELOPE=$(gitlab_gate_envelope '{"regression":{"status":"fail","enforced":true}}' '"regression":{"delta":4}')
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false \
  FALLOW_FAIL_ON_REGRESSION=true \
  FALLOW_TOLERANCE=0) || true
assert_contains "$OUT" "ERROR: Fallow regression gate failed" \
  "gitlab gate: regression fails with FALLOW_FAIL_ON_ISSUES false"

# The security gate keeps exit 8 with FALLOW_FAIL_ON_ISSUES off (#2685).
ENVELOPE=$(gitlab_gate_envelope '{"security":{"status":"fail","enforced":true}}' '"gate":{"mode":"new","verdict":"fail","new_count":2}')
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=security \
  FALLOW_FAIL_ON_ISSUES=false \
  FALLOW_SECURITY_GATE=new)
GATE_STATUS=$?
assert_contains "$OUT" "ERROR: Fallow security gate failed" \
  "gitlab gate: security fails with FALLOW_FAIL_ON_ISSUES false"
if [ "$GATE_STATUS" = "8" ]; then
  pass "gitlab gate: security keeps exit 8"
else
  fail "gitlab gate: security keeps exit 8" "got $GATE_STATUS"
fi

# #2727: no variable owns the parse-error gate. The entry exists only when
# `failOnParseError` in config or `--fail-on-parse-error` in FALLOW_ARGS armed
# it, so an enforced failure fails the pipeline both ways and names each file.
PARSE_ERROR_ENTRY='{"parse-error":{"status":"fail","enforced":true,"observed":1.0,"files":[{"path":"src/Broken.tsx","error_count":1,"panicked":true}]}}'
for PARSE_ARGS in "" "--fail-on-parse-error"; do
  PARSE_LABEL=${PARSE_ARGS:-config}
  ENVELOPE=$(gitlab_gate_envelope "$PARSE_ERROR_ENTRY")
  OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
    MOCK_GATE_ENVELOPE="$ENVELOPE" \
    FALLOW_COMMAND=dead-code \
    FALLOW_FAIL_ON_ISSUES=false \
    FALLOW_ARGS="$PARSE_ARGS")
  GATE_STATUS=$?
  assert_contains "$OUT" "ERROR: Fallow parse-error gate failed: fallow could not parse src/Broken.tsx (1 parser error, the parser stopped)." \
    "gitlab gate: parse-error armed by $PARSE_LABEL fails and names the file"
  if [ "$GATE_STATUS" = "1" ]; then
    pass "gitlab gate: parse-error armed by $PARSE_LABEL exits 1"
  else
    fail "gitlab gate: parse-error armed by $PARSE_LABEL exits 1" "got $GATE_STATUS"
  fi
done

# #6070: no variable owns the guardrail-weakening gate either. The entry
# exists only when audit.failOnWeakening or --fail-on-weakening armed it.
WEAKENING_ENTRY='{"guardrail-weakening":{"status":"fail","enforced":true,"observed":2.0,"threshold":0.0,"threshold_label":"test-weakened,suppression-added"}}'
ENVELOPE=$(gitlab_gate_envelope "$WEAKENING_ENTRY")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=audit \
  FALLOW_FAIL_ON_ISSUES=false)
GATE_STATUS=$?
assert_contains "$OUT" "ERROR: Fallow guardrail-weakening gate failed: the change weakens 2 guardrail(s) (kinds: test-weakened,suppression-added)." \
  "gitlab gate: guardrail-weakening fails and names the kinds"
if [ "$GATE_STATUS" = "1" ]; then
  pass "gitlab gate: guardrail-weakening exits 1"
else
  fail "gitlab gate: guardrail-weakening exits 1" "got $GATE_STATUS"
fi

# #6347: no variable owns the stale-threshold-override gate either. The entry
# exists only when health.failOnStaleThresholdOverride or
# --fail-on-stale-threshold-override armed it.
STALE_OVERRIDE_ENTRY='{"stale-threshold-override":{"status":"fail","enforced":true,"observed":1.0,"threshold":0.0,"threshold_label":"no-match"}}'
ENVELOPE=$(gitlab_gate_envelope "$STALE_OVERRIDE_ENTRY")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=health \
  FALLOW_FAIL_ON_ISSUES=false)
GATE_STATUS=$?
assert_contains "$OUT" "ERROR: Fallow stale-threshold-override gate failed: 1 health.thresholdOverrides entr(ies) are out of date (level: no-match); run \`fallow health --fail-on-stale-threshold-override=no-match\` to list them." \
  "gitlab gate: stale-threshold-override fails and names the level"
if [ "$GATE_STATUS" = "1" ]; then
  pass "gitlab gate: stale-threshold-override exits 1"
else
  fail "gitlab gate: stale-threshold-override exits 1" "got $GATE_STATUS"
fi

# A non-number observed or a label with other characters does not reach the
# log, and the enforced failure still fails the pipeline.
HOSTILE_WEAKENING='{"guardrail-weakening":{"status":"fail","enforced":true,"observed":"1\ninjected-line","threshold_label":"all\ninjected-label"}}'
ENVELOPE=$(gitlab_gate_envelope "$HOSTILE_WEAKENING")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=audit \
  FALLOW_FAIL_ON_ISSUES=false)
GATE_STATUS=$?
assert_contains "$OUT" "ERROR: Fallow guardrail-weakening gate failed." \
  "gitlab gate: a hostile guardrail-weakening entry still fails"
assert_not_contains "$OUT" "injected-line" \
  "gitlab gate: a hostile guardrail-weakening observed does not reach the log"
assert_not_contains "$OUT" "injected-label" \
  "gitlab gate: a hostile guardrail-weakening label does not reach the log"
if [ "$GATE_STATUS" = "1" ]; then
  pass "gitlab gate: a hostile guardrail-weakening entry exits 1"
else
  fail "gitlab gate: a hostile guardrail-weakening entry exits 1" "got $GATE_STATUS"
fi

# A file that nests too deep to parse counts for the gate, but it is not a
# parser error, so the message names the reason instead.
DEEP_PARSE_ENTRY='{"parse-error":{"status":"fail","enforced":true,"observed":1.0,"files":[{"path":"src/deep.ts","error_count":1,"panicked":true,"reason":"nesting-too-deep"}]}}'
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$(gitlab_gate_envelope "$DEEP_PARSE_ENTRY")" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false)
assert_contains "$OUT" "ERROR: Fallow parse-error gate failed: fallow could not parse src/deep.ts (nests too deep to parse)." \
  "gitlab gate: parse-error names a too-deep file by its reason"

# A newline in a file name must not split the ERROR line of the job log.
ENVELOPE=$(gitlab_gate_envelope '{"parse-error":{"status":"fail","enforced":true,"observed":1.0,"files":[{"path":"src/a%\r\nERROR: injected.ts","error_count":1,"panicked":true}]}}')
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_contains "$OUT" "could not parse src/a%25%0D%0AERROR: injected.ts (1 parser error, the parser stopped)." \
  "gitlab gate: a parse-error path with a newline stays on one line"
if grep -q '^ERROR: injected' <<< "$OUT"; then
  fail "gitlab gate: a parse-error path starts no new log line" "$OUT"
else
  pass "gitlab gate: a parse-error path starts no new log line"
fi

# A gate nobody asked for reports and never fails.
ENVELOPE=$(gitlab_gate_envelope '{"regression":{"status":"fail","enforced":true}}')
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false)
GATE_STATUS=$?
assert_contains "$OUT" "WARNING: Fallow regression gate reports a failure" \
  "gitlab gate: an unowned failure warns"
if [ "$GATE_STATUS" = "0" ]; then
  pass "gitlab gate: an unowned failure leaves the pipeline green"
else
  fail "gitlab gate: an unowned failure leaves the pipeline green" "got $GATE_STATUS"
fi

# On the bare combined run, --fail-on-issues in FALLOW_ARGS enforces the
# duplication-threshold entry. FALLOW_FAIL_ON_ISSUES false stays authoritative:
# the verdict warns and the pipeline stays green. With the variable true, the
# enforced verdict fails the pipeline.
COMBINED_THRESHOLD_ENTRY='{"duplication-threshold":{"status":"fail","enforced":true,"observed":40.0,"threshold":5.0}}'
ENVELOPE=$(gitlab_gate_envelope "$COMBINED_THRESHOLD_ENTRY")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND= \
  FALLOW_FAIL_ON_ISSUES=false \
  FALLOW_THRESHOLD=5 \
  FALLOW_ARGS=--fail-on-issues)
GATE_STATUS=$?
assert_contains "$OUT" "WARNING: Fallow duplication-threshold gate reports a failure: duplication 40% exceeds the 5% threshold. It does not fail this pipeline: the combined run enforces that gate through FALLOW_FAIL_ON_ISSUES" \
  "gitlab gate: a combined threshold verdict that FALLOW_ARGS enforced warns"
assert_not_contains "$OUT" "ERROR: Fallow duplication-threshold gate failed" \
  "gitlab gate: a combined threshold verdict that FALLOW_ARGS enforced prints no error"
if [ "$GATE_STATUS" = "0" ]; then
  pass "gitlab gate: a combined threshold verdict that FALLOW_ARGS enforced leaves the pipeline green"
else
  fail "gitlab gate: a combined threshold verdict that FALLOW_ARGS enforced leaves the pipeline green" "got $GATE_STATUS: $OUT"
fi
ENVELOPE=$(gitlab_gate_envelope "$COMBINED_THRESHOLD_ENTRY")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND= \
  FALLOW_FAIL_ON_ISSUES=true \
  FALLOW_THRESHOLD=5 \
  FALLOW_ARGS=--fail-on-issues)
GATE_STATUS=$?
assert_contains "$OUT" "ERROR: Fallow duplication-threshold gate failed" \
  "gitlab gate: a combined threshold verdict fails with FALLOW_FAIL_ON_ISSUES true"
if [ "$GATE_STATUS" = "1" ]; then
  pass "gitlab gate: a combined threshold verdict with FALLOW_FAIL_ON_ISSUES true exits 1"
else
  fail "gitlab gate: a combined threshold verdict with FALLOW_FAIL_ON_ISSUES true exits 1" "got $GATE_STATUS: $OUT"
fi

# Every envelope carries its default exit rule, also when no gate was armed.
# A failing default rule belongs to the count gate: with FALLOW_FAIL_ON_ISSUES
# false it prints nothing and leaves the pipeline green.
# The dotenv still names the failing default rule, so a job that reads
# `FALLOW_GATES_FAILED != ''` sees it on every run with findings.
for DEFAULT_CASE in \
  '{"error-severity-findings":{"status":"fail","enforced":true}}|error-severity-findings' \
  '{"health-findings":{"status":"fail","enforced":true}}|health-findings' \
  '{"error-severity-findings":{"status":"fail","enforced":false},"health-findings":{"status":"fail","enforced":false}}|error-severity-findings,health-findings' \
  '{"duplication-findings":{"status":"fail","enforced":true,"observed":1.0,"threshold":0.0}}|duplication-findings' \
  ; do
  IFS='|' read -r DEFAULT_GATES DEFAULT_FAILED <<< "$DEFAULT_CASE"
  ENVELOPE=$(gitlab_gate_envelope "$DEFAULT_GATES")
  rm -f "$GATE_WORK/fallow-gates.env"
  OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
    MOCK_GATE_ENVELOPE="$ENVELOPE" \
    FALLOW_COMMAND=dead-code \
    FALLOW_FAIL_ON_ISSUES=false)
  GATE_STATUS=$?
  if grep -qx "FALLOW_GATES_FAILED=${DEFAULT_FAILED}" "$GATE_WORK/fallow-gates.env" 2>/dev/null; then
    pass "gitlab gate: the default rule $DEFAULT_GATES is named in FALLOW_GATES_FAILED"
  else
    fail "gitlab gate: the default rule $DEFAULT_GATES is named in FALLOW_GATES_FAILED" \
      "expected FALLOW_GATES_FAILED=${DEFAULT_FAILED}, got: $(cat "$GATE_WORK/fallow-gates.env" 2>/dev/null)"
  fi
  assert_not_contains "$OUT" "gate reports a failure" \
    "gitlab gate: the default rule $DEFAULT_GATES prints no gate line"
  if [ "$GATE_STATUS" = "0" ]; then
    pass "gitlab gate: the default rule $DEFAULT_GATES leaves the pipeline green"
  else
    fail "gitlab gate: the default rule $DEFAULT_GATES leaves the pipeline green" "got $GATE_STATUS"
  fi
done

# A pinned binary older than the index still delivers the verdicts that had a
# feature-local field, and warns only about the gates that never had one.
ENVELOPE=$(gitlab_gate_envelope '' '"regression":{"exceeded":true,"delta":4}')
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false \
  FALLOW_FAIL_ON_REGRESSION=true \
  FALLOW_TOLERANCE=0) || true
assert_contains "$OUT" "ERROR: Fallow regression gate failed" \
  "gitlab gate: the regression fallback reads .regression.exceeded"
ENVELOPE=$(gitlab_gate_envelope '')
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_not_contains "$OUT" "could not be checked" \
  "gitlab gate: a pinned binary warns about nothing the pipeline did not configure"

# #2686: one aggregated warning, and the empty case behind its own variable.
DEGRADED='"workspace_diagnostics":[{"path":"a","kind":"skipped-large-file","message":"m","degrades_analysis":true},{"path":"b","kind":"skipped-large-file","message":"m","degrades_analysis":true},{"path":".","kind":"boundaries-not-configured","message":"m"}]'
ENVELOPE=$(gitlab_gate_envelope '' "$DEGRADED")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_contains "$OUT" "skipped-large-file (2)" "gitlab degraded: kinds and counts are aggregated"
assert_not_contains "$OUT" "boundaries-not-configured" "gitlab degraded: unconfigured-check kinds are not reported"
assert_contains "$OUT" "Fallow ran with degraded inputs" \
  "gitlab degraded: the sentence covers a degraded input as well as a narrower file set"

# #2959: config patterns that matched nothing reach the job log in one line,
# also on a review-only pipeline. Audit keeps the entries under `dead_code`.
UNMATCHED_PATTERNS='"workspace_diagnostics":[{"path":".","kind":"ignore-findings-pattern-unmatched","pattern":"src/legcy/**","message":"m"},{"path":".","kind":"ignore-dependencies-glob-unmatched","pattern":"@typo/*","message":"m"}]'
ENVELOPE=$(gitlab_gate_envelope '' "$UNMATCHED_PATTERNS")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_contains "$OUT" "WARNING: Fallow config entries matched nothing in this run, so they have no effect: ignoreDependencies @typo/*, ignoreFindings src/legcy/**." \
  "gitlab unmatched patterns: one line names each setting and pattern"
AUDIT_UNMATCHED='"dead_code":{"workspace_diagnostics":[{"path":".","kind":"ignore-dependencies-glob-unmatched","pattern":"@typo/*","message":"m"}]}'
ENVELOPE=$(gitlab_gate_envelope '' "$AUDIT_UNMATCHED")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=audit \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_contains "$OUT" "have no effect: ignoreDependencies @typo/*." \
  "gitlab unmatched patterns: the audit envelope is read under dead_code"
ENVELOPE=$(gitlab_gate_envelope '' "$DEGRADED")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_not_contains "$OUT" "matched nothing in this run" \
  "gitlab unmatched patterns: no line without an unmatched entry"

# #4067: a requested check whose rule is off reaches the job log in one line,
# because this job runs fallow with --quiet --format json.
REQUESTED_OFF='"workspace_diagnostics":[{"path":".","kind":"requested-rule-off","rule":"unused-dependencies","flag":"--unused-deps","message":"m"},{"path":".","kind":"requested-rule-off","rule":"unused-dev-dependencies","flag":"--unused-deps","message":"m"}]'
ENVELOPE=$(gitlab_gate_envelope '' "$REQUESTED_OFF")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_contains "$OUT" "WARNING: Fallow did not run these requested checks because their rules are off in config: unused-dependencies (--unused-deps), unused-dev-dependencies (--unused-deps). Set each rule to error or warn to run the check." \
  "gitlab requested rule off: one line names each rule and flag"
ENVELOPE=$(gitlab_gate_envelope '' "$DEGRADED")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_not_contains "$OUT" "did not run these requested checks" \
  "gitlab requested rule off: no line without an entry"

# #2689: the health pipeline's own degraded inputs reach the same aggregated
# line through the same selector, with no change to this template's jq.
HEALTH_DEGRADED='"workspace_diagnostics":[{"path":".","kind":"hotspots-skipped","message":"m","degrades_analysis":true},{"path":"coverage/coverage-final.json","kind":"coverage-auto-detected","message":"m"}]'
ENVELOPE=$(gitlab_gate_envelope '' "$HEALTH_DEGRADED")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=health \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_contains "$OUT" "hotspots-skipped (1)" \
  "gitlab degraded: the health kinds are reported without a template change"
assert_not_contains "$OUT" "coverage-auto-detected" \
  "gitlab degraded: auto-detected coverage is provenance and not a degraded run"

# #2736: a build config a framework plugin could not read reaches the same line
# through the same selector, and the quiet sibling kind stays out of it.
PLUGIN_DEGRADED='"workspace_diagnostics":[{"path":"module-federation.config.ts","kind":"plugin-config-unreadable","plugin":"module-federation","key":"exposes","reason":"not-object-literal","message":"m","degrades_analysis":true},{"path":"module-federation.config.ts","kind":"plugin-config-unreadable","plugin":"module-federation","key":"remotes","reason":"spread","message":"m","degrades_analysis":true},{"path":"nuxt.config.ts","kind":"plugin-effect-not-modeled","plugin":"nuxt","key":"imports","reason":"key-effect-not-modeled","message":"m"}]'
ENVELOPE=$(gitlab_gate_envelope '' "$PLUGIN_DEGRADED")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_contains "$OUT" "plugin-config-unreadable (2)" \
  "gitlab degraded: two unreadable keys in one config are counted separately"
assert_not_contains "$OUT" "plugin-effect-not-modeled" \
  "gitlab degraded: a config whose effect is not modeled lost nothing measurable"

# #2757: the reason set is open, so the call and import reasons reach the same
# line with no template change.
PLUGIN_NEW_REASONS='"workspace_diagnostics":[{"path":"webpack.config.js","kind":"plugin-config-unreadable","plugin":"webpack","key":"exposes","reason":"unrecognized-call","message":"m","degrades_analysis":true},{"path":"rspack.config.js","kind":"plugin-config-unreadable","plugin":"rspack","key":"remotes","reason":"import-target-unreadable","message":"m","degrades_analysis":true}]'
ENVELOPE=$(gitlab_gate_envelope '' "$PLUGIN_NEW_REASONS")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_contains "$OUT" "plugin-config-unreadable (2)" \
  "gitlab degraded: the call and import reasons are counted like every other reason"

# #2687, #2688: this job runs fallow with --quiet and a machine format, so the
# envelope is the only channel that reaches the pipeline.
REQUESTS='"request_outcomes":{"changed-since":{"status":"not-applied","affects":"scope","requested":"origin/main","reason":"git-failed","message":"m"},"diff-filter":{"status":"applied","affects":"scope","requested":"--diff-stdin"}}'
ENVELOPE=$(gitlab_gate_envelope '' "$REQUESTS")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false)
GATE_STATUS=$?
assert_contains "$OUT" "WARNING: Fallow could not apply: changed-since (git-failed)" \
  "gitlab requests: an unapplied request warns once with its reason"
assert_not_contains "$OUT" "could not apply: changed-since (git-failed), diff-filter" \
  "gitlab requests: an honoured request is not named in the warning"
if [ "$GATE_STATUS" = "0" ]; then
  pass "gitlab requests: an unapplied request leaves the pipeline green"
else
  fail "gitlab requests: an unapplied request leaves the pipeline green" "got $GATE_STATUS"
fi

APPLIED='"request_outcomes":{"diff-filter":{"status":"applied","affects":"scope","requested":"--diff-stdin"}}'
ENVELOPE=$(gitlab_gate_envelope '' "$APPLIED")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_not_contains "$OUT" "could not apply" \
  "gitlab requests: a run that applied everything it was asked stays silent"
assert_not_contains "$OUT" "empty scope" \
  "gitlab requests: an applied request that measured nothing is not called empty"

# #2734: an applied request over a scope it measured as empty. The unapplied
# line must stay clear of it while the advisory names it.
EMPTY_SCOPE='"request_outcomes":{"diff-filter":{"status":"applied","affects":"scope","requested":"--diff-file pr.diff","scope_size":0}}'
ENVELOPE=$(gitlab_gate_envelope '' "$EMPTY_SCOPE")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false)
GATE_STATUS=$?
assert_contains "$OUT" "WARNING: Fallow applied diff-filter over an empty scope" \
  "gitlab requests: an applied request over an empty scope is advised"
assert_not_contains "$OUT" "could not apply" \
  "gitlab requests: an empty scope is not reported as an unapplied request"
if [ "$GATE_STATUS" = "0" ]; then
  pass "gitlab requests: an empty scope leaves the pipeline green"
else
  fail "gitlab requests: an empty scope leaves the pipeline green" "got $GATE_STATUS"
fi

FULL_SCOPE='"request_outcomes":{"diff-filter":{"status":"applied","affects":"scope","requested":"--diff-file pr.diff","scope_size":12}}'
ENVELOPE=$(gitlab_gate_envelope '' "$FULL_SCOPE")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_not_contains "$OUT" "empty scope" \
  "gitlab requests: a measured non-empty scope stays silent"

ENVELOPE=$(gitlab_gate_envelope '')
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_not_contains "$OUT" "could not apply" \
  "gitlab requests: a pinned binary that publishes no object warns about nothing"

# A request that writes a file beside the report narrows nothing.
ARTIFACT='"request_outcomes":{"sarif-file":{"status":"not-applied","affects":"artifact","requested":"gl-fallow.sarif","reason":"write-failed","message":"m"}}'
ENVELOPE=$(gitlab_gate_envelope '' "$ARTIFACT")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false) || true
assert_not_contains "$OUT" "could not apply" \
  "gitlab requests: an unwritten output file is not reported as an unscoped run"

EMPTY='"workspace_diagnostics":[{"path":".","kind":"no-source-files-analyzed","message":"m","excluded_file_count":3,"degrades_analysis":true}]'
ENVELOPE=$(gitlab_gate_envelope '' "$EMPTY")
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false)
GATE_STATUS=$?
assert_contains "$OUT" "WARNING: Fallow analyzed no source file at all" "gitlab empty analysis: warns by default"
if [ "$GATE_STATUS" = "0" ]; then
  pass "gitlab empty analysis: passes by default"
else
  fail "gitlab empty analysis: passes by default" "got $GATE_STATUS"
fi
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=dead-code \
  FALLOW_FAIL_ON_ISSUES=false \
  FALLOW_FAIL_ON_EMPTY_ANALYSIS=true)
GATE_STATUS=$?
assert_contains "$OUT" "ERROR: Fallow analyzed no source file at all" "gitlab empty analysis: fails behind the variable"
if [ "$GATE_STATUS" = "1" ]; then
  pass "gitlab empty analysis: exits 1 behind the variable"
else
  fail "gitlab empty analysis: exits 1 behind the variable" "got $GATE_STATUS"
fi

# #2682: --min-score implies --score, so the template keeps the reporting
# surfaces populated unless a health section variable is set.
ENVELOPE=$(gitlab_gate_envelope '')
FALLOW_TEST_LOG="$GATE_WORK/argv.log"
: > "$FALLOW_TEST_LOG"
run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_TEST_LOG="$FALLOW_TEST_LOG" \
  FALLOW_COMMAND=health \
  FALLOW_MIN_SCORE=90 \
  FALLOW_FAIL_ON_ISSUES=false > /dev/null 2>&1 || true
ARGV=$(cat "$FALLOW_TEST_LOG")
assert_contains "$ARGV" "--min-score 90" "gitlab gate: min-score reaches the CLI"
assert_contains "$ARGV" "--complexity" "gitlab gate: min-score adds --complexity"

# Error-level styling findings count toward health issues and fail
# FALLOW_FAIL_ON_ISSUES, while warn-level styling findings stay advisory (#6606).
ENVELOPE=$(gitlab_gate_envelope '{"health-findings":{"status":"fail","enforced":true,"observed":1.0,"threshold_label":"error"}}' '"summary":{"functions_above_threshold":0},"styling_findings":[{"code":"css-broken-reference","sub_kind":"undefined-keyframes","path":"app.css","line":1,"value":"missing","effective_severity":"error"},{"code":"css-token-drift","sub_kind":"tailwind-arbitrary-value","path":"app.css","line":2,"value":"w-[13px]","effective_severity":"warn"}]')
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=health \
  FALLOW_FAIL_ON_ISSUES=true)
GATE_STATUS=$?
assert_contains "$OUT" "Found 1 issues" "gitlab health: counts error-level styling findings only"
if [ "$GATE_STATUS" = "1" ]; then
  pass "gitlab health: error-level styling finding fails FALLOW_FAIL_ON_ISSUES"
else
  fail "gitlab health: error-level styling finding fails FALLOW_FAIL_ON_ISSUES" "got $GATE_STATUS: $OUT"
fi

ENVELOPE=$(gitlab_gate_envelope '{"health-findings":{"status":"pass","enforced":true,"observed":0.0,"threshold_label":"error"}}' '"summary":{"functions_above_threshold":0},"styling_findings":[{"code":"css-broken-reference","sub_kind":"undefined-keyframes","path":"app.css","line":1,"value":"missing","effective_severity":"warn"}]')
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=health \
  FALLOW_FAIL_ON_ISSUES=true)
GATE_STATUS=$?
assert_contains "$OUT" "Found 0 issues" "gitlab health: warn-level styling finding counts as zero"
if [ "$GATE_STATUS" = "0" ]; then
  pass "gitlab health: warn-level styling finding leaves pipeline green"
else
  fail "gitlab health: warn-level styling finding leaves pipeline green" "got $GATE_STATUS: $OUT"
fi

ENVELOPE=$(gitlab_gate_envelope '{"health-findings":{"status":"fail","enforced":false,"observed":1.0,"threshold_label":"error"}}' '"summary":{"functions_above_threshold":0},"styling_findings":[{"code":"css-broken-reference","sub_kind":"undefined-keyframes","path":"app.css","line":1,"value":"missing","effective_severity":"error"}]')
OUT=$(run_generated_gitlab_fixture "$GATE_WORK" \
  MOCK_GATE_ENVELOPE="$ENVELOPE" \
  FALLOW_COMMAND=health \
  FALLOW_FAIL_ON_ISSUES=true)
GATE_STATUS=$?
if [ "$GATE_STATUS" = "0" ]; then
  pass "gitlab health: standalone health with unenforced health-findings leaves pipeline green"
else
  fail "gitlab health: standalone health with unenforced health-findings leaves pipeline green" "got $GATE_STATUS: $OUT"
fi

rm -rf "$GATE_WORK"

# --- Architecture command (issue #3271) ---
#
# `fallow architecture` runs the dead-code analysis with only the cycle,
# boundary and policy issue types. Its JSON has `kind: "architecture"` and the
# dead-code body. The fixture is real `fallow architecture --format json`
# output, shared with the GitHub Action suite.

echo ""
echo "Architecture command"

ARCH_WORK="$RUNNER_TMP/architecture"
mkdir -p "$ARCH_WORK"
ARCH_FIXTURE="$DIR/../../action/tests/fixtures/architecture.json"
ARCH_TOTAL=$(jq -r '.total_issues' "$ARCH_FIXTURE")
FALLOW_TEST_LOG="$ARCH_WORK/argv.log"

: > "$FALLOW_TEST_LOG"
OUT=$(run_generated_gitlab_fixture "$ARCH_WORK" \
  MOCK_GATE_ENVELOPE="$ARCH_FIXTURE" \
  FALLOW_TEST_LOG="$FALLOW_TEST_LOG" \
  FALLOW_COMMAND=architecture \
  FALLOW_FAIL_ON_ISSUES=false)
ARCH_STATUS=$?
if [ "$ARCH_STATUS" = "0" ]; then
  pass "gitlab architecture: the command is accepted"
else
  fail "gitlab architecture: the command is accepted" "got $ARCH_STATUS: $OUT"
fi
if grep -qE '^fallow architecture ' "$FALLOW_TEST_LOG"; then
  pass "gitlab architecture: the analysis runs fallow architecture"
else
  fail "gitlab architecture: the analysis runs fallow architecture" "argv: $(cat "$FALLOW_TEST_LOG")"
fi
assert_contains "$OUT" "Found ${ARCH_TOTAL} issues" "gitlab architecture: the issue count is total_issues"

OUT=$(run_generated_gitlab_fixture "$ARCH_WORK" \
  MOCK_GATE_ENVELOPE="$ARCH_FIXTURE" \
  FALLOW_COMMAND=architecture \
  FALLOW_FAIL_ON_ISSUES=true)
ARCH_STATUS=$?
assert_contains "$OUT" "ERROR: Fallow found ${ARCH_TOTAL} architecture issues" \
  "gitlab architecture: FALLOW_FAIL_ON_ISSUES names architecture issues"
assert_not_contains "$OUT" "unused code issues" \
  "gitlab architecture: the gate line does not say unused code"
if [ "$ARCH_STATUS" = "1" ]; then
  pass "gitlab architecture: FALLOW_FAIL_ON_ISSUES exits 1"
else
  fail "gitlab architecture: FALLOW_FAIL_ON_ISSUES exits 1" "got $ARCH_STATUS: $OUT"
fi

: > "$FALLOW_TEST_LOG"
run_generated_gitlab_fixture "$ARCH_WORK" \
  MOCK_GATE_ENVELOPE="$ARCH_FIXTURE" \
  FALLOW_TEST_LOG="$FALLOW_TEST_LOG" \
  FALLOW_COMMAND=architecture \
  FALLOW_ISSUE_TYPES="cycles, policy" > /dev/null 2>&1 || true
assert_contains "$(grep '^fallow architecture ' "$FALLOW_TEST_LOG")" "--cycles --policy" \
  "gitlab architecture: FALLOW_ISSUE_TYPES forwards the architecture filter flags"

: > "$FALLOW_TEST_LOG"
OUT=$(run_generated_gitlab_fixture "$ARCH_WORK" \
  MOCK_GATE_ENVELOPE="$ARCH_FIXTURE" \
  FALLOW_TEST_LOG="$FALLOW_TEST_LOG" \
  FALLOW_COMMAND=architecture \
  FALLOW_ISSUE_TYPES="boundaries, circular-deps")
ARCH_STATUS=$?
if [ "$ARCH_STATUS" = "2" ]; then
  pass "gitlab architecture: an unknown FALLOW_ISSUE_TYPES value exits 2"
else
  fail "gitlab architecture: an unknown FALLOW_ISSUE_TYPES value exits 2" "got $ARCH_STATUS: $OUT"
fi
assert_contains "$OUT" "ERROR: Invalid FALLOW_ISSUE_TYPES value for the architecture command: 'circular-deps'. Valid values: cycles, boundaries, policy." \
  "gitlab architecture: the FALLOW_ISSUE_TYPES error names the valid values"
assert_not_contains "$(cat "$FALLOW_TEST_LOG")" "fallow architecture " \
  "gitlab architecture: an unknown FALLOW_ISSUE_TYPES value does not run the analysis"

: > "$FALLOW_TEST_LOG"
run_generated_gitlab_fixture "$ARCH_WORK" \
  MOCK_GATE_ENVELOPE="$ARCH_FIXTURE" \
  FALLOW_TEST_LOG="$FALLOW_TEST_LOG" \
  FALLOW_COMMAND=duplication > /dev/null 2>&1 || true
assert_contains "$(cat "$FALLOW_TEST_LOG")" "fallow dupes " \
  "gitlab: FALLOW_COMMAND=duplication runs fallow dupes"

: > "$FALLOW_TEST_LOG"
run_generated_gitlab_fixture "$ARCH_WORK" \
  MOCK_GATE_ENVELOPE="$ARCH_FIXTURE" \
  FALLOW_TEST_LOG="$FALLOW_TEST_LOG" \
  FALLOW_COMMAND=architecture \
  FALLOW_ONLY_RULES="cycles, policy-violation" > /dev/null 2>&1 || true
assert_contains "$(grep '^fallow architecture ' "$FALLOW_TEST_LOG")" "--only-rules=cycles,policy-violation" \
  "gitlab architecture: FALLOW_ONLY_RULES forwards one --only-rules argument"

: > "$FALLOW_TEST_LOG"
run_generated_gitlab_fixture "$ARCH_WORK" \
  MOCK_GATE_ENVELOPE="$ARCH_FIXTURE" \
  FALLOW_TEST_LOG="$FALLOW_TEST_LOG" \
  FALLOW_COMMAND=dead-code \
  FALLOW_SKIP_RULES="unused-deps" > /dev/null 2>&1 || true
assert_contains "$(grep '^fallow dead-code ' "$FALLOW_TEST_LOG")" "--skip-rules=unused-deps" \
  "gitlab dead-code: FALLOW_SKIP_RULES forwards one --skip-rules argument"

: > "$FALLOW_TEST_LOG"
OUT=$(run_generated_gitlab_fixture "$ARCH_WORK" \
  MOCK_GATE_ENVELOPE="$ARCH_FIXTURE" \
  FALLOW_TEST_LOG="$FALLOW_TEST_LOG" \
  FALLOW_COMMAND=architecture \
  FALLOW_ONLY_RULES="cycles" \
  FALLOW_ISSUE_TYPES="policy")
ARCH_STATUS=$?
if [ "$ARCH_STATUS" = "2" ]; then
  pass "gitlab architecture: FALLOW_ONLY_RULES with FALLOW_ISSUE_TYPES exits 2"
else
  fail "gitlab architecture: FALLOW_ONLY_RULES with FALLOW_ISSUE_TYPES exits 2" "got $ARCH_STATUS: $OUT"
fi
assert_contains "$OUT" "ERROR: Set FALLOW_ONLY_RULES or FALLOW_SKIP_RULES instead of FALLOW_ISSUE_TYPES" \
  "gitlab architecture: the FALLOW_ONLY_RULES conflict names both variables"

: > "$FALLOW_TEST_LOG"
run_generated_gitlab_fixture "$ARCH_WORK" \
  MOCK_GATE_ENVELOPE="$ARCH_FIXTURE" \
  FALLOW_TEST_LOG="$FALLOW_TEST_LOG" \
  FALLOW_COMMAND= \
  FALLOW_ONLY_ANALYSES="dead-code, duplication" > /dev/null 2>&1 || true
assert_contains "$(cat "$FALLOW_TEST_LOG")" "--only dead-code,dupes" \
  "gitlab bare run: FALLOW_ONLY_ANALYSES maps duplication to dupes"

OUT=$(run_generated_gitlab_fixture "$ARCH_WORK" \
  MOCK_GATE_ENVELOPE="$ARCH_FIXTURE" \
  FALLOW_COMMAND=architectural)
ARCH_STATUS=$?
if [ "$ARCH_STATUS" = "2" ]; then
  pass "gitlab architecture: a misspelled command exits 2"
else
  fail "gitlab architecture: a misspelled command exits 2" "got $ARCH_STATUS"
fi
assert_contains "$OUT" "Must be dead-code, architecture, dupes, health, audit, security, fix, or empty (the combined run of dead-code, dupes and health)." \
  "gitlab architecture: the invalid-command error lists architecture"

assert_contains "$(grep -E '^  FALLOW_COMMAND:' "$DIR/../gitlab-ci.yml")" "architecture" \
  "gitlab architecture: the FALLOW_COMMAND variable documents the command"

unset FALLOW_TEST_LOG
rm -rf "$ARCH_WORK"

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
