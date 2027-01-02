### Fixed

- **`fallow mutation` checks Vitest results in a fresh worker when mutants share a process.**
  A mutant that changed a dependency's state could make the next mutant appear killed or
  hide a real failure, even in the same test file. This could let a score gate pass incorrectly.
  Confirmation adds work on a cold run. The mutation result cache rebuilds once for all runners.
