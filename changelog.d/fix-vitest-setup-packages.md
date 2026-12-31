### Fixed

- **`fallow dead-code` no longer reports a package that Vitest `setupFiles` or `globalSetup` names.** `fallow fix` removed it, and every test then failed. For `setupFiles: ["fake-indexeddb/auto", "./test/setup.ts"]`, the Vitest plugin read both values as files of the project. It now credits `fake-indexeddb`, also in an inline project.
