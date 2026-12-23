#!/usr/bin/env bash
# The commands that use each input of the GitHub Action and of the GitLab
# template. GitLab includes one file, so ci/gitlab-ci.yml holds a copy of the
# block between the two markers. ci/tests/run.sh compares the copy with this
# file.

# --- input rules: begin ---
# Columns: the Action input, the GitLab variable, the values that set it, and
# the commands that use it. `combined` is the run without a command. The type
# `switch` is set only by `true`, and `number` by each value except 0, so the
# default of an input never sets it. `text` is set by each value.
input_rules() {
  cat <<'INPUT_RULES'
production FALLOW_PRODUCTION switch combined dead-code architecture duplication health audit fix
baseline FALLOW_BASELINE text combined dead-code architecture duplication health audit
save-baseline FALLOW_SAVE_BASELINE text combined dead-code architecture duplication health
fail-on-stale-baseline FALLOW_FAIL_ON_STALE_BASELINE switch combined dead-code architecture duplication health audit
fail-on-findings FALLOW_FAIL_ON_FINDINGS switch combined dead-code architecture duplication health audit security
only-analyses FALLOW_ONLY_ANALYSES text combined audit
skip-analyses FALLOW_SKIP_ANALYSES text combined audit
fail-on-regression FALLOW_FAIL_ON_REGRESSION switch combined dead-code architecture
tolerance FALLOW_TOLERANCE number combined dead-code architecture
regression-baseline FALLOW_REGRESSION_BASELINE text combined dead-code architecture
save-regression-baseline FALLOW_SAVE_REGRESSION_BASELINE text combined dead-code architecture
min-score FALLOW_MIN_SCORE text health
min-severity FALLOW_MIN_SEVERITY text health
score FALLOW_SCORE switch health
trend FALLOW_TREND switch health
save-snapshot FALLOW_SAVE_SNAPSHOT text health
coverage FALLOW_COVERAGE text combined health audit
coverage-root FALLOW_COVERAGE_ROOT text combined health audit
runtime-coverage FALLOW_PRODUCTION_COVERAGE text health audit security
gate FALLOW_AUDIT_GATE text audit
worsened FALLOW_AUDIT_WORSENED text audit
security-gate FALLOW_SECURITY_GATE text security
INPUT_RULES
}

# Exits 2 when an input is set that the command does not use, and names each
# such input. $1 is `action` or `gitlab`, and $2 is the command.
check_input_rules() {
  local integration=$1 command=${2:-combined} failed=false
  local input variable type commands name value word used_by run
  while read -r input variable type commands; do
    case " $commands " in *" $command "*) continue ;; esac
    name=$variable
    if [ "$integration" = action ]; then
      name=$input
      variable="INPUT_$(printf '%s' "$input" | tr '[:lower:]-' '[:upper:]_')"
    fi
    value=${!variable:-}
    [ -n "$value" ] || continue
    case "$type:$value" in
      number:0) continue ;;
      switch:true) ;;
      switch:*) continue ;;
    esac

    used_by=""
    for word in $commands; do
      [ "$word" = combined ] || used_by="${used_by:+$used_by, }$word"
    done
    case "$used_by" in *", "*) used_by="${used_by%, *} or ${used_by##*, }" ;; esac
    if [ "$integration" = action ]; then
      run="command: $command"
      if [ "$command" = combined ]; then run="The combined run (no command)"; fi
      case "$commands" in combined*) used_by="$used_by, or no command" ;; esac
      echo "::error::$run does not accept $name. Remove $name, or use it with command: $used_by."
    else
      run="FALLOW_COMMAND=$command"
      if [ "$command" = combined ]; then run="The combined run (empty FALLOW_COMMAND)"; fi
      case "$commands" in combined*) used_by="$used_by, or an empty FALLOW_COMMAND" ;; esac
      echo "ERROR: $run does not accept $name. Set $name to an empty string for this job, or use it with FALLOW_COMMAND=$used_by."
    fi
    failed=true
  done < <(input_rules)
  if [ "$failed" = true ]; then exit 2; fi
}
# --- input rules: end ---
