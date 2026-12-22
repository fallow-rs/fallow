#!/usr/bin/env bash
# Each test runner supplies its input prefix, output file and gate keys.
prefix=$1
gate_output=$2
failed_key=$3
skipped_key=$4

# Both CI jobs must use the report exit code, even when the report lists
# fewer findings than the gate counted.
check_health_gate() {
  local command=$1 gate=$2 code=$3 outcome=$4
  shift 4
  local report="$RUNNER_TMP/gate.json" label="${command:-combined} $gate" out status
  jq --arg gate "$gate" --argjson outcome "$outcome" --argjson code "$code" '
    .exit_code = $code | .gate_outcomes = {($gate): $outcome}
    | if .kind == "health" then
        .findings = (if $gate == "health-findings" and $code == 1 then .findings[:1] else [] end)
        | .summary.total_findings = (.findings | length)
      else . end
  ' "$DIR/../../action/tests/fixtures/${command:-combined}.json" > "$report"
  out=$(run_health_gate "$report" "$command" "$@")
  status=$?
  if [ "$status" = "$code" ]; then
    pass "$label exits $code"
  else
    fail "$label exits $code" "exit $status: $out"
  fi
  if [ "$gate" = health-coverage-gaps ]; then
    assert_contains "$out" "fallow health --coverage-gaps" "$label explains coverage gaps"
  fi
  if [ "$code" = 1 ]; then
    assert_contains "$(cat "$gate_output")" "$failed_key=$gate" "$label publishes a failure"
  else
    assert_contains "$(cat "$gate_output")" "$skipped_key=$gate" "$label publishes a skip"
  fi
}

for command in health ""; do
  check_health_gate "$command" health-coverage-gaps 1 '{"status":"fail","enforced":true}'
done

assert_contains "$(cat "$RUNNER_TMP/findings-gate")" "true" "enforce findings by default"
assert_not_contains "$(cat "$RUNNER_TMP/argv")" "--fail-on-findings" "keep warnings advisory by default"
check_health_gate health health-min-score 1 '{"status":"fail","enforced":true}' \
  "${prefix}FINDINGS_GATE=false" "${prefix}MIN_SCORE=95"
assert_contains "$(cat "$RUNNER_TMP/findings-gate")" "false" "disable only default gates"
assert_not_contains "$(cat "$RUNNER_TMP/argv")" "--report-only" "keep explicit gates active"

check_health_gate health health-min-severity 1 \
  '{"status":"fail","enforced":true,"observed":1,"threshold_label":"high"}' \
  "${prefix}FINDINGS_GATE=false" "${prefix}MIN_SEVERITY=high"
assert_contains "$(cat "$RUNNER_TMP/findings-gate")" "false" "keep only the severity floor"
assert_contains "$(cat "$RUNNER_TMP/args")" "--min-severity high" "keep the explicit severity gate"
assert_not_contains "$(cat "$RUNNER_TMP/args")" "--complexity" "keep all default sections with only a severity gate"

check_health_gate health health-min-severity 1 \
  '{"status":"fail","enforced":true,"observed":1,"threshold_label":"high"}' \
  "${prefix}SCORE=true" "${prefix}MIN_SEVERITY=high"
assert_contains "$(cat "$RUNNER_TMP/args")" "--min-severity high" "pass the severity threshold"
assert_contains "$(cat "$RUNNER_TMP/args")" "--score" "keep the score section"
assert_contains "$(cat "$RUNNER_TMP/args")" "--complexity" "include findings for the severity gate"

check_health_gate health health-min-severity 1 \
  '{"status":"fail","enforced":true,"observed":1,"threshold_label":"high"}' \
  "${prefix}MIN_SCORE=80" "${prefix}MIN_SEVERITY=high" "${prefix}ARGS=--complexity"
if [ "$(grep -cx -- --complexity "$RUNNER_TMP/argv")" = 1 ]; then
  pass "both thresholds accept an explicit complexity section"
else
  fail "both thresholds accept an explicit complexity section" "$(cat "$RUNNER_TMP/args")"
fi

check_health_gate health health-min-severity 1 \
  '{"status":"fail","enforced":true,"observed":1,"threshold_label":"high"}' \
  "${prefix}ARGS=--min-severity=high --effort=high"
assert_contains "$(cat "$RUNNER_TMP/args")" "--complexity" "include findings when effort selects targets"

check_health_gate health health-findings 1 \
  '{"status":"fail","enforced":true,"observed":3,"threshold_label":"error"}' "${prefix}ARGS=--top 1"
assert_contains "$(cat "$RUNNER_TMP/args")" "--top 1" "keep the report limit"

check_health_gate health health-findings 0 '{"status":"skipped","enforced":false}' "${prefix}SCORE=true"
assert_not_contains "$(cat "$RUNNER_TMP/args")" "--complexity" "keep a score-only report"

# Both wrappers pass the audit switch and publish the failed verdict.
jq '.kind = "audit" | .verdict = "fail" | .exit_code = 1 |
    .gate_outcomes = {"audit-verdict":{"status":"fail","enforced":true}}' \
  "$DIR/../../action/tests/fixtures/combined.json" > "$RUNNER_TMP/audit.json"
