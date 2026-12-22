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
if [ "${INPUT_COMMAND:-}" = security ]; then
  if [ "${INPUT_PRODUCTION:-}" = true ]; then
    echo "::error::security does not accept production."
    exit 2
  fi
  if [ -n "${INPUT_BASELINE:-}" ]; then
    echo "::error::security does not accept baseline."
    exit 2
  fi
  if [ -n "${INPUT_SAVE_BASELINE:-}" ]; then
    echo "::error::security does not accept save-baseline."
    exit 2
  fi
  if [ "${INPUT_FAIL_ON_STALE_BASELINE:-}" = true ]; then
    echo "::error::security does not accept fail-on-stale-baseline."
    exit 2
  fi
fi
if [ "${INPUT_COMMAND:-}" != health ] && [ -n "${INPUT_MIN_SCORE:-}${INPUT_MIN_SEVERITY:-}" ]; then
  echo "::error::Use min-score and min-severity with command: health."
  exit 2
fi
if [ "${INPUT_COMMAND:-}" != health ]; then
  if [ "${INPUT_SCORE:-}" = true ] || [ "${INPUT_TREND:-}" = true ] || [ -n "${INPUT_SAVE_SNAPSHOT:-}" ]; then
    echo "::error::Use score, trend and save-snapshot with command: health."
    exit 2
  fi
  if [ "${INPUT_COMMAND:-}" != audit ] && [ -n "${INPUT_COVERAGE:-}${INPUT_COVERAGE_ROOT:-}" ]; then
    echo "::error::Use coverage and coverage-root with command: health or command: audit."
    exit 2
  fi
fi
