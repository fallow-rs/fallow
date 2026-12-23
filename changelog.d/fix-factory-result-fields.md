### Fixed

- **`unused-class-member` follows a class instance through a wrapper in another
  file.** Fallow reported a method that the program calls when a function only
  passes the instance on, such as `export const useStore = () => makeStore()`
  or `export const useManager = () => Manager.getInstance()`. These reads now
  count. (Refs [#7318](https://github.com/fallow-rs/fallow/issues/7318))
- **`unused-class-member` follows a factory result in a class field.** Reads now
  count for `manager = Manager.getInstance()` in a class and for
  `this.store = makeStore()` in a constructor or a method. A field that also
  gets another value stays reported.
  (Closes [#7317](https://github.com/fallow-rs/fallow/issues/7317))
- **`unused-class-member` follows a class through a dynamic import.** Reads now
  count for `const lib = await import("./lib")` with `lib.makeJob().run()`,
  `new lib.Job()` and `lib.config.job.run()`. The last form also works for
  `import * as lib`.
  (Closes [#7320](https://github.com/fallow-rs/fallow/issues/7320))
- **A call of an inherited method in a class that is not exported counts as a
  use.** Fallow reported `Base.close` when the only call was `this.close()` in a
  local `class View extends Base`.
