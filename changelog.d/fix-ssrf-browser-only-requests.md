### Fixed

- **`ssrf` no longer reports a request that only the browser sends.**
  A request from the browser is not a server-side request.
  Now `fallow security` skips an `ssrf` candidate in a `"use client"` file without a server export such as `getServerSideProps`, in a file that imports `client-only`, in a React Router `.client` module, and in a module that only such files import.
  It also skips a request in a React effect callback, in a JSX `on*` event handler, and in a local function that only these places call.
  A request in render code, in an exported function, or in a file that server code imports stays reported.
  (Closes [#5397](https://github.com/fallow-rs/fallow/issues/5397))
