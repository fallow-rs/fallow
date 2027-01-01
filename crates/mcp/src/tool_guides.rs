//! Long-form per-tool detail, served as the `fallow://tools/{name}` resource
//! template.
//!
//! The `tools/list` wire description is a routing summary: what a tool
//! returns, when to reach for it, and how it differs from its siblings. Every
//! agent pays for it on every session, so per-flag payload shapes, unit
//! vocabularies, and suppression placements live here instead, where an agent
//! reads them once and only for the tool it actually called.
//!
//! This is NOT the `fallow://tools` manifest resource: that one is the terse
//! catalogue (one line per tool). Two drift tests in `server/tests` hold that
//! line: one keeps guide prose out of the catalogue, and
//! `tool_descriptions::catalogue_lines_stay_shorter_than_the_wire_description`
//! keeps every catalogue line shorter than the tool's own `tools/list` text.
//! Long prose belongs in this template only.

/// One topic of a tool's long-form guide, keyed by the parameter or output
/// section it explains.
#[derive(Clone, Copy)]
pub struct ToolGuideSection {
    /// Parameter or output key this section explains.
    pub topic: &'static str,
    /// One line naming what the detail below answers.
    pub summary: &'static str,
    /// The prose moved out of the wire description, verbatim.
    pub detail: &'static str,
}

/// The long-form guide for one tool.
pub struct ToolGuide {
    /// Wire tool name, matching a [`fallow_types::mcp_manifest::MCP_TOOLS`] entry.
    pub tool: &'static str,
    /// Ordered topics.
    pub sections: Vec<ToolGuideSection>,
}

/// Shared note explaining what a guide is and is not, so a cached copy is
/// self-describing.
pub const TOOL_GUIDE_NOTE: &str = "This guide explains parameters and output for one tool. Read only the guide for the tool you are about to call.";

/// The over-limit refusal is the same on every tool, so the guides of the
/// tools with the largest output share one section.
const OUTPUT_LIMIT_SECTION: ToolGuideSection = ToolGuideSection {
    topic: "narrow",
    summary: "What to do when a response is over the output cap.",
    detail: "The server refuses a response over its cap (1000000 bytes by default) with `isError: true`, `exit_code: 2` and `code: FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT`. The body has `result_bytes`, `limit_bytes` and a short `result_preview`, but no analysis. `narrow` lists the parameters of this tool that make the output smaller, the most effective first. Call again with one or more of them, for example a smaller `only_rules` set, a `files` list, a `workspace`, a `changed_since` ref or a `top` value. `max_output_bytes` only lowers the cap. The server operator sets the cap with `FALLOW_MCP_MAX_OUTPUT_BYTES`, up to 16 MiB.",
};

const CONFIG_BASELINES_SECTION: ToolGuideSection = ToolGuideSection {
    topic: "config_baselines",
    summary: "How the `baselines` config section hides findings by default.",
    detail: r"When the project config has a `baselines` section, a call loads the file that the section names for its analysis: `baselines.deadCode`, `baselines.health` or `baselines.duplication`. The response then hides the findings that the file accepts, and `baseline_staleness.source` is `config` (on `analyze`, the object is in `summary`). A baseline file parameter (`baseline`, or `dead_code_baseline`, `health_baseline` and `duplication_baseline` on `audit`) wins over the config key, with `source` set to `flag`. Use the CLI to save a baseline. Set `no_baseline: true` to ignore the config keys for one call and see every finding. A call that sets `no_baseline` together with a baseline file parameter fails with exit code 2.",
};

