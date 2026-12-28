### Fixed

- **Fallow recognizes member reads after an `instanceof` test.** It checks successive guards, conditional expressions, short circuits, `while` loops, and early exits. It also recognizes a path such as `event.detail` and a class such as `errors.Missing`.
- **Two functions can use the same local name for different classes or stores.** Fallow checks each Pinia store, Svelte context, typed parameter, or `useMemo` result in its own scope.
- Fallow refreshes the extraction cache so that a warm scan uses the same member reads as a cold scan.
