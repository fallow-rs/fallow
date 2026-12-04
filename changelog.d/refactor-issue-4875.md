### Removed

- **Rust crates: a config load without a resolved run is for tests only.**
  These items exist only with the `testing` feature of `fallow-engine`: `fallow_engine::session::AnalysisSession::from_resolved_config`, `fallow_engine::project_config::ProductionFlags` and `fallow_engine::project_config::ConfigFile::{for_analysis, validate, resolve}`.
  `ProductionFlags::single_analysis_override` is removed: it had no caller.
  Each CLI command option struct now takes a resolved run, and the benchmark hooks resolve one.
  Open a session from a resolved run: `fallow_api::run::resolve_run`, then `Runnable::open_session`.
  (Closes [#4875](https://github.com/fallow-rs/fallow/issues/4875))
