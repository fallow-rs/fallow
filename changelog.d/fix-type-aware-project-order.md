### Fixed

- **Type-aware symbol scanning no longer depends on `tsconfig.json` order or treats error-typed member calls as unused.** Multi-project runs now scan shared source files in every complete project in canonical config order and deduplicate matched sites. A use resolved in any project now wins on both `typescript-go` and `tsrs`. When no project confirms a use and a project with resolved imports fails to typecheck a matching member access, Fallow abstains with `unresolved-types` instead of offering an automatic removal. (Closes [#8268](https://github.com/fallow-rs/fallow/issues/8268))
