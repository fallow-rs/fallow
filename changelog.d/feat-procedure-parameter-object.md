### Added

- **`fallow security` reads the input of a tRPC or oRPC procedure through one parameter object.** A handler such as `.mutation((opts) => exec(opts.input.cmd))` now gives a source-backed candidate, as `.mutation(({ input }) => exec(input.cmd))` does. The other members of the object, such as `opts.ctx`, are not a source. Fallow also finds the input of a callback that the same file declares by name (`.mutation(run)`), of a middleware that uses `next` (`.use(({ input, next }) => ...)`, or `({ next }, input) => ...` in oRPC), and of a chain without a `procedure` name that calls `.input(schema)`. A project can get new candidates. The parse cache version changes, so the first run after the update is a cold run. (Closes [#7315](https://github.com/fallow-rs/fallow/issues/7315))

### Fixed

- **The input of one tRPC or oRPC handler no longer counts for a local with the same name in another function.** `fallow security` matched the names of these locals in the full file. A value from the session could give a candidate, because another handler takes a local with the same name from its input. A constant that replaces the input before the read also gives no candidate now.
