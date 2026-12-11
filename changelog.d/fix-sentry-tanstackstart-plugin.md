### Fixed

- **The built-in Sentry plugin now activates on `@sentry/tanstackstart-react`.** Fallow treats the server instrumentation file that the SDK loads as a runtime entry point and follows its imports. Like the SDK, Fallow takes the first `instrument.server.{ts,mts,js,mjs}` in the project root, else in `src/`. Thanks [@viclafouch](https://github.com/viclafouch) for the report. (Closes [#6220](https://github.com/fallow-rs/fallow/issues/6220))
