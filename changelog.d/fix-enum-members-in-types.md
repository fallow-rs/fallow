### Fixed

- **An enum member that a type needs is no longer reported.** A template literal type such as `` `${E}` `` uses each member of the enum. A numeric literal in a place with the enum type does so too, for example `const x: E = 1`, a parameter default, a class field or a direct `return 1`. Before, `fallow fix` removed the member and the type check failed. (Closes [#7396](https://github.com/fallow-rs/fallow/issues/7396))
