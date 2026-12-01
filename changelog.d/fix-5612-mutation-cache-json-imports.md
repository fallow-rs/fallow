### Fixed

- **A change of a JSON file that a test imports now invalidates the stored mutation results.** The result cache key and the dry-run cache key now hold each file inside the project that a test file, a file that it reaches, a runner setup file or a runner config module imports, when the module graph has no node for that file. A JSON fixture is the usual case. The key finds such a file also through a `tsconfig` path alias. A change of a JSON file that no keyed module imports keeps the stored results. Before, a run after such a change reused each stored result, also when the change made the test fail. A file that a test reads through `fs`, and a snapshot file, are still not in the key.
  (Closes [#5612](https://github.com/fallow-rs/fallow/issues/5612))
