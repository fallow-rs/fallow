### Fixed

- **`fallow migrate v4` names the gates that counted near matches in v3.** Since 4.0.0, the matches of `duplication.near` and `--near` do not count in the duplication percentage, the health score or a gate. A gate that failed on them in v3 can thus pass in v4, and the migration did not tell you. It now lists each config gate and each command that is affected, and gives a command that fails on near matches. (Closes [#7499](https://github.com/fallow-rs/fallow/issues/7499))
