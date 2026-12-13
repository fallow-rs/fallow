### Fixed

- **An ESLint or TypeScript config in a workspace no longer hides an unused dependency of a sibling workspace.** A package that such a config names now counts as used only in the manifest of that workspace and in each manifest above it. A plugin in `compilerOptions.plugins` of a `tsconfig.json` gets the same scope. ([#6358](https://github.com/fallow-rs/fallow/issues/6358))
- **A root Prettier or Browserslist config no longer credits its packages in a workspace with its own config.** These tools read only the nearest config, so the root config does not apply to that workspace. ([#6356](https://github.com/fallow-rs/fallow/issues/6356))
- **The ESLint plugin now reads a legacy `.eslintrc` file without an extension and a YAML `.eslintrc.yml` file.** It also maps a scoped plugin name such as `@scope/name` to the package `@scope/eslint-plugin-name`, as ESLint does. Before, the packages of these configs could show as unused.
