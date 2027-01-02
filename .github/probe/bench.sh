#!/usr/bin/env bash
# Compare the macOS binaries on one runner. A/A shows the noise.
set -euo pipefail
mkdir -p probe-out
chmod +x bins/*/fallow-multicall
compare() {
  node .github/scripts/pgo-compare.mjs --base "bins/probe-bin-$1/fallow-multicall" --pgo "bins/probe-bin-$2/fallow-multicall" \
    --fixtures benchmarks/fixtures/real-world --projects query,vite,astro --commands dead-code,duplication,health \
    --rounds 7 --title "$1 to $2" | tee "probe-out/compare-$1-$2.md" || echo "compare exit $?"
}
for n in 1 2; do
  compare opt-base-1 "opt-units1-$n"
  compare opt-base-1 "opt-units16-$n"
  compare "opt-units1-$n" "opt-units16-$n"
done
compare opt-units1-1 opt-units1-2
