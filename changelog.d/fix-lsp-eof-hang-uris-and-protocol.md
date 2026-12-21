### Fixed

- **LSP exits cleanly when stdin closes during watched-file registration.**
  `fallow-lsp` now sends `client/registerCapability` in a background task so
  `initialized` returns immediately and does not hang on EOF. Session reuse and
  clean-buffer assumptions wait until the client accepts the registration.
- **LSP keeps logical symlinked workspace URIs on outbound messages.**
  Published diagnostics, diagnostic clears, and code-lens reference targets now
  use the open document URI spelling or the logical workspace root instead of
  the physical target path.
- **LSP validates workspace root URI schemes during initialization.**
  `initialize` ignores non-`file:` and relative root URIs with a warning
  instead of scanning the server working directory or shadowing a valid
  `rootUri`. Deprecated `rootPath`-only initialization also logs a warning.
- **LSP gates workspace refresh requests on client capabilities.**
  `workspace/codeLens/refresh` and `workspace/diagnostic/refresh` are sent only
  when the client advertises the matching refresh capability.
- **LSP respects `codeAction` kind filters and attaches export diagnostic codes.**
  `textDocument/codeAction` now filters against `context.only`, and unused
  export quick fixes include the `unused-export` or `unused-type` code with
  `Hint` severity.
