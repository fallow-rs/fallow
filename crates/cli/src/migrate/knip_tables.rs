/// Knip rule names mapped to fallow rule names. One source rule name can
/// map to several fallow rules: `duplicates` (one binding exported under several
/// names) maps to `duplicate-export-alias`, and also to `duplicate-export`
/// so that a migrated config keeps the severity that earlier versions wrote.
pub(super) const KNIP_RULE_MAP: &[(&str, &str)] = &[
    ("files", "unused-file"),
    ("dependencies", "unused-dependency"),
    ("devDependencies", "unused-dev-dependency"),
    ("exports", "unused-export"),
    ("types", "unused-type"),
    ("enumMembers", "unused-enum-member"),
    ("classMembers", "unused-class-member"),
    ("namespaceMembers", "unused-namespace-member"),
    ("unlisted", "unlisted-dependency"),
    ("binaries", "unlisted-binary"),
    ("unresolved", "unresolved-import"),
    ("duplicates", "duplicate-export"),
    ("duplicates", "duplicate-export-alias"),
    ("cycles", "circular-dependency"),
    ("catalog", "unused-catalog-entry"),
    ("catalogReferences", "unresolved-catalog-reference"),
];

/// Knip fields that cannot be mapped and generate warnings.
pub(super) const KNIP_UNMAPPABLE_FIELDS: &[(&str, &str, Option<&str>)] = &[
    (
        "paths",
        "Fallow reads path mappings from tsconfig.json automatically",
        None,
    ),
    (
        "ignoreFiles",
        "Fallow has no dedicated ignoreFiles field",
        Some(
            "use overrides[].files with rules.unused-file = \"off\"; this keeps matching files in the analysis graph",
        ),
    ),
    (
        "ignoreMembers",
        "Member-level ignoring is not configurable in fallow",
        Some("use inline suppression comments: // fallow-ignore-next-line"),
    ),
    (
        "tags",
        "Tag-based filtering is not supported in fallow",
        None,
    ),
    (
        "compilers",
        "Custom compilers are not supported in fallow (uses Oxc parser)",
        None,
    ),
    ("treatConfigHintsAsErrors", "No equivalent in fallow", None),
    ("treatTagHintsAsErrors", "No equivalent in fallow", None),
    (
        "asyncCompilers",
        "Custom compilers are not supported in fallow (uses Oxc parser)",
        None,
    ),
    (
        "ignoreGlobalBinaries",
        "Fallow has no switch for globally installed binaries",
        Some("add the binary names to ignoreBinaries"),
    ),
    (
        "preprocessor",
        "Custom report preprocessors are not supported in fallow",
        Some("post-process `fallow --format json` output instead"),
    ),
    (
        "includeSubpathExports",
        "Fallow does not report unused subpaths of the package.json exports field",
        None,
    ),
    (
        "preprocessorOptions",
        "Custom report preprocessors are not supported in fallow",
        None,
    ),
];

/// Knip root keys that `migrate_knip` translates into fallow config, plus the
/// `$schema` key every JSON config may carry. A key here is neither a plugin
/// section nor an unmappable field, so the unknown-key ladder in
/// `warn_unhandled_root_keys` must stay quiet about it.
pub(super) const KNIP_MIGRATED_FIELDS: &[&str] = &[
    "$schema",
    "cycles",
    "entry",
    "exclude",
    "ignore",
    "ignoreBinaries",
    "ignoreDependencies",
    "ignoreExportsUsedInFile",
    "ignoreIssues",
    "ignoreUnresolved",
    "ignoreWorkspaces",
    "include",
    "includeEntryExports",
    "project",
    "rules",
    "workspaces",
];

/// Knip issue type names that have no fallow equivalent.
pub(super) const KNIP_UNMAPPABLE_ISSUE_TYPES: &[&str] = &["optionalPeerDependencies", "subpaths"];

