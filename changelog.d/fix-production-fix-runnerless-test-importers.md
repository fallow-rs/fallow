### Fixed

- **`fallow fix --production` keeps exports that runnerless test files import.** Projects that run `node --test` without a `scripts.test` entry, a test-runner dependency, or a runner config do not seed test files as graph entry points. The production test-importer safety scan now counts direct imports from excluded test-matching files (`*.test.*`, `*.spec.*`, `__tests__/**`, and related test patterns) so `fix --production` withholds those exports with `test_importers` while still removing unrelated dead exports.
