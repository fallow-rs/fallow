### Fixed

- **`unused-class-member` follows a class instance through more factory calls.**
  Fallow reported a method that the program calls when a function in another
  file only passes the instance on, such as
  `export const useStore = () => makeStore()`. The same applied to
  `const { store } = await setup()`. These reads now count.
  (Closes [#7318](https://github.com/fallow-rs/fallow/issues/7318))
- **`unused-class-member` follows a factory result in a class field or a `let`.**
  Reads now count for `manager = Manager.getInstance()` in a class, for
  `this.store = makeStore()` in a constructor, and for a `let store` that
  `beforeEach` assigns. `$derived`, `$derived.by` and `$state` around the call
  work too.
  (Closes [#7317](https://github.com/fallow-rs/fallow/issues/7317),
  [#7296](https://github.com/fallow-rs/fallow/issues/7296))
- **`unused-class-member` follows React and Vue dependency injection.**
  `useContext(StoreContext)` gives the class of `createContext<Store>()`, and
  `inject(StoreKey)` gives the class of `InjectionKey<Store>`.
  (Closes [#7295](https://github.com/fallow-rs/fallow/issues/7295))
- **`unused-class-member` follows a class through a dynamic import.** Reads now
  count for `const lib = await import("./lib")` with `lib.makeJob().run()`,
  `new lib.Job()` and `lib.config.job.run()`. The last form also works for
  `import * as lib`.
  (Closes [#7320](https://github.com/fallow-rs/fallow/issues/7320))
- **A call of an inherited method in a class that is not exported counts as a
  use.** Fallow reported `Base.close` when the only call was `this.close()` in a
  local `class View extends Base`.
