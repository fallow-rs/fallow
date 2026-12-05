### Performance

- **A bare `fallow` run parses each JavaScript and TypeScript file one time.** When health shares the parse of the dead-code analysis, the duplication analysis now takes its tokens from that parse. It does not read or parse these files again. The duplication output does not change.
  (Closes [#5793](https://github.com/fallow-rs/fallow/issues/5793))
- **The duplication analysis keeps its tokens in less memory.** Each token now takes 16 bytes in place of 40, and the texts of the identifiers and literals of a file share one buffer. On a project with 3,500 files, the peak memory of `fallow dupes` went down by about a quarter. The duplication token cache format changed, so the first run after the update tokenizes each file again.