const CHECK_HEALTH_SECTIONS: &[ToolGuideSection] = &[
    ToolGuideSection {
        topic: "top",
        summary: "Which lists `top` cuts, and how large a bounded result is.",
        detail: r"`top` keeps the first N rows of `findings`, `file_scores`, `hotspots`, `large_functions` and `targets`, in the project report and in each group. With runtime coverage, it also cuts `runtime_coverage.findings`, `hot_paths`, `blast_radius` and `importance`. `large_functions_omitted` counts the large functions that the cut removed. The opt-in sections `coverage_gaps`, `prop_drilling_chains` and the CSS styling findings have no cut. Without `top`, the runtime-coverage tools return the full report, which is millions of characters on a mid-size project and over the server cap. Set `top: 20` on `coverage` with `kind = summary` to limit the response.",
    },
    ToolGuideSection {
        topic: "group_by",
        summary: "What each group recomputes.",
        detail: r#"Each group gets its own `vital_signs`, `health_score`, `findings`, `file_scores`, `hotspots`, `large_functions`, and `targets`, recomputed against the files of the group. The top-level metrics stay project-wide. Use it to answer per-team or per-package quality questions, such as "which workspace has the worst maintainability?", without one fallow run per package."#,
    },
    ToolGuideSection {
        topic: "css",
        summary: "What `css_analytics` contains and why it is opt-in.",
        detail: r"Set css=true to add a `css_analytics` section. It reports specificity hotspots, `!important` density, over-complex selectors, deep nesting, and design-token sprawl through distinct color, font-size, and z-index counts. It also reports unreferenced custom-property and `@keyframes` cleanup candidates.

This analysis is opt-in because it parses every project stylesheet. Standard CSS is parsed structurally. Sass/Less sources are scanned only where fallow can stay conservative without expanding preprocessor semantics.",
    },
    ToolGuideSection {
        topic: "shallow_directories",
        summary: "When a directory is shallow, and how to act on one.",
        detail: r"Set shallow_directories=true to add the `shallow_directories` section. Files outside a shallow directory use at least as many of its interface items as it keeps inside. The directory also shows at least `health.shallowDirectories.minInterface` items (default 8). An interface item is a module-scope function or an exported class with a method. Types, constants, enums and UI components do not count. Exports that a package entry re-exports do not count either. Catalogs (about one item per file), families of functions with one parameter list, and items with about one outside user are not reported.

Each entry lists the 7 items with the most outside users. To act on an entry, follow `narrow-interface`: move the logic behind fewer items, or merge the directory into its callers. When the width is on purpose, add the `value` of the `ignore-directory` action to the `config_key` list in the config file. The section is advisory: it has no score weight and never gates.",
    },
    ToolGuideSection {
        topic: "complexity_breakdown",
        summary: "What a `contributions[]` entry names, and how React context is carried.",
        detail: r"Set complexity_breakdown=true to add a `contributions[]` array to each complexity finding. The array breaks down cyclomatic and cognitive scores per decision point. Each entry names the construct (if, else-if, ternary, boolean operator, loop, case, or catch), its source line, and its weight. Use these entries to identify why a function scored high and which lines to refactor.

React hook count (`react_hook_count`), destructured prop count (`react_prop_count`), and JSX depth (`react_jsx_max_depth`) are descriptive context outside the contribution array.",
    },
    ToolGuideSection {
        topic: "react_hook_profile",
        summary: "When the React/Preact per-component hook breakdown is included.",
        detail: r"React/Preact complexity findings carry a `react_hook_profile` object only when component-scope hooks were attributed. It needs no extra flag and is omitted when no such hooks were attributed, including non-React findings. The breakdown counts `state` (`useState`, `useReducer`), `effect` (`useEffect`, `useLayoutEffect`, `useInsertionEffect`), `memo`, `callback`, optional `builtin` (other built-in React and Preact hooks such as `useRef`, `useContext`, and `useId`, omitted when zero), and `custom` hooks. It also reports `max_effect_dep_arity`, the largest dependency-array arity among effect hooks with a literal deps array.

The breakdown refines the `react_hook_count` headline. A high `effect` count identifies components with many effects; a high `max_effect_dep_arity` identifies large effect dependency arrays. The breakdown counts component-scope hooks only. Its total may be lower than `react_hook_count` when a `use*` call sits in a plain helper.",
    },
    ToolGuideSection {
        topic: "vital_signs.render_fan_in",
        summary: "Render-fan-in concentration on React/Preact projects.",
        detail: r"On React/Preact projects, `vital_signs` reports render-fan-in concentration through `p95_render_fan_in`, `render_fan_in_high_pct`, and `max_render_fan_in`. Module fan-in counts importing modules. Render fan-in counts distinct rendering parents, keyed by source file and parent component. A module-level render also counts, keyed to its source file with no parent component. A shared `<Button>` can have more rendering parents than importing modules. These metrics are descriptive context and create no gate or finding.

The headline `max_render_fan_in` is the highest distinct-parent count. Test, spec, story, and fixture files are excluded. `vital_signs.top_render_fan_in` lists the components with the highest fan-in, sorted by distinct parents. Each entry carries the `component` name, project-relative `path`, and `distinct_parents` as the headline. Its `render_sites` count includes repeated renders and provides secondary context.",
    },
    ToolGuideSection {
        topic: "churn_file",
        summary: "Importing VCS history for the churn-backed signals.",
        detail: r"Set churn_file to a `fallow-churn/v1` JSON path to power the churn-backed signals (hotspots, ownership, and refactoring targets) from imported VCS history instead of git, so they work on projects with no git repository (Yandex Arc, Mercurial, Perforce); a small wrapper translates the VCS log into the contract, and the `since` window then only labels output since the file is authoritative.",
    },
    ToolGuideSection {
        topic: "coverage_source",
        summary: "How a CRAP finding reports where its coverage came from.",
        detail: r"CRAP findings carry a `coverage_source` discriminator (`istanbul`, `estimated`, or `estimated_component_inherited`); `summary.coverage_source_consistency` and grouped `coverage_source_consistency` report whether emitted CRAP finding sources are uniform or mixed.",
    },
    ToolGuideSection {
        topic: "synthetic units",
        summary: "The `<template>`, `<snippet:NAME>` and `<module>` units scored alongside real functions.",
        detail: r#"Synthetic `<template>` findings apply to Angular `.html` and inline `@Component({ template: ... })` literals, Vue SFCs, Svelte components, and Astro components. Each is scored against its own control-flow vocabulary.

Svelte components also emit each top-level `{#snippet name(...)}` block as its own `<snippet:NAME>` unit. This is an exact-match key for `health.thresholdOverrides[].functions`. Snippet nesting is rebased to zero, so extracting an in-file snippet changes the score. Snippets nested inside logic blocks or other snippets stay folded into the parent template unit.

On `.svelte`, `.vue`, and `.astro` files, the `suppress-line` action uses `placement: "above-template-anchor-line"` with the markup comment `<!-- fallow-ignore-next-line complexity -->`. The comment must sit on the line immediately preceding the reported line. The template unit is anchored at its first contributing construct, rather than the top of the file.

Synthetic template-family units (`<template>` and `<snippet:NAME>`) are not scored on the CRAP dimension because a template carries no direct test coverage. Their findings never include `crap`, `coverage_pct`, `coverage_tier`, `coverage_source`, or `inherited_from`. They gate on cyclomatic and cognitive dimensions only. A `maxCrap` override scoped to a template unit reports a matched crap-dimension row explaining that the entry can be removed.

Branching outside every function is extracted as a synthetic `<module>` unit, one per file that branches at module scope. Examples include a top-level `if` ladder, a module-scope `??` or `||` default, and an `?.` access on a config object. This unit is aggregate-only. It feeds `vital_signs` (average, critical share, and p90 cyclomatic), per-file complexity totals and density, and the review brief's branching conservation. It never appears as a finding, in `large_functions`, on the CRAP dimension, or as a `health.thresholdOverrides[].functions` key. Read `<module>` in the aggregates; it has no entry in `findings`.

Svelte await-block entries use explicit `await`, `then`, and `catch` kinds."#,
    },
    ToolGuideSection {
        topic: "component_rollup",
        summary: "The Angular class-plus-template rollup finding.",
        detail: r#"Angular components whose class and template both contribute to complexity also emit a synthetic `<component>` rollup finding. It is anchored at the worst class method's `(line, col)`. The rollup's `cyclomatic` is `worst_class_method.cyclomatic + template.cyclomatic`. The same worst-by-cyclomatic method drives both metrics; cognitive is `worst.cognitive + template.cognitive`.

The `component_rollup` payload reports the breakdown before summation. It carries `class_worst_function` (method name), `class_cyclomatic` and `class_cognitive` (per-method numbers), and `template_path`, `template_cyclomatic`, and `template_cognitive`. Its `component` identifier comes from the .ts owner's file stem.

The rollup's `suppress-line` action uses `placement: "above-component-worst-method"`. A `// fallow-ignore-next-line complexity` placed above the worst class method hides both the per-function finding and the rollup. One suppression edit covers both findings. Per-function and per-`<template>` entries stay alongside the rollup. Ranking and `--targets` use the rollup so a template-heavy component appears as one unit instead of scattered medium findings."#,
    },
    ToolGuideSection {
        topic: "threshold_overrides",
        summary: "How to read one `threshold_overrides` state row.",
        detail: r"Each state row carries a `dimension` (`complexity` or `crap`). One configured override produces one row per dimension it participates in. Group on `override_index` to count configured overrides rather than rows.

A row's `outstanding[]` names every dimension on which the matched unit still produces a finding after the override applies. An override can read `active` alongside a surviving finding when it leaves that dimension's ceiling unconfigured. A row reads `insufficient` when the override raises the ceiling to a value the unit still exceeds.

A `// fallow-override-threshold-next-line maxCognitive=40 -- <reason>` comment sets the ceilings of the function on the next line. Its rows go to `inline_threshold_overrides[]`, keyed by `path` and `comment_line`, with the same `status` values. For each ceiling that it sets, the comment wins over a config entry. A finding that a comment ceiling applies to carries `override_comment_line`. An invalid comment has no effect. The `invalid-threshold-override` finding gives the cause in `details.problem`. Do not add such a comment only to make a gate pass: `fallow audit` reports a new one as `added-suppression`.",
    },
    ToolGuideSection {
        topic: "gate_outcomes",
        summary: "How a gated run reports its verdict when the exit code cannot.",
        detail: r"A CLI-backed result carries `gate_outcomes` at the envelope root, keyed by gate name. It includes the default exit rule, `health-findings`, even when no gate was armed, unless `min_severity` replaces that rule. Displayed sections (`--score`, `--hotspots`, and similar flags), `--top`, and `--format` never scope `health-findings` or `health-min-severity`: both judge every blocking finding left after the baseline. `min_score` adds a `health-min-score` entry alongside `health-findings` (or `health-min-severity`). `min_severity` produces a `health-min-severity` entry.

Each entry carries `status` (`pass`, `warn`, `fail`, or `skipped`) and `enforced` (whether a `fail` from it makes the CLI exit non-zero). It also carries `observed` and `threshold` where the gate compared a number. A gate failed the run only when `status` is `fail` and `enforced` is true. A passed gate can still be enforced. Read both `status` and `enforced`.

A baselined run also carries `baseline_staleness`. Read `gate_trips` for the `--fail-on-stale-baseline` rule. Check `change_scoped` before dividing `matched_entries` by `baseline_entries`. Read `scope_reasons` for the channels that stop the run from judging the file.

The MCP server converts the CLI's exit 1 into a successful result so the findings reach you. Read `gate_outcomes` and `baseline_staleness` for the verdict. Every entry that reported `fail` or `warn`, and a baseline that matched less than it was saved with, is also restated as a plain sentence in the result's root `warnings` array.",
    },
    CONFIG_BASELINES_SECTION,
    OUTPUT_LIMIT_SECTION,
];

