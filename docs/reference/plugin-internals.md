# Plugin internals

Use this reference for built-in framework plugins, external plugin loading, and
plugin activation.

## Ownership

- `crates/core/src/plugins/`: built-in framework and tool behavior.
- `crates/config/src/external_plugin/`: external plugin schema and loading.
- `crates/config/src/config/`: plugin configuration and resolution.
- `crates/core/src/plugins/registry/`: built-in registry and activation
  predicates.
- `crates/engine/src/plugins.rs`: public facade and external plugin inspection.
- `plugin-schema.json`: generated public schema for external plugins.
- `docs/plugin-authoring.md`: contributor workflow for authoring plugins.

## Bundled definitions

Put each bundled definition in `crates/core/src/plugins/bundled/<name>.json`.
Use the fields in `plugin-schema.json` and supply `enablers` or `detection`.
The build script embeds the files in file name order. The registry parses
them once with `ExternalPluginDef`.

Rust plugins reserve their names. The tests reject a bundled name that
duplicates a Rust plugin or another bundled definition. A project plugin
with the same name replaces the entire bundled definition before activation.
Fallow reports the replacement once, even if the project plugin stays inactive.

## Discovery and activation

Plugins may contribute entry points, always-used files, used exports, tooling
dependencies, config patterns, manifest-derived entries, and detection rules.
Activation must be derived from explicit project evidence such as a dependency,
config file, or declared combinator.

A plugin's tooling dependencies credit an unused devDependency only with
evidence that the project runs the tool: a file that the plugin's config or
always-used patterns match, its config key in package.json, or a script, CI
workflow or git hook that invokes one of its tooling dependencies or exact
enablers. `crates/core/src/plugins/registry/tooling_evidence.rs` records the
config side per plugin, and `crates/core/src/scripts/hooks.rs` adds hook
commands to the script-used set. The root run probes the package root first,
then the plugin config search roots, so a config file in a workspace package
credits a tool that only the root manifest declares. The search roots resolve
against the in-memory candidate index of the discovery walk, so the walk also
captures the literal always-used file names of a plugin with tooling
dependencies, such as `.c8rc.json`. The filesystem probe stays only for a
directory that the walk does not enter, such as `.husky`, and only when that
directory exists. Production mode skips the search roots, because it turns the
unused devDependency check off. Activation is not evidence, because a declared
package activates the plugin. The unlisted-dependency and
`dev-dependencies-in-production` checks still read every declared tooling
dependency, and so do production dependencies.

When only the project's `ignorePatterns` excludes a plugin config, the
discovery walk keeps the config outside the analyzed source set. The plugin
can still credit packages that the config references or requires. Its entry
points, aliases, diagnostics, dependency providers and JSX rules stay out of
the result. Source configs still participate in plugin path matching.
Non-source configs stay in the candidate index and do not add search roots.
Production mode probes configs on disk and does not use this index.

An import of a virtual module or a generated module is a use of the package
whose build provides it. A plugin names that package with
`Plugin::virtual_module_package`. For SvelteKit, an import of `$app/*`,
`$env/*`, `$service-worker` or a relative `./$types` credits `@sveltejs/kit`,
also when the project has no `svelte.config.js`. The credit applies only in
the package where the plugin is active, and it goes to the nearest manifest of
the importing file that declares the package, as for a real import. A match
hides an unused package, so `VirtualModuleProviderRule::matches` is narrower
than the unresolved-import filter. `--trace-dependency` reports the credit
with the `virtual-module-import` reason, the first importing file in path
order and the imported specifier.

`--trace-dependency` gives a credit for each route by which the
unused-dependency check keeps a declared name. A name that a config result
credits keeps a `DependencyReference` with the plugin and the config path.
The trace names it with the `config-reference` reason. A name that only one
manifest credits gets the credit only when that manifest declares the name.
The trace reads the same manifests as the check: it skips a workspace
manifest that `ignorePatterns` excludes, and it ignores a byte order mark.
The Iconify scan and the inline loader scan run after the plugin stage. The
analysis hands their names to the trace through
`AnalysisResults::analysis_dependency_credits`. When you add a route to
`collect_unused_for_category` or to the plugin-referenced set, add its trace
credit too. `the_trace_agrees_with_the_report_for_every_declared_dependency`
checks one fixture for each route.

Framework-specific AST interpretation belongs in a built-in plugin. Portable
declarative behavior belongs in the external plugin contract.

## Invariants

- Detection must not activate on an unrelated package or same-named local
  symbol.
- Normalize paths before matching and keep workspace scope explicit.
- Seeded entries must still pass normal discovery and extension rules.
- Plugin output is additive. One malformed external plugin must produce a
  useful configuration error without corrupting unrelated built-ins.
