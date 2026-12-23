#!/usr/bin/env bash
# Rejects an input that the selected command does not use. The first step of
# the Action runs this file, so a wrong input stops the job before mutation
# testing. analyze.sh sources it, so a direct call has the same checks.

case "${INPUT_COMMAND:-}" in
  ""|dead-code|architecture|duplication|health|audit|security|fix) ;;
  check) echo "::error::Fallow v4 removed command: check. Use command: dead-code. For the CLI, use \`fallow dead-code\`."; exit 2 ;;
  dupes) echo "::error::Fallow v4 removed command: dupes. Use command: duplication. For the CLI, use \`fallow duplication\`."; exit 2 ;;
  *) echo "::error::Invalid Fallow command."; exit 2 ;;
esac
# shellcheck source=input-rules.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/input-rules.sh"
check_input_rules action "${INPUT_COMMAND:-}"
