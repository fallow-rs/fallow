### Fixed

- **A command that deletes a file of a package no longer counts as a use of that package.** `rm -rf node_modules/.bin/esbuild` in a script, a Dockerfile or a CI file credited `esbuild`, so fallow did not report it as an unused dependency. The same applies to `rmdir`, `unlink` and `rimraf`. A command that runs the binary still credits the package. (Closes [#8055](https://github.com/fallow-rs/fallow/issues/8055))
