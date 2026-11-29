### Performance

- **`fallow mutation` uses each core of a small CI runner by default.** Without `--concurrency` or `mutation.concurrency`, a run now starts one runner process for each usable core up to 4 cores. Above 4 cores it keeps half the cores, with a minimum of 4. The CPU set and the CPU quota of a container set the usable cores. The memory limit of the container, or the physical memory, caps the count at one process for each GiB above 1 GiB. On a 4-core, 16 GB Linux runner, the dry run of a pull request in a large monorepo took 84 s instead of 158 s, with equal verdicts. The human output states the worker count in a new `Workers:` line.
  (Closes [#5529](https://github.com/fallow-rs/fallow/issues/5529))
