### Fixed

- **`fallow fix` keeps an export that a hidden import can need.** `fix` removed
  the `export` keyword in three cases where the report hides an import or
  cannot resolve it. It now keeps the exports of a file with an unresolved
  import when `--diff-file` or `"unresolved-import": "off"` hides the finding,
  because the use of these exports is not known. It keeps an export that an
  unreachable file reads, and still removes the other unused exports of the
  same file. It also keeps an export that an unresolved path alias can name,
  for example when `tsconfig.json` is not valid.
