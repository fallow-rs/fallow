### Added

- **Project-scope agent gates support `--local-only` and `FALLOW_GATE_LOCAL_ONLY=1`.**
  `fallow setup hooks install --target agent --local-only` and
  `fallow setup agent install --local-only` write `GATE_LOCAL_ONLY='1'` into the
  project-scope `fallow-gate.sh` script. The gate then runs only the project's
  own `node_modules/.bin/fallow` or Yarn Plug'n'Play install, never falls back
  to `fallow` on `PATH` or `npx --no-install`, and exits 2 with a package
  manager install hint when the local launcher is missing or fails the
  `--version` probe. `jq` stays allowed as a JSON reader, `--local-only` works
  alongside `--strict`, a reinstall keeps the setting until `--no-local-only`,
  and project-scope gates now check Yarn Plug'n'Play before `PATH` fallback.
  (Closes [#7580](https://github.com/fallow-rs/fallow/issues/7580))
