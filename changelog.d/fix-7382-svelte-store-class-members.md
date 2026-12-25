### Fixed

- **Svelte `$store` reads credit class members.** Fallow now extracts the class
  type from `svelte/store` annotations (`Writable<T>`, `Readable<T>`), generic
  calls (`writable<T>()`, `readable<T>()`, `derived<..., T>()`),
  `writable(new T())`, and conditional store initializers, remaps `$store`
  member accesses and local `$store` aliases in Svelte `<script>` blocks, and
  avoids crediting store protocol calls (`subscribe`, `set`, `update`) as
  members of the wrapped class.
  (Refs [#7382](https://github.com/fallow-rs/fallow/issues/7382))
