# Migrating from fallow-core analyzer functions

`fallow-core` is an internal implementation crate. Starting with 2.76.0, the
top-level `fallow_core::analyze*` entry points plus the detector helpers under
`fallow_core::analyze::*` emit deprecation warnings. `fallow-core` is published
only because `fallow-engine` uses it as a private detector backend. Within the
workspace, use the typed `fallow_engine::programmatic` runners
instead. These Rust crate APIs are integration seams for Fallow's own adapters,
not semver-stable external consumer surfaces.

Import options and results from their owning crates. Product adapters should
call the typed `run_*` functions (`run_dead_code`, `run_dupes`,
`run_feature_flags`, `run_health`, `run_circular_dependencies`,
`run_boundary_violations`) and serialize only at their own protocol boundary
via the matching `serialize_*_programmatic_json` function.

Use `fallow_engine` for in-process consumers that need typed analysis results.
It owns the adapter boundary over the internal `fallow-core` backend and is
where editor, API, and embedding surfaces should depend before using typed
`AnalysisResults`.

## Architecture north star

For the contributor-facing crate rules, IO boundaries, contract rules, and
final ownership policy, see [`architecture-invariants.md`](architecture-invariants.md).

Fallow is a deterministic repo-intelligence engine. New analysis flows should
start in `fallow_engine::programmatic` and serialize
only at CLI, LSP, MCP, NAPI, CI, or other protocol boundaries.

Use these boundaries when adding new product flows:

- **Engine-first**: config resolution, discovery, parsing, graph construction,
  cache/fingerprint handling, and typed analysis results belong behind
  `fallow-engine`.
- **Contracts-first**: outward-facing issue metadata, root envelopes, JSON,
  SARIF, CodeClimate, suppressions, docs anchors, LSP diagnostic metadata, and
  TypeScript aliases must derive from typed contract registries instead of
  scattered string tables.
- **Output-owned protocol formatting**: SARIF, CodeClimate, GitHub/GitLab
  markdown, compact, and human render helpers should live in `fallow-output` or
  protocol adapter crates once analysis findings have been normalized. API
  layers may walk typed result structures, but they should delegate common
  result assembly, fingerprints, docs metadata, and formatter invariants to the
  shared output boundary.
- **Session reuse before broad persistence**: grow `AnalysisSession` toward a
  lightweight query model for shared discovery, parsed modules, graph state,
  changed files, fingerprints, and production modes. Persisted cache expansion
  should only follow when invalidation is covered by transparency tests.
- **Repo-policy as code**: project-specific boundaries, zones, banned imports,
  banned exports, banned calls, and framework-aware facts are the preferred
  extension path before a general arbitrary-code plugin runtime.
- **Core stays backend-only**: `fallow-core` may keep private detector
  implementation details and compatibility shims, but product surfaces should
  depend on `fallow-engine`. Only the engine can depend on `fallow-core`.

## Analysis options in v4

Use the flag type for each set of options in `fallow_engine::programmatic`.
For example, to switch off duplication and keep the other defaults, use
`options.flags = options.flags.without(CombinedFlags::DUPLICATION)`.
To check a selection, use `options.flags.contains(CombinedFlags::HEALTH)`.

| Options | Type of the `flags` field |
|---|---|
| `ArchitectureOptions` | `ArchitectureFlags` |
| `CombinedOptions` | `CombinedFlags` |
| `ComplexityOptions` | `ComplexityFlags` |
| `ProjectInfoOptions` | `ProjectInfoFlags` |
| `fallow_engine::health::HealthGateOptions` | `fallow_engine::health::HealthGateFlags` |
| `fallow_engine::health::HealthRunOptionsInput` | `fallow_engine::health::HealthRunOptionsInputFlags` |
| `fallow_engine::health::HealthExecutionOptions` | `fallow_engine::health::HealthExecutionFlags` |

Use `derive_complexity_sections` with `ComplexitySectionOptions` for a
programmatic request. The engine builds `HealthSectionOptions` internally.

For each former switch, use its name in upper case. For example, use
`ComplexityFlags::FILE_SCORES` for `file_scores`. Start with
`CombinedFlags::ALL_DOMAINS` to select all three domains. An empty set
selects none. For `ComplexitySectionOptions`, `DerivedComplexityOptions` and
`DerivedHealthSections`, call `contains` directly on the set.

## Function mapping

