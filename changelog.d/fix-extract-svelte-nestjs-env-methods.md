### Fixed

- **SFC extraction skips data `<script>` blocks.** Data scripts such as `<script type="application/ld+json">` no longer trigger `source-parse-degraded` in Svelte and Vue components.
- **Merged interface and class exports no longer duplicate `unused-class-member` findings.** `enrich_local_class_exports` skips type-only exports when a matching value export already owns those class members.
- **Env-read extraction ignores `Object.prototype` method calls on `process.env` and `import.meta.env`.** Direct dot, bracket, and TypeScript-wrapped calls no longer report as `client-server-leak` reads. Bumped extraction `CACHE_VERSION` to `4002` and `GRAPH_CACHE_VERSION` to `4007`.
