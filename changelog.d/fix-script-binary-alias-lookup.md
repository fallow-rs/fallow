### Fixed

- **`fallow fix` keeps an npm alias from a catalog when a script names its binary.** For `"runner": "catalog:"`, the check now reads the catalog entry in `pnpm-workspace.yaml` or in the root `package.json` of a Bun project. Before, the plan removed a dependency that the script needs when the package was not installed.
  (Closes [#7260](https://github.com/fallow-rs/fallow/issues/7260))
- **`fallow fix` keeps an npm alias when a parent `node_modules` directory holds another package with the same name.** When the installed package is not the package that the alias installs, the check now also looks for the names of the alias and its target.
  (Closes [#7277](https://github.com/fallow-rs/fallow/issues/7277))
- **`fallow fix` reads a manifest that starts with a byte order mark for the script check.** Before, the scripts of such a workspace package and the binaries of such an installed package did not count.
