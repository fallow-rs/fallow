### Fixed

- **`fallow mutation --recheck` counts each carried mutant in its own callback.**
  Two callbacks on one line, for example `xs.map((x) => x + 1).filter((y) => y > 0)`, give two `functions[]` entries with the same path, name and first line.
  Before, the merge counted the carried mutants of both callbacks in the first entry, and the second entry showed zero mutants.
  Each `functions[]` entry now has the optional byte `span` of its function, and each mutant has the optional `function_span`.
  The merge and the `--verdicts` join use these spans to find the entry of a mutant.
  A report from an older version has no spans, so a recheck of such a report keeps the old count.
  (Closes [#5026](https://github.com/fallow-rs/fallow/issues/5026))
