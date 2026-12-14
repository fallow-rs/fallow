### Fixed

- **An uncovered `reverted-change` mutant no longer lets an extra mutant run.**
  With `--max-mutants 1`, a covered ordinary mutant uses the full limit.
  The next covered ordinary mutant stays pending.
