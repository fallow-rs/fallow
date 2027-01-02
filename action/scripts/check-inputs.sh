#!/usr/bin/env bash
# Rejects an input that the selected command does not use, and an extra
# argument that the Action cannot use. The first step of the Action runs this
# file, so a wrong input stops the job before mutation testing. analyze.sh
# sources it, so a direct call has the same checks.

case "${INPUT_COMMAND:-}" in
  ""|dead-code|architecture|duplication|health|audit|security|fix) ;;
  check) echo "::error::Fallow v4 removed command: check. Use command: dead-code. For the CLI, use \`fallow dead-code\`."; exit 2 ;;
  dupes) echo "::error::Fallow v4 removed command: dupes. Use command: duplication. For the CLI, use \`fallow duplication\`."; exit 2 ;;
  *) echo "::error::Invalid Fallow command."; exit 2 ;;
esac
# shellcheck source=input-rules.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/input-rules.sh"
check_input_rules action "${INPUT_COMMAND:-}"

# Action-only audit approval inputs (not mirrored in GitLab CI).
if [ "${INPUT_COMMAND:-}" != audit ]; then
  run="command: ${INPUT_COMMAND}"
  if [ -z "${INPUT_COMMAND:-}" ]; then run="The combined run (no command)"; fi
  approval_input_failed=false
  if [ "${INPUT_ALLOW_PR_APPROVALS:-false}" = true ]; then
    echo "::error::$run does not accept allow-pr-approvals. Remove allow-pr-approvals, or use it with command: audit."
    approval_input_failed=true
  fi
  if [ -n "${INPUT_APPROVE_CONFIG_CHANGES:-}" ]; then
    echo "::error::$run does not accept approve-config-changes. Remove approve-config-changes, or use it with command: audit."
    approval_input_failed=true
  fi
  if [ "$approval_input_failed" = true ]; then exit 2; fi
fi

# An argument after `--` is a path, not an option.
CHECKED_ARGS=()
if [ -n "${INPUT_ARGS:-}" ]; then
  read -ra CHECKED_ARGS <<< "${INPUT_ARGS//[$'\r\n']/ }"
fi
for checked_arg in ${CHECKED_ARGS[@]+"${CHECKED_ARGS[@]}"}; do
  case "$checked_arg" in
    --) break ;;
    --summary)
      echo "::error::The args input cannot contain --summary. The JSON report then has counts and no findings, and the Action cannot make the comment, the annotations or the SARIF file. Remove --summary."
      exit 2
      ;;
    --approve-config-change|--approve-config-change=*|--approve-config-change-file|--approve-config-change-file=*)
      echo "::error::The args input cannot contain config-change approval flags. Use the allow-pr-approvals or approve-config-changes Action inputs instead."
      exit 2
      ;;
  esac
done
