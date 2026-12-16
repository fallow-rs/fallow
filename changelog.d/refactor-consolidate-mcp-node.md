### Breaking

- **Update MCP and Node calls.** MCP groups 45 tools into 15 tools. The default `analyze` call runs a combined check. Pass the approved preview as `plan` to `fix_apply`. Use the CLI to save a baseline or snapshot. Node accepts `onlyAnalyses` or `skipAnalyses` for analyses and `onlyRules` or `skipRules` for rules. See the [migration guide](docs/backwards-compatibility.md#v4-migration-for-mcp-and-node).

  | V3 tool | V4 call |
  | --- | --- |
  | `analyze` | `analyze` with `kind = dead-code` |
  | `audit` | `audit` with `view = report` |
  | `check_architecture` | `analyze` with `kind = architecture` |
  | `check_changed` | `analyze` with `kind = dead-code` and `changed_since` |
  | `check_health` | `analyze` with `kind = health` |
  | `check_runtime_coverage` | `coverage` with `view = summary` |
  | `code_execute` | `code_execute` with the v4 host names |
  | `decision_surface` | `audit` with `view = decision-surface` |
  | `fallow_explain` | `explain` with `rule` |
  | `feature_flags` | `analyze` with `kind = flags` |
  | `find_dupes` | `analyze` with `kind = duplication` |
  | `find_similar_code` | `similar_code` with `action = find` |
  | `fix_apply` | `fix_apply` with `plan` from `fix_preview` |
  | `fix_preview` | `fix_preview` |
  | `get_blast_radius` | `coverage` with `view = blast-radius` |
  | `get_cleanup_candidates` | `coverage` with `view = cleanup-candidates` |
  | `get_cloud_deployment_changes` | `coverage` with `view = cloud-deployment-changes` |
  | `get_cloud_review_packet` | `coverage` with `view = cloud-review-packet` |
  | `get_cloud_runtime_context` | `coverage` with `view = cloud-context` |
  | `get_hot_paths` | `coverage` with `view = hot-paths` |
  | `get_importance` | `coverage` with `view = importance` |
  | `get_token_blast_radius` | `analyze` with `kind = health` and `css = true` |
  | `guard` | `guard` |
  | `impact` | Run `fallow project impact` in the CLI. |
  | `impact_all` | Run `fallow project impact --all` in the CLI. |
  | `impact_closure` | `inspect` with `kind = impact-closure` |
  | `inspect_similar_code` | `similar_code` with `action = inspect` |
  | `inspect_target` | `inspect` with `kind = target` |
  | `list_boundaries` | `project` with `view = boundaries` |
  | `list_suppressions` | `project` with `view = suppressions` |
  | `mutation_inspect` | `mutation` with `action = inspect` |
  | `mutation_plan` | `mutation` with `action = plan` |
  | `mutation_tasks` | `mutation` with `action = tasks` |
  | `project_info` | `project` with `view = info` |
  | `recommend` | Run `fallow setup recommend` in the CLI. |
  | `security_candidates` | `security` with `candidates = true` |
  | `submit_feedback` | `feedback` |
  | `symbol_impact` | `trace` with `kind = symbol-impact` |
  | `trace_clone` | `trace` with `kind = clone` |
  | `trace_dependency` | `trace` with `kind = dependency` |
  | `trace_error` | `trace` with `kind = error` |
  | `trace_export` | `inspect` with `kind = export` |
  | `trace_file` | `inspect` with `kind = file` |
  | `trace_import_path` | `trace` with `kind = import-path` |
  | `trace_symbol` | `trace` with `kind = symbol` |

  | V3 function | V4 call |
  | --- | --- |
  | `computeComplexity` | `analyze({ kind: "health", complexity: true })` |
  | `computeHealth` | `analyze({ kind: "health" })` |
  | `detectArchitecture` | `analyze({ kind: "architecture" })` |
  | `detectBoundaryViolations` | `analyze({ kind: "architecture", onlyRules: ["boundaries"] })` |
  | `detectCircularDependencies` | `analyze({ kind: "architecture", onlyRules: ["cycles"] })` |
  | `detectDeadCode` | `analyze({ kind: "dead-code" })` |
  | `detectDuplication` | `analyze({ kind: "duplication" })` |
  | `detectFeatureFlags` | `analyze({ kind: "flags" })` |
  | `detectSimilarCode` | `similarCode(options)` |
