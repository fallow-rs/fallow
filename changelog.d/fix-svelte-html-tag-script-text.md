### Fixed

- **Svelte `<script>` and `<style>` text inside `{@html ...}` no longer opens component blocks.** The SFC block scan skips `<script>` and `<style>` openings inside closed `{@html ...}` tags when the body parses as one expression without diagnostics. Components that render JSON-LD scripts or inline styles through `{@html ...}` keep their real scripts, styles, and template expression references visible. The extraction, duplication, and graph cache versions increase, so the next run rebuilds those caches.
