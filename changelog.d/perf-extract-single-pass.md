### Performance

- **Fallow reuses syntax trees for Module Federation, Alchemy and Astro.**
  Fallow reads runtime calls and bundle entries from the JavaScript or TypeScript tree.
  It scores each Astro script from the same tree it uses for imports.
  It also reuses memory across template expressions.
