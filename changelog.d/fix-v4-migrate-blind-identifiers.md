### Fixed

- **`fallow migrate` keeps the setting `ignoreIdentifiers: "blind"` of a migrated duplication config.** The new config contained only `ignoreIdentifiers: true`. Because `consistentIdentifiers` is on by default, Fallow found fewer clones than the setting asks for, and the command gave no warning. The new config now also contains `consistentIdentifiers: false`.
