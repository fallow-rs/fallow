### Fixed

- **`fallow fix` keeps an export that a hidden import needs.** `fix` removed
  the `export` keyword in three cases where another file still imported the
  export. It now keeps the exports of a file with an unresolved import when
  `--diff-file` or `"unresolved-import": "off"` hides the finding. It keeps an
  export that an unreachable file reads, and still removes the other unused
  exports of the same file. It also keeps an export that an unresolved path
  alias can name, for example when `tsconfig.json` is not valid.
