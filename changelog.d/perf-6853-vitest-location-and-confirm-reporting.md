### Performance

- **Vitest mutant runs disable `includeTaskLocation` by default.** Dry runs keep `includeTaskLocation: true` so test line numbers remain available, while mutant runs and worker checks disable stack-trace location capture unless the project explicitly sets `includeTaskLocation: true` in its Vitest config. (Ref [#6853](https://github.com/fallow-rs/fallow/issues/6853))

### Fixed

- **`fallow mutation` reports Vitest confirmation second runs in `runner.worker_modes` and `duration_ms`.** Previously, isolated confirmation runs triggered after a reused-worker or shared-worker kill were omitted from `worker_modes` and from the mutant's reported `duration_ms`. Each execution now counts under its own worker mode and contributes to `duration_ms`. (Ref [#6853](https://github.com/fallow-rs/fallow/issues/6853))
