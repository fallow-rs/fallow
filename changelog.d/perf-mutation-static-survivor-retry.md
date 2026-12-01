### Performance

- **`fallow mutation` does not retry a surviving static mutant that ran each covering test.** A static mutant changes code that runs when the module loads, so its first run already runs each test of the files that load the module. The retry ran the same tests again in a new runner process and could give only `flaky`. Of 135 such retries in saved reports, none changed the status. On a large Vitest monorepo, one such retry took 16 s of a 43 s mutation step. When the runner dropped a covering test, the survivor keeps its retry. The mutant result has no `retried` field, and the result cache and the journal keep the survivor as final.
  (Refs [#5607](https://github.com/fallow-rs/fallow/issues/5607))
