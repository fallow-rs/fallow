### Fixed

- **Svelte `$store` reads credit class members.** Fallow now extracts the class
  type from `svelte/store` annotations (`Writable<T>`, `Readable<T>`), generic
  calls (`writable<T>()`, `readable<T>()`, `derived<..., T>()`), and
  `writable(new T())` initializers, and remaps `$store` member accesses in
  Svelte `<script>` blocks so called class members are not reported as unused.
  (Closes [#7382](https://github.com/fallow-rs/fallow/issues/7382))