/// Knip issue types for members of a namespace, with the knip issue type
/// that fallow reports them under.
///
/// Fallow reports an unused export or type that a consumer reads through a
/// namespace (`nsExports`, `nsTypes`) as an unused export or type of its
/// module, so a scope controls them through `exports` and `types`.
pub(super) const KNIP_NAMESPACE_ISSUE_TYPES: &[(&str, &str)] =
    &[("nsExports", "exports"), ("nsTypes", "types")];

/// Knip adds these issue types to the defaults when `include` names no other type.
pub(super) const KNIP_ADD_ON_ISSUE_TYPES: &[&str] = &["nsExports", "nsTypes", "classMembers"];

/// Knip plugin config keys that a built-in fallow plugin covers. Fallow
/// detects these frameworks and tools from the project itself, so the knip
/// section has no fallow counterpart and can be dropped.
///
/// Keys come from the `Plugins` map in knip and from the plugin sections of
/// knip's published JSON schema, which still accepts a few keys that the
/// plugin map has since renamed. A key belongs here only when a plugin in
/// `fallow_core::plugins` registers the same tool. Keys that no fallow plugin
/// covers belong in `KNIP_UNSUPPORTED_PLUGIN_KEYS` instead.
pub(super) const KNIP_PLUGIN_KEYS: &[&str] = &[
    "angular",
    "astro",
    "astro-markdoc",
    "ava",
    "babel",
    "biome",
    "bun",
    "c8",
    "capacitor",
    "changesets",
    "cloudflare",
    "commitizen",
    "commitlint",
    "convex",
    "cspell",
    "cucumber",
    "cypress",
    "danger",
    "dependency-cruiser",
    "docusaurus",
    "dotenv",
    "drizzle",
    "electron-builder",
    "electron-forge",
    "electron-vite",
    "eleventy",
    "ember",
    "eslint",
    "eve",
    "expo",
    "expo-router",
    "firebase",
    "flue",
    "fumadocs",
    "gatsby",
    "github-action",
    "graphql-codegen",
    "hardhat",
    "husky",
    "jasmine",
    "jest",
    "karma",
    "knex",
    "lefthook",
    "lingui",
    "lint-staged",
    "lit",
    "lunaria",
    "markdownlint",
    "mise",
    "mocha",
    "msw",
    "nest",
    "netlify",
    "next",
    "next-intl",
    "next-mdx",
    "nitro",
    "nodemon",
    "nuxt",
    "nuxtjs-i18n",
    "nx",
    "nyc",
    "oclif",
    "openapi-ts",
    "osls",
    "oxfmt",
    "oxlint",
    "panda-css",
    "parcel",
    "playwright",
    "plop",
    "pm2",
    "pnpm",
    "postcss",
    "prettier",
    "prisma",
    "qwik",
    "railway",
    "react-native",
    "react-router",
    "relay",
    "release-it",
    "remark",
    "remix",
    "rolldown",
    "rollup",
    "rsbuild",
    "rspack",
    "rspress",
    "rstest",
    "sanity",
    "semantic-release",
    "sentry",
    "serverless-framework",
    "simple-git-hooks",
    "size-limit",
    "steiger",
    "storybook",
    "stryker",
    "stylelint",
    "supabase",
    "svelte",
    "sveltekit",
    "svgo",
    "svgr",
    "swc",
    "syncpack",
    "tailwind",
    "tanstack-router",
    "tanstack-start",
    "textlint",
    "tsd",
    "tsdown",
    "tsrs",
    "tsup",
    "turbo",
    "typedoc",
    "typescript",
    "typescript-content-mapper",
    "unocss",
    "unplugin-icons",
    "varlock",
    "vercel",
    "vite",
    "vite-plugin-pages",
    "vite-plugin-pwa",
    "vite-plus",
    "vite-pwa-assets-generator",
    "vitepress",
    "vitest",
    "webdriver-io",
    "webpack",
    "wrangler",
    "wxt",
];

