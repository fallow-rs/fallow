### Fixed

- **`fallow config show` tells when type-aware analysis can raise the severity of an unused class member.** The JSON shows `warn` for `unused-class-member`, but a type-aware run can give `error` to a finding that it confirms. This applies only when the config does not set the rule. The command now prints a note on stderr for such a config. The note says how to keep `warn`, and that a matching `overrides` entry has priority. The JSON does not change, and `--quiet` hides the note. (Refs [#7484](https://github.com/fallow-rs/fallow/issues/7484))