const ANALYZE_SECTIONS: &[ToolGuideSection] = &[
    ToolGuideSection {
        topic: "absent_component_props",
        summary: "Optional props that inspected callers do not supply.",
        detail: r#"Set only_rules to ["absent-component-prop"] to enable this default-off rule. Each candidate carries the declaration, framework, default presence and inspected caller locations. Review defaults and API intent manually; static evidence does not prove runtime unreachability. Its actions are not auto-fixable. Configured warning or error severity still controls the normal finding gates."#,
    },
    ToolGuideSection {
        topic: "unused_return_keys",
        summary: "Keys that no caller reads on a returned object.",
        detail: r#"Set only_rules to ["unused-return-key"] to enable this rule. Fallow must see all callers and a read of another key. Check the value for side effects before you remove a key. No automatic fix is available."#,
    },
    ToolGuideSection {
        topic: "unused_frozen_object_members",
        summary: "Static keys of internal Object.freeze literal maps that no code reads.",
        detail: r#"Set only_rules to ["unused-frozen-object-member"] to enable this default-off rule. Fallow requires at least one known key read and skips maps on a public entry surface, typed or asserted maps, and maps that escape or are enumerated. Check the initializer for side effects before removing a key. No automatic fix is available."#,
    },
    ToolGuideSection {
        topic: "unused_argument_keys",
        summary: "Keys of object arguments that the called function never reads.",
        detail: r#"Set only_rules to ["unused-argument-key"] to enable this rule. Fallow must see all callers, a read of another key and a parameter type that no other code names. Each finding lists the calls that pass the key. Check each value for side effects before you remove a key. No automatic fix is available."#,
    },
    ToolGuideSection {
        topic: "absent_component_slots",
        summary: "Named Vue slots that inspected callers do not fill.",
        detail: r#"Set only_rules to ["absent-component-slot"] to enable this default-off rule. Each finding has every `<slot>` tag of the name in `outlets`, with `has_fallback`, and the inspected callers. When `has_fallback` is true, each caller renders that content: keep it when you remove the slot. Suppress with a markup comment, not a `//` comment. One Pug template or one parse error in reachable code stops the rule for all Vue components, so an empty result does not prove that each slot has a caller. No automatic fix is available."#,
    },
    ToolGuideSection {
        topic: "absent_component_listeners",
        summary: "Vue events that a component emits and no inspected caller listens to.",
        detail: r#"Set only_rules to ["absent-component-listener"] to enable this default-off rule. Each finding has the event in `emit_name`, the position of its declaration, and the inspected callers. First check whether a caller misses a handler: the finding can be a bug in the caller, not dead code. For an `update:` event, check for a missing `v-model`. An event that the component never emits is a finding of `unused-component-emit`. One Pug template, one parse error or one computed `$on` event name stops the rule for all Vue components, so an empty result does not prove that each event has a listener. No automatic fix is available."#,
    },
    ToolGuideSection {
        topic: "constant_parameters",
        summary: "Parameters that each visible call passes in one way.",
        detail: r#"Set only_rules to ["constant-parameter"] to enable this default-off rule. Each candidate carries the function, the parameter, the reason (identical-argument, never-passed, or unused-default), the value, the call count, the condition reads and up to 20 inspected calls. The rule abstains when any caller can be invisible. Review the calls and the intent manually; a test caller counts unless production mode is on. Its actions are not auto-fixable."#,
    },
    ToolGuideSection {
        topic: "namespace_escapes",
        summary: "Namespace imports that hide exports from the unused-export check.",
        detail: r#"Set only_rules to ["namespace-escape"] to enable this default-off rule. Each finding carries the binding, the target module, the count of hidden exports and the reason (whole-object-use, re-exported-binding or no-member-read). Fallow credits every export of the target module while the binding escapes, so it does not check those exports. Read the members by name or import them by name. When the whole object is the intent, add // fallow-ignore-next-line namespace-escape above the import. Its actions are not auto-fixable."#,
    },
    ToolGuideSection {
        topic: "test_only_exports",
        summary: "Exports that only test files use.",
        detail: r#"This rule is off by default. Set only_rules to ["test-only-export"] to enable it. Set testOnlyExports.includeTypes to true in the project config to include type-only exports. With production=true, check unused-export and unused-type instead. Each finding includes the export, test_importers (up to five files and the remaining count) and colocated_only. If is_type_only is true, derive the type from the public API or move it into test code. For a value, remove the export and its tests together, or test the public interface and make the value internal. An automatic fix cannot remove the export safely because the test files import it."#,
    },
    ToolGuideSection {
        topic: "test_only_files",
        summary: "Non-test source files reachable only from test files.",
        detail: r#"This rule is off by default. Set only_rules to ["test-only-file"] to enable it. With production=true, check unused-file instead. Each finding includes path, test_importers (up to five files and the remaining count), and colocated_only. Remove the file and its tests together, move it into a test directory, or add // fallow-ignore-file test-only-file at the top."#,
    },
    ToolGuideSection {
        topic: "unconsumed_workspace_exports",
        summary: "Private workspace package.json#exports subpaths not imported by any other workspace.",
        detail: r#"This rule is off by default. Set only_rules to ["unconsumed-workspace-export"] to enable it. Inspects concrete subpaths in package.json#exports of private workspaces (not matched by publicPackages). Remove unused subpaths or add the package to publicPackages."#,
    },
    ToolGuideSection {
        topic: "unused_package_imports",
        summary: "Unused #... keys in package.json#imports.",
        detail: r#"This rule is off by default. Set only_rules to ["unused-package-import"] to enable it. Reports #... keys in package.json#imports that no file in the owning package imports. Skipped in production mode. Remove the unused key from package.json#imports."#,
    },
    ToolGuideSection {
        topic: "missing_package_targets",
        summary: "Missing local target files referenced by package.json#imports or package.json#exports.",
        detail: r#"This rule is off by default. Set only_rules to ["missing-package-target"] to enable it. Reports concrete local target paths (./...) in package.json#imports or package.json#exports that do not exist on disk and map to no source file or gitignored build output. Update the path, create the file, or remove the stale entry."#,
    },
    ToolGuideSection {
        topic: "low_signal_tests",
        summary: "Tests that provide weak or noisy verification signal.",
        detail: r#"By default this rule reports only empty-test-body, discarded-test-result, and duplicate-table-case. Set only_rules to ["low-signal-test"], or set the rule in the config, to analyze test files for eight categories: empty-test-body, smoke, discarded-test-result, no-production-reach, mock-call-mirror, real-timer-wait, wall-clock-perf, and duplicate-table-case, plus opt-in unguarded-assertion-loop (enabled only when listed in lowSignalTests.categories). Production mode skips test files and reports no findings. Configure lowSignalTests.categories to narrow categories and lowSignalTests.keep to exempt test files reaching matching source globs."#,
    },
    ToolGuideSection {
        topic: "missing_unique_constraints",
        summary: "Creates that check for an existing row without a unique constraint.",
        detail: "Reports a Prisma or Drizzle create that runs only when a read of the same table finds no row, while no unique constraint covers the checked fields. Two parallel requests can both find no row and both create it. Each finding includes model, table, fields, null_fields (the fields that the read compares with null), check_line and the schema location. Remove duplicate rows, add the constraint to the schema, and handle the conflict in the code. For null_fields, use a partial unique index. Locks, serializable transactions, upserts, seed files and test files give no finding.",
    },
    ToolGuideSection {
        topic: "only_rules",
        summary: "How to select rules for architecture and duplication.",
        detail: r#"Set kind to "architecture" and only_rules to ["boundaries"] to check boundary rules. For kind "duplication", use ["code-duplication"] for clones or ["suppressions"] for both marker rules. To select one marker rule, use ["stale-suppression"] or ["invalid-suppression-marker"]. Use skip_rules to exclude rules instead. An empty only_rules list selects no findings. An empty skip_rules list excludes none. If the config sets a requested marker rule to "off", check workspace_diagnostics for "requested-rule-off"."#,
    },
    ToolGuideSection {
        topic: "group_by",
        summary: "What each grouping mode keys on.",
        detail: r#"Set group_by to "owner", "directory", "package", or "section" to group results. `owner` groups by the CODEOWNERS owner of each finding file, `directory` by its first directory, and `package` by its workspace package. The `section` mode reads GitLab CODEOWNERS `[Section]` headers and emits `owners` metadata per group. A cycle finding goes into one group: a circular dependency or re-export cycle by its first file, and a package cycle by the file of its first example import. Each finding keeps its `finding_id` inside its group, so an id compares the same way in a grouped and an ungrouped run."#,
    },
    ToolGuideSection {
        topic: "next_steps",
        summary: "How to dispatch the follow-up commands a response suggests.",
        detail: r"Each entry in `next_steps[]` has an `id`, a read-only `command` and a `reason`.
The `id` is stable. To select a tool or a `code_execute` host call, dispatch on `id`.
For `trace-unused-export`, call `inspect` with kind `export`.
For `trace-clone`, call `trace` with kind `clone`.
For `complexity-breakdown`, call `analyze` with kind `health` and `complexity_breakdown`.
Do not execute the CLI `command` directly.
When the answer has `reachability_caveats`, `is_used: false` cannot prove that the export has no use. Read or repair the files in `unread_sources` first.",
    },
    CONFIG_BASELINES_SECTION,
    OUTPUT_LIMIT_SECTION,
];

