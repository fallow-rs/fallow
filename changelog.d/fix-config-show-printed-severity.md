### Fixed

- **`fallow config show --resolved` now reports the effective severity of each rule.** When a run uses a different severity than the configured value, the `rules` map reports both severities and the reason. When individual findings can get another severity, the rule entry lists each condition and severity under `exceptions`. `fallow config show` also prints stderr notes when the config can produce a different runtime severity, without changing its stdout JSON. (Closes [#7484](https://github.com/fallow-rs/fallow/issues/7484))
