### Performance

- **`duplicate-export` runs faster on a barrel with many named re-exports**, such
  as a barrel that `zod-prisma-types` generates. To find a module that replaces
  names of a star re-export, the rule walked the imports and re-exports of the
  barrel again for each name. It now walks them once for this check. The findings
  do not change.
