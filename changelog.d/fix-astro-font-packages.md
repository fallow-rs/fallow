### Fixed

- **`fallow dead-code` no longer reports a font package that an Astro config loads as an unused dependency.** `fallow fix` removed it. The build then failed or lost the font with `fontProviders.local()` and with `fontProviders.npm({ remote: false })`. The Astro plugin now credits the package in a `src`, the package in `options.package`, and the package that the npm provider finds for the font `name`, such as `@fontsource/inter` for "Inter". The package of a font with another built-in provider, such as `fontProviders.google()`, is still reported.
