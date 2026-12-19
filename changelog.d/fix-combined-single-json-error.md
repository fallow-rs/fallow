### Fixed

- **A bare `fallow --format json` run prints one error when the dead-code baseline and the duplication baseline are both malformed.** Before, stdout held two JSON documents, which is not valid JSON. Stdout now holds the first error, and stderr shows the second error as text. `fallow audit` and `fallow --only dead-code,dupes` also show a second error with another cause on stderr. The exit code stays 2. (Closes [#6998](https://github.com/fallow-rs/fallow/issues/6998))