const GET_CLOUD_RUNTIME_CONTEXT_SECTIONS: &[ToolGuideSection] = &[
    ToolGuideSection {
        topic: "FALLOW_API_KEY",
        summary: "Where the key comes from and what an absent one returns.",
        detail: r#"The key never travels in a tool call. The CLI that the tool runs reads `FALLOW_API_KEY` in the MCP server process environment, else the key that `fallow cloud login` stored on the machine. A whitespace-only key counts as absent. Restart the server after exporting a new value. The server does not inherit later changes to its launch environment.

A call without a key stops before the analysis starts. It returns `isError` and a body carrying `error: true`, `exit_code: 2`, `code: "cloud_api_key_missing"`, and the same remediation sentence the CLI prints for `coverage analyze --cloud`. This refusal does not justify retrying with different parameters: the tool cannot answer without a key. For a local report, call `coverage` with `kind = summary` and a `coverage` path."#,
    },
    ToolGuideSection {
        topic: "root",
        summary: "Why the checkout matters as much as the repository name.",
        detail: r"The cloud returns functions by file path and name. Before reporting them, the tool joins them against static analysis of the project at `root`. A cloud function that no longer matches a definition in the checkout is dropped from the merge and counted in a `cloud_functions_unmatched` warning. When under 80% of the cloud functions match, `safe_to_delete` findings become `review_required` and a `cloud_local_join_incomplete` warning says so.

Pointing `root` at an unrelated project or a checkout many commits away from production can leave the findings empty without failing. Pin `commit_sha` to the deployed revision, or check out that revision, when the answer must align with a specific deployment.",
    },
    ToolGuideSection {
        topic: "period_days",
        summary: "What the observation window changes, and its bounds.",
        detail: r#"`period_days` selects how far back the cloud aggregates runtime observations, from 1 to 90, defaulting to 30. A value outside that range is refused locally with `code: "cloud_period_out_of_range"` before a network round trip.

A short window can make rarely exercised code appear never called. Do not treat a lack of observations as proof that code is unused. A long window blends several deployments together. `summary.deployments_seen` and `summary.last_received_at` report what the window contained."#,
    },
    ToolGuideSection {
        topic: "runtime_coverage.warnings",
        summary: "The codes that explain a thin or surprising answer.",
        detail: r"`no_runtime_data` means the cloud holds no observations for the selection at all, which is a configuration answer (wrong repository, wrong environment, no beacon reporting) and not evidence that the code is cold. `cloud_functions_unmatched` counts functions the cloud reported that the checkout no longer has, and is the signal that the two sides are on different revisions. Codes prefixed `cloud_warning_` are passed through from the cloud unchanged. Read these before acting on an empty or near-empty `findings` array.",
    },
    ToolGuideSection {
        topic: "cloud_context",
        summary: "The production signals that the cloud sends next to each row.",
        detail: r"Each finding and hot path carries `cloud_context`: the fields of its cloud row that the CLI does not read itself, as the cloud sent them. Examples are `errors`, `performance.cpu`, `performance.browser`, `branches`, `covered_by_test` and `test_hit_count`. A cloud blast-radius row carries `production_callers` and `caller_sites` the same way. When the cloud has no caller graph, the caller counts of the row come from the local AST. `runtime_coverage.cloud_context` holds the top-level fields, such as `capabilities` and `page`. A `null` count or an `untracked` state means not measured, never zero. These signals are context only: they never change a verdict, a confidence or an action. A called function below the hot-path threshold has no row, so its signals are not in the output. Set `min_invocations_hot` to 1 to get a hot path, with its signals, for each called function.",
    },
];

