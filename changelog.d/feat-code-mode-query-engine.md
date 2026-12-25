### Added

- Expand code-config custom-rule queries and add `fallow_engine::programmatic::run_graph_query` with `graph.shortestPath`, `graph.impactClosure`, `graph.affectedWorkspaces`, statement-grouped `facts.imports`, `facts.callees`, `facts.dependencies`, `facts.complexity`, pre-build filter validation, module fan-in/fan-out and reachability fields, and optional re-export inclusion in `facts.exports`.

### Fixed

- Invalidate the in-process code-config evaluation cache when a tracked `ctx.env.get()` variable changes.
- Skip executing code-config custom rules during non-policy commands (`security`, `health`, `fix`, `trace`, `flags`) and propagate cancellation tokens to running custom-rule workers.
