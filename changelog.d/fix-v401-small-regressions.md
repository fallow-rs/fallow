### Fixed

- **A class member that a test uses after a second load of its factory is no
  longer an `unused-class-member`.** In 4.0.1,
  `const { createStore } = await import("./store")` hid the import of
  `createStore` in the same file. The same applied to `require`,
  `vi.importActual`, `jest.requireActual` and a `let` that a `beforeEach` fills.
  Parameters and mocks with the name of the import still hide it. This raises
  the extraction cache version, so the first run after the upgrade is cold.
