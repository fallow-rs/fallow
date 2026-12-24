### Fixed

- **`fallow dead-code` no longer reports a service worker in `public/` as an unused file.** A static URL in `navigator.serviceWorker.register("/sw.js")` now credits `public/sw.js` of the app that runs the code. `new Workbox("/sw.js")` and `new Serwist("/sw.js")` register a service worker in the same way.
  (Closes [#7230](https://github.com/fallow-rs/fallow/issues/7230))
- **`fallow dead-code` now finds a worker script in `public/` when a framework renders the page.** Before, `new Worker("/task.js")` credited its file only when an HTML file of the project loaded the code.