const GET_CLOUD_REVIEW_PACKET_SECTIONS: &[ToolGuideSection] = &[
    ToolGuideSection {
        topic: "scope",
        summary: "What the call sends, and the default when it sends nothing.",
        detail: r"`files` are repo-relative paths and `functions` are `{file, name, line?}` targets, at most 1000 of each. With neither, the tool sends the source files changed against `base` in the checkout at `root`. The base resolves like `audit`: `base`, then `FALLOW_AUDIT_BASE`, then the merge-base with the upstream or the remote default branch. A checkout with no changed source files is refused with `exit_code: 2` before any network call.",
    },
    ToolGuideSection {
        topic: "tracking states",
        summary: "How to read `tracking_state` against `period_tracking_state`.",
        detail: r"`tracking_state` covers only the current deployment. A service that deploys several times a day can hold only hours of evidence for it, which `evidence_window.observed_hours` states. `period_tracking_state` covers every deployment of the period: `called` when the function ran in any of them. Boot code that a new deployment has not run yet is `never_called` now and `called` over the period, so never treat it as dead. `repo_path` is `file_path` without the proven runtime prefix; it is null when the cloud proved no prefix.",
    },
];

/// The literal-search fields for the impact closure in `inspect`.
const SEARCH_VISIBILITY_DETAIL: &str = r"`search_visibility` says whether a whole-word text search for the export name (`grep -w`) finds the consumer. `found`: the consumer source contains the name and uses it under that name. `renamed`: the source contains the name, but the uses go by another local name. `missed`: the source does not contain the name. `reason` names the cause: `import-alias` (`import { foo as bar }`), `default-import` (a default import under another name), `re-export-alias` (a barrel renames the export), `namespace-use` (`import * as ns` with no `ns.foo`), or `dynamic-import`. A file that only forwards the export is `found` with `reason` `pass-through`: a barrel (`export * from`, `export { foo } from`) with no import of it, or a file that imports the export and only exports it again (`import { foo } from`, then `export { foo }`). It needs no edit when the export changes, and the files that import through it are checked on their own. A file that also uses the binding stays a consumer. A file that forwards with `export default foo` or `export = foo` stays a consumer, because its importers are not listed under the export. `import * as ns` with `ns.foo` is `found`. `search_as` is the name to search for in that consumer instead. The check reads the consumer source when the tool runs. A match in a comment or a string counts as found, because a text search finds it too. The fields are absent when no check applies, for example when the consumer source cannot be read. A class member trace (`FILE:MEMBER`) carries the same fields on `owner_direct_references[]`. There the check uses the owner export name, because a search for the class name finds the users of the class.";

const TRACE_EXPORT_SECTIONS: &[ToolGuideSection] = &[ToolGuideSection {
    topic: "direct_references.search_visibility",
    summary: "Which consumers a text search for the export name does not find.",
    detail: SEARCH_VISIBILITY_DETAIL,
}];

const IMPACT_CLOSURE_SECTIONS: &[ToolGuideSection] = &[ToolGuideSection {
    topic: "coordination_gap.search_visibility",
    summary: "Which gap consumers a text search for the symbol names does not find.",
    detail: r"Each coordination gap carries `search_visibility`, `reason`, and `search_as` for the consumed symbols. When a consumer uses more than one symbol, the worst level wins: `missed`, then `renamed`, then `found`. `search_symbol` names the entry of `consumed_symbols` that the three fields describe, `default` for a default export. The levels and reasons are the same as for `inspect`: read fallow://tools/inspect for their meaning.",
}];

const INSPECT_TARGET_SECTIONS: &[ToolGuideSection] = &[
    ToolGuideSection {
        topic: "cloud",
        summary: "What cloud=true adds, where the key comes from, and the section statuses.",
        detail: r"Set `cloud: true` on a file target to add `evidence.cloud`, the same section as `fallow inspect --file <path> --cloud`. The tool refuses `cloud: true` with a symbol target, and `repo` without `cloud: true`. The call sends the repository and the file path to Fallow Cloud. The key never travels in a tool call: the CLI that the tool runs reads `FALLOW_API_KEY` in the MCP server environment, else the key that `fallow cloud login` stored on the machine. `repo` (`owner/repo`) wins over `FALLOW_REPO` in the server environment, which wins over the `origin` git remote.

The section `status` is one of these values:

- `ok`: `functions[]` pairs each local function with its deployed function (`match` is `stable_id` or `name_ordinal`) and carries state, calls, error groups, CPU milliseconds per hour and never-run branch ranges. `unpaired_local[]` lists local functions without a pair in this read. Each entry has a `note`. A function without a pair can still have production data when the cloud withheld never_called rows or cut its answer to fit a size limit; `message` then says so.
- `no_key`: no key, or the cloud refused the key. Run `fallow cloud login`, or set `FALLOW_API_KEY` and restart the server.
- `plan_required`: the organization of the key has no plan that includes production data.
- `unavailable`: the cloud did not answer, or the repository is unknown or cannot be resolved. The read has one attempt and a 2 second limit.
- `untracked`: the cloud has no production data for this file.

A status other than `ok` does not fail the call: `isError` stays false, and the cloud status does not change the other evidence sections. Read the `status` of each section on its own. A `null` count means not measured, never zero.",
    },
    ToolGuideSection {
        topic: "format",
        summary: "When to ask for the compact text instead of the JSON bundle.",
        detail: r#"`format: "compact"` returns the plain text of `fallow inspect --format compact`: about 1 KB, one line per item, no JSON. The lines are a `fallow <path>` header, `finding <kind> <path:line> <text>`, `prod <name:line> <text>` for the functions with production data, `cloud <status>: <text>` for a status other than `ok`, and `truncated <n> more` when the byte cap cuts lines. The text leaves out the trace, the impact closure, scopes, warnings and identities. Use it to put a short summary into the context, and use the default `json` when the next step reads fields. When the run requires complete type-aware evidence and does not get it, the call fails with `code: "FALLOW_TYPE_AWARE_INCOMPLETE"` and the text in `output`."#,
    },
];

