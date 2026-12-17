### Fixed

- Mutation tests with Node.js and Bun now select tests that have a null character in their name. Previously, the test process could fail to start or skip the test. [#6865](https://github.com/fallow-rs/fallow/issues/6865)
