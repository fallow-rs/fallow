# `migrate`: Config Migration

Convert Knip, jscpd and Stylelint settings to a fallow config.

## Flags

<!-- generated:flags:migrate:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--toml` | `bool` | `false` | Generate `fallow.toml` instead of JSONC |
| `--jsonc` | `bool` | `false` | Write `.fallowrc.jsonc` instead of `.fallowrc.json`. Both contain the same JSONC with comments, while `.jsonc` helps editors enable comment highlighting. By default, Fallow mirrors the source extension (`knip.jsonc` writes `.fallowrc.jsonc`; `knip.json` writes `.fallowrc.json`) |
| `--dry-run` | `bool` | `false` | Preview the generated config file without writing it |
| `--from` | `string` | - | Source config or saved baseline. Baseline conversion prints JSON to stdout |

Common global flags for this command: [`--root`](global-flags.md), [`--config`](global-flags.md).
<!-- generated:flags:migrate:end -->
Without `--jsonc` or `--toml`, fallow auto-mirrors the source extension: a `knip.jsonc` migration writes `.fallowrc.jsonc`, a `knip.json` migration writes `.fallowrc.json`.

## Detected source configs

Fallow reads the first file it can parse for each tool. It checks the files in the order below.

- Knip uses `knip.json`, `knip.jsonc`, `.knip.json` or `.knip.jsonc`.
- jscpd uses `.jscpd.json`.
- Stylelint uses `.stylelintrc` (JSON), `.stylelintrc.json`, `.stylelintrc.jsonc`, `.stylelintrc.js`, `.stylelintrc.cjs`, `.stylelintrc.mjs`, `stylelint.config.js`, `stylelint.config.cjs` or `stylelint.config.mjs`. JavaScript must export a plain object. Fallow does not execute the file.

Fallow combines the `knip` field in `package.json` with the Knip file. The file takes precedence for each top-level key. For jscpd and Stylelint, fallow uses the `jscpd` or `stylelint` field in `package.json` only if it cannot read a separate config file.

A warning names each file that fallow cannot read. Convert a JavaScript or TypeScript Knip config to `knip.json`. Convert a TypeScript or YAML Stylelint config to `.stylelintrc.json`.

Fallow still migrates other tools. If it cannot migrate any source, it exits with code 2. With `--from`, fallow reads only the file you specify.

## Examples

```bash
fallow migrate --dry-run        # preview
fallow migrate                  # auto-detect; mirrors source extension
fallow migrate --jsonc          # force .fallowrc.jsonc output
fallow migrate --toml           # output as fallow.toml
fallow migrate --from knip.jsonc
```