- Generated schema and examples must move with external plugin fields.
- Do not document volatile built-in plugin counts as architecture.
- A plugin that reads a file at a path from a config keeps the read inside
  the project root. See [Files read from config paths](#files-read-from-config-paths).

## Markdown sources

A built-in plugin can return a package-relative glob and a dialect from
`Plugin::markdown_sources`. The registry checks activation before the walk.
At this stage, a plugin can use package data, scripts and files on disk.
The list of discovered files is empty.

Only a matching `.md` file becomes a source. The nearest package takes
precedence. If two rules in that package match, the first rule in registry
order wins. The usual ignore rules apply. Fallow skips pages over 1 MiB and
reports the path in the workspace diagnostics.

Fallow treats each page as an entry point. Its imports count as uses, and
Fallow does not report its exports. Dead code and duplication use the same
dialect. `VueScriptBlocks` selects `<script>` and `<script setup>` blocks.
`Mdx` selects top-level MDX statements. Both ignore fenced examples.

Docusaurus selects `.md` pages under its content roots, including localized
and versioned content. If `markdown.format` is `md` or `detect`, Fallow skips
these pages. Fallow uses the site format and does not read page overrides
from the front matter. The site package supplies the dependencies for pages
in a sibling directory. Other Markdown files stay outside the source set.

## File probes in a workspace run

The registry runs the plugins one time for each workspace package. A large
monorepo has hundreds of packages, and each run probes the same config names.
Most of those names do not exist. A plugin that probes a fixed name uses the
helpers of `crates/core/src/discover/project_read.rs`:

- `is_probed_file`, `is_probed_dir` and `probed_exists` replace
  `Path::is_file`, `Path::is_dir` and `Path::exists`.
- `read_project_file` reads a project file inside the read scope. It also
  reads a file of a pnpm or Bun global store package that a `node_modules`
  link of the project leads to. `crates/io/src/global_store.rs` recognizes such
  a package by the store layout. A link to any other place outside the scope
  counts as a missing file.

The plugin stage and the script stage each open a `ListingScope`. In a scope,
a thread lists a directory one time, and a name that the listing does not
have needs no `stat` call. A listed name that differs only in letter case,
or a directory with a name that is not ASCII, goes to the file system,
because a file system can ignore case or the Unicode form of a name. Each
scope starts a new epoch, so a stage does not use the listing of an earlier
stage. Outside a scope, each probe asks the file system.

A text check can skip the parse of a config when the config cannot have the
key that the reader looks for. An escape can spell a key without its text, so
the check keeps each file that has a backslash (`\u` in JSON). Each such
check has a test with an escaped key.

## Project-root files of a workspace tool

A workspace run prefixes the `always_used` patterns of a plugin with the path
of the workspace package. Some tools read a config file at the project root,
but only a workspace package declares the tool. For example, Directus starts
`pm2-runtime start ecosystem.config.cjs` from a root container script, and
only `api/package.json` declares `pm2`. `Plugin::project_root_always_used`
holds the patterns for this case. The registry stores them in
`AggregatedPluginResult::project_root_always_used`, and
`apply_workspace_prefix` does not change them. Discovery matches them with
the other always-used patterns. A `used_exports` rule with the same pattern
also keeps its path. A PM2 config file in a sibling workspace that does not
declare the tool stays unused. The Liveblocks plugin uses this hook with a
`**/` pattern, because a shared package often declares the Liveblocks packages
and each app holds a config file.

## Files that a tool selects by their source

A glob of a tool config can match more files than the tool uses. For example,
the default glob of Figma Code Connect matches each `.tsx` file, and the tool
keeps the files with a `figma.connect()` call. The plugin stage runs beside the
parse, so a plugin cannot see the calls, and it must not read or parse each
matched file. The plugin returns a `MarkedFileRule` (`plugins/marked_files.rs`)
in `PluginResult::marked_files`. `discover_marked_entry_points` applies the rule
to the parsed modules and gives support entries. It compares the end of each
callee path in `ModuleInfo::callee_uses`, so `figma['connect']()` counts and
`get().figma.connect()` does not. It reads only the files with a template name.

The entry points then depend on the text of source files. The in-memory base of
`fallow audit` reuses the entry points of the head, so it stops when a changed
file gains or loses such a call.

## An active plugin is not a bundled-app signal

Do not use an active bundler or framework plugin as proof that a project is a
bundled application. The `rollup` and `tsup` plugins activate from a bare
`devDependencies` name, and many published libraries carry these names. A
rule that changes its behavior for "bundled apps" on this signal also changes
it for the libraries it must protect. The `private: true` field alone does not
help either: a private Node service that deploys with `npm ci --omit=dev`
needs its runtime packages in `dependencies`.

A plugin can still give a rule a narrow fact. For example,
`dev-dependencies-in-production` reads the tooling dependencies that each
active plugin declares, so a framework package that the plugin owns does not
report. Tooling credits suppress only those named packages, not the whole
project.

The per-plugin declaration for self-contained production output is
`ProductionOutputBundling` in `crates/core/src/plugins/production_output.rs`.
Each plugin records its verdict scoped to the package root (`""` for the root
project, or the workspace prefix for a workspace package) from the manifest and
config it already parses. Within one `(scope, plugin)`, `ExternalRuntime`
overrides `SelfContained`, and any non-`vite` `ExternalRuntime` vetoes the
exemption across plugins in that scope. The default answer (`Unknown`) keeps
the strict check active, so plugins that do not answer change nothing.
`find_dev_dependencies_in_production` skips a private root package only when it
declares no `main`, `module`, `exports`, or `bin` entry, has no independent
Node/Bun/Deno start script, has
`AggregatedPluginResult::has_self_contained_production_output("") == true`, and
has no package script or Dockerfile (under `root`, `config`, `docker`,
`deploy`, or `.docker`) that runs a production-only install (`--prod`,
`--production`, or `--omit=dev`). When a higher-level framework plugin is
active in the same scope as `vite`, `vite` stands down so that framework owns
the verdict.

## Config facts for each plugin

A plugin with more detail also has its own section in this file.

- **ESLint**: legacy short names of `extends`, `plugins` and `parser` resolve at the top level and inside `overrides[*]`.
  - The `extends`, `plugins` and `config` calls of a `FlatCompat` instance use the same name rules.
  - Flat config plugin keys, JSON configs and `settings["import/resolver"]` (string, array and object forms) are read.
  - `parserOptions.parser` (one package, or a map by `<script lang>`), the map of `parserOptions.templateTokenizer` and the inline presets and plugins of `parserOptions.babelOptions` are read, at the top level, in `overrides[*]` and in `languageOptions`. A `babelOptions.configFile` is not followed.
  - An imported shared config is followed one level deep, to find its peer dependencies. Its `settings` and `parserOptions` are not read.
  - Relative `extends` chains, such as `./config/base.js`, are followed with cycle protection and a depth limit.
- **Vite**: the plugin reads these keys:
  - `rollupOptions.input` of the top-level `build` and of each `environments.<name>.build`, and `lib.entry`.
  - The include and exclude lists of `optimizeDeps`, and `ssr.external` and `ssr.noExternal`.
  - `resolve.alias`. Regex entries credit their replacement packages. See "Package and exact aliases".
  - The load paths of `css.preprocessorOptions`: `loadPaths` and `includePaths` of the `scss` and `sass` blocks.
    - `sass_options` in `style_load_paths.rs` selects the Sass option from the installed major version of Vite and the `api` option. Vite 7 and later read only `loadPaths`. Vite 6 also has the legacy API with `includePaths`, and Vite 5 uses it by default. The legacy API also reads the working directory. An unknown version reads both options.
    - The same function reads the Vite options in a Vitest, Astro, Nuxt, VitePress and electron-vite config.
    - A value that the plugin cannot read, or a Sass importer, sets `has_unknown_dirs`. The paragraph about `apply_config_load_paths` in the detection reference describes its effect.
- **Jest**: the plugin reads `preset`, `setupFiles`, `globalSetup`, `globalTeardown` and `testMatch`, also from a JSON config.
  - `moduleNameMapper` gives `<rootDir>` file targets and package targets.
  - `jest_modules.rs` lists the options that name a module, such as `transform`, `reporters` and `resolver`. A `<rootDir>` or relative value is a used file. Another value is a package.
  - `jest_transform_options.rs` reads the second item of a `transform` pair and `globals["ts-jest"]`: the Babel options of `babel-jest`, the inline `babelConfig` and the `astTransformers` of `ts-jest` and `jest-preset-angular`, and the plugins and `externalHelpers` of `@swc/jest`.
- **Storybook**: `addons`, `framework` (string or object), `stories`, `core.builder` and `typescript.reactDocgen`.
  - A resolver call in `addons`, `framework` and `core.builder` names the package. Examples are `getAbsolutePath("<package>")` and `require.resolve("<package>")`.
- **Tailwind**: content globs, plugins (require/strings), presets. Tailwind 4 does not
  find `tailwind.config.*` by its name, so `tailwind_config_use.rs` finds the
  files that nothing loads. The plugin does not read them, and no config
  exemption keeps them in use. A path in a stylesheet `@config`, in a source
  file, in the `paths` of a `tsconfig` or in a tool config keeps the file in use.
  An unknown Tailwind version and `@nuxtjs/tailwindcss` keep it in use too. The
  search for a reader walks the tree only when no known stylesheet names the
  file. A base replay of `fallow audit` stops for a changed file that can name a
  config, because the replay keeps the plugin result of the head.
- **Webpack**: `entry` (string, array, object, and descriptor with a context), `plugins` `require()` calls, `externals`, and the loaders in `module.rules`.
  - `webpack_rules.rs` credits the Babel presets and plugins that the `options` or `query` of a `babel-loader` rule name.
  - `webpack_provide_plugin.rs` credits the modules that each `new ProvidePlugin(...)` call names, also inline loaders, for webpack and Rspack. A package is a used dependency, and the file of a `path.resolve(__dirname, ...)` or `path.join(__dirname, ...)` is a used file. Under `includeEntryExports`, only the export that the value names counts as used, and a value without a name uses the whole file.
  - The argument of `ProvidePlugin` is read as an object or a top-level constant of the same file. A constant from another file and an unsimplified `Object.assign()` call stay unread. So does a relative request, such as `"./shim.js"`, because webpack resolves it from each module that uses the variable. So does a path that is built with `+` or a template. `path.resolve()` without `__dirname` starts at the config directory.
  - `resolve.alias` gives path aliases. See "Package and exact aliases".
- **TypeScript**: extends (string/array TS 5.0+), compilerOptions.types → @types/*, jsxImportSource, plugins, references, the `require`, `compiler`, `transpiler` and helpers package of `ts-node` (also in an extended config; an installed config decides only the helpers package), JSONC
- **Babel**: presets/plugins with short-name resolution, extends, JSON/.babelrc
- **Rollup**: input entries, external deps
- **Electron**: electron-vite `main` / `preload` / `renderer` `build.rollupOptions.input` (string/array/object forms, path-helper calls resolved) seeded as entry points relative to `electron.vite.config.*`, so multi-window renderer HTML entries keep their `<script src>` trees reachable; static main/preload globs cover `{ts,tsx,js,jsx,mts,mjs}`
- **Playwright**: `globalSetup` / `globalTeardown` and custom `reporter` paths (each branch of `a ? x : y`, `a || x`, `a ?? x`) credited as loaded modules with their default export used; reporter package names credited; `webServer.command` (object or array form, with `cwd`) analyzed for packages and entry files; `testDir` / `testMatch` of the top level and each `projects[]` element turned into test entry patterns, with `defineConfig(a, b, ...)` merge order; named `playwright.<name>.config.*` configs and configs passed with `--config` / `-c` in package scripts
- **PostCSS**: `parser`, `syntax`, `stringifier` and `plugins` (object keys, `require()` calls, string arrays, and local files) from `postcss.config.*`, `.postcssrc*` (including YAML) and the `postcss` key of `package.json`
- **Prettier**: `plugins` array (packages and local files) and `overrides[].options.plugins` (JSON, YAML, TOML and JS configs)
- **remark**: `plugins` (short names with `remark-` prefix, full package names, and local files) from `.remarkrc`, `.remarkrc.{json,yml,yaml,js,cjs,mjs}` and `remarkConfig` in `package.json`
- **release-it**: `plugins`, `extends` and `hooks` shell commands from `.release-it.{json,jsonc,js,cjs,mjs,ts,cts,mts,yaml,yml,toml}` and `release-it` in `package.json`
- **semantic-release**: `extends`, `plugins` (packages and local files, also in each branch of a condition), the `conventional-changelog-<preset>` package of a top-level `preset` or of the `preset` option of `@semantic-release/commit-analyzer` and `@semantic-release/release-notes-generator`, and `@semantic-release/exec` `*Cmd` commands from `release.config.*`, `.releaserc`, `.releaserc.{json,yaml,yml,js,cjs,mjs}` and `release` in `package.json`
- **SWC**: `jsc.experimental.plugins` and `jsc.externalHelpers` (`@swc/helpers`) from `.swcrc` (object or array form) and `swc.config.*`
- **SVGR**: `plugins` from `.svgrrc`, `.svgrrc.{js,cjs,mjs,json,yaml,yml}` and `svgr.config.*`
- **TypeDoc**: `plugin` modules and `entryPoints` (respecting `entryPointStrategy` and `exclude`) from `typedoc.*`, `typedoc.config.*`, `.config/typedoc*` and `typedocOptions` in `package.json`
- **Stylelint**: `extends`, `plugins`, `customSyntax`, `processors` and non-built-in `formatter` from `stylelint.config.*`, `.stylelintrc*`, `.config/stylelintrc*` and `stylelint` in `package.json`
- **nyc**: `extends` and `require` of `.nycrc*`, `nyc.config.*` and the `nyc` key of `package.json`
- **NestJS**: `nestjs_cli_config.rs` reads `nest-cli.json` and `.nest-cli.json`. The entry file of the root application and of each application in `projects`, the bundler config of the builder, and the `compilerOptions.plugins` packages are used. A project value replaces the root value. A bundler build also credits the optional peer packages that the CLI loads for it, for example `ts-loader`. A library index file gets no credit. The builder decides which entry extensions apply and whether the plugins load. The reader does not see the `--config`, `--builder` and `--type-check` flags of a script.
- **Next.js**: `pageExtensions`, `transpilePackages`, `serverExternalPackages` (before Next.js 15 `experimental.serverComponentsExternalPackages`) and `swcPlugins`.
  - The local files of `images.loaderFile`, `cacheHandler` and `cacheHandlers` are used files.
  - `nextjs_modules.rs` reads the loaders in `turbopack.rules` and in each `module.rules` change of a `webpack()` hook, also of a hook that the file assigns to `config.webpack`. `webpack_rules.rs` holds the rule reader that the webpack plugin also uses, with the `babel-loader` options. A package is a used dependency, and a local loader is a used file.
  - The request config path in a `createNextIntlPlugin` call of `next-intl/plugin` is a used file.
  - The string plugins of the `@next/mdx` factory are used dependencies with `@mdx-js/loader`. They get no credit when `experimental.mdxRs` is on or not static, because the Rust compiler loads no JavaScript plugin. A package in `options.providerImportSource` is a used dependency. Without that option, `@mdx-js/react` gets credit when the project has no `mdx-components` file.
  - `experimental.adapterPath` replaces `adapterPath`. A string names a package. A local file needs an absolute path, such as `path.join(__dirname, "adapter.js")`. The modules in `instrumentationClientInject` and `instrumentationInject` are used packages or files.
- **Astro**: `srcDir`, `fetchFile`, `fonts`, Starlight `components`, `customCss` and `routeMiddleware`, and `vite.resolve.alias`.
  - `srcDir` moves each static pattern below `src`. See "Source locations that a config moves".
  - The default export of `fetch.*` in the source directory is the request handler of Astro 7. `fetchFile` names another file, and `null` turns it off. Astro 6 uses `experimental.advancedRouting`, with `app.*` as the default. Earlier versions have no request handler.
  - `fonts` credits the packages that a font provider reads (`astro_fonts.rs`). A config often builds the list with `map`, a helper or a condition, so the plugin reads each object of the config file. An object with a `cssVariable` is a font. A config without one has no fonts.
    - A `src` of a font file names a package when it is `<package>/<file>` or a path below `node_modules`, also as a template literal or a `+` expression that starts with the package. The `options.package` of a font names a package too.
    - A font without `options.package` credits the names that `fontProviders.npm()` finds for its `name`, such as `@fontsource/inter` for "Inter" and `@fontsource-variable/inter` for "Inter Variable". It does not when the provider is another built-in one. An imported or wrapped provider can be the npm provider.
    - A `name` that a function parameter supplies and a list of fonts from another file stay unread.
  - The `layout` in the frontmatter of a Markdown or MDX page is a used file. Without a config file, the package hook reads the pages in `src`.
  - Each `routeMiddleware` path of Starlight, a string or an array item, is a runtime entry that credits `onRequest`. Another export of that file is still reported. A package specifier is a used dependency.
  - `ec.config.mjs` at the package root and its default export are used when the `package.json` of that package depends on `@astrojs/starlight` or `astro-expressive-code`.
- **Markdoc for Astro** (`@astrojs/markdoc`): keeps `markdoc.config.{js,mjs,mts,ts}` used and credits the package imports of the config. A config below the package root is not read, because Astro does not load it.
  - Each `component(path, name)` call of `@astrojs/markdoc/config` credits the export `name`, or the default export, of its file. Another export of that file is still reported. A `name` that is not a string literal credits each export.
  - A path that is not relative is a `paths` alias of the tsconfig or a package. A Vite alias from the Astro config stays unread.
  - A call in a file that the config imports stays unread, because the plugin reads only the config file.
- **Lunaria** (`@lunariajs/core`): keeps `lunaria.config.{mjs,js,ts,mts,cjs,cts}` used, also when a script passes another file with `lunaria build --config <path>`.
  - The files of `dashboard.customCss` are used files. Lunaria resolves them from its working directory. That is the package directory, also for a config in another directory that a script passes with `--config`.
- **Svelte**: activates on `svelte`, also without SvelteKit. Keeps `svelte.config.{js,mjs,cjs,ts,mts}` and credits the packages that it imports.
- **SvelteKit**: the imported packages, and `alias` and `files` below `kit` in `svelte.config.*` or in the `sveltekit(...)` call of `vite.config.*`.
  - SvelteKit ignores the Svelte config when the call has options. The plugin then also ignores its `alias` and `files`.
  - `files` moves the static patterns, `$lib` and the static asset directory. A default below `src` follows `files.src`. See "Source locations that a config moves".
  - An alias with `/*` at the end of the name and the target maps each path below the target.
  - SvelteKit 2 ignores an alias `$lib/*`, because `files.lib` comes first. The plugin uses that alias only for version 3 and later.
- **Remix**: `appDirectory` in `remix.config.*` and in the `vitePlugin(...)` call of `@remix-run/dev` moves `app`.
- **Nuxt**: modules, css, plugins, extends, PostCSS plugins, and the path aliases `~`, `~~` and `#shared`.
  - `serverHandlers`, `devServerHandlers`, `nitro.plugins`, `nitro.handlers` and `nitro.errorHandler` name used files.
  - The `pwa` key names the source of the service worker. See "vite-plugin-pwa service worker".
  - A relative directory in `imports.dirs` resolves against the source directory.
  - `nitro.imports.dirs` names used files too, by the rules of `imports.dirs` in a Nitro config. For `stores/*` in either option, the installed `unimport` version decides whether it loads only the files in `stores/` or also the files one level below. Fallow keeps both.
  - With `@nuxtjs/i18n` in `modules`, these files are used: `i18n/i18n.config.*`, `i18n/locales/` and `i18n/localeDetector.*`.
  - The i18n options `restructureDir`, `langDir`, `vueI18n` and `experimental.localeDetector` move these files.
  - A path in a nested `nuxt.config.*` starts at the app that holds the config. In the config of a local layer, a directory alias such as `~/` starts at the app that uses the layer, because Nuxt merges the two configs.
  - The `~`, `~~`, `@` and `@@` aliases of a nested app apply only to the files of that app.
  - In the source files of a local layer, these aliases point to the layer. With `experimental.localLayerAliases: false`, they point to the app.
- **Nitro**: `nitro.config.*` in a JavaScript, TypeScript, JSON or JSONC file sets the entry points.
  - The nearest manifest gives the version. `nitropack` 2 scans the package root and has no server entry, so it keeps the static entry patterns. Nitro 3 (`nitro`) scans no directory by default.
  - Nitro 2 loads each file below `api/`, `routes/`, `middleware/`, `plugins/` and `modules/`, and below `tasks/` with `experimental.tasks`. The `ignore` globs remove files, and test files count. It scans `srcDir`, and it resolves each `scanDirs` directory against `srcDir`.
  - Nitro 2 imports the exports of `utils/` and of the `imports.dirs` directories where code names them, unless `imports` is `false`. An item that starts with `!` removes files. Nitro resolves a relative item against the directory that it runs in: `dirsScanOptions.cwd`, or else the directory of the nearest manifest. It expands no alias there.
  - The scan of Nitro 2 needs an app. That is a Nitro config, or a package script that runs Nitro in a directory without a config that the plugin reads. A library can depend on `nitropack` without an app of its own.
  - The static patterns stay for Nitro 3 when the plugin cannot read `serverDir`: a dynamic value, a spread, `extends`, an environment block such as `$production`, a `vite.config.*` or `rsbuild.config.*` file, `.nitrorc` or `.config/nitro.*`. The items of `ignorePluginEntries` name these patterns by exact text, so do not change that text.
  - Only the first existing config file in the c12 order counts.
  - `serverDir` replaces the static patterns. `false` or a directory outside the package scans nothing.
  - Nitro 3 loads each file below `api/`, `routes/`, `middleware/` and `plugins/`, and below `tasks/` with `experimental.tasks`. It loads only direct files and one-level `index` files of `modules/`. Test, spec and declaration files do not count. The `ignore` globs also remove files, and each glob is relative to the scan directory.
  - `detect_server_entry` finds `server.<ext>` or `server.node.<ext>` in `serverDir`, then in the package root. Without a config, the same function is evidence of bundled production output.
  - `serverEntry`, `scanDirs`, `handlers`, `routes`, `plugins`, `tasks`, `errorHandler`, `renderer.handler` and relative `modules` name used files.
  - A config below the root adds rules for its own directory and does not replace the defaults of the root.
  - Nitro 3 loads its builder by name, so the plugin credits the builder package. The rule follows `src/config/resolvers/builder.ts` of `nitrojs/nitro` at `2fd58b9f`. The `--builder` flag of `nitro build` and `nitro deploy` wins over the `builder` option, and the option wins over `NITRO_BUILDER`.
  - Without a choice, the builder is `rolldown`. It is `vite` when the app declares `vite` and a `vite.config.*` contains the text `nitro(`. `nitro dev` does not run Vite, so it still uses `rolldown`.
  - `rolldown`, `rollup` and `rspack` credit `rolldown`, `rollup` and `@rspack/core`. `vite`, `bun` and `false` credit nothing. An option that the plugin cannot read credits all three packages: a dynamic value, a spread, `extends`, an environment block, `.nitrorc`, `.config/nitro.*`, or a JSON5, YAML or TOML config.
  - The plugin reads the flag and the variable from the commands in the package scripts. An assignment before a command applies to that command only. An `export` applies to the commands after it. The plugin does not read `.env` files or CI variables.
  - `nitro serve` and `nitro start` run the server from its sources, so they credit nothing. `vite build` and `vite dev` with the `nitro()` plugin use the `vite` builder, also when `nitro.config.*` sets another one.
  - `--dir`, or else the first positional argument, names the app of a command. The config of that directory selects the builder. A package whose Nitro scripts all run other apps gets no credit as an app.
  - The credit goes to the manifest of the app and to each manifest above it. A sibling package gets no credit.
- **Drizzle**: schema field (string/array/glob/directory → entry points), out directory. A config file that `drizzle-kit --config` names in a package script is read too.
- **Angular**: the files that the `build` and `test` targets of `angular.json` name → entry points; peer dep awareness. The plugin reads `options` and each entry of `configurations`, under `architect` and under `targets`.
  - In every target, the package of each `builder` is a used dependency. A local builder (`./<path>:<name>`) keeps the files of its builder collection, as a local Nx executor does. Its path resolves from the package root.
  - In every target, `styles`, `scripts` and `polyfills` credit the package that a value names: a path into `node_modules`, or a module specifier. A specifier that is also the path of a workspace file credits no package.
  - In every target, `assets` and `stylePreprocessorOptions.includePaths` credit a package only for a path into `node_modules`. For an `assets` object, the path is `input` followed by `glob`.
- **AVA**: the default test locations and `files`. The default locations leave out the helper and fixture folders and each file with a `_` prefix, as AVA does. A pattern in `files` replaces them. `files` with exclusions only filters them. The extensions come from `extensions` and `typescript`. The patterns in `ENTRY_PATTERNS` stay in each project. A config below the root applies to its own directory.
- **Cucumber**: the support files and modules of each profile. The default `.mjs` and `.cjs` support files stay unless each profile names support files or feature `paths`. Without support files, a profile loads the scripts in the folder of its `paths`. A config above the package does not apply, because cucumber-js searches only its working directory. A `require` folder gives only `.js` files. A profile is the config object, a key of it, or a named export. A string or array profile is a list of command-line arguments.
- **Karma**: `files`, `exclude` and `plugins` of the `config.set()` calls. A later call replaces the options of an earlier one. Each branch of a condition is a separate set of options, because a run can skip it. A config without `plugins` credits each declared `karma-*` package, because Karma loads all of them.
- **Mocha**: `spec`, `ignore`, `exclude`, `file`, `require`, `node-option`, `reporter` and `ui` from `.mocharc.{json,jsonc,yaml,yml,js,cjs,mjs}` and from the `mocha` key of `package.json`, plus configs passed with `mocha --config`. Paths resolve relative to the working directory (package root for `--config`, or nearest package directory for a discovered config). Built-in reporters and UIs credit no package.
- **Capacitor** reads the `includePlugins` list for each platform. A platform list overrides the shared list. Without a list, Fallow checks installed packages for platform metadata, Cordova descriptors and explicit plugin settings.
- **Netlify** activates on `netlify.toml`. Fallow reads the `package` field from the main plugin list and each deploy context. It skips local paths and plugin inputs.
- **Vitest**: `test.include`, `setupFiles` and `globalSetup` (files and packages), `environment`, `reporters`, `coverage.provider`, `typecheck.checker` and `browser.provider`.
  - These options name local files or packages: `runner`, `snapshotSerializers`, `snapshotEnvironment`, `diff`, `pool`, `coverage.customProviderModule` and `benchmark.reporters`.
  - The same options are read in each `projects[*]` element.
- **Stryker**: documented default `stryker.conf.{json,js,mjs,cjs}` / `stryker.config.{json,js,mjs,cjs}` configs plus fallow-compatible `jsonc` and `ts` variants stay alive at the root or inside workspaces; static imports/requires are credited; `plugins` / `appendPlugins` credit explicit package names; `checkers: ["typescript"]` credits `@stryker-mutator/typescript-checker`; known `testRunner` short names credit their runner packages
- **Nx**: project.json targets.*.executor → deps; targets.*.options.{main, browser, styles, scripts, tsConfig} → entry points; targets.*.options.stylePreprocessorOptions.includePaths → SCSS include paths (with `{projectRoot}`/`{workspaceRoot}` token expansion)
  - `nx_target_options.rs` has a table with the options that each Nx or Angular executor reads, such as `webpackConfig` and `fileReplacements`. It reads them in `options` and in `configurations`. In production mode, an executor that runs tests gives no credit.
  - `nx_target_scripts.rs` analyzes the target commands as scripts, from the directory that `cwd` names. It needs an `nx.json` at the project root. It reads each `project.json`, and `nx.targets` of the `package.json` of each workspace and of each folder with a `project.json`. A target in `project.json` replaces the target with the same name in `package.json`. `config_task_scripts` reads the commands that run from a package directory.
- **Prisma** reads generator packages from the default schema files and the schema path in the Prisma config. It skips comments, local paths, commands and datasource providers. Fallow checks `prisma.seed` in `package.json` and `migrations.seed` in the Prisma config for script files and packages.
- **AdonisJS**: v5 `.adonisrc.json` (`preloads`, `providers`, `commands`, `aceProviders` mixed string / `{ file, environment }` forms; `aliases` → path-alias table; `metaFiles[].pattern` → always-used; `types` declarations). v6 / v7 `adonisrc.ts` (walks `defineConfig({...})` for thunk-wrapped `() => import('SPEC')` in `preloads` / `providers` / `commands`, `directories.*` overrides → extra entry patterns, project `package.json#imports` → Node subpath path aliases). `@ioc:` v5 IoC virtual import prefix suppresses `unlisted-dependency` for runtime-resolved container imports.
- **Fumadocs**: activates on `fumadocs-mdx`, `fumadocs-core`, `fumadocs-ui`, or a root/workspace `source.config.{ts,tsx,js,jsx,mts,mjs,cts,cjs}` file. Keeps `source.config.*` and generated `.source/**/*.{ts,tsx,js,jsx,mts,mjs,cts,cjs}` modules alive, traverses the hidden `.source` directory when active, suppresses `fumadocs-mdx:*` virtual imports, credits packages imported by `source.config.*`, and extracts literal `dir` values from `defineCollections`, `defineDocs`, and direct `defineConfig({ collections })` object entries as Markdown/MDX/JSON/YAML content roots.
- **Oxlint**: parses `.oxlintrc.json`, `.oxlintrc.jsonc`, `oxlint.json`, `oxlint.config.ts`, and `oxlint.config.mts`; `jsPlugins` string entries, tuple first-elements, and alias-object specifier values are credited as npm dependencies; relative/absolute plugin paths are recorded as support setup files; built-in Oxlint plugin names are ignored for dependency credit. A nested config in any directory of the project is a config file too, because Oxlint reads the config nearest to each file.
- **markdownlint**: keeps `.markdownlint.*` and `.markdownlint-cli2.*` in each directory that has a source file. Credits the modules in `customRules`, `markdownItPlugins` and `outputFormatters` of `.markdownlint-cli2.{jsonc,yaml,cjs,mjs}`: a package, or a file relative to the config. Follows two rules of the tool: a directory uses only the first of its options files in that order, and `outputFormatters` counts only in the package root and in the file that a package script passes with `--config`. Does not read `modulePaths`.
- **Oxfmt**: keeps `.oxfmtrc.{json,jsonc}` and `oxfmt.config.{ts,mts,cts,js,mjs,cjs}` alive at the root or inside workspaces; credits static package imports from TypeScript configs (usually `defineConfig` from `oxfmt` itself); treats `oxfmt` as a tooling dependency. Oxfmt configs carry formatting options only (no plugins, extends, or presets), so there is nothing else to extract. The `fmt` block of a Vite+ `vite.config.*` holds options only, so nothing reads it.
- **dprint**: parses `dprint.json`, `dprint.jsonc`, `.dprint.json` and `.dprint.jsonc`, also in a subdirectory, and the first two names in `.config`. A `plugins` or `extends` entry credits a package when it is a path into `node_modules` or an `npm:` specifier without a version. dprint downloads a URL and an `npm:` specifier with a version, so these two credit no package.
- **editorconfig-checker**: activates on `editorconfig-checker`. Keeps `.editorconfig-checker.json` and the legacy `.ecrc` config file alive at the package root and project root, and treats `editorconfig-checker` as a tooling dependency. The script binary `ec` maps to `editorconfig-checker` as a fallback when `node_modules` does not name another owner. `.editorconfig` alone is not tooling evidence.
- **Vite+**: activates on a `vite-plus` dependency or on a root `vite.config.*` that imports `vite-plus`. Reads `pack.entry` (one tsdown config or an array of them; string, array or object map) as runtime entry points, and the `lint` block as an Oxlint config through `oxlint::credit_oxlint_config`. The `vite-plus` dependency also enables the Vitest plugin, which reads the `test` block. The script layer reads the `staged` and `run.tasks` commands, the `.vite-hooks/` scripts, and the `vp`, `vpr` and `vpx` binaries (`crates/core/src/scripts/vite_plus.rs`).
- **Strapi**: activates on `@strapi/strapi`. Makes the files that Strapi v5 loads by path entry points and credits their default export. Strapi reads only the top level of each convention directory: `config/*`, `config/env/*/*`, `src/index`, `src/api/*/index`, `src/api/*/{config,routes,controllers,services,policies,middlewares}/*`, `src/api/*/content-types/*/*`, `src/middlewares/*`, `src/policies/*` and `database/migrations/*`. Also marks `src/extensions/**/strapi-server.*`, `src/plugins/*/strapi-{server,admin}.*`, `src/admin/app.*` and `src/admin/vite.config.*`. Treats `@strapi/strapi`, its admin peer dependencies (`react`, `react-dom`, `react-router-dom`, `styled-components`) and the database clients `better-sqlite3`, `mysql2` and `pg` as tooling dependencies. Credits each declared Strapi plugin or provider package (`@strapi/plugin-*`, `@strapi/provider-*`, `@strapi-community/*`, and `strapi-plugin-*` or `strapi-provider-*` under any scope).
- **Vue CLI**: activates on `@vue/cli-service`. Credits each package in `dependencies`, `devDependencies` or `optionalDependencies` of that `package.json` whose name `vue-cli-service` loads as a plugin: `@vue/cli-plugin-*`, `vue-cli-plugin-*` and `@<scope>/vue-cli-plugin-*`. Keeps the local files of `vuePlugins.service`. A `package.json` with `vuePlugins.resolveFrom` gets no credit and no kept file, because the service reads another `package.json` in place of it. Does not follow that path, so the plugins that only the other `package.json` lists stay uncredited. Does not read `vue.config.js`.
- **Figma Code Connect**: activates on `@figma/code-connect`. Reads `codeConnect.include`, `codeConnect.exclude` and `codeConnect.parser` of `figma.config.json`. Without `parser`, the nearest `package.json` decides: `react` with a React dependency, else `html`. Without `include`, the default globs of the parser and of the templates apply, and an empty list matches no file. A matched file counts only when it has a `figma.connect()` call that the parser reads, or when it is a template such as `*.figma.ts` that starts with a `// url=`, `// component=` or `// source=` directive. So an unused component that a broad glob matches stays reported. A run without a config file does not add files below a directory that has its own config. A package without a config uses the config of a directory above, unless a script of the package runs `figma connect`.
- **Liveblocks**: activates on a `@liveblocks/*` package in the project root or in any workspace. Keeps the TypeScript file `liveblocks.config.*` in each directory. The exports of the file stay reportable.
- **auto**: activates on `auto` or a `@auto-it/*` package. Reads `plugins` and `extends` of the config that `auto` uses: the `auto` key of `package.json`, else the first file of `.autorc` (JSON or YAML), `.autorc.*` and `auto.config.*`. Follows `extends` to a local JSON file. A plugin name credits `auto-plugin-<name>`, `@auto-canary/<name>` and `@auto-it/<name>`, because `auto` tries them in this order. A local name credits the module relative to the config. A config without a `plugins` list credits `@auto-it/npm`, and so does an `auto` script without a config.
- **taze**: activates on `taze` and keeps `taze.config.*`, `.tazerc` and `.tazerc.json` of the package and of the project root.
- **Steiger**: activates on `steiger`. Keeps `steiger.config.{js,ts,cjs,mjs}`, `.steigerrc`, `.steigerrc.{json,yaml,yml,js,ts,cjs,mjs}`, `.config/steigerrc`, and `.config/steigerrc.{json,yaml,yml,js,ts,cjs,mjs}` alive at the package root and project root, recognizes inline `steiger` config in `package.json` and `steiger --config`/`-c` script arguments, credits static package imports in config files, and treats `steiger` as a file-target linter tool.
- **Tombi**: activates on `tombi`, `@tombi-toml/cli`, or `@tombi-toml/tombi`. Keeps `.tombi.toml`, `tombi.toml`, and `.config/tombi.toml` alive at the package root and project root, and treats all three packages as tooling dependencies. The script binary `tombi` maps to `tombi`, `@tombi-toml/cli`, and `@tombi-toml/tombi` without `node_modules`. Bare `pyproject.toml` is not tooling evidence.
- **Vite Ruby**: activates on `vite-plugin-ruby` or `vite-plugin-rails` in `package.json`, or on a root `vite.config.*` that imports or requires either package. Marks `config/vite.json` and `config/vite.rb` as used, and treats both enabler packages as tooling dependencies. Reads `config/vite.json` across `"all"` and environment blocks (`sourceCodeDir` default `app/frontend`, `entrypointsDir` default `entrypoints`, `additionalEntrypoints` default `~/{assets,fonts,icons,images}/**/*`, `ssrBuildEnabled` and `ssrEntrypoint` default `~/ssr/ssr.{js,ts,jsx,tsx}`), keeping defaults for omitted standard environments (`development`, `production`, `test`) and expanding `~/` against `sourceCodeDir`. Maps `~/` and `@/` path aliases to `sourceCodeDir` (using directory-scoped aliases when environments set distinct source trees). Static `build.ssr` overrides in `vite.config.*` stay unread.
- **Eleventy**: activates on `@11ty/eleventy`. Keeps the one config file that Eleventy loads alive and follows its imports: the first of `.eleventy.js`, `eleventy.config.js`, `eleventy.config.mjs` and `eleventy.config.cjs` that exists in the directory. Makes global data files (`<input>/<data>/**/*.{js,cjs,mjs}`), template and directory data files (`<input>/**/*.11tydata.{js,cjs,mjs}`) and JavaScript templates (`<input>/**/*.11ty.{js,cjs,mjs}`, only when the template formats include `11ty.js`) entry points, and credits every export of these files under `includeEntryExports`. Reads `dir.input`, `dir.data` and `templateFormats` from the `config` export (ESM or CommonJS), the returned config object and the `set*Directory`, `setTemplateFormats` and `addTemplateFormats` calls, with the precedence of Eleventy `mergeConfig`. The values of a loaded config replace the static default patterns. An input that names a file uses its directory. Reads config calls only on the first parameter of a function. Makes each script that `addPassthroughCopy` copies an entry point, and credits the package of a copied `node_modules` path after lexical normalization. Skips the `html-relative` copy mode. Reads the static path of each `{% include "..." %}` tag in the `.njk` and `.liquid` files below the input and includes directories (`dir.includes` or `setIncludesDirectory`, default `_includes`), also in a project without a config file. Skips a page that `.eleventyignore` names or whose format the static `templateFormats` leave out. Skips comments (`{# #}` in Nunjucks only), output expressions, and `raw`, `verbatim` (Nunjucks) and `comment` (Liquid) blocks. Reads the lines of a Liquid `{% liquid %}` tag and both paths of a Nunjucks inline `if ... else`. Looks up a path in the includes directory, then the root (Nunjucks) or the input directory (Liquid); a `./` or `../` path starts next to the template. The first file that exists wins: a file in `node_modules` credits its package, another file becomes an entry point. Without an existing file, the first `node_modules` candidate credits its package. Treats `@11ty/eleventy` as a tooling dependency. A dynamic value, a dynamic include path, an extglob copy pattern and a custom `dataFileSuffixes` stay unread.
- **Paraglide JS**: activates on `@inlang/paraglide-js`. Keeps `paraglide.config.{js,mjs,ts,cjs}` alive inside any `*.inlang` project directory, at the root or inside workspaces. The Vite plugin reads a static `project` option of the named `paraglideVitePlugin` export through `paraglide::credit_vite_project`, resolved against the Vite `root` option or the config directory, so a project directory without the `.inlang` suffix also keeps its config file. A Vite config is not tooling evidence for Paraglide JS. Credits package imports of the config file, and each package that the `modules` list of `settings.json` loads from a `node_modules` path component, for `project.inlang/settings.json` and for each known project directory. Treats `@inlang/paraglide-js` as a tooling dependency. A dynamic `project` value, a `--project` flag of `paraglide-js compile` that names a directory without the `.inlang` suffix, and other bundler plugins stay unread.
- **Lingui**: activates on `@lingui/cli`, `@lingui/conf`, `@lingui/vite-plugin`, `@lingui/loader`, `@lingui/macro`, `@lingui/babel-plugin-lingui-macro` or `@lingui/metro-transformer`. Keeps the files that `@lingui/conf` searches alive at the root or inside workspaces: `lingui.config.{js,cjs,ts,mjs}`, `.linguirc`, `.linguirc.json`, `.linguirc.ts` and `.linguirc.js`. The `lingui` key of `package.json` and a `lingui --config <path>` script argument are config sources too. The graph follows the imports of a script config, and the plugin credits its package imports, such as a `@lingui/format-po` formatter, and the packages that `runtimeConfigModule` names (a `[module, export]` tuple or a map of such tuples), because the macro imports them. Treats `@lingui/cli` as a tooling dependency, and the script binary `lingui` maps to `@lingui/cli` without `node_modules`. A local `runtimeConfigModule` path stays unread. A `LINGUI_CONFIG` environment variable stays unread.
- **Wuchale**: keeps documented `wuchale.config.js` files alive at the root or inside workspaces; credits package imports/requires from those config files; treats `wuchale` and `@wuchale/vite-plugin` as tooling dependencies; and follows static `configFile` values passed to `@wuchale/vite-plugin` in `vite.config.*` only when they point at JavaScript config modules. Dynamic values and unsupported `wuchale.config.ts` files remain reportable.

## Runtime-provided specifiers

A plugin may contribute a `ProvidedDependencyRule` from parsed config, not only
as a static list. Use it for an import specifier the framework supplies at
runtime rather than npm, such as a Module Federation remote alias.

Scope the rule to the directory of the config file that declared it, not to the
whole project: a config inside a workspace package must not silence a finding in
a sibling package. Match the specifier exactly plus its `alias/` subpath prefix,
never a bare prefix that would also cover a sibling package name.

The rule suppresses unlisted-dependency findings only. It does not change
resolution, so a real installed package, a path alias, or a workspace package
with the same name still wins, and the import keeps crediting that package.

The React Native plugin adds such a rule for each static key of the Metro
`resolver.extraNodeModules` object (`crates/core/src/plugins/metro.rs`).
Metro maps the key to a folder, which is often generated output. The plugin
reads the object as a `extraNodeModules` property value or as the right side
of a `config.resolver.extraNodeModules = {...}` assignment.

## Inline config in package.json

A plugin with a `package_json_config_key`, such as `prettier` or `jest`, also
reads its config from that key of a `package.json`. `PackageJson` keeps the
raw value of each key in `INLINE_TOOL_CONFIG_KEYS`
(`PackageJson::inline_tool_config`), so the plugin run reads it from the
loaded manifest. A repeated key keeps its last value, as `JSON.parse` does,
and no value of these keys fails manifest parsing. A new key goes in that
list; a registry test fails for a built-in key that the list does not have.

The root run reads the root manifest, and each workspace run reads the
workspace manifest. Each run skips the key when the plugin matches a config
file of the same package among its files. A config file of a nested package
does not hide the key, but then the value keeps the default entry patterns,
because they serve the nested package. The value goes through `resolve_config_in_project`
like a config file, so its entries, setup files and entry pattern
replacements apply to that package.

A package that the root manifest's key names counts as used in every package,
except where a nearest-config tool does not read the root config (see below).
A package that a workspace manifest's key names counts as used only in the
manifests that the tool resolves the package from: that workspace manifest and
each manifest above it, up to the root manifest. A sibling workspace that
declares the same package gets no credit.

A config file of a plugin in `config_scope::scopes_config_dependencies`, such
as `eslint`, `karma` or `typescript`, gets the same scope. `config_scope::scope_config_dependencies` finds
the nearest `package.json` above the config file. When that manifest is not
the root manifest, the packages that the config names count as used only in
that manifest and in each manifest above it. A required dependency, such as a
plugin in `compilerOptions.plugins` of a `tsconfig.json`, gets the same scope.
Its `credits_every_manifest` flag is then false, so the unused-dependency check
does not credit it in every manifest.

The list in `config_scope::scopes_config_dependencies` holds only plugins
whose config names packages that the tool loads for the directory of the
config. TypeScript reads the merged config of an `extends` chain, and these
packages count for the workspace of the config that the tool runs with.
ESLint also reads the files that a config extends. ESLint loads the parser
and the `extends` entries of such a file from the folder of the file, and
the plugins from the folder of the entry config. The packages of a followed
file thus count for the package of the entry config and for the package of
the followed file (`config_scope::credit_config_package`).

A config that a package script names with `--config` also credits its
packages in the package that runs the script and in each manifest above it
(`config_scope::credit_script_config_package`). For example,
`prettier --config ../a/.prettierrc.json` in `packages/b` credits the plugins
of that config in `packages/b`. A plugin that follows other configs, such as
Vitest `test.projects`, can return the packages of a config in another
workspace, so it keeps the shared credit. A plugin whose config extraction
misses packages also keeps the shared credit, because a scope reports each
missed package as unused. Webpack (a loader in a variable), Babel and Vite
(a CSS `transformer` in a server script) are such plugins on public projects.

A root config, whose nearest manifest is the root manifest, credits its
packages in every package, except for a tool that reads only the nearest
config. Prettier and Browserslist are such tools: a workspace with its own
config does not use the root config. After the root run and the workspace
runs, `config_scope::scope_root_config_dependencies` moves the credit of a
root config of these tools to the root manifest and to each workspace that
the config applies to. A root config can also be in a folder without a
manifest, such as `packages/prettier.config.cjs`. The config applies to a
workspace when no folder from the workspace up to the folder of the config
holds a config file of the same tool or a manifest with its inline config
key. The pass scopes each reference on its own, and a package gets the union
of the manifests of its references. A package keeps the shared credit when
another reference credits it in every manifest, or when its root configs
apply to every workspace.

Outside production mode, the root run searches each workspace root for config
files, also a workspace with no source file. Then the config file of a
workspace that holds only a `package.json` and a config still credits the
packages of that workspace.

## Browserslist shareable configs

The `browserslist` plugin credits each package that an `extends <package>`
query names. It reads the `browserslist` key of `package.json`, a
`.browserslistrc` file and a `browserslist` file. The key can hold a query
string, an array of queries, or an object of environments. A config file can
hold `#` comments and `[environment]` headers. Browserslist splits a file on
line breaks and commas before it reads a header. An `extends` keyword starts
a query at the start of a `,` part or after `not`, `or` or `and`. The next
word is the package specifier.

Most projects get Browserslist as a transitive dependency of a build tool.
So these conditions activate the plugin: a declared `browserslist` package, a
declared package with a shareable config name (`browserslist-config-*`,
`@scope/browserslist-config` or `@scope/browserslist-config-*`), a config
file, or the `browserslist` key. The config file and the key matter for a
config below a package of another name, such as
`extends @acme/tools/browserslist-config`.

## Packages that a config needs installed

A plugin may push a `RequiredDependency` when a config needs a package that no
source file imports. The check reports the package as unlisted when no
manifest that the config can use lists it. The manifest that owns the config,
each ancestor manifest, and the root manifest count. A sibling manifest does
not, and `ignoreDependencies` suppresses the finding. The finding points at the
config value.

Push a requirement only for a value that names a package with certainty. A
shorthand that a tool expands to an unknown package name, or a path, must stay
a dependency credit only. Mark a requirement `dev_only` when only a development
tool loads the package, so a `--production` run skips it.

The current producers are:

- the TypeScript plugin, for each bare `compilerOptions.plugins[].name`,
  except the plugins that editor extensions ship (`EDITOR_BUNDLED_PLUGINS`).
  `PLUGIN_PROVIDERS` lists the other packages that provide a plugin name, for
  example `@effect/tsgo` for `@effect/language-service`. A requirement keeps
  these packages in `provided_by`: a listed provider satisfies it and counts
  as used;
- the Expo and Expo Router plugins, for `expo-system-ui` when the app config
  sets `userInterfaceStyle` at the top level or under `android`. iOS applies
  its own key without `expo-system-ui`.

The check also reads each `package.json` from the config directory up to the
project root, so a manifest that owns no analyzed file still counts. A config
that `ignorePatterns` covers gives no finding.

## Advisories about a config a plugin could not use

A plugin never prints an advisory about the config it read. It pushes a
`PluginConfigDiagnostic` onto its `PluginResult`, and the end of the plugin run
converts the set once and writes it to the workspace-diagnostic registry as a
plugin-stage kind. Two reasons:

- A plugin knows the fact but not the root the message renders against. In a
  workspace run its own `root` is the package root, while the diagnostic's path
  and message are project-root-relative. Keep the config path ABSOLUTE in the
  advisory so the registry's canonical dedupe and the serialized root-relative
  form both work from one value, and leave it out of the workspace-prefix pass.
- A `tracing::warn!` from inside a plugin reaches no envelope, no CI consumer and
  no dedupe, so a combined run printed it once per analysis and
  `--quiet --format json` never saw it at all.

Two kinds exist. Use `plugin-config-unreadable` when a declaration the user
wrote did not reach the analysis, which degrades the run and warns on stderr.
Use `plugin-effect-not-modeled` when the config was readable and fallow stood a
modeled default down instead, which loses nothing measurable, warns on no
channel, and must not fire on every run of a project that cannot change its
config. Record either one only where a finding was actually affected: a surface
whose patterns were retained, not every root that has a config file.

A result that carries only an advisory is not empty, so it survives the
registry's empty-result gate. The reason token is a kebab-case string from an
open set, and the sentence is composed once in `fallow-types` from the plugin,
the key and that token, so a plugin contributes no prose.

## Reading Module Federation options

One reader serves the standalone `module-federation.config.*` file and the
Federation plugin call inside a webpack, rspack, rsbuild, vite or `next.config.*`
file. A call is found wherever it sits in the config program, because a plugin
list is a nested array, a variable, a tool-specific key such as
`tools.rspack.plugins`, or a hook body such as the Next.js `webpack(config)`
hook as often as it is a literal array. The walk runs over the AST that the
plugin's `read` already parsed, so the reader adds no parse of its own.

Position must never be the accept gate. A call is read only when the callee name
is a known Federation plugin AND the first argument is an object that declares
`exposes`, `remotes` or `shared`. Without the shape gate a library that exports a
same-named function would seed entry points in a project that does not use
Module Federation. The gate applies to the whole options value, after the
reader resolves it.

The reader resolves the first argument through a small set of shapes: an object
literal, a name, an object spread of one of these, `Object.assign(...)` over
them, and the argument of a wrapper call. A name resolves to a top-level binding
of the same file, including `export const`, and then to a relative ESM import of
a sibling config. A relative CommonJS `require('./x')` resolves to the value
that module exports as a whole. A standalone config goes through the same
resolver for the value it exports, so both paths read a wrapper the same way.

A known identity wrapper (`createModuleFederationConfig`, `defineConfig`)
passes its argument through, so the argument is read with no advisory. Any
other call can add to or change what it returns. The reader reads the object
literal that the call receives as a lower bound, and records the
`unrecognized-call` advisory against each Federation key that literal declares.
The allowlist lives in the Federation reader only. The shared
`extract_object_from_expression` still reads the first object argument of any
call, because many config readers depend on it for wrappers such as `withMDX`.

A followed relative import or `require` whose target cannot be read records the
`import-target-unreadable` advisory against each Federation key that the
readable part does not declare. A missing file and a file whose export is not a
readable options value are both unreadable targets. The
parser resolves a same-file name only when the program holds one binding of it,
as a top-level `const` or `let`, and no expression writes to the binding or to
one of its members. A name that a hook body or a parameter declares again, and a
binding that a later statement reassigns or mutates, name another object at the
call, so the resolver declines. A package `require` does not resolve. An
argument that does not resolve and has no relative binding is silent. A spread or an `Object.assign`
argument that does not resolve records the `spread` advisory against each
Federation key that the readable part does not declare, because the hidden part
can declare that key. When the readable part declares no Federation key, only a
callee that names Module Federation beyond doubt records it. The bare
`federation` callee does not, because other libraries export a function of that
name. Resolution stops after a fixed number of steps, so a
spread cycle ends as an unreadable spread.

The array form of `exposes` is read. A bundler uses a string element both as the
public name and as the module request, and an object element goes through the
same mapping reader as the object form. An element that holds glob syntax, a
nested array or a value that is not a string joins the `unreadable-entries`
advisory, because a bundler resolves one element as one request. The array form
of `remotes` stays
unread: a bundler derives the request scope of an element from the whole
container location, so the alias is not a bare specifier a provider rule can
cover, and splitting the element on `@` would provide a specifier the bundler
does not route to the remote. That declaration keeps its `array-form` advisory.

A workspace package is read with its own directory as the plugin root. An
`exposes` target that climbs out of that directory, such as
`../shared/src/Thing.tsx`, keeps its leading `../` segments in the entry
pattern, and the reader marks the rule as parent-relative. The workspace prefix
pass resolves the segments of a marked rule against the package prefix, so the
target names a file in a sibling workspace. An unmarked rule keeps the plain
prefix, because other plugins emit patterns relative to a config directory,
such as the Storybook `../src/**`, and these must not climb out of the
workspace. A target that climbs out of the
project keeps the segments and matches no project file. It records nothing,
because the run loses nothing that it could measure.

A standalone `module-federation.config.*` that declares `exposes`, `remotes` or
`shared` credits the build plugin packages, such as `@module-federation/enhanced`,
`@module-federation/rsbuild-plugin` and `@module-federation/vite`, because no
config file imports them. It never credits `@module-federation/runtime`, which
application code imports and credits on its own.

A `shared` entry, and a bare package that `exposes` names, credits the package
as a dependency of the package that owns the config: the nearest `package.json`
at or above the config, within the plugin root. A sibling workspace that
declares the same package gets no credit from it. The reader takes each key of the
object form, each string element of the array form, an object element of the
array form as the object form, and the string `import` and `packageName` of an
entry descriptor. A trailing `/` shares every subpath and credits the same
package. A relative key shares a project module and gets no credit. An unread
`shared` value records no advisory: it only withholds credit, so the package
still reports as unused, which is the behavior before the reader read `shared`.

A bundler config often creates its Federation plugins in a helper module, such
as `config/module-federation.js`, and imports the instances. The bundler
plugins read the plugin calls of each module that the config imports with a
relative `import` or `require`, one import deep, inside the project root, and
only when the module names a Federation callee. The helper declarations are
anchored to the config that imports the helper, so the base directory, the
remote scope and the owning package match an inline call. The advisory and the
trace source name the helper file.

The runtime `registerRemotes`, `loadRemote`, `init` and `createInstance` calls
live in source files, not in a config, so the plugin stage cannot see them.
Extraction reads them in a file that imports them from
`@module-federation/runtime` or `@module-federation/enhanced/runtime`, by name
or through a namespace import, and records a `FederationRuntimeRemote` semantic
fact per remote. The `loadRemote` and `registerRemotes` methods of a binding
that holds the result of `init` or `createInstance` are read too. In a `.vue`
or `.svelte` file, the inline `<script>` blocks are read together, so an import
in one block covers a call in another. A source that names neither package is
not parsed a second time. Only a static literal argument names a remote: a
`registerRemotes` array of object literals with a literal `name` (and a literal
`alias`, when present), the same array under the `remotes` key of an `init` or
`createInstance` options object literal, or a `loadRemote` request whose first
segment (two for a scoped name) is the alias. Options with no `remotes` key
name no remote and record nothing. Any other argument records a fact with no
remote. The dead-code analysis turns the facts
into provider rules scoped to the workspace that holds the file, the same rule
a `remotes` entry gets, and records a `plugin-config-unreadable` advisory with
the reason `dynamic-argument` for a fact with no remote. The facts live in the
parse cache, so a warm run records the same rules and advisories.

Each exposed entry rule and each remote alias also records a
`FederationSource` with the config path and the plugin label. The workspace
merge prefixes the rule the same way as the entry pattern. After the plugin
run, `federation_trace_provenance` matches the exposed rules against the
discovered files once and hands plain data (`TraceProvenance`) to the trace
output, so `--trace-file` and `--trace-dependency` can name the config and the
key. A project with no Federation config skips the match. A remote that a
literal runtime call names also gets a trace source, built from the
`FederationRuntimeRemote` facts: `config` is the source file and `key` is
the runtime function name.

## Config paths read from a nested config

When only the root manifest declares a tool, the root run also reads the
configs of the packages below the root. Each plugin declares the base of the
relative paths in its configs with `Plugin::config_base`:

- `ConfigBase::ConfigFile` is the default. The registry passes the root of the
  run. The plugin joins each path to a directory that it derives from the path
  of the config file, for example with `normalize_config_path` or `package_dir`.
  A default directory has no path in the config. Expo Router and TanStack
  Router put it in the package with `path_in_package`, and Vite does the same
  for a leading `/` in an alias.
- `ConfigBase::WorkingDirectory` is for a tool that reads the paths from its
  working directory, for example webpack, Rollup, Cypress and Drizzle. The
  registry passes the directory of the package as `root`. It then makes each
  path of the result relative to the root of the run
  (`registry/working_dir.rs`). Such a plugin can use a raw config value as a
  pattern.

The directory of the package is the nearest directory above the config with a
`package.json` or a `project.json` of Nx. A config with no such directory below
the root of the run keeps the root. A config that a script names with `--config`
always resolves from the package of the script. With `WorkingDirectory`, a
nested config adds its patterns to the defaults and never replaces them.

A script of the root that names a nested config starts the tool in the root, so
that config keeps the root as its base.

Tailwind CSS stays on `ConfigFile`. Its `content` globs name files to scan for
class names, and a scan does not make a file used. With the package as base,
the globs would keep unused files of the package in use.

A nested config can also name a directory outside its package, for example
`context: path.resolve(__dirname, '../..')` in webpack. The plugin keeps the
leading `../` segments of such a path, and the registry resolves them against
the package directory.

A path read out of a config file resolves against that file's directory unless
the config declares its own base, as webpack and rspack `context` and rsbuild
`root` do. A webpack config in a config directory (`config/`, `build/` or
`webpack/`) runs from the package root, so its Federation `exposes` targets and
`remotes` scope resolve against the parent of that directory.

A file with a `webpack.<target>` name in a config directory counts as a webpack
config only when it exports a configuration: an object with at least one webpack
config key, an array of configurations, or a `merge(...)` call. A helper module
such as `config/webpack.paths.js` stays reportable. The generic keys `name`
and `dependencies` do not count, and a `merge(...)` call counts only for the
`webpack-merge` functions. The `build/` directory also holds build output, so automatic
discovery does not read a `webpack.config.*` file there, because it can be
compiled or stale. The plugin also reads `.webpack/webpack.config.*` and
`.webpack/webpackfile.*`, as `webpack-cli` does.

A script can name a config with `webpack --config`. The plugin reads that file,
whatever its name or directory. A `webpack.<target>` file in the package root
that no script and no config loads is not read.

`webpack_config_imports.rs` finds the local files that a loaded config is built
from. It follows the exported expression through merge calls, spreads, arrays,
functions and local variables. Each such file, for example `webpack.common.js`,
is a used file, and its entries and loaders are in use. An import with another
purpose, such as `webpack.paths.js`, is not read as a config.

- A relative entry resolves against the `context` of the whole configuration,
  which any of its files can set. Without a `context`, it resolves against the
  package root.
- When two files set different values, the plugin credits no relative entry of
  an imported file, because it does not read the order of the merge.
- Each element of an exported array has its own `context`.
- A path below `__dirname` always resolves against the directory of its file.

A built-in ignore pattern excludes `build/` from source discovery, so config
discovery probes the filesystem for a pattern under it. It probes such a
pattern also for a plugin that already resolved a config, because the first
discovery phase never saw these files. A tool config
that is not at the project root is therefore only correct for the tree it sits
in, which is what keeps a workspace package from seeding entries for a sibling.

When a plugin is active at the root, its root run also reads the configs of the
packages below the root. `registry/nested_aliases.rs` gives each path alias of
such a config the scope of its package. A plugin can set a smaller scope with
`scoped_path_aliases`. A file outside the scope can also use the alias, for
example a shared source file that the package bundles. `fallback_scope` marks
the alias that has such a copy. Four cases prevent this:

- A root config declares the same prefix.
- The plugin sets the scope and also gives the root a default alias with that
  prefix.
- The prefix is `/`, which names the root directory of one site.
- The nearest `package.json` of the importing file declares the imported
  package, and the alias does not point to the source of that package.
  `resolve/declared_package.rs` in `crates/graph` holds this rule. It also
  applies to a package in a subdirectory of the scope. `resolve/upgrades.rs`
  uses it when it gives a bare import the internal target that another file has
  for the specifier.

An entry pattern is a glob while a config value is a literal path, so escape a
value before pushing it as a pattern. Bracketed route filenames and `*` in a
path would otherwise both miss the named file and cover files the config does
not name.

A tool glob can hold extglob groups, such as `*.@(js|ts)` or `!(*.dev)`, which
the entry glob matcher reads as literal text. Build the rule with
`PathRule::from_extglob` and add tool excludes with
`PathRule::with_excluded_extglobs`. Both use the shared rewrite in
`fallow_config::extglob`. The include rewrite matches at least the files of the
tool, and each negated group becomes an excluded glob. The exclude rewrite
matches at most the files of the tool, so an exclude with a negated group
removes no file. A glob set that holds several includes with one shared exclude
list, such as a Vitest JSX rule, needs one rule per include that has a negated
group, because its excludes apply only to that include.

A config value that names a module request is credited as a dependency and is
never pushed as an entry pattern. An entry pattern is a glob over project files,
so a value a bundler resolves through module resolution, one without a leading
`./`, `../` or `/` and without a source extension, would match no file while its
package still needs the credit. A value carrying glob syntax is exempt: no module
resolution accepts a glob, so `src/pages/**` stays a pattern. A trailing resource
query is dropped first, because a bundler hands it to the loader rather than
resolving it as part of the request, so `pkg/client?reload=true` credits `pkg`
while the `?` of `src/pag?.ts` still marks a glob. Bundler `entry` values and
Module Federation `exposes` targets share one predicate for this.

Rollup `input`, rolldown `input` and vite `build.rollupOptions.input` are the
exception. These tools resolve an `input` value with no importer: a resolve
plugin can read it as a module request, and without one it is a path relative
to the working directory. A value that the predicate calls a module request can
therefore name either one, so it keeps the entry pattern AND credits the
package. The package credit is skipped when the value names a file under the
plugin root (the value, the value with a source extension, or a directory
index). Then the value is a path, and the credit must not hide an unused package
with the same first segment. Vite `build.lib.entry` stays a path only, because
vite resolves it against its root with `path.resolve`. Webpack keeps the module
request reading, because webpack resolves an entry without `./` as a module.

Vite 8 names the bundler options object `build.rolldownOptions` and keeps
`rollupOptions` as an alias. The Vite and Electron plugins read `input` under
both names, also in `environments.<name>.build`.

A bundler resolves an entry path without a source extension the way it resolves
an import: as a file with each extension, then as a directory through its index
file. A webpack, rspack or rsbuild entry such as `./lib` therefore also yields
`lib.{ext}` and `lib/index.{ext}` patterns. The entry is classified as a path or
a module request before it is joined to a `context` or `root` directory,
because the joined value no longer carries its `./` prefix.

The Jest plugin replaces the `<rootDir>` token as Jest does. Jest has two
root directories:

- In a top-level config, `<rootDir>` is the `rootDir` option, resolved
  against the config directory (`jest_root_dir`). Without the option, it is
  the config directory. This rule applies to the setup files and to a string
  `projects` entry.
- In an inline project (`projects: [{ ... }]`), `<rootDir>` is the `rootDir`
  of that project (`inline_project_root_dir`). The default is the directory of
  the parent config, not its `rootDir` option. A `rootDir` in the project
  that starts with `<rootDir>` resolves against that directory. Jest resolves
  a relative `rootDir` without the token against the working directory of
  the process. Fallow uses the config directory for it, because Fallow does
  not know the working directory.

The plugin reads the `rootDir` and the setup files of each inline project
together (`extract_config_array_object_fields`), so one project does not use
the root directory of another project.

## Files read from config paths

A config comes from the analyzed repository, so its paths are untrusted. A
plugin that reads a file at a path from a config must not read outside the
project root. The Jest `projects` expansion, the Vitest `test.projects`
expansion and inline project `extends`, the Rstest `projects` expansion, the
Stylelint `extends` chain, and the script `--config` files use two checks
from `config_parser`:

- `glob_base_is_inside_root` runs before a glob. It compares the literal base
  of the pattern with the root, so a pattern such as `../**` or `/etc/*` does
  not walk the file system above the project.
- `is_inside_root` runs on each path before the plugin reads it. It
  canonicalizes the path, so a `..` match of a `.*` glob segment and a symlink
  to a directory above the project do not pass. A path that does not exist
  does not pass.

The project globs also go through
`fallow_config::glob_validation::disk_glob_pattern`, so a `.*` segment does
not match `..` and the glob does not list the parent directory.

For Jest, Vitest and Stylelint, the boundary is the project root, not the
`root` argument of `resolve_config`. In a workspace run, that argument is the
workspace package directory, and a package config can name a sibling package.
The registry calls `Plugin::resolve_config_in_project` with both roots. A
plugin that reads config paths overrides it. The default calls
`resolve_config`. The Jest, Vitest and Stylelint plugins override it. The
Rstest plugin does not, so its boundary is the `root` argument. In a workspace
run, Rstest therefore does not follow a sibling package. This is stricter than
the project root.

The Nx plugin also keeps the `root` argument as its boundary. It reads the
`package.json` of a local plugin or executor path, and the executor and
generator collections that the manifest names. Nx resolves these paths from
the workspace root. The root run reads each `project.json` of the workspace
with the project root as `root`, so a local executor in a workspace package
still resolves.

A declared `always_used` pattern is matched against the project-relative path
without a `**/` rewrite, so it covers a root-level file only. A plugin that
reads a config at any depth must push the resolved path onto
`always_used_files` itself, or the file it just consumed is reported as unused.

## Config entry patterns that replace the defaults

A `PluginResult` with `replace_entry_patterns` removes the static
`entry_patterns()` of its plugin. Without `accumulate_config_entry_patterns`,
the last replacing config of the plugin wins. With it, the first replacing
config removes only the static defaults. The patterns that earlier configs
added stay, also from a config that did not replace. The Jest, Playwright,
Rstest, Jasmine, Vitest and Nitro plugins accumulate.

A replacing config with no entry pattern keeps the static defaults, because
the reader can have missed a dynamic value. A plugin that knows that the tool
loads no file by convention sets `EmptyEntryPatterns::RemoveDefaults`. Nitro 3
uses it, because it scans no directory without `serverDir`.

Vitest resolves `test.include` and a reporter path against the directory that
it runs in. It finds a `vitest.config.<ext>` or `vite.config.<ext>` file in
that directory, so for these names the plugin uses the directory of the
config. A config with another name, such as `vitest.config.e2e.ts`, loads only
through `--config` from a package script, so the plugin uses the `root`
argument. The include globs of a config that runs below `root` get the prefix
of that directory. Only a config that runs in `root` replaces the defaults. A
config below `root` is often a fixture, and its `test.include` must not remove
the test entries of the project. A replacing config keeps the bench files,
because `test.benchmark.include` is a separate Vitest option with its own
default.

Vitest also runs type test files. It reads them from `test.typecheck.include`
when `test.typecheck.enabled` is true or when a script passes `--typecheck`.
The default include is `**/*.{test,spec}-d.?(c|m)[jt]s?(x)`. A config
`typecheck.include` replaces that default. The plugin registers a configured
`typecheck.include` as entry patterns, also without `enabled`. It registers
the default include only for `enabled: true`. `enabled: false` or an empty
`typecheck.include` registers no type test. These globs use the same
directory as `test.include`, and they stay when a `test.include` replaces the
defaults.

A package script that runs Vitest with `--typecheck`, `--typecheck.enabled`
or `--typecheck.only` enables the type tests of the config that it uses. That
config is the `--config` file, else the config that Vitest finds in the
package directory. Vitest tries `vitest.config` before `vite.config`, and the
extensions in the order `ts`, `mts`, `cts`, `js`, `mjs`, `cjs`. It does not
look in the parent directories. The config read of the plugin reads the
`package.json` next to the config to find these scripts. The flag overrides
`enabled: false`. The last value of the flag wins, and a `--` ends the
options. A `--typecheck.include` value replaces the include of the config.
Without a config, the plugin registers the default include, or the
`--typecheck.include` values, below the package directory. Vitest does not
pass the flag to a test project, so a config with `test.projects` gets no
type tests from the flag.

The flag path has these known limits. Each one makes the plugin register
more type tests than Vitest runs, except the last one:

- A `cd` before the command, `--root` and `--dir` do not change the base of
  the globs.
- `typecheck.exclude` and a negated include entry do not remove type tests.
- A `--typecheck=false` of one script does not remove the type tests that
  the config enables.
- A `--config` value without an extension does not resolve. The plugin then
  registers no type tests for that config.

An inline project of `test.projects` reads `typecheck.enabled` and
`typecheck.include` with the same rules as a config file. It merges them with
its base config, as for `test.include`. The plugin registers the type test
globs below the directory of the project. `test.exclude` does not apply to
type tests. A project `typecheck.include` counts also without `enabled`, as
for a config file. Vitest runs those files only when `enabled` is true, so
this credit is conservative.

A config without a root `test.include` also replaces the defaults when each
entry of `test.projects` is an inline object. The plugin then registers the
globs of every project, with the default include for a project that sets no
include. So the static `**/__tests__/**` pattern does not make a helper
module an entry point. A string entry, a spread or a call in
`test.projects` can name projects that the plugin does not read, so such a
config keeps the defaults. A config also keeps them when the plugin cannot
read the include values of a project or of its base in full: a spread in
the project or in its `test` object, a `test`, `include`, `root` or `dir`
value that is not a literal, or an `extends` file that it cannot read.

A package script that passes a config below the package root with `--config`
runs Vitest in the package root. The normal plugin run reads such a config
against its own directory, so `resolve_script_config_files` reads it again
against the package root. Both results add up. A `vite.config` file next to
a `vitest.config` file is shadowed only when the `vitest.config` file does not
name it: a `projects` entry, an `extends` path and an import all load it.

Playwright reads `playwright.config.<ext>` and `playwright.<name>.config.<ext>`
by file name, and a config with any other name through `--config` or `-c`
from a package script. Playwright resolves `testDir`, `globalSetup`,
`globalTeardown` and a reporter path against the directory of the config, not
the directory that it runs in, so the plugin reads a script config the same
way as a config that it finds by name.

The test entries of a Playwright config come from `testDir` and `testMatch`
of the top level and of each project. The plugin reads each branch of a
spread conditional in `projects` and in a `testMatch` array. A value that it
cannot read, such as `projects: shard([...])` or a call as `testMatch`, keeps
a fallback. When `testDir` is the project root, the fallback is the
Playwright default `testMatch` (`*.{spec,test}.<ext>`), so that an unused
source file stays reportable. Below a dedicated `testDir`, the fallback is
every script file. A glob with a directory part is narrowed below `testDir`
only when no directory name of the glob names `testDir` or a parent of it,
because Playwright matches the glob against the absolute path.

A regular-expression `testMatch` or `testIgnore` becomes globs when it
matches inside one path segment: literal characters, escaped punctuation,
`.`, groups of literal alternatives, `?`, top-level alternatives, a leading
`.*` and a trailing `$` (see `playwright/test_regex.rs`). The `testMatch`
globs select every file that the expression selects and can select more: a
`.` becomes `*` or `/`, case is ignored (also the Unicode folds of `s` and
`k`), and an `m` flag removes the end anchor. They select only script files,
as Playwright does. An expression without a `$` can also match a directory
name, so it also selects the files below such a directory. When a name can
match at or above `testDir`, the scope keeps every script file. A `testMatch`
expression without a translation keeps every script file below `testDir`
(or the config directory) and records a `plugin-config-unreadable` advisory
with the key `testMatch` and the reason `regex-not-translated`.

The `testIgnore` globs select only files that Playwright ignores, because a
broader exclusion makes a test file look unused. The plugin reads only
string literals and regular expressions without a spread in the array. It
leaves out a glob with braces, an expression with a `.`, and an expression
with the `y` or `g` flag. A regular expression keeps its case unless it has
the `i` flag.

A project element `a ? {...} : {...}` gives one project for each branch. A
branch that is not an object literal adds the fallback scopes, and the other
branch keeps its entries.

A Playwright `webServer` can start an app that exists only for the tests,
such as `app/` for `pnpm start` with a `start` script
`cd ./app && pnpm run dev`. The plugin follows each `webServer.command`
through `cd`, the `--dir`, `-C`, `--prefix` and `--cwd` options, the
`webServer.cwd` and the package scripts that it runs (`web_server_app.rs`).
A folder counts when a command that can start a server runs in it. A setup
command such as `install` or `build` does not count. The plugin keeps a
folder below the config folder that has its own `package.json`. Entry
discovery then moves the runtime entry points below such a folder to the
support role. Two kinds of entry stay runtime: an entry that the user
lists in `entry`, and an entry in a folder that a workspace pattern of the
root manifest declares, the app folder included. The coverage gap rules then
skip the files that only the app reaches. A server that runs in the config
folder itself, such as `vite dev` next to the config, adds no folder
(issue #5270).

The run directory is not always the base of the globs. The Vitest root is
`test.root`, else the Vite `root`, against the run directory. `setupFiles`,
`globalSetup` and a reporter path are relative to the Vitest root. A value
that names a top-level array binding gives the array values and the values
that top-level `push`, `unshift` and `splice` calls add, also in an `if` or
`try` statement, so a `globalSetup` file that a condition adds counts. The include
globs are relative to `test.dir`, else to the root. Vitest does not resolve
`test.dir` against the root, so a relative `dir` is relative to the run
directory. A
config whose include directory is outside the plugin root adds no entries.
An inline project in `test.projects` goes through `ProjectScope`: it merges
its base config, gets its own `root` and `dir`, and runs the default include
when it sets none. A project element `mergeConfig(a, b)` is one inline
project, also inside parentheses, `as` or `satisfies`. The plugin reads each
argument that resolves to an object, also through `defineProject(...)` or a
local variable, and merges the arguments as Vite does (see the list below).

An inline project's `test.environment` credits the package Vitest loads, even
without installed packages. For example, `edge-runtime` credits `@edge-runtime/vm`
and a custom `foo` credits only `vitest-environment-foo`. In `mergeConfig`, a
later literal overrides an earlier one. A dynamic override can be `undefined`,
so the plugin keeps the last literal as a possible environment.

A project element can also be a call of another config helper, such as
`await defineVitestProject({ ... })` of `@nuxt/test-utils/config`, or a
variable that holds one. The plugin reads the config that the helper gets.
The helper can add settings of its own, so such a scope is never complete.
`@nuxt/test-utils` before 3.22 resolves a setup file from the Nuxt
`srcDir`, and later versions resolve it from the project directory. The
installed version decides which directory goes first. Without an installed
version, that is the project directory. The other directory counts when the
first one does not hold the file.

The merge rules are:

- `include` and `exclude` concatenate in argument order.
- `setupFiles` and `globalSetup` concatenate when one side is a list. A
  later single string replaces an earlier single string.
- `root`, `envDir` and `mode` come from the last argument that sets them.
  `test.root` wins over the Vite `root` of a later argument.
- An `oxc` object replaces an earlier `oxc: false`.

An argument can be an import that the plugin cannot read, so the scope of
a merged project is never complete, and the default include stays. When the
config exports `mergeConfig(...)`, the `test.projects` lists of all
arguments concatenate.

A `test.projects` string entry can name project config files by path or by
glob, also with a brace group such as `vitest.config.{e2e,unit}.ts`. The entry
is relative to the Vitest root, which `<rootDir>` also names. A negated glob
removes matches of the other globs, and no path without a glob. Config
discovery finds only `vitest.config.<ext>` and `vite.config.<ext>`. The plugin
reads each other match, such as `vitest.unit.config.ts` or
`vitest.config.browser.mts`. That file is the root of its project: its
includes, setup files and module options are relative to its own directory.
A `vitest.config.browser.mts` that no entry and no script names stays unread.

## Source locations that a config moves

Astro, SvelteKit and Remix load files by convention, and one config option can
move a convention location. Examples are `srcDir`, `kit.files.params` and
`appDirectory`. The plugin lists the default location of each option in
`SourceLocations` (`crates/core/src/plugins/source_locations.rs`).
`SourceLocations::apply` then writes the static entry patterns, used exports
and always-used files again for the configured location. A new static pattern
therefore needs no second list for the moved location.

- A default below a moved location moves with it. `files.src: "app"` moves the
  routes to `app/routes`, unless `files.routes` has a value.
- A location can be a directory, a path without an extension or one source file.
  A source file replaces only the patterns that name one file.
- A value with a leading slash is a filesystem path.
- `option_paths` gives each possible value of an option: both branches of a
  conditional, both sides of `??` and `||`, and the default when the value is
  not static or a later spread can replace it. The default patterns stay only
  when the default stays possible.
- `is_active_config` skips a config that the tool does not load, because another
  config comes first in its search order.
- A config in the plugin root replaces the static entry patterns and used
  exports. An old module in the default location then becomes a finding. The
  static always-used files stay. A config below the root only adds patterns.

## Entries that a source file declares

Some tools name a bundle entry in an ordinary source file, not in a config
file. Alchemy is one: a Worker or a function names its entry in a `main`
property, and a Worker module declares it as often as a stack file does. The
plugin stage reads only config files, so it cannot see these declarations.

Extraction reads them instead (`crates/extract/src/alchemy.rs`), in a file
that imports `alchemy` or an `alchemy/*` subpath. A form counts only when its
target is certain from the source alone: `new URL(..., import.meta.url)`,
`import.meta.dirname` or `__dirname` joined with a literal, a literal next to
a `rootDir` of one of these forms, or a literal in a stack file. A literal in
another file is relative to the working directory of the CLI, so it is not
read.

Extraction records each target as a speculative namespace import whose whole
object is used, with an out-of-thread load kind. Thus the target and its value
exports stay reachable only while the declaring file is reachable. A type
export of the target stays reportable, because the platform reads no type. A
missing target is dropped without an `unresolved-import` finding. A `main`
that names the declaring file
(`import.meta.url`) marks the `default` export and the exported classes with a
platform base class as used by a side effect. A class counts when the root of
its `extends` expression is a binding imported from Alchemy,
`cloudflare:workers` or `@cloudflare/containers`. An exported error class stays
reportable.

The plugin itself makes each `alchemy.run.*` file a support entry, because a
stack runs at deploy time.

An Astro integration is another. A hook passes a module path to an integration
function, in any source file or package
(`crates/extract/src/visitor/visit_impl_astro_entries.rs`). Extraction records
each path as a speculative import of the exports that Astro reads:

| Function | Option | Exports |
| --- | --- | --- |
| `injectRoute` | `entrypoint`, else the deprecated `entryPoint` | the page exports for an `.astro` file, else the endpoint exports |
| `addMiddleware` | `entrypoint` | `onRequest` |
| `addClientDirective`, `addDevToolbarApp` | `entrypoint` | `default` |
| `addRenderer` | `clientEntrypoint`, `serverEntrypoint` | `default` |
| `setAdapter` | `previewEntrypoint` | `default` |
| `setAdapter` | `serverEntrypoint` | `createExports`, `start`, `default` and the names in `exports`; every export with `entrypointResolution: "auto"` |

The name `injectRoute` is specific to Astro. The other functions count only in
a file that has an `astro:config:setup` or `astro:config:done` hook, or that
imports `astro`, because other libraries use the same names.

An option value can be a string, a `new URL(..., import.meta.url)`, a join on
the module directory, a `const` of one of these, or a conditional of them.
Astro resolves a string as a package path and then from the project root. So a
relative string resolves from the nearest package directory, and then from the
analysis root. Another export of the module stays reportable. A missing target gives a
finding only for a `new URL(...)` with a file extension. An options object in a variable, a loop over a route
list and a path from a function call are not read.

These imports have the path reference load kind. They close no cycle and cross
no architecture boundary. A `new URL(...)` in a `const` is also an edge of its
own, with the out-of-thread load kind. They also do not make the integration a common
importer for `duplicate-export`: each page can export `prerender`.

## Built-in plugins on the manifest engine

A built-in plugin can declare its manifest rules in the external
`manifestEntries` shape and evaluate them with `seed_parsed_manifest`. The
gates, the `${...}` interpolation and the root containment are then the same
as for an external plugin. The `kibana` plugin works this way.

The external path finds manifests with its own bounded walk. A built-in plugin
uses normal config discovery instead: the manifest file name is a config
pattern, so the discovery walk captures each manifest as a config candidate,
and the root run probes it in every ancestor directory of a source file. The
plugin reads each manifest in `resolve_config`, with the project root as its
root, so a manifest in a workspace package seeds a project-relative pattern.
The workspace runs skip the config because the root run already read it.

Kibana has no root manifest. The plugin activates when the candidate index
holds a `kibana.jsonc` anywhere below the root. In production mode, which has
no candidate index, it probes the directories of the discovered files and
their ancestors. Runtime entries come only from manifests with
`"type": "plugin"`: `public/index` when `plugin.browser` is `true`,
`server/index` when `plugin.server` is `true`, `common/index`, and each
`plugin.extraPublicDirs` index. A package manifest (`shared-browser`,
`shared-server`, `shared-common`) seeds no entry: the package index is
already a default index entry of its workspace. The Scout files that the
Scout runner loads by name (`test/scout/**/*playwright.config.ts` and
`global.{setup,teardown}.ts`) are support files, so they go to
`always_used_files`. A class that implements `Plugin`, `PrebootPlugin` or
`AsyncPlugin` gets `setup`, `start` and `stop` as used class members, because the platform calls them on the
object that a plugin entry returns.

## GitHub Action manifests

The `github-action` plugin reads `action.yml` and `action.yaml` in the package
root. It activates only when `runs.using` starts with `node`, so a composite or
Docker action, such as the Fallow action, changes nothing. The `runs.pre`,
`runs.main` and `runs.post` values go through the package entry resolver
(`resolve_entry_path_with_tracking`), the same resolver as a `package.json`
`main` field. The tsconfig output map, the output-directory-to-`src/` map and
the source index fallback then apply. The plugin collects the skipped paths,
so a missing target writes no warning. An action in a nested directory, such
as `.github/actions/<name>/action.yml`, is not read.

## MkDocs and Zensical site assets

The `mkdocs` plugin reads `mkdocs.yml`, `mkdocs.yaml` and `zensical.toml`.
Both tools are Python tools with no npm dependency, so a config file
activates the plugin. A JavaScript project often keeps its site in a
directory such as `docs/` that is not a workspace package. The plugin
therefore activates on a config anywhere below the root, through
`ConfigCandidateIndex::any_descendant_contains`. Config discovery then reads
each nested config that is an ancestor of a source file. In production mode,
only a config in the root activates the plugin.

Each item of `extra_javascript` and `extra_css` is a path string or a
mapping with a `path` key. The plugin joins the path to `docs_dir` (default
`docs`) next to the config, and resolves `.` and `..` without the
filesystem. It drops a path that leaves the root or names a URL. Zensical
keeps the same keys in its `[project]` table. The YAML reader accepts the
custom tags of a Material for MkDocs config, such as `!!python/name:` and
`!ENV`.

Each entry rule sets `PathRule::package_relative`. The workspace prefix then
applies also when the path starts with the name of its package. A site in a
workspace package named `docs` with the default `docs_dir` needs this. The
flag matters only for a workspace pass that runs without the root pass, for
example in production mode with no root config.

## Mintlify sites

The `mintlify` plugin reads `docs.json` and the older `mint.json`. It
activates from a `mint` or `mintlify` dependency, from a config in the package
root, and from a config in a folder below it whose `$schema` is a Mintlify
schema. Other tools also use these file names. A config below the root
therefore needs a Mintlify `$schema`, or a `navigation` object or list and no
`$schema`. In production mode only a dependency or a config in the package root
activates the plugin.

Mintlify loads each `.css` and `.js` file of the site folder on every page. The
plugin keeps these files alive, without the files that `.mintignore` excludes.
It reads only the patterns after the last negated pattern. For a site in the
package root it leaves out the `.js` files, because that folder also holds
other code. It leaves out the `.js` files of a site folder with a
`package.json`, and those of each workspace package below a site, because a
package also holds other code.

Mintlify resolves an import such as `/snippets/note.mdx` from the folder of the
config. For a config below the root, the plugin gives that folder a scoped path
alias with the prefix `/`. `crates/graph/src/resolve/root_relative.rs` resolves
such an import of an `.mdx`, `.jsx` or `.tsx` file only from the deepest site
folder. A package below the site folder keeps its own root.

## VitePress `vite` block

The `vitepress` plugin parses `.vitepress/config.*` and
`.vitepress/config/index.*` in each directory, because `vitepress build <dir>`
can name any directory as the site. Each theme file is an entry, because a
Markdown page can use a theme component that no source file imports. The
`vite` key of the config object is a Vite config:
`vite::credit_dependency_lists` credits its `optimizeDeps` and `ssr` lists
with the prefix `["vite"]`, and its `resolve.alias` entries become path
aliases. Imports in `<script setup>` of a Markdown page are not read.

## Egg.js load units and tegg modules

The `egg` plugin activates on `egg`, `@eggjs/core` or `@eggjs/tegg`, or on an
`egg`, `eggPlugin` or `eggModule` key in `package.json`. The Egg loader loads
the files of a load unit by directory convention. The plugin follows
`packages/core/src/loader/egg_loader.ts` of the Egg repository.

- The static entry patterns cover the load unit at the package root. They are
  two globs only, because every active workspace adds them to one compiled
  glob set.
- A nested load unit, such as an example app or a test fixture app, has a
  `config/config.default.*` or a `config/plugin.*` file. These are config
  patterns with a `**/` prefix. For each nested unit, the plugin walks the unit
  and seeds each convention file as one literal entry path.
- tegg loads every source file of a directory whose `package.json` has an
  `eggModule` object. The `package.json` hook walks the package for these
  directories, or reads `config/module.json` when it exists. Each module file
  is one literal entry path. The walk skips the directories and files that
  `LoaderUtil.filePattern` of tegg skips.

Nested units and modules use literal paths and not globs. A repository can
hold hundreds of fixture apps and modules. One glob for each of them makes
the glob set too large to compile, and then no plugin entry point applies.
`discover/entry_points.rs` logs a warning when that happens.

The plugin credits each `package` value of a `config/plugin.*` file, the
`package` values of `config/module.json`, and `egg.framework`, `egg.tscompiler`
and the package specifiers of `egg.require`. A load unit without
`egg.framework` also credits `egg`, the default framework that `egg-bin` and
`egg-scripts` start. Each credit goes to the owning manifest: the nearest
`package.json` that has a dependency section and is not in a `test` or
`fixtures` directory. A fixture app manifest does not install packages, so
its enclosing workspace package must declare them. A credit never goes to the
whole project, because a package that only another workspace names is still
unused in this one.

The plugin has no tooling dependencies. The Egg binaries (`egg-bin`,
`egg-scripts`) are credited by the scripts that call them.

## Configs exported through `mergeConfig`

A Vite, Vitest or Vite+ config can export `mergeConfig(defaults, overrides)`.
Each argument can be an object literal, a `defineConfig(...)` or
`defineProject(...)` call, a local variable, or a nested `mergeConfig(...)`.
The call can also be the value that a config callback returns, and an argument
can name a local of that callback. The `extract_config_*` readers in
`config_parser.rs` read every argument
that resolves to an object, as Vite merges them:

- A list value concatenates in argument order.
- A single value comes from the last argument that sets it. When that value
  is not static, the reader gives no value, and an earlier static value does
  not apply.

Before a reader runs, the constant inline pass replaces a list element
`defineProject(value)` or `defineConfig(value)` with `value`. A
`test.projects` list of such calls then gives its project objects, also when
`value` names a local constant.

The same pass replaces a list element `...[a, b]` with `a, b`. A spread of
`test ? [a] : [b]` gives `a, b`, and `test && [a]` gives `a`, because the
reader cannot know the test. A branch without a known array stays a spread. A `test.projects` list
of `...(flag === false ? [] : [defineProject(value)])` then gives each
project object. The rule applies to each list in a config, not only to
`test.projects`.

## Export forms of a script config

`config_parser_export_forms.rs` rewrites the parsed config once, so a reader
only looks for a default export, a `module.exports` assignment and a literal.
A new export form belongs in this module, not in a reader.
`config_parser_export_arguments.rs` puts the arguments of a call in the place of
the parameters. `config_parser_export_facts.rs` finds the names that the file
changes. `config_parser_export_effects.rs` finds the functions that change an
object that they do not make.

The syntax changes first:

- `export { config as default }` and `export = config` become
  `export default config`.
- `exports = module.exports = config` and `module.exports = exports = config`
  become `module.exports = config`.

Then the exported value changes. The value can be the export, the value of an
exported variable, an element of an exported list, or an argument of
`defineConfig` or `mergeConfig`:

- A call to a function of the file, such as `make()`, becomes the literal that
  the function returns. When the function has more statements and no other
  reference, the call becomes the function, because the readers read the value
  that an exported function returns. In the other cases, each `const` local
  takes the place of its name.
- Each argument takes the place of its parameter, also through a static key of
  the parameter and a destructured parameter.
- A key of a literal argument becomes its value. A key of a name stays a key, as
  in `base.entry`. Other code can change the object of a name, so its value in
  the declaration never decides a result.
- `Object.assign({}, a, { b })` becomes `{ ...a, b }` in each position. An
  exported `Object.assign(base, { b })` changes in the same way.

The rewrite runs in two stages. The first stage runs for each parse, also for
the readers that accept only literal values. Those readers follow no names, so
the result is an object with all its keys, or the call stays. The export
syntax also stays when the exported value still holds such a call, or when the
value needs too many steps to follow. A call to an imported or global function,
such as `defineConfig`, does not have this effect. The second stage runs before
the constant inline pass and can give spreads and functions.

A call stays when the file does not show its value. The readers then read it
like a call to a function of another file. Examples:

- the function hides an argument, as in `[options.entry].flat()`;
- an argument for a parameter with a default can be `undefined`, as in
  `process.env.ENTRY`. A call gives a value only when it is a helper of the
  `path` module or `require.resolve`, and the file does not change that name;
- another value names the target of `Object.assign(base, ..)`, or the target is
  not an object literal or a module;
- the function reads a key that the argument also gives to the config, and the
  argument is a name, as in `make(base)` for `(o) => ({ entry: o.entry })`;
- the function writes to an object, or passes an object of its own or a local to
  a call that can change it, and names one of its literal objects more than
  once. `OwnObjects` makes this check once for each call. It does not follow
  which name holds which object. A plain value, such as the string of `o.name`,
  gives no access to the object;
- an argument reads a name that the function also binds;
- the function uses a parameter without a known value, except a string such as
  `process.env.ENTRY`;
- a later statement, or another part of the exported value, changes a name that
  the call or the function reads;
- a write changes the name of the function, or a parameter has the name of
  another binding;
- an object has a getter, a computed key or `__proto__`;
- the file declares its own `Object`, or writes to `Object`.

A reader can miss a value in the rewritten config that it finds in the original
one. Examples are a value that moves into a condition, or a spread of a config
that another module changes. So the parser keeps both forms, and a plugin reads
both when they differ (`config_parser_config_forms.rs`). `read_forms` runs the
reader two times, also for the configs that the reader opens itself.
`PluginResult::add_original` joins the results:

- each file, package and pattern of the original form stays;
- an alias of the original form gives way when the rewritten form has its prefix
  or a shorter one. When the rewritten form gives the prefix more targets, and
  the target of the original form is one of them, the original alias stays;
- all entry files share these aliases. An entry that only the original form has
  resolves its imports with the alias of the rewritten form;
- the original form decides whether the config replaces the default patterns of
  the plugin;
- the messages about the config come from the rewritten form.

A change of the export syntax also gives two forms. A reader outside
`resolve_config` must call `read_forms` with its own join to get the rewritten
form, as the script command readers and the Nuxt layer walks do. Without
`read_forms`, it gets the original form. A `read_forms` inside another one keeps
the form of the outer one, so a result never has values of both forms before the
join. Values that belong together, such as the Markdown format and the page
directories of Docusaurus, must come from one read.

The rewrite can thus only add credit for a file or a package. To support a new
form, extend the rewrite.

All exports stay when a write such as `module.exports.entry = value` changes a
key that an object of the file has. The number of calls, the nodes and the text
of the copies, and the number of key lookups have limits. The limits for nodes
and text are separate, so long names in a shared object take no nodes from a
list of builds.

The constant inline pass puts an exported list in the place of its name, as in
`const configs = [a, b]; export default configs`. A list that `push` or
`unshift` extends has the added entries. A list that a write or another method
changes stays unread.

## Constants and functions in a script config

A config can keep a part of its value under a name. Before a reader runs, the
constant inline pass puts the literal value in each property value, list
element and spread that names it. `config_parser_literals.rs` holds the rules:

- A top-level `const` or `let`, or a local of an exported callback or of a
  top-level function, gives its object, array or string literal. The name must
  have one binding in the file and no writes.
- A config object binding that statements mutate before returning or exporting
  it keeps each unchanged key (`config_parser_changed_values.rs`). Unconditional
  property writes replace or add keys, conditional writes keep existing values
  and add absent keys, and `push` or `unshift` calls extend array properties.
  Complete-list keys (`include`, `exclude`, `testMatch`, `testIgnore`, and
  similar keys outside additive objects such as `optimizeDeps`) are removed
  whenever a conditional write, a mutating call, a computed key, an unknown
  `Object.assign` source, or a merge replacement reaches them. Indirect writes
  through aliases or local helper calls remove only the mutated keys. An
  unconditional reassignment to another non-merge value leaves the binding
  unresolved.
- An array that `push` and `unshift` statements extend gives its own entries
  and the added entries, also from an `if` branch. When the file changes the
  array in another way, for example through an alias, in a loop or with
  `splice`, the array has no known value.
- A call to a top-level function, such as `presets: makePresets()`, gives the
  literal that the function returns. When the function has more than one
  `return` with an array, the call gives the entries of each one. As a list
  element, each `return` is an element of its own.
- `[...].filter(Boolean)` gives the array.

A list holds the entries of each run of the config. The pass does not follow
the value of an argument or a condition, or the order of a `push` and a copy.

The pass does not run code. A value that depends on a parameter, an import or
a computed member stays as it is. A function that nothing calls gives no
value. The pass limits the number of copied nodes and the nesting of copies.
Copies for spreads and calls have their own limit, so an unused list does not
stop the copies for a name in the config.

The options object of another call, such as a plugin call, is not a config.
An imported argument gives no object, because the parser does not follow
imports. Code that calls `find_config_object` directly still reads one
object only.

## Vite+ config blocks

Vite+ keeps the config of each tool that it bundles in `vite.config.*`.
Each block goes to the code that reads the same tool elsewhere:

- `build`, `environments`, `resolve` and `root`: the Vite plugin. A
  `vite-plus` dependency enables it, so the build inputs, `build.lib.entry`
  and the default Vite entries count for a project that lists no `vite`.
  The Vite rule for exports applies too: Vite+ reads only the `default`
  export of `vite.config.*`, so a named export needs an importer. Vite
  plugin readers also unwrap `lazyPlugins(...)` callbacks from `vite-plus`.
  They follow `await import(...)` bindings inside the callback body.
- `test`: the Vitest plugin. A `vite-plus` dependency enables it.
- `pack`: the Vite+ plugin. Each `entry` is a runtime entry point. `pack` is
  one tsdown config or an array of them.
- `lint`: the Vite+ plugin, with the Oxlint rules for `jsPlugins`,
  `overrides[].jsPlugins` and `extends`.
- `fmt`: nothing. The block holds formatter options only.
- `staged`: the hook scanner, like a lint-staged config. It credits packages
  only.
- `run.tasks`: the script layer, keyed `vp:<task>`. A task with `cwd` gives
  no command, because its paths resolve against another directory.

The hook scanner and the task scripts read the first root `vite.config.*` of
the project root and of each workspace root. A nested config in a fixture
directory gives no command.

`vp <subcommand>` credits `vite-plus`. The bundled tool decides how the
arguments are read: `vp lint` and `vp fmt` take file targets that are not
entry points, `vp test -c <file>` sends the file to the Vitest plugin, and
`vp pack <file>` makes an entry point. `vp run <task>` and `vpr <task>` call a
declared script. `vp exec`, `vp dlx` and `vpx` run their child command, as a
command wrapper does.

## GraphQL config files

The `graphql-config` plugin reads `graphql.config.*`, `.graphqlrc`,
`.graphqlrc.*`, and the `graphql` key in `package.json`. GraphQL tools read
the files that the `schema` and `documents` globs name, so the plugin pushes
these globs to `always_used_files`. It reads the top level and each
`projects.<name>` entry. Each glob is relative to the directory of the config
file. Only a glob whose extensions are all GraphQL extensions (`graphql`,
`gql`, `graphqls`) gets credit. An import reaches a source file, and a credit
for a broad glob such as `src/**/*.tsx` hides real unused files. A URL and a
negated glob get no credit. The plugin does not apply a negated glob to the
other globs, so a file that a negation excludes stays used. A workspace run
reads a package config with the package directory as its root. A glob that
climbs out of the package, such as `../../shared/*.graphql`, becomes a
parent-relative entry pattern.

A tool that reads the config often depends on `graphql-config` only
transitively. So the plugin also activates from a config file anywhere below
the root, through the candidate index of the discovery walk, and from a
`graphql` object in `package.json`. Production mode has no candidate index,
so the plugin probes only the root for a config file. The `graphql-codegen`
plugin reads `graphql.config.*` too. Both results add up.

The `graphql-codegen` plugin reads `documents` and `schema` at the top level
and in each output of `generates`. A value can be a string, an array, or a
map from a glob to its loader options. Each glob becomes an entry pattern.
Codegen resolves a glob from its working directory, so the plugin resolves
it from the root, not from the directory of the config file. A negated glob
excludes files from the other globs of its scope. A top-level negated glob
also applies to each output. Only a `schema` glob that passes the
GraphQL-extension filter of the `graphql-config` plugin gets credit, so a
URL, a JSON introspection file, and a TypeScript schema module get none. A
glob that climbs out of a workspace package becomes a parent-relative entry
pattern. An absolute path outside the root gets no credit.

Codegen tries several package names for a `plugins` or `preset` name, for
example `@graphql-codegen/<name>` and `graphql-codegen-<name>`. The plugin
credits the first one that the manifest declares, or else the name as written.

## pnpm hook files

The registry calls `is_enabled_with_deps` and `is_enabled_with_files`, not
`Plugin::is_enabled`. A plugin that activates from a file must probe for the
file in one of these methods. The pnpm plugin probes the root for
`pnpm-workspace.yaml`, `pnpm-lock.yaml`, `.pnpmfile.cjs`, and `.pnpmfile.mjs`,
and also activates from a `packageManager` field that names pnpm. pnpm loads
the pnpmfile next to the lockfile. The `pnpmfile` setting in
`pnpm-workspace.yaml` (one path or a list) or in `.npmrc` moves it. The plugin
reads both settings and marks the files as used.

## Author verification

Use `plugin-check` as the primary read-only authoring check:

```bash
fallow config plugins --format json --quiet
fallow project info --plugins
```

`plugin-check` reports activation and manifest-entry evidence. Advisory
findings return success, while invalid configuration or serialization errors
return exit code 2.

For built-in changes, add a focused plugin test and an end-to-end fixture that
proves entry points and usage crediting.

## Package and exact aliases

`crates/core/src/plugins/alias_replacement.rs` decides how an alias of Vite, Vitest,
webpack, Rspack or Rsbuild is applied.

- An alias from one package to another, such as `react: "preact/compat"`, credits
  the replacement package. The original name is a provided dependency.
  If the manifest declares only `@types/react` for `react`, the resolver also
  credits `@types/react` through a type-only edge. For `@m/ui`, the companion
  package is `@types/m__ui`.
- An exact key matches one import only. Examples are `react$` in webpack and
  `/^react$/` in Vite.
- The resolver matches each path alias as a prefix. An exact key of a declared or
  installed package therefore gives no path alias. Its replacement file is an
  entry point, and an import of a subpath still loads the package.
- An exact key that names no package of the project stays a path alias.
- A wildcard key such as `"@app/*": path.resolve(__dirname, "src/*")` in webpack gives
  the prefix `@app/` and the directory `src`. The option `kit.alias` of SvelteKit has
  the same form (`sveltekit.rs`). When a SvelteKit config has the key with and without
  `/*`, the key without `/*` is exact.
- An alias to the project root, such as `"@": path.resolve(__dirname)`, gives an empty
  replacement.
- Rspack and Rsbuild use the webpack reader (`webpack::push_path_aliases`). Rsbuild has
  the aliases at `resolve.alias` and at `source.alias`.

## Command wrappers in scripts

`crates/core/src/scripts/command_wrappers.rs` holds two tables of commands that
run another command. The child command gives the credits and the entry files. The options
of the wrapper give neither.

- `COMMAND_WRAPPERS`: the child is the argument list after `--`, as in
  `percy exec -- <command>`, or after the options, as in
  `c8 --reporter=text <command>`.
- `INLINE_WRAPPERS`: the child is one quoted argument, as in
  `nodemon --exec "<command>"`. The parser reads it as a script body.

`lerna exec` runs its command in the packages that `--scope` and `--ignore`
select. `--include-dependents` and `--include-dependencies` select every package.

A new wrapper needs a row in one table. It also needs a row in
`BINARY_TO_PACKAGE` when the binary and its package have different names.

## Vercel commands

`crates/core/src/scripts/vercel_commands.rs` reads `ignoreCommand`,
`installCommand`, `buildCommand` and `devCommand` of the `vercel.json` or
`vercel.ts` in the project root and in each workspace. The script layer reads
them as `package.json` scripts. Production mode leaves out `devCommand`,
because only `vercel dev` runs it. A config that `ignorePatterns` excludes gives
no commands.

## wireit commands

`crates/core/src/scripts/config_tasks.rs` reads `wireit.<name>.command` of each
`package.json`, and the script layer reads it as a script. The same rule in
`crates/config/src/workspace/package_json_wireit.rs` applies to the guard of `fallow fix`:

- An entry without a `scripts` entry of its name can run as a dependency of
  another entry, so it counts.
- wireit stops with an error when the script of that name does not call wireit,
  so such an entry does not count.
- An entry with only `dependencies` or `files` has no command.
- Production mode credits only the packages of the entries with a production
  script name, as for `scripts`. It does not follow `dependencies` to other names.

`PackageJson::run_commands` gives the `scripts` with these commands in place of
the call of wireit. Entry point discovery reads it, so `node lib/x.js` keeps
`src/x.ts`. The scope of hidden directories and the activation of plugins in a
workspace package read it too.

## nodemon and PM2 commands

`crates/core/src/scripts/nodemon_commands.rs` reads `nodemon.json`, or `nodemonConfig` in
`package.json` when there is no `nodemon.json`:

- It reads `exec`, else the `execMap` entry for the extension of the file that a
  `nodemon` script starts, else `node`. `main` is the file without an argument.
- A program in a list replaces `execArgs`. Only `node` gets `nodeArgs`.
- It reads `events`.
- A `nodemon` script with `--exec` replaces the program. A script with another
  `--config` or with `--cwd` does not load the config, so it does not count.
- Without a file, nodemon starts `main`, else `index.js`, else the `start` script.
- It does not read `script`, because nodemon ignores that key in a config.
- Production mode reads none of them, because nodemon runs in development only.

`crates/core/src/scripts/pm2_commands.rs` reads each app in an ecosystem file:

- PM2 resolves `script` from `cwd`. A path outside the package gives no command.
- An app with a spread, a computed key, a duplicate key, or a dynamic `script` or
  `cwd` gives no command. The same rule applies to the root object, and a call as
  the export gives no command.
- The interpreter arguments count only when the interpreter is known. PM2 ignores
  them for `interpreter: "none"`.
- The `args` of a script file are data for the app, so they give no credit.
- PM2 reads the named export `apps` of an ES module, not its default export.
- A YAML file, an array at the root of a JSON file, and a shell command with a
  `cwd` below the config are not read.

## mise hooks and file tasks

The mise plugin reads the commands of `[hooks]` and `[[watch_files]]` as task
commands in the project root. It does not read a `cd` hook, or the `script` of
an `enter` or `leave` hook with a `shell`, because these run in the directory of
the shell. The `file` of a task resolves from the config root and replaces `run`.

An executable source file in a task directory is a used file. On Windows, a
shebang marks it, as in mise. `task_config.includes` replaces the default
directories, and `task_config.excludes` removes paths and all
paths below them. The first config file with
the key sets each value, in the precedence order of mise. The plugin reads these
directories once for each package with a `package.json`. It does not read
a remote source, a glob in `includes` or an included TOML file.

## dotenv CLI

The `dotenv` plugin registers dotenv CLI usage for plugin discovery and Knip
migration. The shared script analyzer unwraps `dotenv` as an env wrapper and
`dotenvx run --` as a command wrapper. Binary resolution maps the two binaries
to `dotenv-cli` and `@dotenvx/dotenvx`. Plugin activation requires one of those packages as a
dependency or script evidence. `.env` files are not plugin config or entry
points, and the `dotenv` runtime library is credited only when source or a
supported Node preload actually uses it.

## gulp

The `gulp` plugin activates on a `gulp` or `gulp-cli` dependency. It makes
the `gulpfile` of each package root an entry point, with the extensions that
the gulp module loaders accept. A `gulpfile.js` or `gulpfile.ts` directory
gives its `index` file. The plugin credits no package: a gulpfile imports
`gulp`, and a package script that runs `gulp` credits it.

## n8n node packages

The `n8n` plugin activates on a `package.json` with an `n8n` block. It reads
the string values of `n8n.nodes` and `n8n.credentials`. Each value is a path
relative to the package root. A path to an existing file is the entry. A path
to build output maps to its source through the `tsconfig` output map
(`outDir` and `rootDir`). When no config maps the path, the plugin removes the
first path segment and looks for the source at the package root, because node
packages often set `outDir` without `rootDir`. A path that climbs out of the
package gives no entry. The entries have the runtime role.

The plugin also credits the members that n8n reads from a class that
implements `INodeType` or `ICredentialType`. The rule is scoped to the
implements clause, so other classes keep their findings.

## oclif CLIs

The `oclif` plugin activates on an `@oclif/core` dependency or a `package.json`
with an `oclif` key. It reads the `oclif` key, and the `.oclifrc`,
`.oclifrc.{json,js,mjs,cjs}` and `oclif.config.{js,mjs,cjs}` files of a package.
A config file of a workspace applies to that workspace.

The packages of `plugins` and `devPlugins` are used. A value with glob syntax
matches dependency names, close to `minimatch` in oclif: `plugins` against
`dependencies`, and `devPlugins` against `devDependencies` too. Each leading `!`
negates the pattern. A plain name is credited in every section. The credit of a
workspace applies to its manifest and the manifests above it. The credit of the
root manifest applies to every workspace.

The files of the `commands` directory, the `hooks` modules and the `helpClass`
module are entry points. With the `explicit` or `single` strategy, the `target`
file of `commands` is the entry. A path that starts with `/` is relative to the
package. A path below an output directory also covers its source, with and
without `src`: `dist/commands` gives `src/commands` and `commands`.

Under `includeEntryExports`, a module with an `identifier` other than `default`
keeps that export. The others keep every export: oclif scans a command file for
its class, and it takes any function of a hook that has no `default` export.

Limits:

- A `rootDir` or `outDir` with another name, such as `source` or `compiled`, is
  not mapped. The `tsconfig` files are not read.
- The methods that oclif calls on a base command class, such as `init`, `catch`
  and `finally`, can be reported as unused class members.
- When a package has the key and a config file, Fallow reads the file, as for
  other tools. oclif reads the key.
- The `globPatterns` of a `commands` object are not read, and neither is a path
  that a config file builds at run time.

## unplugin-icons imports

The `unplugin-icons` plugin activates on an `unplugin-icons` dependency. It
marks the `~icons/`, `virtual:icons/` and `virtual/icons/` module prefixes as
virtual modules, so an icon import is not an unlisted dependency or an
unresolved import.

The package credit is in `analyze/iconify.rs`, next to the credit for Iconify
markup strings. The analysis reads the import, re-export and dynamic import
specifiers of each resolved module, because `ModuleInfo` releases its dynamic
imports after resolution. An import of `<prefix><set>/<name>` credits
`@iconify-json/<set>`, `@iconify/json` and `unplugin-icons` when the project
declares them. unplugin-icons loads an icon set from `@iconify-json/<set>`
first and from `@iconify/json` next. The credit applies to the whole project,
the same as the markup credit, because a package can bundle the icon imports
of another workspace package.

## Nuxt module files

`nuxt/module_files.rs` adds the files that a Nuxt module loads by convention
from the app and from each of its layers. It merges the options of the module
in this order: the inline options, the config key, and the configs of the
local and the installed layers. The options of each environment block, such
as `$production`, also add entry points. A module that the config imports has
no name in `modules`. It counts when its config key is set and a manifest
declares the package. The files start at the server directory, which
`serverDir` moves. The convention files below that directory are entry points.

`@nuxtjs/mcp-toolkit` (`nuxt/mcp.rs`):

- The definition files below `server/mcp/` are entry points. `mcp.dir` and
  `mcp.servers.<key>.dir` move the directory.
- The declared version of the toolkit selects the files. Version 0 also has
  the handler files and the Vue components in `mcp/` (`mcp.appsDir`) of the
  source directory. Version 1 also has `events/`, `index.*` and
  `extensions.*`. An unknown version has all of them.
- A file in another folder below `server/mcp/` is a helper and needs an
  import.

`@nuxthub/core` (`nuxt/hub.rs` and `nuxthub.rs`):

- `hub.db` selects the schema files in `server/db/`. A file with the name of
  another dialect needs an import.
- The module generates `@nuxthub/db`, `@nuxthub/kv` and `@nuxthub/blob`, and
  their `hub:` aliases. The package that declares `@nuxthub/core` does not
  have to list them. Another package of the `@nuxthub` scope is a normal
  dependency.

The `nitro-mcp-toolkit` plugin reads the same definition files for a Nitro
project. Each `mcp({ dir })` call in the Nitro `modules` selects a directory,
and the default is `server/mcp/`. The default patterns stay when the config
shows no call or when `dir` is not static.

## Iconify icon sets by name

An icon name uses `@iconify-json/<set>` without an import. The extractor reads
these forms, and `analyze/iconify.rs` credits the set when a manifest declares
it:

- An `icon` or `name` attribute with `<set>:<name>`, also as a template literal
  in a binding, such as `` :name="`jam:${icon}`" ``.
- An icon class `i-<set>-<name>` or `i-<set>:<name>` in any source file, as
  Nuxt UI, UnoCSS and the Tailwind icon plugins use it. A class name with a
  dynamic icon part, such as `` `i-circle-flags-${code}` ``, counts too.

A hyphen does not show where the set name ends, so the longest declared set
name wins. In a script, only string and template literals count, so a comment
gives no credit. The value of a text key such as `label` or `title` does not
count. In markup and stylesheets, the scan leaves out the comments.

The config readers credit the names that a config holds:

- A use of `presetIcons` of UnoCSS credits `@iconify/json`. The UnoCSS, Vite,
  Astro and Nuxt configs share `unocss::credit_icon_collection`. The
  `unocss.icons` option of a Nuxt config credits it too. An import without a
  use gives no credit.
- `icon.clientBundle.icons` and `icon.serverBundle.collections` of a Nuxt
  config credit `@iconify-json/<set>`.

## vite-plugin-pages routes

The `vite-plugin-pages` plugin activates on a `vite-plugin-pages` dependency
and reads `vite.config.*`. It finds the `Pages(...)` call in the `plugins`
array through the default import of `vite-plugin-pages`, also inside a
wrapper call. The shared reader is
`extract_vite_plugin_call_string_lists` in
`config_parser_vite_plugin_call.rs`.

Each `dirs` entry (a string, or the `dir` of an object) becomes the glob
`<dir>/**/*.{<extensions>}` relative to the Vite root: the `root` option, or
the config directory. A dir that climbs out of the workspace package becomes
a parent-relative entry pattern. A call without `dirs` uses `src/pages`. The
default extensions are the union of the Vue, React and Solid resolver
defaults. The options argument is an object literal or a top-level variable
with one. Another argument, or a `dirs` that is not static, gives no entries.
The `exclude` globs are relative to
each page directory, and an excluded file is not an entry point. The plugin
also marks `vite.config.*` as always used. The entries have the runtime role.

## Cloudflare cf CLI

The `cloudflare-cli` plugin activates on `cloudflare.config.ts`, including in
a Worker folder without a package manifest. The config is a runtime entry.
The plugin credits its default export and the `cf` tooling dependency.

A Worker can use a local import with `with { type: "cf-worker" }` or a literal
`worker.entrypoint` path relative to the config. The plugin also reads the
literal path of each `defineWorker` call, inline or in a constant, and of each
branch that a mode selects. The `entrypoint` of a `bindings.worker` call names
an export, so the plugin skips it. The plugin does not run config code or
assume Wrangler's conventional file names.

Production mode excludes root `*.config.*` files from the source graph.
The file walk keeps the root Cloudflare config for the plugin to read, so
the Worker stays reachable. An explicit ignore still takes precedence.

## Wrangler config location

A folder can hold only a Wrangler config, such as `workers/og/wrangler.jsonc`
with the `main` `../../src/workers/og.ts`. `wrangler::plugin_file_paths` adds
each discovered Wrangler config to the paths that the plugins match, also in
production mode. These paths add no config search root. A search root applies to
the configs of every plugin, and an example config in a fixture folder must not
change the result of another plugin.

## vite-plugin-pwa service worker

The `vite-plugin-pwa` plugin activates on a `vite-plugin-pwa` dependency and
reads `vite.config.*`. It finds each `VitePWA(...)` call in the `plugins`
array through the named import `VitePWA` of `vite-plugin-pwa`, also inside a
wrapper call or a conditional branch. The shared reader is
`read_each_vite_plugin_call` in `config_parser_vite_plugin_call.rs`.

With `strategies: "injectManifest"`, vite-plugin-pwa builds the service
worker from `path.resolve(root, srcDir, filename)`, and no module imports
that file. The plugin makes that file an entry point with the runtime role:

- `root` is the Vite `root` option, read from the config directory. Without
  the option, the root is the config directory.
- The defaults are `srcDir: "public"` and `filename: "sw.js"`.
- An absolute `srcDir` or `filename` replaces the segments before it.
- A path that climbs out of the workspace package becomes a parent-relative
  entry pattern.

The plugin gives no entry for a call that builds no source worker: another
strategy, a literal `true` for `disable` or `selfDestroying`, or `strategies`
not a string. A computed value such as `disable: isDev` can be false, so the
worker keeps its entry. The plugin also gives no entry when a value that
decides the path is not static: a computed `root`, `srcDir` or `filename`, or
a spread in the options.

The Nuxt plugin reads the same options from the `pwa` key of a Nuxt config
(`nuxt/pwa.rs`). The value is an object or a constant. The config can import
the constant from a relative module. The nearest manifest that declares
`@vite-pwa/nuxt` or `vite-plugin-pwa` selects the options:

- `vite-plugin-pwa` and `@vite-pwa/nuxt` 1 read `srcDir` and `filename`. The
  path starts at the Nuxt source directory, which is the Vite root.
- `@vite-pwa/nuxt` 2 reads `injectManifest.swSrc` and `buildSW.swSrc`. The path
  starts at the Nuxt root directory or with a directory alias such as `~/`.
- When the range gives no major, such as `catalog:`, `swSrc` wins over
  `srcDir`.
- When no manifest declares a package and `modules` does not name
  `@vite-pwa/nuxt`, nothing reads the key, and the plugin gives no entry.

## GNOME Shell extensions

GNOME Shell loads an extension from a folder that holds `metadata.json`. It
imports `extension.js` from that folder, and `prefs.js` for the preferences
window. The `gnome-shell-extension` plugin has no enabler package. It is active
when a discovered `extension.js` has a `metadata.json` beside it. It then reads
each `metadata.json` and seeds `extension.js` and `prefs.js` of that folder as
entry points, but only when the manifest has a `uuid` string and a
`shell-version` array. GNOME Shell requires both keys, so a `metadata.json` of
another tool seeds nothing.

## Expo packages with no import

`plugins/expo_packages.rs` credits two kinds of dependency that an Expo app
uses with no import. The `expo` and `expo-router` plugins both call it.

- A font file path in the app config names the package that holds the file,
  with or without a `node_modules/` prefix:
  `"@expo-google-fonts/inter/400Regular/Inter_400Regular.ttf"`.
- Expo autolinking adds each installed package with an
  `expo-module.config.json` file to the native build. Such a package with no
  entry key in its `package.json` and no index file is native only, so no
  module can import it. A native module with a JavaScript entry gets no
  credit: when no file imports it, the report is correct.

Both credits apply only to a dependency that the `package.json` beside the app
config declares and that is installed in a `node_modules` folder at or above
that directory, inside the project root.
