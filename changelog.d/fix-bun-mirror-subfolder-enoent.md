### Fixed

- **`fallow mutation` no longer fails with `ENOENT` in Bun when an instrumented file loads another instrumented file from a subfolder.** The Bun overlay now creates the mirror directory tree for every overlay entry before the first `require` runs. Bun then never caches a symlinked subfolder that a later load replaces with a real directory. This fixes strict Bun child processes (`--disallow-code-generation-from-strings=strict`) and CommonJS `require` calls across subfolders.
  (Closes [#6923](https://github.com/fallow-rs/fallow/issues/6923))
