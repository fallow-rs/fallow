### Fixed

- **Plugins now read a config that is exported through a conditional.** A config such as `export default withBundleAnalyzer(isDev ? nextConfig : withSentryConfig(nextConfig, { ... }))` resolved to no config object, so the plugin lost every value of it, for example the Next.js `pageExtensions`. A conditional now resolves to its first branch that gives a config object, in source order, the same rule as for a config callback with a `return` in each branch. Thanks [@jafern14](https://github.com/jafern14) for the fix.
