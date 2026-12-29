### Fixed

- **`fallow duplication --changed-since` excludes short clones that longer groups already cover.** The detector checks coverage in unchanged files before it selects groups that touch a changed file.
