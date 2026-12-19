#!/usr/bin/env bash
# Usage: run-inspect.sh <runs> <rounds> <commit>... Counts `stable_inspect_file_evidence_bundle_json`.
set -euo pipefail
probe=$PWD/.github/probe; runs=$1; rounds=$2; shift 2
out=$PWD/probe-out; mkdir -p "$out/bin"
git worktree add -q --detach "$PWD/../src" "$1"
pushd ../src
export CARGO_TARGET_DIR=$PWD/../probe-target RUSTFLAGS="-C debuginfo=1 -C strip=none" CARGO_PROFILE_BENCH_STRIP=none
for c in "$@"; do
  git checkout -q --detach "$c"
  ex=crates/benchmarks/examples; mkdir -p "$ex"; cp "$probe/cg.inc" "$ex/zz_cg.inc"
  sed -e 's/^criterion_main!(benches);$//' -e 's#^mod support;$#\#[path = "../benches/support/mod.rs"] mod support;#' crates/benchmarks/benches/programmatic_stable.rs > "$ex/zz_inspect.rs"
  cat >> "$ex/zz_inspect.rs" <<'RS'
mod cg { include!("zz_cg.inc"); }
fn main() {
    let n: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    let input = create_inspect_project();
    for i in 0..n + 5 {
        let result = cg::measured(&format!("run{i}"), || {
            benchmark_inspect_file_evidence_bundle_json(&input.root, bench_threads(), &input.corpus)
        });
        assert_eq!(result.1, INSPECT_CHILD_CALL_COUNT);
    }
}
RS
  s=$SECONDS
  cargo build --locked --profile bench -p fallow-benchmarks --example zz_inspect > "$out/build-$c.log" 2>&1 || { grep -A12 '^error' "$out/build-$c.log" | head -60; exit 1; }
  cp ../probe-target/release/examples/zz_inspect "$out/bin/$c"; echo "built $c in $((SECONDS - s))s"
  rm "$ex/zz_inspect.rs" "$ex/zz_cg.inc"
done
popd
export RAYON_NUM_THREADS=1
one() { # commit runs round extra
  local d; d=$(mktemp -d); valgrind --tool=callgrind ${4:-} --callgrind-out-file="$d/c" "$out/bin/$1" "$2" > "$d/log" 2>&1 || { tail -20 "$d/log"; exit 1; }
  perl "$probe/sum.pl" "$1" inspect "$3" "$d"/c.* | tee -a "$out/counts.txt"
  rm -r "$d"
}
for r in $(seq "$rounds"); do for c in "$@"; do one "$c" "$runs" "round$r"; done; done
for c in "$@"; do one "$c" 10 sim --cache-sim=yes; done
rm -r "$out/bin"
