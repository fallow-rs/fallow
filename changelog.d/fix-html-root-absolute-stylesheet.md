### Fixed

- **`unresolved-import` no longer reports a root-absolute stylesheet link of an HTML page that no file holds.** An example is `<link rel="stylesheet" href="/custom.css">` in a SvelteKit `src/app.html`, where a server route serves the URL. The same applies to a stylesheet link in an `html` tagged template of a JS or TS module, such as a Hono layout. The build keeps such a URL and leaves it to the server at runtime. A relative stylesheet `href` must still resolve. A module script `src`, a `modulepreload` link and an import in an inline script must also still resolve, because the build bundles them and fails on a missing file.
  (Closes [#5395](https://github.com/fallow-rs/fallow/issues/5395))
