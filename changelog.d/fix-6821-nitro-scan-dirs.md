### Fixed

- **`fallow dead-code` no longer reports Nitro's root server entry and scan-directory files as unused.** The Nitro plugin now treats a root `server.{ts,js,mts,mjs,cts,cjs}` as the server entry and app evidence for production output, reads `serverDir` from `nitro.config.*`, and credits `routes/`, `api/`, `middleware/`, `plugins/` and `modules/` under it. Files outside the configured directory stay reportable.
  (Closes [#6821](https://github.com/fallow-rs/fallow/issues/6821))
