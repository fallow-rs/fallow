### Fixed

- **A dependency finding points at the entry in its own `package.json` section.** When a package was also in `peerDependencies`, `overrides`, `resolutions` or `pnpm.overrides`, an unused, test-only, type-only or dev-in-production dependency finding could point at that earlier entry. The line now comes from the `dependencies`, `devDependencies` or `optionalDependencies` entry of the finding. This line is in the JSON, SARIF, CodeClimate and compact output. (Closes [#5450](https://github.com/fallow-rs/fallow/issues/5450))
