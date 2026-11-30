### Fixed

- **A type-only import of a server-only module no longer gives a `server-only-import` candidate.** TypeScript removes `import type { Stats } from "node:fs"` and `import { type Stats } from "node:fs"` at build time, so no server-only code reaches the client bundle. `fallow security` reported such a client file as a server-only sink, and `candidate.sink.callee` could name the type-only import instead of the value import that is the real cause. The `mixed-client-server-barrel` check uses the same rule, so a module with only type-only server-only imports is no longer server-only there either.
  (Closes [#5588](https://github.com/fallow-rs/fallow/issues/5588))
