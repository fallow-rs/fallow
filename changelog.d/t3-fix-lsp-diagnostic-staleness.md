### Fixed

- **The language server no longer shows findings on the wrong lines of a
  buffer that differs from the file it analyzed.** The server now compares
  the content of each open buffer with the content that the analysis read,
  instead of document versions and a disk comparison at another moment.
  This fixes wrong-line diagnostics after another tool rewrites an open
  file (also for a client without a file watcher, such as Neovim on Linux),
  and after a file is opened, edited and saved during a run. A buffer that
  is edited and restored during a run now gets its findings.
  (Closes [#6698](https://github.com/fallow-rs/fallow/issues/6698),
  [#6699](https://github.com/fallow-rs/fallow/issues/6699),
  [#6700](https://github.com/fallow-rs/fallow/issues/6700),
  [#6701](https://github.com/fallow-rs/fallow/issues/6701))
- **The language server matches a document whose URI the client does not
  percent-encode.** Zed and Helix leave `(`, `)`, `+` and `@` as they are,
  so files in a Next.js route group, SvelteKit `+page.ts` files and `@scope`
  directories got diagnostics on unsaved edits and an empty pull report.
  The server now uses one identity for each file and answers with the URI
  spelling of the client.
  (Closes [#6696](https://github.com/fallow-rs/fallow/issues/6696))
- **Pull diagnostics no longer return the ranges of the saved file for an
  edited buffer.** A `textDocument/diagnostic` report now has a `resultId`,
  and the server answers `unchanged` when the client already holds the
  result.
  (Closes [#6697](https://github.com/fallow-rs/fallow/issues/6697))
- **Code lenses, hovers and the "Dismiss this security candidate" actions no
  longer use the line numbers of the last analysis on an edited buffer.**
  They return when the buffer has the analyzed content again.
  (Closes [#6702](https://github.com/fallow-rs/fallow/issues/6702))
