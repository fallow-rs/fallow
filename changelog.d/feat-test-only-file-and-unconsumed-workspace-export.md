### Added

- **Opt-in `test-only-file` rule.** Reports non-test source files that no
  production entry point reaches, while at least one test-side file reaches
  them. Defaults to `off`; enable via `rules.test-only-file` or
  `--only-rules test-only-file`.
- **Opt-in `unconsumed-workspace-export` rule.** Reports concrete
  `package.json#exports` subpaths of private workspace packages that no file
  outside that workspace imports. Defaults to `off`; enable via
  `rules.unconsumed-workspace-export` or
  `--only-rules unconsumed-workspace-export`.
