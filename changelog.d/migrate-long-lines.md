### Fixed

- **`fallow migrate v4` reads a file with one long line in proportional time.** The time for a minified script or a JSON file on one line grew with the square of the length of the line. (Closes [#7527](https://github.com/fallow-rs/fallow/issues/7527))
