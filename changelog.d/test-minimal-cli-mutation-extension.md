### Fixed

- **The minimal CLI reads plans and reports from the signed mutation extension.**
  `fallow mutation` now returns the extension's result or diagnostic instead of
  failing to decode the reply.
  (Closes [#6540](https://github.com/fallow-rs/fallow/issues/6540))
