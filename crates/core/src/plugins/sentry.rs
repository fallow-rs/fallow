//! Sentry error tracking plugin.
//!
//! Detects Sentry projects and marks client/server/edge config files as always used.
//! For TanStack Start, the `sentryTanstackStart()` Vite plugin loads
//! `instrument.server.{ts,mts,js,mjs}` from the project root or `src/` when the
//! server starts, so those files are runtime entry points.

use super::Plugin;

const ENABLERS: &[&str] = &[
    "@sentry/nextjs",
    "@sentry/react",
    "@sentry/node",
    "@sentry/browser",
    "@sentry/tanstackstart-react",
];

const ENTRY_PATTERNS: &[&str] = &[
    "instrument.server.{ts,mts,js,mjs}",
    "src/instrument.server.{ts,mts,js,mjs}",
];

const ALWAYS_USED: &[&str] = &[
    "sentry.client.config.{ts,js,mjs}",
    "sentry.server.config.{ts,js,mjs}",
    "sentry.edge.config.{ts,js,mjs}",
];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@sentry/nextjs",
    "@sentry/react",
    "@sentry/node",
    "@sentry/browser",
    "@sentry/tanstackstart-react",
    "@sentry/cli",
    "@sentry/webpack-plugin",
    "@sentry/vite-plugin",
];

define_plugin! {
    struct SentryPlugin => "sentry",
    enablers: ENABLERS,
    entry_patterns: ENTRY_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
}
