### Added

- **A `server-only-import` candidate names the imported server-only module.** `fallow security --format json` now sets `candidate.sink.callee` to the specifier of the server-only import, for example `"node:fs"`, `"server-only"` or `"next/headers"`. For a direct import, the client file is the only trace hop, so before this change no field named the module. For a transitive import, the specifier is the server-only import of the `sink` hop module. The `evidence` text names the same specifier instead of the generic list of server-only modules. A React Router `.server` module is a sink by its file name, so its candidate has no `callee`.
  (Closes [#5586](https://github.com/fallow-rs/fallow/issues/5586))
  Thanks [@cr101](https://github.com/cr101) for the report.
