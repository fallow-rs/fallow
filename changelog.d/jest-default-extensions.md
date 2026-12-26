### Fixed

- **Fallow recognises module tests that Jest 30 runs by default.**
  Tests in `.mjs`, `.cjs`, `.mts` and `.cts` files no longer appear as unused
  when Jest 30 selects them by name or under `__tests__`.