out=$(run_health_gate "$RUNNER_TMP/audit.json" audit "${prefix}FAIL_ON_FINDINGS=true")
if [ "$?" = 1 ]; then
  pass "fail the job on the audit verdict"
else
  fail "fail the job on the audit verdict" "$out"
fi
assert_contains "$(cat "$RUNNER_TMP/argv")" "--fail-on-findings" "pass the audit findings switch"
assert_contains "$(cat "$gate_output")" "$failed_key=audit-verdict" "publish the failed audit gate"

# Exercise the generated GitLab runner and the Action against the same argv.
for command in security duplication dead-code; do
  for setting in true false; do
    rm -f "$RUNNER_TMP/argv"
    out=$(run_health_gate "$RUNNER_TMP/0.json" "$command" "${prefix}TYPE_AWARE=$setting")
    if [ "$?" != 0 ] || [ ! -s "$RUNNER_TMP/argv" ]; then
      fail "$command with type-aware=$setting" "$out"
    elif [ "$command" = dead-code ]; then
      flag=--type-aware
      if [ "$setting" = false ]; then flag=--no-type-aware; fi
      assert_contains "$(cat "$RUNNER_TMP/argv")" "$flag" "$command uses $flag"
    else
      assert_not_contains "$(cat "$RUNNER_TMP/argv")" "type-aware" "$command skips type-aware=$setting"
    fi
  done
done
for setting in PRODUCTION BASELINE SAVE_BASELINE FAIL_ON_STALE_BASELINE; do
  rm -f "$RUNNER_TMP/argv"
  out=$(run_health_gate "$RUNNER_TMP/0.json" security "${prefix}${setting}=true")
  if [ "$?" = 2 ] && [ ! -e "$RUNNER_TMP/argv" ]; then
    label="${prefix}${setting}"
    if [ "$prefix" = INPUT_ ]; then label=$(printf '%s' "$setting" | tr '[:upper:]_' '[:lower:]-'); fi
    assert_contains "$out" "security does not accept $label" "security rejects $label"
  else
    fail "security rejects $setting before analysis" "$out"
  fi
done

check_health_inputs() {
  local health_error=$1 coverage_error=$2 setting expected command out
  # The empty command is the combined run.
  for command in "" dead-code architecture duplication security fix audit; do
    for setting in SCORE=true TREND=true SAVE_SNAPSHOT=true SAVE_SNAPSHOT=report.json COVERAGE=coverage.json COVERAGE_ROOT=/src; do
      expected=$health_error
      if [[ "$setting" == COVERAGE* ]]; then
        if [ "$command" = audit ]; then continue; fi
        expected=$coverage_error
      fi
      rm -f "$RUNNER_TMP/argv"
      out=$(run_health_gate "$RUNNER_TMP/0.json" "$command" "${prefix}$setting")
      if [ "$?" = 2 ] && [ ! -e "$RUNNER_TMP/argv" ]; then
        assert_contains "$out" "$expected" "${command:-combined run} rejects $setting"
      else
        fail "${command:-combined run} rejects $setting before analysis" "$out"
      fi
    done
  done

  # The default values of the inputs request nothing. The default of the trend
  # input is empty in the Action and false in the GitLab template.
  for setting in TREND= TREND=false; do
    rm -f "$RUNNER_TMP/argv"
    out=$(run_health_gate "$RUNNER_TMP/0.json" dead-code "${prefix}$setting" "${prefix}SCORE=false" \
      "${prefix}SAVE_SNAPSHOT=" "${prefix}COVERAGE=" "${prefix}COVERAGE_ROOT=")
    if [ "$?" = 0 ] && [ -s "$RUNNER_TMP/argv" ]; then
      pass "dead-code accepts the default health inputs with $setting"
    else
      fail "dead-code accepts the default health inputs with $setting" "$out"
    fi
  done

  for command in health audit; do
    local inputs=("${prefix}COVERAGE=coverage.json" "${prefix}COVERAGE_ROOT=/src")
    if [ "$command" = health ]; then
      inputs+=("${prefix}SCORE=true" "${prefix}TREND=true" "${prefix}SAVE_SNAPSHOT=report.json")
    fi
    rm -f "$RUNNER_TMP/argv"
    out=$(run_health_gate "$RUNNER_TMP/0.json" "$command" "${inputs[@]}")
    if [ "$?" != 0 ]; then
      fail "$command accepts the inputs" "$out"
      continue
    fi
    local argv
    argv=$(cat "$RUNNER_TMP/argv")
    assert_contains "$argv" $'--coverage\ncoverage.json' "$command passes coverage"
    assert_contains "$argv" $'--coverage-root\n/src' "$command passes the coverage root"
    if [ "$command" = health ]; then
      assert_contains "$argv" "--score" "health requests the score"
      assert_contains "$argv" "--trend" "health requests the trend"
      assert_contains "$argv" $'--save-snapshot\nreport.json' "health passes the snapshot path"
    fi
  done
}
