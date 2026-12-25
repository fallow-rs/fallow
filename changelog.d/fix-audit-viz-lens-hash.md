### Fixed

- **Ignore prototype keys in the visualization `#lens=` hash parameter.** `parseLens` now looks up legacy lens aliases in a `Map` instead of indexing a plain object. URL hashes such as `#lens=toString` or `#lens=constructor` no longer crash the visualization viewer.
