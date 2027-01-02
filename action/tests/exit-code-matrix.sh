#!/usr/bin/env bash
# Table-driven exit-code matrix for the GitHub Action wrapper (analyze.sh).
# Sourced by action/tests/run.sh.
#
# Covers every gate-capable Action command across four core outcomes:
#   1. Error findings / tripped gate -> exact non-zero exit (1, or 8 for security --gate).
#   2. No findings / passing gate -> exit 0 (and --report-only preserves exit 0).
#   3. Check did not run / incomplete comparison / missing required input -> exit 2.
#   4. Invalid Action input or rejected CLI flag -> exit 2 before running fallow.

echo ""
echo "Exit-code matrix (analyze.sh):"

EXIT_MATRIX_TMP=$(mktemp -d "${TMPDIR:-/tmp}/fallow-exit-matrix.XXXXXX")
mkdir -p "$EXIT_MATRIX_TMP/bin" "$EXIT_MATRIX_TMP/repo"

cat > "$EXIT_MATRIX_TMP/bin/fallow" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" > "$EXIT_MATRIX_MARKER"
if [ -n "${MOCK_STDERR:-}" ]; then
  printf '%s\n' "$MOCK_STDERR" >&2
fi
if [ -n "${MOCK_ENVELOPE:-}" ] && [ -f "$MOCK_ENVELOPE" ]; then
  cat "$MOCK_ENVELOPE"
fi
exit "${MOCK_EXIT:-0}"
SH
chmod +x "$EXIT_MATRIX_TMP/bin/fallow"

assert_exact_line() {
  local file=$1 expected=$2 name=$3
  if grep -qxF -- "$expected" "$file"; then
    pass "$name"
  else
    fail "$name" "expected exact line '$expected' in $(cat "$file")"
  fi
}

run_exit_matrix_case() {
  local command=$1 envelope=$2 mock_exit=$3 mock_stderr=$4 artifacts_subdir=$5
  shift 5
  : > "$EXIT_MATRIX_TMP/env"
  : > "$EXIT_MATRIX_TMP/output"
  rm -f "$EXIT_MATRIX_TMP/ran"
  (
    cd "$EXIT_MATRIX_TMP/repo" || exit 1
    env PATH="$EXIT_MATRIX_TMP/bin:$PATH" \
      EXIT_MATRIX_MARKER="$EXIT_MATRIX_TMP/ran" \
      MOCK_ENVELOPE="$envelope" \
      MOCK_EXIT="$mock_exit" \
      MOCK_STDERR="$mock_stderr" \
      INPUT_COMMAND="$command" \
      INPUT_ROOT="." \
      INPUT_AUTO_CHANGED_SINCE="false" \
      INPUT_ARTIFACTS_DIR="$artifacts_subdir" \
      FALLOW_SCOPE_CHANGED_SINCE="" \
      GITHUB_ENV="$EXIT_MATRIX_TMP/env" \
      GITHUB_OUTPUT="$EXIT_MATRIX_TMP/output" \
      "$@" \
      bash "$DIR/../scripts/analyze.sh" 2>&1
  )
}

# Build shared envelopes once per outcome shape to keep the matrix fast.
MATRIX_ERROR_ENVELOPE="$EXIT_MATRIX_TMP/error-envelope.json"
cat > "$MATRIX_ERROR_ENVELOPE" <<'JSON'
{"protocol_version":1,"error":true,"exit_code":2,"message":"missing required baseline file"}
JSON

