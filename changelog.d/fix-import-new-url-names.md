### Fixed

- **An export that code reads through `import(new URL('./x.js', import.meta.url))`
  is no longer an `unused-export`.** Before, only the `default` export was
  credited, so every other name that the result read was reported as unused, and
  `fallow fix` removed the `export` keyword. Such an `import()` now follows the
  rules of `import('./x.js')`, also for `.href`, `.pathname`, `.toString()`,
  `String(...)` and a `const` that holds the URL. Other uses of `new URL(...)`
  keep their rules.
- **Some findings can be new for such an `import()`.** An unused `default` export
  of a module that an inline URL loads is reported. `circular-dependency` treats
  the load as an `import()`, and so does a `banned-import` policy for an inline
  URL. A finding for an inline URL points at the line of `import(`, so a
  suppression comment above a `new URL(...)` on a later line must move there. The
  first run after the upgrade rebuilds the extraction cache.
