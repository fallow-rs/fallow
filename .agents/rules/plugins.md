---
paths:
  - "crates/core/src/plugins/**"
  - "crates/config/src/external_plugin/**"
---

# Plugin system

Built-in plugins implement the `Plugin` trait with enablers (package.json detection), static patterns, and optional `resolve_config()` for AST-based config parsing. `npm/fallow/capabilities.json` (`plugins.count` and `plugins.names`) is the source of the plugin count and the plugin list. Do not copy the count into this file.

## Rich config parsing

- **ESLint**: Legacy plugin/extends/parser short-name resolution (top-level AND inside `overrides[*]`), flat config plugin keys, JSON config, shared config following (reads imported config packages' entry points one level deep to discover peer deps), relative-path `extends` chain following (`./config/base.js`, `../shared/eslintrc.json`) with cycle protection and depth cap, settings["import/resolver"] (string/array/object formats)
- **Vite**: rollupOptions.input (top-level `build` and each `environments.<name>.build`), lib.entry, optimizeDeps include/exclude, ssr.external/noExternal, package replacements of regex `resolve.alias` entries
- **Jest**: preset, setupFiles, globalSetup/Teardown, moduleNameMapper (`<rootDir>` file targets and package targets), testMatch, transform, reporters, testEnvironment, watchPlugins, resolver, snapshotSerializers, testRunner, runner, JSON config
- **Storybook**: addons, framework (string/object), stories, core.builder, typescript.reactDocgen
- **Tailwind**: content globs, plugins (require/strings), presets
- **Webpack**: entry (string/array/object/descriptor with context), resolve.alias mappings, plugins require(), externals, module.rules loader extraction
- **TypeScript**: extends (string/array TS 5.0+), compilerOptions.types → @types/*, jsxImportSource, plugins, references, JSONC
- **Babel**: presets/plugins with short-name resolution, extends, JSON/.babelrc
- **Rollup**: input entries, external deps
- **Electron**: electron-vite `main` / `preload` / `renderer` `build.rollupOptions.input` (string/array/object forms, path-helper calls resolved) seeded as entry points relative to `electron.vite.config.*`, so multi-window renderer HTML entries keep their `<script src>` trees reachable; static main/preload globs cover `{ts,tsx,js,jsx,mts,mjs}`
- **Playwright**: `globalSetup` / `globalTeardown` and custom `reporter` paths (each branch of `a ? x : y`, `a || x`, `a ?? x`) credited as loaded modules with their default export used; reporter package names credited; `webServer.command` (object or array form, with `cwd`) analyzed for packages and entry files; `testDir` / `testMatch` of the top level and each `projects[]` element turned into test entry patterns, with `defineConfig(a, b, ...)` merge order; named `playwright.<name>.config.*` configs and configs passed with `--config` / `-c` in package scripts
- **PostCSS**: plugins (object keys, require() calls, string arrays)
- **Prettier**: plugins array (JSON/.prettierrc and JS configs)
- **Nuxt**: modules, css, plugins, extends, postcss plugins; path aliases (`~`, `~~`, `#shared`)
- **Drizzle**: schema field (string/array/glob/directory → entry points), out directory
- **Angular**: angular.json projects.*.architect.build.options → entry points; peer dep awareness
- **Vitest**: test.include, setupFiles, globalSetup, environment, reporters, coverage.provider, typecheck.checker, browser.provider; projects[*] nested extraction
- **Stryker**: documented default `stryker.conf.{json,js,mjs,cjs}` / `stryker.config.{json,js,mjs,cjs}` configs plus fallow-compatible `jsonc` and `ts` variants stay alive at the root or inside workspaces; static imports/requires are credited; `plugins` / `appendPlugins` credit explicit package names; `checkers: ["typescript"]` credits `@stryker-mutator/typescript-checker`; known `testRunner` short names credit their runner packages
- **Nx**: project.json targets.*.executor → deps; targets.*.options.{main, browser, styles, scripts, tsConfig} → entry points; targets.*.options.stylePreprocessorOptions.includePaths → SCSS include paths (with `{projectRoot}`/`{workspaceRoot}` token expansion)
- **Prisma**: `generator { provider = "..." }` extraction from default `schema.prisma` / `prisma/schema.prisma` files and the multi-file `prisma/schema/*.prisma` layout; credits custom-generator npm packages; skips `datasource` providers, shell-command form (`node ./gen.js`), relative-path form, and commented-out providers. Custom schema paths configured via `prisma.config.ts`'s `schema` field are out of scope (filesystem fallback is non-recursive); users with non-canonical layouts fall back to `ignoreDependencies`.
- **AdonisJS**: v5 `.adonisrc.json` (`preloads`, `providers`, `commands`, `aceProviders` mixed string / `{ file, environment }` forms; `aliases` → path-alias table; `metaFiles[].pattern` → always-used; `types` declarations). v6 / v7 `adonisrc.ts` (walks `defineConfig({...})` for thunk-wrapped `() => import('SPEC')` in `preloads` / `providers` / `commands`, `directories.*` overrides → extra entry patterns, project `package.json#imports` → Node subpath path aliases). `@ioc:` v5 IoC virtual import prefix suppresses `unlisted-dependency` for runtime-resolved container imports.
- **Fumadocs**: activates on `fumadocs-mdx`, `fumadocs-core`, `fumadocs-ui`, or a root/workspace `source.config.{ts,tsx,js,jsx,mts,mjs,cts,cjs}` file. Keeps `source.config.*` and generated `.source/**/*.{ts,tsx,js,jsx,mts,mjs,cts,cjs}` modules alive, traverses the hidden `.source` directory when active, suppresses `fumadocs-mdx:*` virtual imports, credits packages imported by `source.config.*`, and extracts literal `dir` values from `defineCollections`, `defineDocs`, and direct `defineConfig({ collections })` object entries as Markdown/MDX/JSON/YAML content roots.
- **Oxlint**: parses `.oxlintrc.json`, `.oxlintrc.jsonc`, `oxlint.json`, `oxlint.config.ts`, and `oxlint.config.mts`; `jsPlugins` string entries, tuple first-elements, and alias-object specifier values are credited as npm dependencies; relative/absolute plugin paths are recorded as support setup files; built-in Oxlint plugin names are ignored for dependency credit.
- **Oxfmt**: keeps `.oxfmtrc.{json,jsonc}` and `oxfmt.config.{ts,mts,cts,js,mjs,cjs}` alive at the root or inside workspaces; credits static package imports from TypeScript configs (usually `defineConfig` from `oxfmt` itself); treats `oxfmt` as a tooling dependency. Oxfmt configs carry formatting options only (no plugins, extends, or presets), so there is nothing else to extract. The `fmt` block of a Vite+ `vite.config.*` holds options only, so nothing reads it.
- **Vite+**: activates on a `vite-plus` dependency or on a root `vite.config.*` that imports `vite-plus`. Reads `pack.entry` (one tsdown config or an array of them; string, array or object map) as runtime entry points, and the `lint` block as an Oxlint config through `oxlint::credit_oxlint_config`. The `vite-plus` dependency also enables the Vitest plugin, which reads the `test` block. The script layer reads the `staged` and `run.tasks` commands, the `.vite-hooks/` scripts, and the `vp`, `vpr` and `vpx` binaries (`crates/core/src/scripts/vite_plus.rs`).
- **Paraglide JS**: activates on `@inlang/paraglide-js`. Keeps `paraglide.config.{js,mjs,ts,cjs}` alive inside any `*.inlang` project directory, at the root or inside workspaces. The Vite plugin reads a static `project` option of the named `paraglideVitePlugin` export through `paraglide::credit_vite_project`, resolved against the Vite `root` option or the config directory, so a project directory without the `.inlang` suffix also keeps its config file. A Vite config is not tooling evidence for Paraglide JS. Credits package imports of the config file, and each package that the `modules` list of `settings.json` loads from a `node_modules` path component, for `project.inlang/settings.json` and for each known project directory. Treats `@inlang/paraglide-js` as a tooling dependency. A dynamic `project` value, a `--project` flag of `paraglide-js compile` that names a directory without the `.inlang` suffix, and other bundler plugins stay unread.
- **Wuchale**: keeps documented `wuchale.config.js` files alive at the root or inside workspaces; credits package imports/requires from those config files; treats `wuchale` and `@wuchale/vite-plugin` as tooling dependencies; and follows static `configFile` values passed to `@wuchale/vite-plugin` in `vite.config.*` only when they point at JavaScript config modules. Dynamic values and unsupported `wuchale.config.ts` files remain reportable.

## Plugin trait extensions
- `path_aliases()` for framework-specific alias resolution (Nuxt `~/`, Next.js `@/`)
- `virtual_module_prefixes()` for framework virtual modules (Docusaurus `@theme/`, `@docusaurus/`)
- `virtual_module_package()` for the package behind a plugin's virtual and generated modules (SvelteKit `$app/`, `./$types` -> `@sveltejs/kit`)
- `virtual_package_suffixes()` for framework virtual package conventions. Matches as `ends_with` on the extracted package name, suppressing `unlisted-dependency` reports for matching specifiers. No built-in plugin declares a suffix since issue #2226 (Vitest dropped `/__mocks__`, so a literal `X/__mocks__` import reports as unlisted under both Jest and Vitest); the capability stays available to external plugins.

## External plugins
Standalone definitions in JSONC/JSON/TOML or inline via `framework` config field. Discovered from `plugins` config, `.fallow/plugins/`, and `fallow-plugin-*` files. See `docs/plugin-authoring.md`.
