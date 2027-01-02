# Shared functions of the probe scripts. Each cargo call keeps its log, its
# times, its timings report and the unit hashes in build/.
set -euo pipefail
OUT="$PWD/probe-out"
mkdir -p "$OUT"
export CARGO_TERM_COLOR=never
TIMEFORMAT='%R %U %S'
bash .github/probe/sample.sh "$OUT/memory.txt" &
SAMPLER=$!
trap 'kill "$SAMPLER" 2>/dev/null || true' EXIT
{
  uname -a
  rustc -vV
  cargo -V
  getconf _NPROCESSORS_ONLN 2>/dev/null || nproc
  sysctl -n machdep.cpu.brand_string hw.memsize hw.ncpu hw.perflevel0.physicalcpu 2>/dev/null || true
  grep -m1 'model name' /proc/cpuinfo 2>/dev/null || true
  lscpu 2>/dev/null | grep -E 'Model name|MHz' || true
  grep MemTotal /proc/meminfo 2>/dev/null || true
} > "$OUT/host.txt" 2>&1 || true

mark() { echo "$1 $2 $(date +%s)" | tee -a "$OUT/marks.txt"; }

# step <label> <command...>
step() {
  local label="$1"
  shift
  mark "$label" start
  { time "$@" 2>&1; } 2> "$OUT/$label.time" | node .github/scripts/pgo-build-log.mjs "$OUT/$label.log"
  mark "$label" end
  echo "$label real/user/sys: $(cat "$OUT/$label.time")"
  cp target/cargo-timings/cargo-timing.html "$OUT/$label.timings.html" 2>/dev/null || true
  # Cargo 1.100 keeps each unit in build/<package>/<hash>.
  (cd "target/$TARGET/release/build" && find . -mindepth 2 -maxdepth 4 | sort) > "$OUT/$label.units.txt"
}

sums() {
  (
    cd "target/$TARGET/release"
    for bin in fallow-multicall fallow-lsp fallow-mcp fallow-similar-code; do
      for file in "$bin" "$bin.exe"; do
        [ -f "$file" ] || continue
        echo "$(wc -c < "$file" | tr -d ' ') $(openssl dgst -sha256 "$file" | sed 's/.*= //') $file"
      done
    done
  ) | tee "$OUT/binaries.txt"
}