# Columns: label | INPUT_COMMAND | base fixture | fail exit | gate key | extra env
while IFS='|' read -r label cmd fixture fail_exit gate_key extra_env; do
  [ -n "$label" ] || continue
  base="$FIXTURES/$fixture"
  fail_json="$EXIT_MATRIX_TMP/fail-${label}.json"
  pass_json="$EXIT_MATRIX_TMP/pass-${label}.json"
  ro_json="$EXIT_MATRIX_TMP/ro-${label}.json"
  incomplete_json="$EXIT_MATRIX_TMP/incomplete-${label}.json"

  jq --argjson code "$fail_exit" --arg gate "$gate_key" --arg kind "$label" '
    .protocol_version = 1
    | .exit_code = $code
    | .summary.total_findings = 1
    | .gate_outcomes = {($gate): {"status": "fail", "enforced": true}}
    | if $kind == "audit" then .kind = "audit" | .verdict = "fail"
      elif $kind == "security" then .kind = "security" | .gate = {"mode": "new"}
      else . end
  ' "$base" > "$fail_json"

  jq --arg gate "$gate_key" --arg kind "$label" '
    .protocol_version = 1
    | .exit_code = 0
    | .summary.total_findings = 0
    | .gate_outcomes = {($gate): {"status": "pass", "enforced": true}}
    | if $kind == "audit" then .kind = "audit" | .verdict = "pass"
      elif $kind == "security" then .kind = "security" | .gate = {"mode": "new"}
      else . end
  ' "$base" > "$pass_json"

  jq --arg gate "$gate_key" --arg kind "$label" '
    .protocol_version = 1
    | .exit_code = 0
    | .summary.total_findings = 1
    | .gate_outcomes = {($gate): {"status": "fail", "enforced": false}}
    | if $kind == "audit" then .kind = "audit" | .verdict = "fail"
      elif $kind == "security" then .kind = "security" | .gate = {"mode": "new"}
      else . end
  ' "$base" > "$ro_json"

  jq --arg gate "$gate_key" --arg kind "$label" '
    .protocol_version = 1
    | .exit_code = 2
    | .summary.total_findings = 0
    | .gate_outcomes = {($gate): {"status": "skipped", "enforced": true}}
    | if $kind == "audit" then .kind = "audit" | .verdict = "pass"
      elif $kind == "security" then .kind = "security" | .gate = {"mode": "new"}
      else . end
  ' "$base" > "$incomplete_json"

  extra_args=()
  if [ -n "$extra_env" ]; then
    extra_args=("$extra_env")
  fi

  # 1. Error findings / tripped gate -> exact non-zero exit code.
  rc=0
  out=$(run_exit_matrix_case "$cmd" "$fail_json" "$fail_exit" "" "m-fail-$label" "${extra_args[@]}") || rc=$?
  if [ "$rc" = "$fail_exit" ]; then
    pass "matrix [$label] gate fail exits $fail_exit"
  else
    fail "matrix [$label] gate fail exits $fail_exit" "got exit $rc: $out"
  fi
  assert_exact_line "$EXIT_MATRIX_TMP/output" "gates_failed=$gate_key" \
    "matrix [$label] gate fail publishes gates_failed=$gate_key"

  # 2a. Clean run / passing gate -> exit 0.
  rc=0
  out=$(run_exit_matrix_case "$cmd" "$pass_json" 0 "" "m-pass-$label" "${extra_args[@]}") || rc=$?
  if [ "$rc" = 0 ]; then
    pass "matrix [$label] gate pass exits 0"
  else
    fail "matrix [$label] gate pass exits 0" "got exit $rc: $out"
  fi
  assert_exact_line "$EXIT_MATRIX_TMP/output" "findings=0" \
    "matrix [$label] gate pass publishes findings=0"

  # 2b. Report-only mode -> passes --report-only and exits 0 while publishing gates_failed.
  rc=0
  out=$(run_exit_matrix_case "$cmd" "$ro_json" 0 "" "m-ro-$label" "INPUT_REPORT_ONLY=true" "${extra_args[@]}") || rc=$?
  if [ "$rc" = 0 ]; then
    pass "matrix [$label] report-only exits 0"
  else
    fail "matrix [$label] report-only exits 0" "got exit $rc: $out"
  fi
  assert_contains "$(cat "$EXIT_MATRIX_TMP/ran")" "--report-only" \
    "matrix [$label] report-only passes --report-only to fallow"

  # 3a. Missing required input (JSON error envelope) -> exit 2.
  rc=0
  out=$(run_exit_matrix_case "$cmd" "$MATRIX_ERROR_ENVELOPE" 2 "Error: missing baseline" "m-err-$label" "${extra_args[@]}") || rc=$?
  if [ "$rc" = 2 ]; then
    pass "matrix [$label] JSON error envelope exits 2"
  else
    fail "matrix [$label] JSON error envelope exits 2" "got exit $rc: $out"
  fi
  assert_contains "$out" "::error::missing required baseline file" \
    "matrix [$label] JSON error envelope emits error annotation"

  # 3b. Incomplete comparison report (exit_code 2 + skipped gate) -> exit 2.
  rc=0
  out=$(run_exit_matrix_case "$cmd" "$incomplete_json" 2 "Error: incomplete comparison" "m-inc-$label" "${extra_args[@]}") || rc=$?
  if [ "$rc" = 2 ]; then
    pass "matrix [$label] incomplete report exits 2"
  else
    fail "matrix [$label] incomplete report exits 2" "got exit $rc: $out"
  fi
  assert_exact_line "$EXIT_MATRIX_TMP/output" "gates_skipped=$gate_key" \
    "matrix [$label] incomplete report publishes gates_skipped=$gate_key"

  # 3c. CLI crash with empty stdout and exit 1 -> analyze.sh maps empty stdout to exit 2.
  rc=0
  out=$(run_exit_matrix_case "$cmd" "" 1 "Error: unexpected CLI crash" "m-crash-$label" "${extra_args[@]}") || rc=$?
  if [ "$rc" = 2 ]; then
    pass "matrix [$label] empty-stdout CLI exit 1 maps to exit 2"
  else
    fail "matrix [$label] empty-stdout CLI exit 1 maps to exit 2" "got exit $rc: $out"
  fi
