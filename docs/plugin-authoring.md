# Plugin Authoring Guide

Fallow supports external plugin definitions that let you add framework and tool support without writing Rust code. External plugins provide the same declarative capabilities as built-in plugins.

## Quick Start

Create a file named `fallow-plugin-<name>.jsonc` beside your config file. For example, use the following definition.

```jsonc
{
  "$schema": "https://raw.githubusercontent.com/fallow-rs/fallow/main/plugin-schema.json",
  "name": "my-framework",
  "enablers": ["my-framework"],
  "entryPoints": ["src/routes/**/*.{ts,tsx}"],
  "alwaysUsed": ["src/setup.ts"],
  "toolingDependencies": ["my-framework-cli"],
  "usedExports": [
    { "pattern": "src/routes/**/*.{ts,tsx}", "exports": ["default", "loader", "action"] }
  ]
}
```

Fallow discovers `fallow-plugin-*` files beside the config file. Without a config it searches the analysis root.

## Supported Formats

| Format | Extension | Comments | `$schema` support |
|--------|-----------|----------|-------------------|
| JSONC  | `.jsonc`  | `//` and `/* */` | Yes |
| JSON   | `.json`   | No | Yes |
| TOML   | `.toml`   | `#` | No |

All formats use `camelCase` field names. We recommend JSONC for its comment support and `$schema` IDE autocomplete. Generate the schema with:

```bash
fallow schema plugin
```

## Plugin File Format

### Required

| Field | Type | Description |
|-------|------|-------------|
| `name` | string | Unique plugin name (shown in `fallow project info --plugins`) |

### Optional

| Field | Type | Description |
|-------|------|-------------|
| `detection` | object | Rich activation logic (dependency, fileExists, all/any) |
| `enablers` | string[] | Package names that activate this plugin |
| `entryPoints` | string[] | Glob patterns for framework entry point files |
| `entryPointRole` | string | Reachability role for entry points: runtime, test, or support |
| `manifestEntries` | object[] | Entry points derived from framework manifest files |
| `configPatterns` | string[] | Glob patterns for config files (marked always-used) |
| `configDefaultExportOptOut` | string[] | Config patterns whose files do not get the `default` export credit |
| `alwaysUsed` | string[] | Glob patterns for files always considered used |
| `toolingDependencies` | string[] | Packages used via CLI, not source imports |
| `usedExports` | object[] | Exports always considered used in matching files |
| `usedClassMembers` | array | Class members invoked by the framework at runtime |

### `enablers`

Package names checked against `package.json` dependencies. The plugin activates if **any** enabler matches. Only used when `detection` is not set.

Supports prefix matching with a trailing `/`:

```jsonc
{
  "enablers": ["@myorg/"]  // matches @myorg/core, @myorg/cli, etc.
}
```

A plugin with neither `enablers` nor `detection` never activates. Config load prints a warning on stderr. The findings and the exit code do not change.

### `detection`

Rich activation logic with boolean combinators. Takes priority over `enablers` when set.

```jsonc
{
  // Activate when a specific package is installed
  "detection": { "type": "dependency", "package": "next" }
}
```

```jsonc
{
  // Activate when a config file exists
  "detection": { "type": "fileExists", "pattern": "nuxt.config.*" }
}
```

```jsonc
{
  // Combine conditions
  "detection": {
    "type": "all",
    "conditions": [
      { "type": "dependency", "package": "@my-org/core" },
      { "type": "fileExists", "pattern": "my-org.config.*" }
    ]
  }
}
```

### `entryPoints`

Glob patterns for files that serve as entry points to your application. These files are never flagged as unused, and their imports are traced through the module graph.

```jsonc
{
  "entryPoints": [
    "src/routes/**/*.{ts,tsx}",
    "src/middleware.{ts,js}",
    "src/plugins/**/*.ts"
  ]
}
```

### `entryPointRole`

Controls how every entry from `entryPoints` and `manifestEntries` contributes
to coverage reachability. Use `runtime` for application roots, `test` for test
roots, or `support` for setup and configuration roots. The default is
`support`.

In production mode (`--production`, `production: true` or
`production: { deadCode: true }`), a file that only entries of user plugins
with an explicit `"entryPointRole": "support"` match takes no part in
dead-code analysis, like a test file. A plugin that sets no role keeps its
entries, although its effective role is `support`. A left-out file
is not an entry point, it gets no finding, and its imports credit no export,
file or dependency. A file that a runtime root also seeds, such as a config
`entry` glob, a `runtime` role glob, a built-in plugin entry or a production
package.json script, stays a runtime root. A file that the analyzed code
imports stays a normal module. Built-in plugin support entries do not change.
The production `health` vital signs that come from dead code follow this
result.

