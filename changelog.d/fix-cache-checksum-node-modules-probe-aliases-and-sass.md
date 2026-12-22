### Fixed

- **A damaged cache file no longer changes the findings.** `cache.bin` and `graph-cache.bin` now carry a checksum of their content. When one bit differs, fallow ignores the file and analyzes the project again. The first run after the upgrade rebuilds both files.
- **A new package link in `node_modules` now invalidates the graph cache.** After `npm link`, `yarn link` or a manual `ln -s`, a warm run gave the findings from before the link, because these commands change no lockfile.
- **`fallow fix` keeps a dependency whose binary a package script names.** A script such as `custom-runner acme-build` runs the binary through a wrapper that fallow does not know. The entry has the skip reason `low_confidence_off_graph` and names the script.
- **An exact bundler alias no longer matches subpaths of its package.** `react$` and `/^react$/` match `react` and not `react/jsx-runtime`, also when no manifest declares the package.
- **An alias from one package to another now resolves to the replacement package.** With `react: "@acme/shim"`, an import from `react` uses the exports of the workspace package `@acme/shim`. A Vitest `test.alias` entry of this kind no longer gives an unlisted dependency.
- **Sass `pkg:` and `~` imports now credit the package.** `@use "pkg:bootstrap/scss/functions"` and `@import "~bootstrap/scss/functions"` gave an unlisted or unresolved import, and an unused `bootstrap`. A webpack `~@/styles/a` import now also follows the `@` alias.
