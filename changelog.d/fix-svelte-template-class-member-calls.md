### Fixed

- **Svelte template and context calls now count toward class member usage.**
  Fallow follows imported factory results into event handlers and other
  template expressions. It recognizes typed `getContext` reads and matches
  interface accessors to a unique provider by context key.
  The parse cache version increases so existing projects get the new facts.
  Thanks [@esafak](https://github.com/esafak) for the report.
  (Closes [#6686](https://github.com/fallow-rs/fallow/issues/6686))