```jsonc
{
  "entryPoints": ["src/main.ts"],
  "entryPointRole": "runtime"
}
```

### `manifestEntries`

Derives entry points from matching JSON or JSONC manifest files. Each rule
selects manifests, can require exact field values through `when`, and resolves
its `entries` relative to the manifest directory. Entry paths may interpolate a
dotted manifest field. A string creates one path and an array creates one path
per value. A field traversal may retain at most 1,024 values at any step, and
one entry template may expand to at most 4,096 concrete paths per manifest.
Fallow skips the affected gate or template and reports a structured
`plugin-check` warning instead of returning a partial result.

Kibana `kibana.jsonc` manifests do not need an external plugin. The built-in
`kibana` plugin uses the same engine to seed the plugin entries.

Use `[*]` to traverse every object in a manifest array. For example,
`${content_scripts[*].js}` emits every JavaScript path from every browser
extension content-script object. The same syntax works in `when`; a wildcard
condition passes when any yielded value equals the expected value. Nested
wildcards are evaluated left-to-right. `[*]` is the only supported bracket
syntax; numeric indexes and other bracket forms are invalid configuration.

Each `when` value is either a JSON value compared by strict equality or an
explicit presence predicate. The exact `{ "exists": true }` shape matches
false, null, empty arrays, and any other present value; `{ "exists": false }`
matches only when the path yields no value. Presence checks never use
truthiness. Other objects and arrays retain their existing equality behavior.

```jsonc
{
  "when": {
    "main": { "exists": true },
    "content_scripts[*].js": { "exists": true },
    "enabled": false
  }
}
```

```jsonc
{
  "entryPointRole": "runtime",
  "manifestEntries": [
    {
      "manifests": "**/framework.jsonc",
      "format": "jsonc",
      "when": { "enabled": true },
      "entries": [
        { "path": "public/index.{ts,tsx}", "when": { "browser": true } },
        { "path": "${modules}/index.ts" }
      ]
    }
  ]
}
```

### `configPatterns`

