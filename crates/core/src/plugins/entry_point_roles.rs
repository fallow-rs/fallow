//! The coverage reachability role of each built-in plugin's entry points.

use fallow_config::EntryPointRole;

pub(super) const TEST_ENTRY_POINT_PLUGINS: &[&str] = &[
    "ava",
    "bun",
    "deno",
    "cucumber",
    "cypress",
    "jasmine",
    "jest",
    "k6",
    "karma",
    "mocha",
    "playwright",
    "rstest",
    "tap",
    "tsd",
    "vitest",
    "webdriverio",
];

/// The plugins of [`TEST_ENTRY_POINT_PLUGINS`] whose tests run against a
/// started application, through their own runner. Vitest, Jest, `node --test`
/// and `bun test` never run these files.
pub(super) const END_TO_END_PLUGINS: &[&str] =
    &["cucumber", "cypress", "k6", "playwright", "webdriverio"];

pub(super) const RUNTIME_ENTRY_POINT_PLUGINS: &[&str] = &[
    "adonis",
    "analog",
    "angular",
    "astro",
    "browser-extension",
    "cloudflare-cli",
    "convex",
    "docusaurus",
    "egg",
    "eleventy",
    "electron",
    "ember",
    "eve",
    "expo",
    "expo-router",
    "flue",
    "gatsby",
    "gnome-shell-extension",
    "hardhat",
    "kibana",
    "mkdocs",
    "module-federation",
    "nestjs",
    "next-intl",
    "nextjs",
    "nitro",
    "nitro-mcp-toolkit",
    "nuxt",
    "nuxthub",
    "obsidian",
    "oclif",
    "parcel",
    "qwik",
    "react-native",
    "react-router",
    "redwoodsdk",
    "remix",
    "rolldown",
    "rollup",
    "rsbuild",
    "rspack",
    "sanity",
    "sentry",
    "solid-start",
    "strapi",
    "supabase",
    "sveltekit",
    "tanstack-router",
    "tsdown",
    "tsup",
    "vercel",
    "vite",
    "vite-plus",
    "vite-ruby",
    "vitepress",
    "waku",
    "webpack",
    "wrangler",
    "wxt",
];

#[cfg(test)]
pub(super) const SUPPORT_ENTRY_POINT_PLUGINS: &[&str] = &[
    "alchemy",
    "content-collections",
    "contentlayer",
    "danger",
    "drizzle",
    "dumi",
    "fumadocs",
    "gulp",
    "i18next",
    "knex",
    "kysely",
    "mintlify",
    "msw",
    "opencode",
    "prisma",
    "storybook",
    "stryker",
    "typeorm",
    "velite",
];

pub(super) fn builtin_entry_point_role(name: &str) -> EntryPointRole {
    if TEST_ENTRY_POINT_PLUGINS.contains(&name) {
        EntryPointRole::Test
    } else if RUNTIME_ENTRY_POINT_PLUGINS.contains(&name) {
        EntryPointRole::Runtime
    } else {
        EntryPointRole::Support
    }
}
