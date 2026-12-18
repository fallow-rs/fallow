### Fixed

- **`fallow mutation` gives the text of a source file to a `?raw` import in a Vitest project.** A `?raw` or `?url` import of a file with mutants got the exports of the instrumented copy, so its default import was `undefined`. A test that read the text failed in the dry run, and each mutant that only this test file covers had no test result. These imports now read the file on disk, as in `vitest run`.
