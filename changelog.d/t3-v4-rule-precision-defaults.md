### Breaking

- **Rule defaults depend on measured precision.** Fallow warns about unused
  enum and class members, unresolved imports, duplicate exports, boundary
  violations, missing catalog entries, invalid dependency overrides, Next.js
  route conflicts and complexity or file length limits. A class member can
  still cause an error if type-aware analysis confirms it has no static
  references and reachability evidence is complete. Use of a deprecated
  export now gives a warning. Set explicit severities in `rules` to keep
  the v3 behavior.
  ([#6399](https://github.com/fallow-rs/fallow/issues/6399))
