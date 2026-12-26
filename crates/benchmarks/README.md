# Fallow Benchmark Suites (`fallow-benchmarks`)

This crate owns deterministic Criterion benchmarks that run under CodSpeed
simulation in `.github/workflows/bench.yml`.

## Realistic Monorepo Corpus (`realistic_monorepo`)

`crates/benchmarks/src/monorepo/` generates a deterministic 16-package pnpm
workspace in a local temporary directory with zero network access. The corpus
exercises real monorepo performance cliffs that flat single-package fixtures
miss:

- **Multi-package workspace graph**: 3 apps (`apps/web`, `apps/admin`,
  `apps/docs`) and 13 internal packages (`packages/*`) wired with
  `pnpm-workspace.yaml`, cross-workspace barrel re-exports, and
  `tsconfig.json` `paths` and project `references`.
- **`node_modules` pruning and bin-map scoping**: hoisted and scoped packages,
  nested `.pnpm/` store directories, root and workspace-local `.bin/` shims,
  and ignored build outputs (`dist/`, `.next/`).
- **Active framework and tooling plugins**: Next.js, Vite, Vitest, ESLint,
  Tailwind CSS, and Storybook configurations, unit tests, and story files.
- **`--production` filtering**: test-only and story-only exports that stay used
  in default mode and surface as unused in `--production` mode.
- **Duplication token-cache pressure**: non-trivial TypeScript modules with
  exact cross-package duplicate validation and response blocks (`exact` mode)
  and `minCorpusSizeForTokenCache: 1` in `.fallowrc.json`.

### Tracked Benchmarks

- `realistic_monorepo_dead_code_default`: full `dead-code` analysis in default
  mode.
- `realistic_monorepo_dead_code_production`: full `dead-code` analysis in
  `--production` mode.
- `realistic_monorepo_workspace_plugin_discovery`: workspace discovery, file walk
  with `node_modules` pruning, plugin resolution, and entry-point discovery.
- `realistic_monorepo_duplication_token_cache`: duplication detection over the
  primed on-disk token cache.

### Running Locally

Run the smoke tests to verify determinism, plugin activation, `--production`
filtering, and duplication findings:

```bash
cargo test -p fallow-benchmarks --test realistic_monorepo_smoke
```

Run the Criterion benchmark suite locally:

```bash
cargo bench -p fallow-benchmarks --bench realistic_monorepo -- --sample-size 10
```

In CI, `.github/scripts/generate-benchmark-matrix.mjs` includes
`realistic_monorepo` in the fast CodSpeed simulation matrix for `ci:perf` pull
requests and nightly `main` runs.