const AUDIT_SECTIONS: &[ToolGuideSection] = &[
    ToolGuideSection {
        topic: "diff_risk",
        summary: "The rules that report facts about the change itself.",
        detail: r"The top-level `diff_risk` object holds a `findings` array. The rules compare the base text and the head text of each changed file, so every finding is introduced by the change. The object is absent when the change has no diff-risk finding.

- `weakened-test`: the change weakens tests. `kind` tells how: `skip-only` (a new skip or focus marker such as `it.skip` or `it.only`), `removed-tests` (fewer test cases across the changed test files), `assertion-drop` (fewer assertions in a test file), `coverage-threshold` (a less strict coverage or quality threshold), `rule-severity` (a less strict rule severity in the Fallow config or a file that it extends), or `ignore-pattern` (a new or broader entry in a config key that removes files or findings from the analysis or makes code count as used, such as `ignorePatterns`, `ignoreFindings`, `entry` or `ignoreDependencies`, or a removed `!` exception; the evidence names the key).
- `added-suppression`: the change adds a lint, type-check, coverage, or Fallow suppression comment.
- `test-only-branch`: the change adds a test-environment branch, such as a `NODE_ENV` check, to non-test source code.
- `diverged-clone-sibling`: the change edits one copy of duplicated code, and its unchanged copies no longer match. `related` names the unchanged copies. This rule needs the base pass.
- `added-dependency`: the change adds a dependency to a `package.json`. This rule is off by default.
- `dropped-mapped-column`: a SQL migration that the change adds drops or renames a column or a table that the Prisma or Drizzle schema of the merge base still maps. `related` names the later statements of the same migration. Do not suppress it to make the audit pass: split the change into two releases, or ask whether the project accepts downtime.

Each finding carries `rule`, `path`, an optional `line`, `message`, `evidence`, `severity`, and `actions`. An `error` finding fails the verdict, and a `warn` finding turns `pass` into `warn`. `attribution.diff_risk_introduced` counts the findings. The `rules` config sets the severity of each rule, and the rule name is also the suppression token. The actions only suppress (`suppress-line`, `suppress-file`, or `suppress-in-config`); none is auto-fixable. Review the change before you suppress a finding.",
    },
    ToolGuideSection {
        topic: "cleared_complexity",
        summary: "Facts about each complexity finding that the change cleared.",
        detail: r"The top-level `cleared_complexity` object holds a `functions` array. Each entry names a function (`path`, `name`, `line`) that was over the cyclomatic or the cognitive threshold on the base, is under it on the head, and has a lower cognitive score on the head. A split into helpers always lowers the score of a function, so the entry gives two facts that stay comparable across a split.

- `expanded_cognitive`: the cognitive total with the single-use helpers and the inline callbacks of the function read inline, as `previous` and `current`. A helper is single-use when it is in the same file, the file calls its name one time and has no other reference to its name, its declaration has no `export` keyword, and it is not on a call cycle. Code in a helper gets the nesting depth of its call site. `inlined_helpers` counts the helpers in the head total. `cognitive` gives the score of the function alone.
- `new_helpers`: each new function that the function reaches on the head, with `name`, `line`, `call_sites`, `parameters`, `read_inline`, `writes_to_argument`, `writes_to_outer_binding` and `status_code_return`.

`flat_total` is true when the head total is `flat_total_percent` percent or more of the base total. `coupled_helper` is true when a new helper has `coupled_helper_parameters` or more parameters, or one of the three coupling facts.

These are facts and not findings. Both flags are also true for good refactors: a parser that becomes two passes keeps its total. The object does not change the verdict or the exit code, and it needs no action by itself. It is absent when the audit has no base, or when the change cleared no complexity finding. The comparison reads one file and matches names as text. A function that shares its name with another function of its file is not in `functions`; `not_compared` counts such functions.",
    },
    ToolGuideSection {
        topic: "selection",
        summary: "How to choose the analyses for an audit.",
        detail: "Set only_analyses to choose the checks for this run. Set skip_analyses to omit checks. The values are dead-code, architecture, duplication and health. Supply one list. A baseline for a check that does not run is an error.",
    },
    ToolGuideSection {
        topic: "styling",
        summary: "What the default styling pass adds, and how css_deep changes it.",
        detail: r"Styling analytics are on by default in audit. CSS and CSS-in-JS evidence can add `styling_findings`, `css_analytics`, and `styling_health` inside the nested `complexity` block. Set css_deep=false to skip project-wide styling reachability and keep the local styling checks. Set css_deep=true to turn it on again when the config turns it off. An unset css or css_deep uses `audit.css` or `audit.cssDeep` from the config. Set css=false to skip all styling analytics; css=true cannot turn them on when `audit.css` is false. Styling actions are report-only: verify each one before you edit.",
    },
    ToolGuideSection {
        topic: "coverage",
        summary: "How to feed Istanbul coverage into CRAP scoring.",
        detail: r"Set coverage to an Istanbul `coverage-final.json` path for accurate CRAP scoring in the health sub-analysis. Set coverage_root to an absolute coverage-data path prefix when the paths in the file need rebasing. CRAP findings in the `complexity` block carry `coverage_source`, and `summary.coverage_source_consistency` says whether the emitted sources are uniform or mixed.",
    },
    ToolGuideSection {
        topic: "complexity",
        summary: "The synthetic units and overrides in the audit `complexity` block.",
        detail: r#"Complexity findings include Angular `<component>` rollups that fold the worst class method and the template into one ranked unit. Synthetic `<template>` findings cover Angular, Vue, Svelte, and Astro markup. Top-level Svelte `{#snippet}` blocks are scored as their own `<snippet:NAME>` units. Template-family units are not scored on the CRAP dimension. Module-scope branching goes into a synthetic `<module>` unit that feeds the aggregate metrics and the branching totals, but never becomes a finding. On `.svelte`, `.vue`, and `.astro` files, a template-family finding suppresses with `<!-- fallow-ignore-next-line complexity -->` at `placement: "above-template-anchor-line"`.

When the config sets `health.thresholdOverrides`, audit complexity findings use the resolved local thresholds, and the `complexity` block includes `threshold_overrides` state. Read the fallow://tools/analyze guide for the `component_rollup` payload and the `threshold_overrides` rows."#,
    },
    ToolGuideSection {
        topic: "group_by",
        summary: "How to partition the audit results.",
        detail: r#"Set group_by to "owner" (CODEOWNERS), "directory", "package" (workspace), or "section" to partition the results. The `section` mode reads GitLab CODEOWNERS `[Section]` headers and adds `owners` metadata to each group."#,
    },
    ToolGuideSection {
        topic: "baselines",
        summary: "How saved baselines keep old findings out of the verdict.",
        detail: r"Set dead_code_baseline, health_baseline, and duplication_baseline to the baseline files that `fallow dead-code|health|duplication --save-baseline` wrote. Pre-existing findings on touched files then do not decide the verdict: only findings that are not in the matching baseline count. When a parameter is unset, the `baselines.deadCode`, `baselines.health`, and `baselines.duplication` config keys apply. These paths can name one shared file. An explicit path overrides its config key. Set `no_baseline: true` to ignore every config key for one call.

Set include_entry_exports=true to also report unused exports in entry files. This finds typos in framework exports, such as `meatdata` for `metadata`. The flag ORs with the `includeEntryExports` config value. explain_skipped only changes the human-format note about skipped default ignores; MCP JSON responses do not change.",
    },
    ToolGuideSection {
        topic: "runtime_coverage",
        summary: "How to fold runtime coverage into the same audit call.",
        detail: r"Set runtime_coverage to a V8 coverage directory, a V8 JSON file, or an Istanbul `coverage-final.json` to add runtime-coverage findings to the audit. One call then gives the `hot-path-touched` verdict next to dead code and complexity. A single local capture is free; continuous or multi-capture monitoring needs an active license. The verdict is informational and does not change the exit code. Set min_invocations_hot=N to tune the hot-path threshold (default 100).

For PR review, `runtime_coverage.verdict` puts `hot-path-touched` before `cold-code-detected`. The full set of signals, with no priority, is in `runtime_coverage.signals[]`.",
    },
    ToolGuideSection {
        topic: "FALLOW_DIFF_FILE",
        summary: "How a diff file and the manifest scope narrow the findings.",
        detail: r"When `FALLOW_DIFF_FILE` (the path to a unified diff) is set in the environment of the agent process, every finding (dead code, complexity, duplication, boundary, and runtime-coverage hot paths) is narrowed to source lines inside an added hunk. Project-level findings in scope (unused dependencies, catalog entries, dependency overrides) skip the line filter, because they anchor at fixed `package.json` or `pnpm-workspace.yaml` lines that a PR rarely touches. When `FALLOW_DIFF_FILE` and `FALLOW_CHANGED_SINCE` are both set, the diff controls the line filter, and `--changed-since` still scopes file discovery.

Dependency-level findings (unused, misplaced, type-only, or test-only dependencies, overrides, and catalog entries) are in audit scope only when the changed set holds the package manifest that declares them, workspace manifests included. Unlisted dependencies follow imports. Use `analyze` to see every dependency finding.",
    },
    CONFIG_BASELINES_SECTION,
    OUTPUT_LIMIT_SECTION,
];

