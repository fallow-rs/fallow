### Breaking

- Rust callers of `fallow_engine::programmatic` must select options with
  named flags. Use the `flags` field of `ArchitectureOptions` with
  `ArchitectureFlags`, `CombinedOptions` with `CombinedFlags`,
  `ComplexityOptions` with `ComplexityFlags`, and `ProjectInfoOptions` with
  `ProjectInfoFlags`. Use `CombinedFlags::ALL_DOMAINS` for the default set of
  analyses. `ComplexitySectionOptions` and `DerivedComplexityOptions` are
  flag sets. Use `with` to select a section and `contains` to test it.
- `HealthSectionOptions` stores its switches in `flags`. Use
  `fallow_engine::health::HealthSectionFlags` for those switches.
  `DerivedHealthSections` is a flag set. `ProgrammaticAnalysisContext`
  stores its switches in `ProgrammaticAnalysisContextFlags`. Its access
  methods keep their signatures. The CLI flags and JSON fields stay the same.
