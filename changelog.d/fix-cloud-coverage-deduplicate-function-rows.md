### Fixed

- **`fallow coverage analyze --cloud` merges duplicate cloud rows for one local function.**
  When Fallow Cloud returns multiple rows for one function, Fallow merges them
  by local AST identity into one finding or hot path when applicable. Fallow
  also merges synthesized blast-radius and importance rows and deduplicates
  server-supplied rows so each output entry keeps a unique ID and one
  consistent verdict.
