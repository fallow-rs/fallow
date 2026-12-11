### Fixed

- **The built-in Sentry plugin now activates on `@sentry/tanstackstart-react`.** Fallow treats `instrument.server.{ts,mts,js,mjs}` and `src/instrument.server.{ts,mts,js,mjs}` as runtime entry points and follows their imports. Fallow also counts `@sentry/tanstackstart-react` as a tooling dependency. Thanks [@viclafouch](https://github.com/viclafouch) for the report. (Closes [#6220](https://github.com/fallow-rs/fallow/issues/6220))
