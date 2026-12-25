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

# Each command runs three times: with every input that it uses, with every
# other input, and with the default of every input. $1 is `action` or
# `gitlab`, and $2 is the file that declares the defaults.
check_inputs_per_command() {
  local integration=$1 declarations=$2 command label input variable type commands name value argv out
  # shellcheck source=../scripts/input-rules.sh
  source "$DIR/../../action/scripts/input-rules.sh"
  # Each input that the Action maps to the CLI has a rule, or this list names
  # it: the CLI rejects it, or it asks nothing of a command that skips it.
  local without_rule=" ARGS CHANGED_SINCE CHANGED_WORKSPACES COMMAND CONFIG DRY_RUN FAIL_ON_EMPTY_ANALYSIS
    FINDINGS_GATE FORMAT NO_CACHE ONLY_RULES REPORT_ONLY ROOT SARIF SKIP_RULES THREADS TYPE_AWARE WORKSPACE "
  local rules
  rules=$(input_rules | cut -d " " -f 1 | tr '[:lower:]-' '[:upper:]_')
  while read -r variable; do
    if grep -qx "$variable" <<< "$rules" || [[ "$without_rule" == *[[:space:]]"$variable"[[:space:]]* ]]; then
      pass "$variable has an input rule or needs none"
    else
      fail "$variable has an input rule or needs none" "add a row to action/scripts/input-rules.sh"
    fi
  done < <(grep -o 'INPUT_[A-Z_]*' "$DIR/../../action/scripts/analyze.sh" | sed 's/^INPUT_//' | sort -u)

  # The empty command is the combined run.
  for command in "" dead-code architecture duplication health audit security fix; do
    label=${command:-combined}
    local used=() unused=() defaults=() used_names=() unused_names=()
    while read -r input variable type commands; do
      name=$input
      if [ "$integration" = action ]; then
        variable="INPUT_$(printf '%s' "$input" | tr '[:lower:]-' '[:upper:]_')"
        value=$(awk -v key="  $input:" '$0 == key { found = 1; next } found && /^  [a-z]/ { exit }
          found && /^    default:/ { gsub(/^    default: *|\047/, ""); print }' "$declarations")
      else
        name=$variable
        value=$(sed -n "s/^  $variable: \"\([^\"]*\)\".*/\1/p" "$declarations")
      fi
      # A user can also write the inactive value of an input without a default.
      if [ -z "$value" ] && [ "$type" = switch ]; then value=false; fi
      defaults+=("$variable=$value")
      # The colon checks that the type prefix of a rule does not match a value.
      value="x-$input:"
      if [ "$type" = switch ]; then value=true; fi
      case " $commands " in
        *" $label "*) used+=("$variable=$value"); used_names+=("$input") ;;
        *) unused+=("$variable=$value"); unused_names+=("$name") ;;
      esac
    done < <(input_rules)

    rm -f "$RUNNER_TMP/argv" "$RUNNER_TMP/ci-baseline" "$RUNNER_TMP/coverage-env"
    out=$(run_health_gate "$RUNNER_TMP/0.json" "$command" "${used[@]}")
    if [ "$?" = 0 ] && [ -s "$RUNNER_TMP/argv" ]; then
      argv=$(cat "$RUNNER_TMP/argv")
      for input in "${used_names[@]}"; do
        case "$input:$label" in
          baseline:combined | baseline:audit)
            assert_contains "$(cat "$RUNNER_TMP/ci-baseline")" "x-baseline" "$label uses baseline"
            continue ;;
          coverage:combined | coverage-root:combined)
            assert_contains "$(cat "$RUNNER_TMP/coverage-env")" "$input=x-$input:" "$label uses $input"
            continue ;;
          security-gate:*) value=$'--gate\nx-security-gate' ;;
          production:* | fail-on-*:* | score:* | trend:*) value="--$input" ;;
          *) value="--$input"$'\n'"x-$input" ;;
        esac
        assert_contains "$argv" "$value" "$label uses $input"
      done
    else
      fail "$label accepts the inputs that it uses" "$out"
    fi

    rm -f "$RUNNER_TMP/argv"
    out=$(run_health_gate "$RUNNER_TMP/0.json" "$command" "${unused[@]}")
    if [ "$?" = 2 ] && [ ! -e "$RUNNER_TMP/argv" ]; then
      for name in "${unused_names[@]}"; do
        assert_contains "$out" " does not accept $name. " "$label rejects $name"
      done
    else
      fail "$label rejects the inputs that it does not use before analysis" "$out"
    fi

    rm -f "$RUNNER_TMP/argv"
    out=$(run_health_gate "$RUNNER_TMP/0.json" "$command" "${defaults[@]}")
    if [ "$?" = 0 ] && [ -s "$RUNNER_TMP/argv" ]; then
      pass "$label accepts the default of each input"
    else
      fail "$label accepts the default of each input" "$out"
    fi
  done
}
