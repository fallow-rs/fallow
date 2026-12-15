### Fixed

- **Parse a package `bin` script that has no file extension.**
  A Node.js CLI often declares `"bin": "./bin/cli"` with a `#!/usr/bin/env node` line.
  Fallow listed such a file as an entry point but did not parse it, so each module that it requires was an unused file.
  Source discovery now admits an extensionless `bin` target of the root package or a workspace package when its shebang runs `node`.
  Fallow parses the file as JavaScript. A `bin` target with a shell shebang stays out of the analysis.
  The first run rebuilds the parse cache to apply JavaScript parsing to these scripts.
  (Closes [#6475](https://github.com/fallow-rs/fallow/issues/6475))
