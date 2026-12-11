### Added

- Classify authored edits without a switch host in `fallow mutation --mutants`: edits that change only comments or erasable TypeScript syntax report `does_not_apply` with `reason: "no-runtime-change"`, while runtime edits bind as overlay edits for whole-file execution (#6084).