Glob patterns for framework config files. When the plugin is active, these files are marked as always-used (they won't be flagged as unused files).

```jsonc
{
  "configPatterns": [
    "my-framework.config.{ts,js,mjs}",
    ".my-frameworkrc.{json,yaml}"
  ]
}
```

Under `includeEntryExports`, the `default` export of a file that matches a
`configPatterns` entry counts as used, because the tool loads the config file
and reads its default export. Named exports of the file stay reportable. Add
them to `usedExports` when the tool reads them. Without `includeEntryExports`,
this rule does not change the output.

Config discovery adds a `**/` prefix to a pattern that has no `/`, does not
start with a dot and names only source extensions (`.ts`, `.js` and similar).
The credit uses the same prefix, so `my-framework.config.ts` also matches
`src/my-framework.config.ts`. A pattern such as `.my-frameworkrc.js` gets no
prefix and gets the credit only at the project root and at the root of each
workspace package.

The prefix rule controls the credit, not the full config discovery. For a
built-in plugin, config discovery also probes a pattern without the prefix in
every ancestor directory of a source file. So `resolve_config` can receive a
nested file that the tool never reads. When the tool reads its config from one
directory only, return an empty result for a nested file in `resolve_config`.
The Serverless plugin does this for a nested `serverless.ts`.
Keep config patterns specific: a broad pattern such as `config*.ts` also
gives the credit to source files such as `src/configUtils.ts`.

A built-in plugin can opt a pattern out of this credit with
`config_default_export_opt_out` (a `define_plugin!` field and a `Plugin`
trait method). Use it when the tool reads named exports (Gatsby
`gatsby-node`), or when the pattern also matches ordinary source files
(GraphQL Codegen `codegen*`, Serverless `serverless.*`, Vercel `vercel.*`).
Each opt-out entry must be identical to an entry of `config_patterns`.

An external plugin uses `configDefaultExportOptOut` for the same purpose.
Write each entry exactly as in `configPatterns`. Other entries have no
effect. The opted-out file stays a config file and an always-used file.

```jsonc
{
  "configPatterns": ["my-framework.config.ts", "my-framework-*.ts"],
  "configDefaultExportOptOut": ["my-framework-*.ts"]
}
```

A built-in plugin can also credit the exports of a config file with
`config_file_exports` (a `define_plugin!` field and a `Plugin` trait method).
Each entry is a pattern and the export names that the tool reads, or `"*"`
for every export. Use it in these cases:

- The tool config file is only in `always_used` (Capacitor
  `capacitor.config.ts`, SVGO `svgo.config.js`).
- The tool reads named exports (cucumber-js reads each named export of
  `cucumber.js` as a profile).
- The config pattern also matches ordinary source files, so only the file at
  the root can get the credit (GraphQL Codegen `codegen*`, Serverless
  `serverless.*`, Vercel `vercel.*`).

These patterns are anchored. They get the workspace prefix, but no `**/`
prefix, so they match only at the project root and at the root of each
workspace package. Like the `default` credit, this credit applies only under
`includeEntryExports`. A `resolve_config` result can give the same credit
for the files that a config names, with
`PluginResult::push_entry_export_credit`. The Serverless plugin uses it for
the export that each `handler` names. Do not use `push_used_export_rule` for
this: a used-export rule also makes the matching entry file reportable
without `includeEntryExports`. External plugins have no anchored credit. The
`usedExports` field is the nearest option, but it also applies without
`includeEntryExports`: fallow then analyses the exports of a matching entry
file.

### `alwaysUsed`

Files that should always be considered used when this plugin is active, even if nothing imports them.

```jsonc
{
  "alwaysUsed": [
    "src/setup.ts",
    "public/**/*",
    "src/global.d.ts"
  ]
}
```

### `toolingDependencies`

Packages used through CLI commands or config files, without source imports. Fallow does not flag them as unused dev dependencies when the project shows that it uses the tool: a file that matches the plugin's `configPatterns` or `alwaysUsed`, a top-level package.json key named after the plugin, or a package.json script, CI workflow or git hook that runs one of these packages or one of the `enablers`. An active plugin alone is not enough, because a declared package activates it. When the plugin finds no such evidence, `fallow dead-code --trace-dependency <name>` names the plugin in `tooling_without_evidence`.

```jsonc
{
  "toolingDependencies": [
    "my-framework-cli",
    "@my-framework/dev-tools"
  ]
}
```

### `usedExports`

Exports that are always considered used for files matching a glob pattern. Use this for convention-based frameworks where specific export names have special meaning.
Use `"*"` when every export in matching convention files is consumed by the framework.

```jsonc
{
  "usedExports": [
    { "pattern": "src/routes/**/*.{ts,tsx}", "exports": ["default", "loader", "action", "meta"] },
    { "pattern": "src/**/*.stories.{ts,tsx}", "exports": ["*"] },
    { "pattern": "src/middleware.ts", "exports": ["default"] }
  ]
}
```

### `usedClassMembers`

Marks class members that a framework invokes without a visible source-level
reference. A string or glob applies to every class. Use a scoped object for
common member names that should apply only when a class extends a named base
class or implements a named interface. A scoped rule must define `extends` or
`implements`. A scoped rule also matches a class whose project ancestor has the
named `extends` or `implements` clause. The match follows project classes only.

```jsonc
{
  "usedClassMembers": [
    "frameworkInit",
    "lifecycle*",
    { "implements": "CellRenderer", "members": ["refresh"] },
    { "extends": "BaseCommand", "members": ["execute"] }
  ]
}
```

## Discovery

In v4, the directory of the config file is the base for explicit paths
and automatic discovery. If no config exists or the directory does not
contain the analysis root, Fallow uses the analysis root as the base.

For example, with a repository config, `--root packages/app` still loads
the repository's plugins. No run with that config automatically loads
`packages/app/.fallow/plugins/custom.json`. To load it, add that path to
`plugins` in the repository config. The package run, `--explain` and
`fallow migrate v4` name the files that need an explicit entry.

Fallow uses the first definition of each plugin name in the following order.

1. **Explicit paths** from the `plugins` config field
2. All `*.jsonc`, `*.json` and `*.toml` files in `.fallow/plugins/` under the base
3. All `fallow-plugin-*.{jsonc,json,toml}` files in the base directory

### Using the `plugins` config field

Point to specific plugin files or directories:

```jsonc
// .fallowrc.json
{
  "plugins": [
    "tools/fallow-plugins/",
    "vendor/my-plugin.jsonc",
    "vendor/another-plugin.json"
  ]
}
```

### Using `.fallow/plugins/`

Place plugin files in `.fallow/plugins/` for automatic discovery:

```
my-project/
  .fallow/
    plugins/
      my-framework.jsonc
      custom-tool.json
  src/
  package.json
```

### Using the base directory

Name plugin files with the `fallow-plugin-` prefix:

```
my-project/
  fallow-plugin-my-framework.jsonc
  fallow-plugin-custom-tool.json
  src/
  package.json
```

## Examples

### React Router / TanStack Router

```jsonc
{
  "$schema": "https://raw.githubusercontent.com/fallow-rs/fallow/main/plugin-schema.json",
  "name": "react-router",
  "enablers": ["react-router", "@tanstack/react-router"],
  "entryPoints": [
    "src/routes/**/*.{ts,tsx}",
    "app/routes/**/*.{ts,tsx}"
  ],
  "configPatterns": [
    "react-router.config.{ts,js}"
  ],
  "toolingDependencies": ["@react-router/dev"],
  "usedExports": [
    { "pattern": "src/routes/**/*.{ts,tsx}", "exports": ["default", "loader", "action", "meta", "handle", "shouldRevalidate"] },
    { "pattern": "app/routes/**/*.{ts,tsx}", "exports": ["default", "loader", "action", "meta", "handle", "shouldRevalidate"] }
  ]
}
```

### Custom CMS

```jsonc
{
  "$schema": "https://raw.githubusercontent.com/fallow-rs/fallow/main/plugin-schema.json",
  "name": "my-cms",
  "enablers": ["@my-cms/core"],
  "entryPoints": ["content/**/*.{ts,tsx}", "schemas/**/*.ts"],
  "alwaysUsed": ["cms.config.ts", "content/**/*.mdx"],
  "configPatterns": ["cms.config.{ts,js}"],
  "toolingDependencies": ["@my-cms/cli"],
  "usedExports": [
    { "pattern": "content/**/*.{ts,tsx}", "exports": ["default", "metadata", "getStaticProps"] }
  ]
}
```

### Internal Tooling

```jsonc
{
  // Internal build system plugin
  "$schema": "https://raw.githubusercontent.com/fallow-rs/fallow/main/plugin-schema.json",
  "name": "our-build-system",
  "enablers": ["@internal/build"],
  "configPatterns": [
    "build.config.{ts,js}",
    ".buildrc"
  ],
  "alwaysUsed": [
    "scripts/build/**/*.ts",
    "config/**/*.ts"
  ],
  "toolingDependencies": [
    "@internal/build",
    "@internal/lint-rules",
    "@internal/test-utils"
  ]
}
```

## Sharing Plugins

Share external plugin files with the rest of your configuration:

- **Git**: check `fallow-plugin-*` files into your repo
- **Monorepo**: put shared plugins in a central `tools/` directory and reference via `plugins` config
- **npm package**: publish a package containing plugin files, then reference them: `plugins = ["node_modules/@my-org/fallow-plugins/"]`

## JSON Schema

Generate the JSON Schema for plugin files to enable IDE autocomplete and validation:

```bash
fallow schema plugin > plugin-schema.json
```

Reference it in your plugin files:

```jsonc
{
  "$schema": "./plugin-schema.json",
  "name": "my-plugin",
  "enablers": ["my-pkg"]
}
```

## Built-in vs External Plugins

| Capability | Built-in | External |
|-----------|---------|---------|
| Entry points | Yes | Yes |
| Always-used files | Yes | Yes |
| Used exports | Yes | Yes |
| Tooling dependencies | Yes | Yes |
| Config file patterns | Yes | Yes |
| AST-based config parsing | Yes | No |
| Custom detection logic | Yes | Yes (dependency, fileExists, all/any combinators) |

AST-based config parsing requires a built-in Rust plugin. This includes extracting entry points from `vite.config.ts` and resolving ESLint plugin short names.

## Verifying

Run the read-only authoring check first:

```bash
fallow config plugins --format json --quiet
fallow project info --plugins
```

`fallow config plugins` reports whether each external plugin activated and shows
manifest-entry evidence. Like the analysis, it evaluates the root and each
workspace with the dependencies of that package, and resolves manifest globs
from its folder. `active_in` lists the packages that activate the plugin (`.`
is the root), and each manifest rule names its `package`. All paths in the
output are relative to the project root. Advisory findings return success.
Invalid configuration or serialization errors return exit code 2.

`fallow project info --plugins` lists the active plugins.