/// Knip plugin config keys that no built-in fallow plugin covers. The section
/// is still recognized so a migration reports it instead of dropping it in
/// silence, but fallow makes no claim to detect the tool.
pub(super) const KNIP_UNSUPPORTED_PLUGIN_KEYS: &[&str] = &[
    "astro-db",
    "astro-og-canvas",
    "aws-cdk",
    "babel-node",
    "borp",
    "buf",
    "bumpp",
    "catalyst",
    "changelogen",
    "changelogithub",
    "create-typescript-app",
    "ember-template-lint",
    "env",
    "env-cmd",
    "esbuild",
    "evalite",
    "execa",
    "expressive-code",
    "fast",
    "filesystem-routing",
    "git-hooks",
    "github-actions",
    "glob",
    "i18next-parser",
    "kysely-codegen",
    "ladle",
    "laravel-vite-plugin",
    "linthtml",
    "lockfile-lint",
    "lost-pixel",
    "maestro",
    "marko",
    "mastra",
    "mcp",
    "mdx",
    "mdxlint",
    "metro",
    "mikro-orm",
    "moonrepo",
    "nano-spawn",
    "nano-staged",
    "node",
    "node-modules-inspector",
    "node-test-runner",
    "npm-package-json-lint",
    "openclaw",
    "orval",
    "oxc-node",
    "payload",
    "pino",
    "playwright-ct",
    "playwright-test",
    "pre-commit",
    "preconstruct",
    "purgecss",
    "quasar",
    "raycast",
    "react-cosmos",
    "react-email",
    "remotion",
    "retry-cli",
    "rslib",
    "rslint",
    "solidjs-vite-plugin",
    "sst",
    "starlight",
    "start-server-and-test",
    "stencil",
    "sveltejs-package",
    "taskfile",
    "tauri",
    "temporal",
    "travis",
    "trigger-dev",
    "ts-node",
    "ts-node-dev",
    "tsx",
    "unbuild",
    "unplugin-auto-import",
    "unplugin-vue-components",
    "unplugin-vue-i18n",
    "unplugin-vue-markdown",
    "unplugin-vue-router",
    "vercel-og",
    "vike",
    "vite-node",
    "vite-plugin-vue-layouts-next",
    "vue",
    "web-test-runner",
    "wireit",
    "xo",
    "yarn",
    "yorkie",
    "zx",
];

/// Knip plugin keys whose spelling differs from the built-in fallow plugin
/// that covers the same tool. Every other entry of `KNIP_PLUGIN_KEYS` has to
/// match a registered plugin name exactly, so a new spelling difference fails
/// `plugin_keys_resolve_to_builtin_plugins` until it is declared here.
const KNIP_PLUGIN_KEY_ALIASES: &[(&str, &str)] = &[
    ("astro-markdoc", "markdoc"),
    ("cloudflare", "cloudflare-cli"),
    ("electron-builder", "electron"),
    ("electron-forge", "electron"),
    ("electron-vite", "electron"),
    ("nest", "nestjs"),
    ("next", "nextjs"),
    ("next-mdx", "nextjs"),
    ("nuxtjs-i18n", "nuxt"),
    ("panda-css", "pandacss"),
    ("tanstack-start", "tanstack-router"),
    ("tsrs", "typescript"),
    ("turbo", "turborepo"),
    ("webdriver-io", "webdriverio"),
];

