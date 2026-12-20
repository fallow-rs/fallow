### Breaking

- **`fallow security` limits the default report to four categories and findings with source evidence.**
  The categories are `weak-crypto`, `insecure-randomness`, `postmessage-wildcard-origin`, and `client-server-leak`.
  Use `--candidates` to keep the v3 scan or set `security.categories.include` to select categories.
  The two secret checks still require an explicit include list.
  (Closes [#6406](https://github.com/fallow-rs/fallow/issues/6406))
