### Fixed

- **Agent hook gate no longer blocks non-write commands whose quoted arguments or globs mention `commit` or `push`.**
  `fallow-gate.sh` now tokenizes commands with quote awareness and checks each
  simple-command segment, so commands such as `git log --grep "commit"` and
  `grep -rn "push(" app/*.vue` are skipped while quoted `git` options, shell
  wrappers, and dynamic program names continue to audit.
  (Closes [#7579](https://github.com/fallow-rs/fallow/issues/7579))
