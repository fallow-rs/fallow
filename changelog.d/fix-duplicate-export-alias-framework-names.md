### Fixed

- **`duplicate-export-alias` no longer reports names that a framework reads.** A
  Next.js route handler that exports one function as `GET` and as `POST` needs
  both names. Fallow now skips a binding when a framework plugin uses each of
  its export names. The finding stays when one of the names has no such use.
  (Closes [#8049](https://github.com/fallow-rs/fallow/issues/8049))