done <<'MATRIX'
combined||combined.json|1|error-severity-findings|
dead-code|dead-code|dead-code.json|1|error-severity-findings|
architecture|architecture|architecture.json|1|error-severity-findings|
duplication|duplication|duplication.json|1|duplication-findings|
health|health|health.json|1|health-findings|
audit|audit|combined.json|1|audit-verdict|
security|security|duplication.json|8|security|INPUT_SECURITY_GATE=new
MATRIX

# 4. Invalid Action inputs / rejected CLI flags -> exit 2 before running fallow.
while IFS='|' read -r label env_spec expected_err; do
  [ -n "$label" ] || continue
  # shellcheck disable=SC2206
  env_parts=($env_spec)
  rm -f "$EXIT_MATRIX_TMP/ran"
  rc=0
  out=$(
    cd "$EXIT_MATRIX_TMP/repo" || exit 1
    env PATH="$EXIT_MATRIX_TMP/bin:$PATH" \
      EXIT_MATRIX_MARKER="$EXIT_MATRIX_TMP/ran" \
      INPUT_ROOT="." \
      INPUT_AUTO_CHANGED_SINCE="false" \
      FALLOW_SCOPE_CHANGED_SINCE="" \
      GITHUB_ENV="$EXIT_MATRIX_TMP/env" \
      GITHUB_OUTPUT="$EXIT_MATRIX_TMP/output" \
      "${env_parts[@]}" \
      bash "$DIR/../scripts/analyze.sh" 2>&1
  ) || rc=$?
  if [ "$rc" = 2 ] && [ ! -e "$EXIT_MATRIX_TMP/ran" ]; then
    pass "matrix [invalid-input: $label] exits 2 before running fallow"
  else
    fail "matrix [invalid-input: $label] exits 2 before running fallow" "got exit $rc (ran=$([ -e "$EXIT_MATRIX_TMP/ran" ] && echo yes || echo no)): $out"
  fi
  assert_contains "$out" "$expected_err" \
    "matrix [invalid-input: $label] reports expected error"
done <<'INVALID_INPUTS'
unknown command|INPUT_COMMAND=nonexistent-command|::error::
incompatible gate on health|INPUT_COMMAND=health INPUT_GATE=all|::error::command: health does not accept gate
leading-dash changed-since|INPUT_COMMAND=dead-code INPUT_CHANGED_SINCE=--exec=evil|::error::changed-since must not begin with '-'
untrusted pull_request_target code-config allow|INPUT_COMMAND=dead-code EVENT_NAME=pull_request_target INPUT_ARGS=--code-config=allow|::error::Code config execution is not allowed on pull_request_target events.
INVALID_INPUTS

rm -rf "$EXIT_MATRIX_TMP"
