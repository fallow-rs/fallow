### Security

- **Code-config worker installs check cache ownership and guard directory creation against symbolic links.**
  Fallow checks the deepest existing cache ancestor and each created directory
  for symbolic links, verifies Unix owner-only write permissions, and reads
  installed worker files through a regular-file, root-confined check.
  Custom-rule runs reuse the pre-config worker cache directory instead of
  `cache.dir` from project config.
- **`ctx.fs` blocks dangling links, ancestor link escapes, and oversized reads.**
  `ctx.fs.readText` and `ctx.fs.exists` reject dangling leaf links and symbolic
  link ancestors that point outside the project root. `ctx.fs.readText` enforces
  a 16 MiB regular-file limit, `ctx.fs.exists` streams SHA-256 hashes and
  rejects special files, and host cache invalidation confines `inputs.files` to
  the project root.

### Fixed

- **Code-config worker evaluation and shutdown always run with bounded limits.**
  Fallow arms a deadline watchdog for every config evaluation and graceful
  shutdown, stops forwarding worker output once an exchange ends, and caps
  sanitized config log forwarding to 64 KiB of UTF-8 bytes per budget.
