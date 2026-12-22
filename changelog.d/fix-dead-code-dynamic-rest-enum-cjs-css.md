### Fixed

- **`fallow dead-code` no longer reports exports that a rest element or a
  computed key reads.** This applies to `const { a, ...rest } = await
  import('./x')`, to a `.then()` callback, to `Promise.all([import('./x')])`,
  and to a computed key on `require()`. Fallow now counts every export of the
  module as used.
- **Members of a class that code constructs from an awaited import count as
  used.** An example is `new (await import('./x')).Job().run()`.
- **Enum members that code reads through a module object count as used.**
  Fallow follows destructured namespaces, `import E = ns.E`, class fields,
  `(await import('./x')).E.A`, and Vue and Svelte templates. A member that
  another member initializer reads, as in `RW = R | W`, also counts as used.
- **`fallow fix` never empties an enum that other code still uses.** It keeps
  each member and records the skip reason `no_safe_edit`.
- **A default import of a CommonJS module credits the exports that it reads.**
  When the whole object escapes, as in `Object.keys(e)`, every export counts as
  used. A re-export of that default also credits the module.
  This also applies when the module sets `exports.default`.
- **An aliased workspace dependency gets the same credit with and without
  `node_modules`.** An example is `"aliased": "workspace:@acme/lib@*"`.
- **CSS Modules classes that the same file composes or extends count as
  used.** This applies to `composes: base` and to `@extend .base`.
- **`import T = ns.T` credits the type `T`.** Fallow reported the type as
  unused before.
- **A Vue template in another language, such as Pug, credits the bindings of
  `<script setup>` that it names.** This applies to imports, props, and store
  members. When the template loads another file, every binding counts as used.
- **`fallow fix` edits a `package.json` that starts with a byte order mark.**
  The fix keeps the mark. Before, the run planned no edit and gave no reason.
