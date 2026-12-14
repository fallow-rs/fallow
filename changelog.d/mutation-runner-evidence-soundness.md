### Fixed

- **Mutation testing checks worker failures before it counts a detection.**
  Fallow retries a failed worker in isolation. If the worker fails again,
  the same tests must pass without the mutant for a crash to count as a kill.
  Two watchdog stops also require a passing control to count as a timeout.
