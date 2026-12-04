### Fixed

- **`client-server-leak` reports only the env reads that client code can run.**
  Before, a client file that imported one helper of a module got a finding for every non-public env read of that module.
  Now a read in a function counts only when the client imports an export that reaches the function.
  A read in top-level code still counts for every import, and so does every read behind a namespace import or a re-export.
  The `secret_reads` of the trace list only the reads that count.
  `import.meta.env.DEV`, `PROD`, `SSR` and `BASE_URL` are public, because Vite always puts them in the client bundle.
  A React Router route module now keeps the imports and env reads of an exported TypeScript `namespace` or `enum` in its client code.
  (Closes [#5396](https://github.com/fallow-rs/fallow/issues/5396))
