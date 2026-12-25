### Fixed

- **A class member that a test uses after a second load of its factory is no
  longer an `unused-class-member`.** In 4.0.1,
  `const { createStore } = await import("./store")` hid the import of
  `createStore` in the same file. The same applied to `require`,
  `vi.importActual`, `jest.requireActual` and a `let` that a `beforeEach` fills.
  Parameters and mocks with the name of the import still hide it. This raises
  the extraction cache version, so the first run after the upgrade is cold.
- **A config key keeps its files when a conditional function follows it in a
  spread.** In 4.0.1, `setupFiles: ["./setup.js"], ...ciOptions()` lost
  `./setup.js` when `ciOptions` returns its object only behind a condition. The
  file was then an `unused-file`.
- **The job summary of `fallow audit` shows the growth of a function that also
  exceeds a new limit.** In 4.0.1, the row of such a function had the status
  `new` and no growth values.
