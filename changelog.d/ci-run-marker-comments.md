### Fixed

- **`fallow dead-code` now reads workflow commands after `run: | # comment`.** A trailing comment on a literal or folded block header no longer makes dependencies used by those commands appear unused.
  (Closes [#7224](https://github.com/fallow-rs/fallow/issues/7224))
