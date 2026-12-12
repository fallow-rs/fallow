### Fixed

- **A TypeScript Vitest config that adds `fallowMutation()` now passes a type check.** The `fallow/vitest` entry typed the result as `unknown[]`. That type does not fit the `plugins` list of `defineConfig`, so `tsc` and a Vitest run with `typecheck.enabled` reported `TS2769` on the config file. The result now has a plugin type that fits the config of Vitest 4 and Vitest 5. The runtime code did not change.
