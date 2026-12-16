### Fixed

- **`fallow migrate v4` warns when a GitLab audit job inherits flags that affect its verdict.**
  The note names the job and explains how to set its arguments in both migration modes.
  If the file uses `include`, the migration leaves global audit arguments
  unchanged because jobs in other files can use them.
  (Closes [#6804](https://github.com/fallow-rs/fallow/issues/6804))
