### Fixed

- **`fallow dead-code` no longer reports `Object.prototype` and `PromiseLike` runtime protocol class members as unused.** Credits `toString`, `valueOf`, and `toLocaleString` alongside `toJSON` on any class, and credits instance `then`, `catch`, and `finally` on classes that define an instance `then` or inherit from `Promise` or a thenable class. Class `toString` is now credited even without a direct coercion site, replacing the narrower `#1638` scope gate.
