#!/usr/bin/env bash
# Compare both binaries on one runner, five times. Each time has an A/A run,
# which shows the noise of the runner.
set -euo pipefail
mkdir -p probe-out bins/copy
chmod +x bins/*/fallow-*
cp bins/with/fallow-multicall bins/copy/fallow-multicall
sha256sum bins/*/fallow-multicall | tee probe-out/sha.txt
lscpu > probe-out/host.txt
perf=()
if perf stat -e instructions:u true >/dev/null 2>&1; then perf=(--perf); fi
compare() {
  node .github/scripts/pgo-compare.mjs --base bins/with/fallow-multicall --pgo "bins/$1/fallow-multicall" \
    --fixtures benchmarks/fixtures/real-world --projects query,vite,astro --commands dead-code,duplication,health \
    --rounds 7 ${perf[@]+"${perf[@]}"} --title "$1 $2" | tee "probe-out/compare-$1-$2.md" || echo "exit $?"
}
for n in 1 2 3 4 5; do
  compare copy "$n"
  compare without "$n"
done
