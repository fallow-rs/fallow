---
paths:
  - "crates/core/src/plugins/**"
  - "crates/config/src/external_plugin/**"
---

# Plugin system

Built-in plugins implement the `Plugin` trait with enablers (package.json detection), static patterns, and optional `resolve_config()` for AST-based config parsing. `npm/fallow/capabilities.json` (`plugins.count` and `plugins.names`) is the source of the plugin count and the plugin list. Do not copy the count into this file.

## Config facts

[Plugin internals](../../docs/reference/plugin-internals.md) lists what each
plugin reads and what stays unread. Search it for the plugin that you change.
Write a new fact there, not in this file.

## Plugin trait extensions
- `path_aliases()` for framework-specific alias resolution (Nuxt `~/`, Next.js `@/`)
- `virtual_module_prefixes()` for framework virtual modules (Docusaurus `@theme/`, `@docusaurus/`)
- `virtual_module_package()` for the package behind a plugin's virtual and generated modules (SvelteKit `$app/`, `./$types` -> `@sveltejs/kit`)
- `virtual_package_suffixes()` for framework virtual package conventions. Matches as `ends_with` on the extracted package name, suppressing `unlisted-dependency` reports for matching specifiers. No built-in plugin declares a suffix since issue #2226 (Vitest dropped `/__mocks__`, so a literal `X/__mocks__` import reports as unlisted under both Jest and Vitest); the capability stays available to external plugins.

## External plugins
Standalone definitions in JSONC/JSON/TOML or inline via `framework` config field. Discovered from `plugins` config, `.fallow/plugins/`, and `fallow-plugin-*` files. See `docs/plugin-authoring.md`.
