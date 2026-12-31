### Changed

- **`dynamicallyLoaded` scopes computed `import()` and `require()` loads in `constant-parameter` and `unused-return-key`.** When `dynamicallyLoaded` matches an analyzed JS, TS, or component module, computed imports no longer suppress exports outside the matched files. Exports and re-exports of matched files stay skipped. An empty or non-code match keeps project-wide suppression. Projects that already set `dynamicallyLoaded` can get new findings. List every file that a computed load can reach. (Closes [#8057](https://github.com/fallow-rs/fallow/issues/8057))