const MUTATION_TASKS_SECTIONS: &[ToolGuideSection] = &[ToolGuideSection {
    topic: "witness",
    summary: "How to read the witness of a task and turn it into a test.",
    detail: "After a `fallow mutation --record-args values` run, a task can have witness. Read witness.verdict first. Only verdict witness can have args, original and mutant: args is a recorded input, original the result of the current code, and mutant the result of the changed code. A test that calls the export with args and asserts original should kill the mutant; run it on the current code to confirm, because the replay ran each call in a new worker with a clock that starts at a fixed time and a fixed Math.random seed. When original.outcome is threw, assert that the call throws (value.name, value.message). Values use the replay encoding: JSON, and objects with a $replay tag for other values: {\"$replay\":\"undefined\"} is undefined, {\"$replay\":\"number\",\"value\":\"NaN\"} is NaN, {\"$replay\":\"bigint\",\"value\":\"12\"} is 12n, and date, regexp, map, set and bytes are a Date, a RegExp, a Map, a Set and a typed array. The text fields are for people, not test code. Other verdicts (no_witness_found, unstable, timeout, not_callable, not_replayable) give no input; none of them means that the mutant is equivalent. A stale task has no args. replay_command shows both sides again.",
}];

fn guide(tool: &'static str, detail: &'static str, sections: &[&[ToolGuideSection]]) -> ToolGuide {
    let usage = ToolGuideSection {
        topic: "usage",
        summary: "How to call this tool.",
        detail,
    };
    let migration = crate::nearest::RETAINED
        .iter()
        .find(|(name, _)| *name == tool)
        .map(|&(_, detail)| ToolGuideSection {
            topic: "migration",
            summary: "How to update a v3 call.",
            detail,
        });
    let sections = std::iter::once(usage)
        .chain(migration)
        .chain(sections.iter().flat_map(|group| group.iter().copied()))
        .collect();
    ToolGuide { tool, sections }
}

pub const TRACE_HINT: &str = r#"For callers and module imports, use {kind:"symbol-chain",file,export_name}. Set callers or callees to true to select one direction. Depth defaults to 2. Set limit to cap resolved callees (default 50, zero for all). Read callees_omitted for the omitted count. For syntactic consumer traces, call inspect with {kind:"export",file,export_name} or {kind:"file",file}. For a syntactic target report, set type_aware to false and omit type_aware_projects and type_aware_require. The trace kinds symbol and symbol-impact need the TypeScript companion. Other trace kinds are import-path, dependency, clone and error."#;

pub const MUTATION_HINT: &str = r#"Use kind "plan" with changed_since, paths or all to list mutants without running tests. The paths list accepts files and directories. Planning saves no report. Use "inspect" with mutant_id or "tasks" for open tasks after a completed run. Both read the last report by default. Use the same root and config as the run. Set report to a saved report path to select another run. Only "inspect" also accepts a saved plan JSON path in report."#;

const FIX_HINT: &str = "After approval, pass the entire fix_preview report object as plan to fix_apply. Include protocol_version, fixes and the nested plan. Use the same root and scope. The server sets no_cache to true for fix_apply.";

const ANALYZE_HINT: &str = r#"Select one kind. Set summary to true for counts without individual findings. Use only_analyses or skip_analyses for combined (default). Use only_rules or skip_rules for dead-code, architecture, duplication or health. For unused exports, pass {kind:"dead-code",only_rules:["unused-export"]}. For dead-code or architecture, files accepts a list of files only. Use top only for health, duplication or flags. The complexity and coverage-gaps groups select health findings. Each exceeded threshold has a separate row."#;

pub fn validation_hint(tool: &str) -> &'static str {
    match tool {
        "trace" => TRACE_HINT,
        "inspect" => {
            r#"Use {kind:"export",file,export_name}, {kind:"file",file}, or {kind:"query",queries:[...]} to trace consumers or run graph queries. Put type inside target for kind "target"."#
        }
        "mutation" => MUTATION_HINT,
        "fix_preview" | "fix_apply" => FIX_HINT,
        "analyze" => ANALYZE_HINT,
        _ => "",
    }
}

