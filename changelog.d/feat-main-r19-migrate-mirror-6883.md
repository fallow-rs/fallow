### Changed

- **Fallow warns when a command ignores an option that version 4 rejects.**
  `fallow migrate v4` removes these options from scripts and CI arguments.
  It leaves dynamic commands and impact traces with a baseline growth gate
  for manual review.
  (Closes [#6883](https://github.com/fallow-rs/fallow/issues/6883))
