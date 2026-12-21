### Fixed

- **`fallow coverage analyze --cloud` merges duplicate cloud rows for one local function.**
  When Fallow Cloud returns multiple rows for one function, Fallow merges them
  by local AST identity into one finding, hot path, blast-radius, and
  importance entry. Fallow also deduplicates server-supplied blast-radius and
  importance rows so each output entry keeps a unique ID and one consistent
  verdict.
