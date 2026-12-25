### Fixed

- **`fallow security` now tracks optional-chained parameter-object input reads.**
  tRPC and oRPC handler reads such as `exec(opts.input?.cmd)`,
  `exec(opts?.input?.cmd)`, and local bindings (`const c = opts.input?.cmd`,
  `const w = opts?.input`, `const { d } = opts?.input`) now produce the same
  security facts as their plain forms. Identifier-only logs
  (`console.log(opts.input?.userId)`) and optional calls
  (`Object.assign(x, opts.input?.pick("a"))`) keep their suppressions, and
  non-source optional chains (`opts.ctx?.user`) stay excluded.
  Bumps `CACHE_VERSION` to `4056` and `SECURITY_BASE_SNAPSHOT_CACHE_VERSION` to `4007`.
  (Closes [#7334](https://github.com/fallow-rs/fallow/issues/7334))