/// The name of the built-in fallow plugin that covers a knip plugin key.
pub(super) fn fallow_plugin_name(knip_key: &str) -> &str {
    KNIP_PLUGIN_KEY_ALIASES
        .iter()
        .find(|(key, _)| *key == knip_key)
        .map_or(knip_key, |(_, plugin)| plugin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustc_hash::{FxHashMap, FxHashSet};

    fn builtin_plugins() -> FxHashSet<&'static str> {
        fallow_engine::plugins::registry::builtin_plugin_names()
            .into_iter()
            .collect()
    }

    #[test]
    fn rule_map_has_no_empty_keys_or_values() {
        for (knip, fallow) in KNIP_RULE_MAP {
            assert!(!knip.is_empty(), "KNIP_RULE_MAP contains an empty knip key");
            assert!(
                !fallow.is_empty(),
                "KNIP_RULE_MAP contains an empty fallow value for key `{knip}`"
            );
        }
    }

    #[test]
    fn rule_map_has_no_duplicate_fallow_values() {
        let mut seen = FxHashSet::default();
        for (_, fallow) in KNIP_RULE_MAP {
            assert!(
                seen.insert(*fallow),
                "KNIP_RULE_MAP has duplicate fallow value `{fallow}`"
            );
        }
    }

    #[test]
    fn unmappable_fields_have_non_empty_names_and_messages() {
        for (field, message, _) in KNIP_UNMAPPABLE_FIELDS {
            assert!(
                !field.is_empty(),
                "KNIP_UNMAPPABLE_FIELDS contains an empty field name"
            );
            assert!(
                !message.is_empty(),
                "KNIP_UNMAPPABLE_FIELDS contains an empty message for `{field}`"
            );
        }
    }

    #[test]
    fn unmappable_fields_do_not_overlap_with_rule_map_keys() {
        let rule_keys: FxHashSet<&str> = KNIP_RULE_MAP.iter().map(|(k, _)| *k).collect();
        for (field, _, _) in KNIP_UNMAPPABLE_FIELDS {
            assert!(
                !rule_keys.contains(field),
                "KNIP_UNMAPPABLE_FIELDS entry `{field}` overlaps with KNIP_RULE_MAP"
            );
        }
    }

    #[test]
    fn unmappable_issue_types_do_not_overlap_with_rule_map_keys() {
        let rule_keys: FxHashSet<&str> = KNIP_RULE_MAP.iter().map(|(k, _)| *k).collect();
        for issue_type in KNIP_UNMAPPABLE_ISSUE_TYPES {
            assert!(
                !rule_keys.contains(issue_type),
                "KNIP_UNMAPPABLE_ISSUE_TYPES entry `{issue_type}` overlaps with KNIP_RULE_MAP"
            );
        }
    }

    #[test]
    fn plugin_keys_are_sorted() {
        for window in KNIP_PLUGIN_KEYS.windows(2) {
            assert!(
                window[0] < window[1],
                "KNIP_PLUGIN_KEYS is not sorted: `{}` should come after `{}`",
                window[1],
                window[0]
            );
        }
    }

    #[test]
    fn plugin_keys_do_not_overlap_with_unmappable_fields() {
        let unmappable: FxHashSet<&str> =
            KNIP_UNMAPPABLE_FIELDS.iter().map(|(f, _, _)| *f).collect();
        for key in KNIP_PLUGIN_KEYS {
            assert!(
                !unmappable.contains(key),
                "KNIP_PLUGIN_KEYS entry `{key}` overlaps with KNIP_UNMAPPABLE_FIELDS"
            );
        }
    }

    /// The unknown-root-key ladder decides by table membership, so a key that
    /// sits in two tables would either warn twice or warn wrongly.
    #[test]
    fn migrated_fields_do_not_overlap_with_the_other_tables() {
        let unmappable: FxHashSet<&str> =
            KNIP_UNMAPPABLE_FIELDS.iter().map(|(f, _, _)| *f).collect();
        let covered: FxHashSet<&str> = KNIP_PLUGIN_KEYS.iter().copied().collect();
        let unsupported: FxHashSet<&str> = KNIP_UNSUPPORTED_PLUGIN_KEYS.iter().copied().collect();
        for field in KNIP_MIGRATED_FIELDS {
            assert!(
                !unmappable.contains(field),
                "KNIP_MIGRATED_FIELDS entry `{field}` overlaps with KNIP_UNMAPPABLE_FIELDS"
            );
            assert!(
                !covered.contains(field),
                "KNIP_MIGRATED_FIELDS entry `{field}` overlaps with KNIP_PLUGIN_KEYS"
            );
            assert!(
                !unsupported.contains(field),
                "KNIP_MIGRATED_FIELDS entry `{field}` overlaps with KNIP_UNSUPPORTED_PLUGIN_KEYS"
            );
        }
    }

    #[test]
    fn unsupported_plugin_keys_are_sorted() {
        for window in KNIP_UNSUPPORTED_PLUGIN_KEYS.windows(2) {
            assert!(
                window[0] < window[1],
                "KNIP_UNSUPPORTED_PLUGIN_KEYS is not sorted: `{}` should come after `{}`",
                window[1],
                window[0]
            );
        }
    }

    #[test]
    fn unsupported_plugin_keys_do_not_overlap_with_plugin_keys() {
        let covered: FxHashSet<&str> = KNIP_PLUGIN_KEYS.iter().copied().collect();
        for key in KNIP_UNSUPPORTED_PLUGIN_KEYS {
            assert!(
                !covered.contains(key),
                "`{key}` is in both KNIP_PLUGIN_KEYS and KNIP_UNSUPPORTED_PLUGIN_KEYS"
            );
        }
    }

    #[test]
    fn unsupported_plugin_keys_do_not_overlap_with_unmappable_fields() {
        let unmappable: FxHashSet<&str> =
            KNIP_UNMAPPABLE_FIELDS.iter().map(|(f, _, _)| *f).collect();
        for key in KNIP_UNSUPPORTED_PLUGIN_KEYS {
            assert!(
                !unmappable.contains(key),
                "KNIP_UNSUPPORTED_PLUGIN_KEYS entry `{key}` overlaps with KNIP_UNMAPPABLE_FIELDS"
            );
        }
    }

    /// The claim `KNIP_PLUGIN_KEYS` makes is that fallow auto-detects the tool,
    /// so every key has to resolve to a plugin the built-in registry actually
    /// registers. Renaming or removing a plugin without moving its knip key
    /// fails here instead of shipping a migration that promises detection
    /// fallow no longer performs.
    #[test]
    fn plugin_keys_resolve_to_builtin_plugins() {
        let builtin = builtin_plugins();
        let aliases: FxHashMap<&str, &str> = KNIP_PLUGIN_KEY_ALIASES.iter().copied().collect();
        for key in KNIP_PLUGIN_KEYS {
            let plugin = aliases.get(key).copied().unwrap_or(key);
            assert!(
                builtin.contains(plugin),
                "KNIP_PLUGIN_KEYS entry `{key}` resolves to plugin `{plugin}`, which the built-in registry does not register; move the key to KNIP_UNSUPPORTED_PLUGIN_KEYS or declare its alias in KNIP_PLUGIN_KEY_ALIASES"
            );
        }
    }

    /// The other half of the same invariant: a key parked as unsupported must
    /// not name a plugin fallow does register, or the migration understates
    /// what fallow covers.
    #[test]
    fn unsupported_plugin_keys_name_no_builtin_plugin() {
        let builtin = builtin_plugins();
        for key in KNIP_UNSUPPORTED_PLUGIN_KEYS {
            assert!(
                !builtin.contains(key),
                "KNIP_UNSUPPORTED_PLUGIN_KEYS entry `{key}` names a registered built-in plugin; move it to KNIP_PLUGIN_KEYS"
            );
        }
    }

    #[test]
    fn plugin_key_aliases_are_used_and_needed() {
        let builtin = builtin_plugins();
        for (key, plugin) in KNIP_PLUGIN_KEY_ALIASES {
            assert!(
                KNIP_PLUGIN_KEYS.contains(key),
                "KNIP_PLUGIN_KEY_ALIASES declares `{key}`, which is not a knip plugin key"
            );
            assert!(
                !builtin.contains(key),
                "KNIP_PLUGIN_KEY_ALIASES entry `{key}` is itself a built-in plugin name; the alias to `{plugin}` is not needed"
            );
        }
    }
}
