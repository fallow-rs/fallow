### Fixed

- **Script analysis now credits packages from additional CLI flags, package-runner `-p` / `--package` flags, and `mise` task template `extends` chains.**
  Added CLI flag credit rules for `babel --presets`/`--plugins`, `postcss --parser`/`--syntax`/`--stringifier`, `playwright --reporter`/`--add-reporter`, `vitest --reporter`, `rollup --plugin`/`-p`/`--configPlugin`, and `remark --use`/`-u` (excluding built-in Playwright and Vitest reporter names).
  Package-runner flags (`-p` / `--package`) on `npx`, `bunx`, `bun x`, `pnpx`, `pnpm dlx`, `npm exec`, `yarn dlx`, `vp exec`, `vpx`, and `nubx` now credit the declared package, and the `mise` plugin now follows `[task_templates]` `extends` chains.
  (Closes [#6769](https://github.com/fallow-rs/fallow/issues/6769))