pub static TOOL_GUIDES: std::sync::LazyLock<Vec<ToolGuide>> = std::sync::LazyLock::new(|| {
    Vec::from([
        guide(
            "analyze",
            ANALYZE_HINT,
            &[ANALYZE_SECTIONS, CHECK_HEALTH_SECTIONS],
        ),
        guide(
            "audit",
            "Choose a full report, a brief or the decisions that need review. Use summary for counts without individual findings on a report or brief. Use only_analyses or skip_analyses to limit the checks of a report. Values for kind are report, brief, decision-surface.",
            &[AUDIT_SECTIONS],
        ),
        guide(
            "inspect",
            r#"Trace consumers with {kind:"export",file:"src/lib.ts",export_name:"parse"} or {kind:"file",file:"src/lib.ts"}. For a report use {kind:"target",target:{type:"file",file:"src/lib.ts"}}. Use {kind:"impact-closure",file:"src/lib.ts"} for transitive impact across the project. Use {kind:"query",queries:[{op:"graph.modules",params:{minFanIn:3}}]} to run up to 32 read-only graph and fact queries against one shared module graph. Only the target kind accepts workspace."#,
            &[
                INSPECT_TARGET_SECTIONS,
                TRACE_EXPORT_SECTIONS,
                IMPACT_CLOSURE_SECTIONS,
                &[
                    ToolGuideSection {
                        topic: "query",
                        summary: "Supported read-only graph and fact query operations for kind = query.",
                        detail: "Pass 1 to 32 `{ op, params }` entries in `queries`. All entries share one module graph build and the warm parse store. Supported ops and params: `graph.modules` (`files`, `exclude`, `workspace`, `reachable`, `entry`, `minFanIn`, `minFanOut`), `graph.importers` (`path`, `files`, `exclude`), `graph.imports` (`path`, `files`, `exclude`), `graph.cycles` (`files`), `graph.shortestPath` (`from`, `to`, `eagerOnly`), `graph.impactClosure` (`files`), `graph.affectedWorkspaces` (`files`), `facts.imports` (`files`, `exclude`, `source`, `kind`: `static`, `re-export`, `require`, `dynamic`), `facts.exports` (`files`, `exclude`, `name`, `isTypeOnly`, `includeReExports`), `facts.callees` (`files`, `exclude`, `name`, `includeNew`), `facts.dependencies` (`files`, `exclude`, `package`), and `facts.complexity` (`files`, `exclude`, `minCyclomatic`, `minCognitive`, `minLines`). Semantics: `files` (and `exclude` where supported) on `graph.modules`, `graph.importers`, `graph.imports`, `graph.cycles` (`files` only), and `facts.*` are glob filters, not literal paths; escape literal brackets such as `src/[id]/index.ts` as `src/[[]id]/index.ts`; `path` on `graph.importers`/`graph.imports`, `from`/`to` on `graph.shortestPath`, and `files` on `graph.impactClosure`/`graph.affectedWorkspaces` are literal seed paths; `workspace` globs match package names from `package.json`, not directory paths; `graph.cycles` `files` returns only cycles where every member matches; `graph.importers` and `graph.imports` return `FALLOW_INVALID_QUERY` for unknown paths; `graph.shortestPath`, `graph.impactClosure`, and `graph.affectedWorkspaces` report unknown seeds in `unresolved`; `facts.imports` emits one row per import or re-export statement with imported names in `names`; `facts.exports` with `includeReExports: true` reports `export *` with `name: \"*\"`.",
                    },
                    ToolGuideSection {
                        topic: "query-shapes",
                        summary: "Return shapes for each kind = query operation.",
                        detail: "Each result in `results[]` has `{ op, data }`. `graph.modules`: `[{ path, workspace, isEntry, isReachable, isTestReachable, isRuntimeReachable, fanIn, fanOut, importCount, exportCount }]`. `graph.importers` and `graph.imports`: `[path]`. `graph.cycles`: `[[path, ...]]`. `graph.shortestPath`: `{ reachable, hops, path, edges: [{ from, to, isTypeOnly, isDynamic }], unresolved }`. `graph.impactClosure`: `{ inDiff, affected, affectedWorkspaces, coordinationGaps, unresolved }`. `graph.affectedWorkspaces`: `{ workspaces, unresolved }`. `facts.imports`: `[{ path, line, col, source, packageName, resolvedPath, kind, names, isTypeOnly }]`. `facts.exports`: `[{ path, line, col, name, isTypeOnly, isDefault, isReExport, reExportSource }]`. `facts.callees`: `[{ path, line, col, name, isNew, rootLocal }]`. `facts.dependencies`: `[{ packageName, workspace, files, importCount, isTypeOnly }]`. `facts.complexity`: `[{ path, name, line, col, cyclomatic, cognitive, lineCount, paramCount }]`.",
                    },
                ],
            ],
        ),
        guide("trace", TRACE_HINT, &[]),
        guide("guard", "Pass the proposed project paths in files.", &[]),
        guide(
            "fix_preview",
            "Check the edits and skipped files before you ask for approval.",
            &[&[ToolGuideSection {
                topic: "plan",
                summary: "Apply an approved preview.",
                detail: FIX_HINT,
            }]],
        ),
        guide("fix_apply", FIX_HINT, &[]),
        guide(
            "explain",
            "Set rule to a rule ID or tool to a tool name. Use exactly one.",
            &[],
        ),
        guide(
            "security",
            "Use files to list individual files. Directories do not match. Set summary to true for counts without individual findings. Use only_rules or skip_rules with codes or groups such as security-sinks and server-leaks. Read matches_without_source_evidence for the number of matches that the evidence filter omitted. Set candidates to true to include those matches for enabled rules. Enable hardcoded-secret and secret-to-network individually in rules. Check the evidence before you report a vulnerability.",
            &[],
        ),
        guide("mutation", MUTATION_HINT, &[MUTATION_TASKS_SECTIONS]),
        guide(
            "similar_code",
            "Use files to list individual files. Directories do not match. The local model must be ready. Verify each candidate before you edit code. Values for kind are find, inspect.",
            &[],
        ),
        guide(
            "coverage",
            "Local views use a coverage capture. Cloud views require a key. Values for kind are summary, hot-paths, blast-radius, importance, cleanup-candidates, cloud-context, cloud-review-packet, cloud-deployment-changes.",
            &[
                GET_CLOUD_RUNTIME_CONTEXT_SECTIONS,
                GET_CLOUD_REVIEW_PACKET_SECTIONS,
            ],
        ),
        guide(
            "project",
            "For info (default), use the sections list to select entry_points, files, plugins or boundaries. Use files to filter suppressions by individual file. For info, boundaries and suppressions, production=true excludes tests and dev files. Pass false to include them even when the server enables production mode.",
            &[],
        ),
        guide(
            "code_execute",
            r#"Set code to a synchronous JavaScript function. For example, `({ fallow }) => fallow.analyze({kind:"dead-code",only_rules:["unused-export"]}).findings.map(f => f.details.export_name)` returns only the names. The v4 dead-code report has `findings: [{ rule, details }]`. Filter by rule and read the fields for that rule from details. Use fallow.inspect({kind:"query",queries:[...]}) to batch up to 32 read-only graph and fact queries into one host call and join them with analyze, audit, security or coverage. Use fallow.run(name, params) or fallow.all(requests) for read-only calls. Defaults: timeout_ms is 5000 (max 30000); max_output_bytes is 1000000 (or FALLOW_MCP_MAX_OUTPUT_BYTES when set, clamped to 1024..4000000, which also caps per-call values). Pass max_output_bytes up to that cap when a compound run joins large reports. Fixed limits: 20000 code bytes, 8 host calls and 32 MiB of memory."#,
            &[],
        ),
        guide(
            "feedback",
            "Review the preview first. Submission asks the user through form confirmation before creating a public issue. Clients without form confirmation receive new_issue_url and start no gh process.",
            &[],
        ),
    ])
});

pub fn tool_guide(name: &str) -> Option<&'static ToolGuide> {
    TOOL_GUIDES.iter().find(|guide| guide.tool == name)
}
