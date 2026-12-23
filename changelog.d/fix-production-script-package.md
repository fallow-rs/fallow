### Fixed

- **`--production` no longer treats a root script as a production script when `start` calls the script of a workspace package.** For `"start": "cd app && npm run task"`, Fallow used the `task` script of the root package when both packages declare `task`. It could then report a development dependency that production does not use. Fallow now uses the `task` script of `app`. (Closes [#7435](https://github.com/fallow-rs/fallow/issues/7435))
