### Fixed

- **`fallow dead-code` finds more files that Angular, Drizzle and Kysely load by path.** Fallow reported these files as unused, for example the `server` and `ssr.entry` files in `angular.json`, or the files in a `seedFolder` of Kysely. (Closes [#7425](https://github.com/fallow-rs/fallow/issues/7425))
