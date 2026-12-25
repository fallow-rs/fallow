### Fixed

- **Config deserialization errors now name the failing config key path.** Type mismatches, invalid enum variants, and unknown nested fields in `.fallowrc.json` and `fallow.toml` now prefix the error with the dotted or indexed key path (for example `ignoreDependencies:` or `rules.unused-export:`). Empty or comment-only JSON config files now report that the file is empty and that `{}` is the smallest valid config instead of naming an internal Rust struct.
