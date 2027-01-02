#!/usr/bin/env bash
# Build one release leg. TARGET is the triple, VARIANT names the change.
source .github/probe/lib.sh
CARGO=(cargo build)
if [ "$TARGET" = aarch64-unknown-linux-musl ]; then CARGO=(cargo zigbuild); fi
if [ "$TARGET" = aarch64-unknown-linux-gnu ] && [ "$VARIANT" != native ]; then
  export CARGO_BUILD_JOBS=1
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
fi
RELEASE=(--release --target "$TARGET" --config target/pgo-profile/pgo.toml --timings)
FOUR=(-p fallow-cli -p fallow-lsp -p fallow-mcp -p fallow-multicall)

link_jobs=()
case "$TARGET" in *-apple-darwin | aarch64-unknown-linux-musl) link_jobs=(-j 1) ;; esac
if [ "$VARIANT" = j3 ]; then link_jobs=(-j 2); fi

# The option goes in the rustflags of every rustc call, as a release leg would
# set it. Both cargo calls then have the same flags.
if [ "$VARIANT" = outliner-leg ]; then
  option="'-Cllvm-args=-enable-machine-outliner=never'"
  if grep -q '^rustflags' target/pgo-profile/pgo.toml; then
    sed "s|^rustflags = \\[|&$option, |" target/pgo-profile/pgo.toml > target/pgo-profile/new.toml
  else
    printf '[target.%s]\nrustflags = [%s]\n' "$TARGET" "$option" > target/pgo-profile/new.toml
  fi
  mv target/pgo-profile/new.toml target/pgo-profile/pgo.toml
  cat target/pgo-profile/pgo.toml
fi

provider() {
  "${CARGO[@]}" --locked --manifest-path tools/similar-code-sidecar/Cargo.toml --target-dir "$1" --release --target "$TARGET"
}

mark total start
case "$VARIANT" in
  j2)
    step one "${CARGO[@]}" "${RELEASE[@]}" "${FOUR[@]}" --bin fallow-lsp --bin fallow-mcp --bin fallow-multicall
    ;;
  opt-*)
    step first "${CARGO[@]}" "${RELEASE[@]}" -p fallow-multicall
    ;;
  cause)
    # -Ztime-passes prints the time and the memory of each pass of the link.
    step one env RUSTC_BOOTSTRAP=1 cargo rustc "${RELEASE[@]}" -p fallow-multicall -- -Ztime-passes
    ;;
  outliner-off)
    # The link generates the machine code of every crate, so the option is
    # only on the last rustc call.
    step one cargo rustc "${RELEASE[@]}" -p fallow-multicall -- -Cllvm-args=-enable-machine-outliner=never
    ;;
  split-b)
    step one "${CARGO[@]}" "${RELEASE[@]}" "${FOUR[@]}" --bin fallow-lsp --bin fallow-mcp
    ;;
  *)
    if [ "$VARIANT" = j5 ]; then
      # The build directory lock of cargo blocks a second build in one target
      # directory, so the background build has its own.
      (
        until grep -q 'Compiling fallow-multicall v' "$OUT/first.log" 2>/dev/null; do sleep 1; done
        mark provider start
        { time provider target/provider; } > "$OUT/provider.log" 2>&1
        mark provider end
      ) &
      background=$!
    fi
    step first "${CARGO[@]}" "${RELEASE[@]}" -p fallow-multicall
    step second "${CARGO[@]}" "${RELEASE[@]}" "${FOUR[@]}" --bin fallow-lsp --bin fallow-mcp ${link_jobs[@]+"${link_jobs[@]}"}
    grep -E '^ +Compiling ' "$OUT/second.log" | grep -vE '^ +Compiling fallow-(lsp|mcp) v' > "$OUT/recompiled.txt" || true
    echo "crates compiled again: $(wc -l < "$OUT/recompiled.txt")"
    ;;
esac
case "$VARIANT" in
  split-b | cause | outliner-off | opt-*) ;;
  j5)
    wait "$background"
    cp "target/provider/$TARGET/release/fallow-similar-code" "target/$TARGET/release/"
    ;;
  *) step provider provider target ;;
esac
mark total end
sums
