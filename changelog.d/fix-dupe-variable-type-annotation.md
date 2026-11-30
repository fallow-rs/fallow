### Fixed

- **`fallow dupes` tokenizes the type annotation of a variable declaration.** Before this fix, `let value: Alpha<One>;` and `let value: Beta<Two>;` gave the same tokens, so a clone could start on a line where the two files differ. The annotation now gives a colon and the type tokens, as a parameter annotation does. With `crossLanguage`, the annotation is still removed. The duplication token cache is rebuilt one time.
  (Closes [#5435](https://github.com/fallow-rs/fallow/issues/5435))
