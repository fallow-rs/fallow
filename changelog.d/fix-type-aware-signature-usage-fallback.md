### Fixed

- **`constant-parameter` now reports never-passed method arguments on `tsrs` and TypeScript 7.1.** Method call evidence now falls back to `project.languageService.getSignatureUsage` when `project.checker.getSignatureUsage` is absent. (Closes [#8124](https://github.com/fallow-rs/fallow/issues/8124))
