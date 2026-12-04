### Fixed

- **Astro self-closing `<script ... />` and `<style ... />` tags no longer swallow following template markup, inline scripts, or style blocks.** `crates/extract/src/astro/blocks.rs` previously searched forward for the next closing `</script>` or `</style>` tag even when an opening tag was self-closing, which caused intervening template expressions, `Props` usage, inline script imports, complexity metrics, and style regions to be skipped or misreported as unused.