| Deprecated `fallow_core` function | Replacement |
| --- | --- |
| `fallow_core::analyze`, `analyze_with_usages`, `analyze_with_trace`, `analyze_retaining_modules` | `fallow_engine::programmatic::run_dead_code` for typed output before serialization, or `fallow_engine` for lower-level in-process analysis |
| Removed top-level wrappers such as `analyze_with_parse_result` and `analyze_project` | Use `fallow_engine::programmatic::AnalysisSession` internally, or `fallow_engine::programmatic` for workspace programmatic flows |
| `fallow_core::analyze::find_dead_code_full` | `fallow_engine::programmatic::run_dead_code` |
| `find_unused_files` | `fallow_engine::programmatic::run_dead_code` |
| `find_unused_exports` | `fallow_engine::programmatic::run_dead_code` |
| `find_duplicate_exports` | `fallow_engine::programmatic::run_dead_code` |
| `find_unused_dependencies` | `fallow_engine::programmatic::run_dead_code` |
| `find_unused_members` | `fallow_engine::programmatic::run_dead_code` |
| Catalog and dependency-override finders | `fallow_engine::programmatic::run_dead_code` |
| `find_boundary_violations` | `fallow_engine::programmatic::run_boundary_violations` |
| Removed `collect_feature_flags` and `correlate_with_dead_code` | `fallow_engine::programmatic::run_feature_flags` for typed output before serialization. The `guarded_dead_exports` field on each flag carries the dead-code correlation. |

For duplication clone detection, use
`fallow_engine::programmatic::run_dupes`. For health, complexity, hotspots, targets, and
coverage-gap output, use `fallow_engine::programmatic::run_health` or
`fallow_engine::programmatic::run_health_with_runner` for typed output. If a Rust embedder needs
JSON, call the matching `serialize_*_programmatic_json` function at its
protocol boundary.

For type-aware dead-code analysis, set `AnalysisOptions::semantic_refinement`
to `Some(fallow_type_aware::refine_programmatic_dead_code)` and select type-aware
analysis in the request. Use `fallow-type-aware` for the TypeScript client and
`fallow-similar` for the similar-code client. Enable the `release-signatures`
feature of `fallow-similar` to verify the provider that the npm launcher
specifies in `FALLOW_SIMILAR_CODE_PROVIDER`. This feature enables
`fallow-engine/release-signatures`. The client rejects that provider if
the engine has no signature verifier.

## Minimal example

```rust
use fallow_engine::programmatic::{AnalysisOptions, DeadCodeOptions, run_dead_code};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = DeadCodeOptions {
        analysis: AnalysisOptions {
            root: Some(std::env::current_dir()?),
            ..AnalysisOptions::default()
        },
        ..DeadCodeOptions::default()
    };

    let output = run_dead_code(&options)?;
    let total = output.output.summary.total_issues;
    println!("{total} issues");
    Ok(())
}
```

The JSON contract is documented in `docs/output-schema.json`. Consumers that
want CLI parity can call the matching `serialize_*_programmatic_json` function
on a typed programmatic output at their protocol boundary. Object-shaped JSON
roots always carry the top-level `kind` discriminator; consumers should branch
on `kind` rather than probing for unique field presence.

## Semantic differences vs. the typed Rust API

The programmatic API runs the full analysis pipeline (discovery, parsing,
plugins, scripts, module resolution, graph construction, all detectors) for
every call. If you previously invoked one detector in isolation, the new call
still runs the entire pipeline. There is no per-detector programmatic entry
point today; if you need to filter, use the typed `run_*` output's retained
result arrays. Consumers that intentionally need JSON can serialize the typed
output and select the relevant JSON array at their boundary.

The JSON compatibility envelope wraps each finding in the same `*Finding` shape
as the typed programmatic output. JSON field access patterns differ from the old
Rust structs; for example:

```jsonc
// old (Rust):     results.unused_exports[i].export.path
// new (JSON):     json["unused_exports"][i]["export"]["path"]
```

Introspect the shape against any real fixture with:

```bash
fallow dead-code --format json --root path/to/project | jq '.unused_exports[0]'
```

`ProgrammaticError` carries the same exit-code ladder as the CLI
(`exit_code: 0` ok, `2` generic, `7` network, etc.) so CI integrations that
branch on exit codes work identically through the programmatic surface.

## Removed compatibility debt

- The previous root-envelope compatibility options have been removed. Tagged
  root envelopes are the only supported object-shaped JSON protocol.
