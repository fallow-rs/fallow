### Fixed

- **`--trace-dependency` agrees with the report on packages kept by the automatic JSX runtime credit.**
  When a file with JSX and no runtime pragma uses the automatic JSX runtime
  (selected by Next.js, a `tsconfig` `react-jsx`/`react-jsxdev` setting without
  `jsxImportSource`, or a Vite/Vitest config without a JSX import source), the
  unused-dependency report keeps the runtime package while `--trace-dependency`
  previously reported `"is_used": false`. When no import, script, or earlier
  tooling credit already marks the package used, the trace now reports
  `"is_used": true` with a `jsx-runtime` `tooling_credit` naming the JSX file
  and the setting that selects the automatic runtime.
  Thanks [@GGGODLIN](https://github.com/GGGODLIN) for the patch in
  [#5762](https://github.com/fallow-rs/fallow/pull/5762).
  (Closes [#5738](https://github.com/fallow-rs/fallow/issues/5738))
