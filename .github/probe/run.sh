#!/usr/bin/env bash
# Usage: run.sh <runs10> <runs100> <rounds> <commit>... Builds each commit, then alternates the builds.
set -euo pipefail
probe=$PWD/.github/probe; runs10=$1; runs100=$2; rounds=$3; shift 3
out=$PWD/probe-out; mkdir -p "$out/bin"
git worktree add -q --detach "$PWD/../src" "$1"
pushd ../src
export CARGO_TARGET_DIR=$PWD/../probe-target RUSTFLAGS="-C debuginfo=1 -C strip=none" CARGO_PROFILE_BENCH_STRIP=none
for c in "$@"; do
  git checkout -q --detach "$c"
  mkdir -p crates/core/examples
  cp "$probe/zz_pipeline.rs" crates/core/examples/; cp "$probe/cg.inc" crates/core/examples/zz_cg.inc
  s=$SECONDS
  cargo build --locked --profile bench -p fallow-core --example zz_pipeline > "$out/build-$c.log" 2>&1 || { tail -40 "$out/build-$c.log"; exit 1; }
  cp ../probe-target/release/examples/zz_pipeline "$out/bin/$c"
  rustc -V; echo "built $c in $((SECONDS - s))s"
  rm -r crates/core/examples/zz_pipeline.rs crates/core/examples/zz_cg.inc
done
popd
export RAYON_NUM_THREADS=1
one() { # commit files runs round extra
  local d; d=$(mktemp -d); valgrind --tool=callgrind ${5:-} --callgrind-out-file="$d/c" "$out/bin/$1" "$2" "$3" > "$d/log" 2>&1 || { tail -20 "$d/log"; exit 1; }
  perl "$probe/sum.pl" "$1" "files$2" "$4" "$d"/c.* | tee -a "$out/counts.txt"
  if [ "$4" = round1 ]; then callgrind_annotate --auto=no --threshold=99.9 "$d/c.15" > "$out/self-$1-$2.txt"; callgrind_annotate --inclusive=yes --auto=no --threshold=100 "$d/c.15" > "$out/incl-$1-$2.txt"; fi
  rm -r "$d"
}
for r in $(seq "$rounds"); do for c in "$@"; do one "$c" 10 "$runs10" "round$r"; one "$c" 100 "$runs100" "round$r"; done; done
[ -z "${SIM:-}" ] || for c in "$@"; do one "$c" 10 10 sim --cache-sim=yes; one "$c" 100 10 sim --cache-sim=yes; done
rm -r "$out/bin"
