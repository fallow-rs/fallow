### Fixed

- **`circular-dependency` no longer reports a cycle that closes only through a
  type-only namespace import or a re-export of types.** TypeScript removes
  `import * as t from './a'` when the file uses `t` only in type positions. It
  also removes `export { Foo } from './a'` when `Foo` is only a type. Such a
  cycle does not exist at runtime. Fallow keeps the import when the compiler
  options keep it, for example with `verbatimModuleSyntax`. The
  `graph.cycles` query now reads these compiler options too. With
  `emitDecoratorMetadata`, the type of a decorated setter parameter now keeps
  its import
  ([#7877](https://github.com/fallow-rs/fallow/issues/7877)).
