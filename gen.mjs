import fs from "fs";
const rows=JSON.parse(fs.readFileSync("matrix.json"));
const inc=rows.map(r=>"          - "+JSON.stringify({patch:"",...r})).join("\n");
fs.writeFileSync(".github/workflows/size-probe.yml",`name: Size probe
on:
  push:
    branches: [test/binary-size-probe]
permissions: {}
env:
  CARGO_TERM_COLOR: never
jobs:
  measure:
    name: \${{ matrix.name }} \${{ matrix.build }}
    strategy:
      fail-fast: false
      max-parallel: 8
      matrix:
        include:
${inc}
    defaults:
      run:
        shell: bash
    runs-on: ubuntu-24.04
    timeout-minutes: 120
    permissions:
      contents: read
    env:
      CARGO_BUILD_JOBS: '2'
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          ref: \${{ matrix.ref }}
          persist-credentials: false
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          path: _probe
          persist-credentials: false
      - uses: ./.github/actions/setup-rust
        with:
          targets: x86_64-unknown-linux-musl
          cache-key: binary-size-\${{ matrix.build }}
          save-if: 'false'
      - uses: actions/setup-node@8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce # v7.2.0
        with:
          node-version: '26'
      - name: Install size tools
        run: |
          sudo apt-get update
          sudo apt-get install -y musl-tools binutils time
          cargo install cargo-bloat --version 0.12.1 --locked
      - name: Add swap for the linker
        run: |
          sudo fallocate -l 20G /swap-ledger
          sudo chmod 600 /swap-ledger
          sudo mkswap /swap-ledger
          sudo swapon /swap-ledger
      - name: Apply the variant
        if: matrix.patch != ''
        env:
          PATCH: \${{ matrix.patch }}
        run: |
          printf '\\n%b\\n' "$PATCH" >> Cargo.toml
          git diff Cargo.toml
      - name: Measure
        env:
          CARGO_HOME: /tmp/ledger-cargo
          BUILD: \${{ matrix.build }}
        run: /usr/bin/time -v node _probe/binary-size-ledger.mjs --measure "$BUILD" --symbols 10000000
      - uses: actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9 # v7
        with:
          name: \${{ matrix.name }}-\${{ matrix.build }}
          path: \${{ matrix.build }}.json
          if-no-files-found: error
          retention-days: 3
`);
