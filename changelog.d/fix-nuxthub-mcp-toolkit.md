### Fixed

- **Imports of the generated NuxtHub modules are no longer unlisted
  dependencies.** `@nuxthub/core` generates `@nuxthub/db`, `@nuxthub/kv` and
  `@nuxthub/blob`, and their `hub:` aliases. A package that declares
  `@nuxthub/core` does not have to list them. The schema files in `server/db/`
  that `hub.db` selects are entry points.
  (Closes [#7211](https://github.com/fallow-rs/fallow/issues/7211))
- **The MCP definition files of a Nuxt or Nitro project are entry points.**
  Fallow reported the files below `server/mcp/` as unused, although
  `@nuxtjs/mcp-toolkit` or `nitro-mcp-toolkit` loads them. Fallow reads the
  options that move the directory, and the declared version of the toolkit.
  (Closes [#7212](https://github.com/fallow-rs/fallow/issues/7212))
- **The Nuxt `serverDir` option is read.** The server files in the configured
  directory are entry points, as the files in `server/` are.
