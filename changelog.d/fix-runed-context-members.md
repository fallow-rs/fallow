### Fixed

- **`unused-class-member` follows a class through a typed Svelte context.**
  Fallow reported members that a component reads through `Ctx.get()` when `Ctx`
  is a `new Context<UserConfig>(...)` of `runed`. These reads now count, also
  through `getOr`, `set` and a re-export. A function such as
  `const useConfig = () => Ctx.get()` works when it is in the same file as `Ctx`.
  A static `create` method that returns `Ctx.set(new Store())` works too. The
  pair of
  `createContext<UserConfig>()` from `svelte` works the same way.
  (Closes [#7232](https://github.com/fallow-rs/fallow/issues/7232))
- **A factory call in component markup counts as a use of the class member.**
  Fallow reported `save` in `<button onclick={() => makeStore().save()}>` when
  the script imports the factory `makeStore`. It read such a call only in the
  script. The same applies to a markup read on `const store = Store.create()`.
  This works in Svelte, Vue and Astro.
- **A parameter with the name of an imported factory no longer hides an unused
  member.** In `list.map((makeStore) => makeStore().save())`, `makeStore` is not
  the import, so the call does not use the class of the imported factory.
