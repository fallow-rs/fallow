### Fixed

- **A local in a class static block or in a switch case no longer hides a namespace import after that scope.** After `import * as e from './errors'`, a `const e` in a `static { }` block or in a `case` of a `switch` hid the import in the rest of the enclosing function. A later read such as `e.usedError()` was then lost, and Fallow reported `usedError` as an unused export. Fallow now keeps each declaration of a static block or a switch case in the scope of that block. At module scope, such a declaration is also no longer a module-level declaration.
  (Closes [#5317](https://github.com/fallow-rs/fallow/issues/5317))
