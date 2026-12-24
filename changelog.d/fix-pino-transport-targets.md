### Fixed

- **`fallow dead-code` no longer reports a pino transport as an unused dependency when a constant or a helper function holds its options.** In a file that imports pino, a static `target` string now credits its package. The `transport` option of `fastify`, `pino-http`, `nestjs-pino` and similar packages counts too.
  (Closes [#7227](https://github.com/fallow-rs/fallow/issues/7227))
