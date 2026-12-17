### Fixed

- **The `mock-call-mirror` category of `low-signal-tests` counts the Vitest-only call matchers.** The rule now recognizes `toHaveBeenCalledOnce`, `toHaveBeenCalledExactlyOnceWith`, `toHaveBeenCalledBefore` and `toHaveBeenCalledAfter` next to the call matchers that Jest and Vitest share. Thanks [@brixtonpham](https://github.com/brixtonpham) for the patch in [#6383](https://github.com/fallow-rs/fallow/pull/6383), and [@cr101](https://github.com/cr101) for the report. (Closes [#6382](https://github.com/fallow-rs/fallow/issues/6382))
