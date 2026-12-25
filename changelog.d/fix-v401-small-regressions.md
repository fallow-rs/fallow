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
- **Unused `.js` files of a workspace package with a Mintlify site are reported
  again.** In 4.0.1, a run from the repository root took each `.js` file below a
  `docs.json` as a script of the site. Now this applies only to a site folder
  without a `package.json`, and not to a workspace package below it. A run with
  `--root` on the package gives the same result.
- **A package run warns when an `exclude` or `allowedFiles` glob of a rule pack
  has no effect.** Since 4.0.1, these globs are relative to the directory of the
  config file, like `files`. A glob relative to the package matched nothing, and
  only `files` had a warning. Add the package path to the globs that the warning
  names. Findings and exit codes do not change.
- **A file that a build script copies and another script runs is no longer an
  `unused-file`.** With `"build": "cp server.js build/"` and
  `"start": "cd build && node server.js"`, 4.0.1 reported `server.js` on a
  machine with a `build` folder. Fallow now reads the source of `cp`, `cpy`,
  `cpx` and `copyfiles`. A clean checkout and a machine with a build give the
  same result.
