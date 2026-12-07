### Fixed

- **Fallow now checks catalog files before it reads them.** When a manifest uses a `catalog:` dependency spec, script analysis reads `pnpm-workspace.yaml` or the root `package.json`. Before this fix, Fallow did not check the file, so a named pipe blocked the run. A link to a large file could use all memory, and Fallow read links outside the project. Fallow now reads only a regular file inside the project within the standard size limit, and otherwise ignores the catalog for npm-alias credit. `fallow init` applies the same checks when it reads `pnpm-workspace.yaml`.
- **The `mutation_inspect` MCP tool now refuses a `mutant_id` that starts with `-`.** Before this fix, the server passed the ID to the CLI as a positional argument, so the CLI could parse it as a flag. Mutant IDs never start with `-`.

(Related to [#4259](https://github.com/fallow-rs/fallow/issues/4259))
