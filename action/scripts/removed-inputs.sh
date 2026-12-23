#!/usr/bin/env bash
set -euo pipefail

removed_inputs() {
  local name replacement variable failed=false
  while read -r name replacement; do
    variable="INPUT_${name//-/_}"
    variable=$(printf '%s' "$variable" | tr '[:lower:]' '[:upper:]')
    if [ -n "${!variable:-}" ]; then
      if [ "$name" = dupes-mode ]; then
        case "$(printf '%s' "${!variable}" | tr '[:upper:]' '[:lower:]')" in
          strict|mild)
            echo "::error::Fallow v4 removed $name. Use $replacement: \"exact\"."
            ;;
          weak)
            echo "::error::Fallow v4 removed $name. Use $replacement: \"exact\" with duplication.normalization.ignoreStringValues: true."
            ;;
          semantic)
            echo "::error::Fallow v4 removed $name. Use $replacement: \"loose\" (set duplication.normalization.consistentIdentifiers: false to keep v3 matches)."
            ;;
          *)
            echo "::error::Fallow v4 removed $name. Use $replacement (exact, structural, or loose)."
            ;;
        esac
      else
        echo "::error::Fallow v4 removed $name. Use $replacement."
      fi
      failed=true
    fi
  done <<'REMOVED'
issue-types only-rules. For circular-deps, use command: architecture with only-rules: cycles. Use boundaries for boundary checks and policy-violation for policy
only only-analyses
skip skip-analyses
fail-on-issues findings-gate
dupes-mode .fallowrc duplication.mode
min-tokens .fallowrc duplication.minTokens
min-lines .fallowrc duplication.minLines
threshold .fallowrc duplication.threshold
skip-local .fallowrc duplication.skipLocal
cross-language .fallowrc duplication.crossLanguage
ignore-imports .fallowrc duplication.ignoreImports
max-cyclomatic .fallowrc health.maxCyclomatic
max-cognitive .fallowrc health.maxCognitive
max-crap .fallowrc health.maxCrap
max-file-lines .fallowrc health.maxFileLines
top args --top
sort args --sort
file-scores args --file-scores
hotspots args --hotspots
targets args --targets
complexity args --complexity
since args --since
min-commits args --min-commits
min-invocations-hot args --min-invocations-hot
min-observation-volume args --min-observation-volume
low-traffic-threshold args --low-traffic-threshold
production-dead-code .fallowrc production.deadCode
dead-code-baseline baseline
production-health .fallowrc production.health
health-baseline baseline
production-dupes .fallowrc production.duplication
dupes-baseline baseline
include-entry-exports .fallowrc includeEntryExports
type-aware-projects .fallowrc typeAware.projects
type-aware-require .fallowrc typeAware.require
REMOVED
  if [ "$failed" = true ]; then exit 2; fi
}
removed_inputs
if [ "${INPUT_COMMAND:-}" = check ]; then
  echo "::error::Fallow v4 removed command: check. Use command: dead-code. For the CLI, use \`fallow dead-code\`."
  exit 2
fi
if [ "${INPUT_COMMAND:-}" = dupes ]; then
  echo "::error::Fallow v4 removed command: dupes. Use command: duplication. For the CLI, use \`fallow duplication\`."
  exit 2
fi
