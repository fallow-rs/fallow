### Added

- **The opt-in `low-signal-test` rule now checks test integrity with four new categories.** `empty-test-body` flags empty test callbacks and skips `it.todo` and `it.skip`. `discarded-test-result` flags standalone `expect()` calls without matchers and unawaited async assertions. `no-production-reach` flags test files whose transitive runtime imports reach zero production modules. `unguarded-assertion-loop` flags tests whose assertions run only inside a loop without a non-empty guard, and runs only when listed in `lowSignalTests.categories`. The rule remains `off` by default.
