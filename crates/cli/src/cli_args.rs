//! Clap definition of the `fallow` command line.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::cli_agent::AgentCli;
use crate::cli_format::Format;
use crate::cli_hooks::HooksCli;
use crate::cli_impact::{ImpactCli, ImpactSortCli};
use crate::dispatch::resolve_negatable_flag;
use crate::dupes::{DupesMode, DupesOverrides};
use crate::health::SortBy;
use crate::runtime_support::{AnalysisKind, GroupBy};
#[path = "cli_args_min_occurrences.rs"]
mod min_occurrences;
use crate::{
    audit_decision_surface, doctor, flags, mutation_cli, security, setup_hooks, similar_code_cli,
    viz,
};
use min_occurrences::parse_min_occurrences;

#[path = "cli_args_root.rs"]
mod root_args;
pub use root_args::{Cli, TOP_LEVEL_AFTER_LONG_HELP};

#[path = "cli_args_overrides.rs"]
mod overrides;

#[derive(Subcommand)]
pub enum Command {
    /// Analyze a project for unused code and dependency hygiene.
    #[command(name = "dead-code", alias = "check")]
    Check {
        #[command(flatten)]
        rules: DeadCodeRules,
        /// Only report unused files.
        #[arg(long, help_heading = "Issue types")]
        unused_files: bool,

        /// Only report unused exports.
        #[arg(long, help_heading = "Issue types")]
        unused_exports: bool,

        /// Only report dependency findings: unused, dev, optional, type-only, test-only, and dev-in-production dependencies.
        #[arg(long, help_heading = "Issue types")]
        unused_deps: bool,

        /// Only report unused type exports.
        #[arg(long, help_heading = "Issue types")]
        unused_types: bool,

        /// Only report private type leak findings (enables this opt-in rule).
        #[arg(long, help_heading = "Issue types")]
        private_type_leaks: bool,

        /// Only report `@deprecated` exports that are still in use (enables this opt-in rule).
        #[arg(long, help_heading = "Issue types")]
        deprecated_exports_in_use: bool,

        /// Only report unused enum members.
        #[arg(long, help_heading = "Issue types")]
        unused_enum_members: bool,

        /// Only report unused class members.
        #[arg(long, help_heading = "Issue types")]
        unused_class_members: bool,

        /// Only report unused store members.
        #[arg(long, help_heading = "Issue types")]
        unused_store_members: bool,

        /// Only report unused namespace members.
        #[arg(long, help_heading = "Issue types")]
        unused_namespace_members: bool,

        /// Only report unused protected class members.
        #[arg(long, help_heading = "Issue types")]
        unused_protected_class_members: bool,

        /// Only report namespace imports used as a whole value (enables this opt-in rule).
        #[arg(long, help_heading = "Issue types")]
        namespace_escapes: bool,

        /// Only report exports used only by test files (enables this opt-in rule).
        #[arg(long, help_heading = "Issue types")]
        test_only_exports: bool,

        /// Only report low-signal tests (enables this opt-in rule).
        #[arg(long, help_heading = "Issue types")]
        low_signal_tests: bool,

        /// Only report unprovided injects.
        #[arg(long, help_heading = "Issue types")]
        unprovided_injects: bool,

        /// Only report unrendered components.
        #[arg(long, help_heading = "Issue types")]
        unrendered_components: bool,

        /// Only report unused component props.
        #[arg(long, help_heading = "Issue types")]
        unused_component_props: bool,

        /// Only report optional props omitted by all reachable callers (enables this opt-in rule).
        #[arg(long, help_heading = "Issue types")]
        absent_component_props: bool,

        /// Only report parameters that receive the same value at every visible call site (enables this opt-in rule).
        #[arg(long, help_heading = "Issue types")]
        constant_parameters: bool,

        /// Only report unused component emits.
        #[arg(long, help_heading = "Issue types")]
        unused_component_emits: bool,

        /// Only report unused component inputs.
        #[arg(long, help_heading = "Issue types")]
        unused_component_inputs: bool,

        /// Only report unused component outputs.
        #[arg(long, help_heading = "Issue types")]
        unused_component_outputs: bool,

        /// Only report unused Svelte dispatched events.
        #[arg(long, help_heading = "Issue types")]
        unused_svelte_events: bool,

        /// Only report Effect layers composed only into unused layers.
        #[arg(long, help_heading = "Issue types")]
        unused_effect_layers: bool,

        /// Only report Effect tagged errors that no code creates.
        #[arg(long, help_heading = "Issue types")]
        unused_tagged_errors: bool,

        /// Only report `catchTag` handlers for tags that no code creates.
        #[arg(long, help_heading = "Issue types")]
        unproduced_catch_tags: bool,

        /// Only report unused server actions.
        #[arg(long, help_heading = "Issue types")]
        unused_server_actions: bool,

        /// Only report unused route load and loader data keys.
        #[arg(long, help_heading = "Issue types")]
        unused_load_data_keys: bool,

        /// Only report unresolved imports.
        #[arg(long, help_heading = "Issue types")]
        unresolved_imports: bool,

        /// Only report unlisted dependencies.
        #[arg(long, help_heading = "Issue types")]
        unlisted_deps: bool,

        /// Only report binaries not provided by any installed package.
        #[arg(long, help_heading = "Issue types")]
        unlisted_binaries: bool,

        /// Only report duplicate exports.
        #[arg(long, help_heading = "Issue types")]
        duplicate_exports: bool,

        /// Only report bindings exported under two or more names from the same file.
        #[arg(long, help_heading = "Issue types")]
        duplicate_export_aliases: bool,

        /// Only report circular dependencies.
        /// Deprecated alias: use `fallow architecture --cycles`.
        #[arg(long, help_heading = "Issue types")]
        circular_deps: bool,

        /// Only report re-export cycles.
        /// Deprecated alias: use `fallow architecture --cycles`.
        #[arg(long, help_heading = "Issue types")]
        re_export_cycles: bool,

        /// Only report dependency cycles between workspaces.
        /// Deprecated alias: use `fallow architecture --cycles`.
        #[arg(long, help_heading = "Issue types")]
        package_cycles: bool,

        /// Only report boundary violations.
        /// Deprecated alias: use `fallow architecture --boundaries`.
        #[arg(long, help_heading = "Issue types")]
        boundary_violations: bool,

        /// Only report rule-pack policy violations.
        /// Deprecated alias: use `fallow architecture --policy`.
        #[arg(long, help_heading = "Issue types")]
        policy_violations: bool,

        /// Only report stale suppression comments.
        #[arg(long, help_heading = "Issue types")]
        stale_suppressions: bool,

        /// Only report unused pnpm or Bun catalog entries.
        #[arg(long, help_heading = "Issue types")]
        unused_catalog_entries: bool,

        /// Only report empty pnpm or Bun catalog groups.
        #[arg(long, help_heading = "Issue types")]
        empty_catalog_groups: bool,

        /// Only report unresolved pnpm or Bun catalog references.
        #[arg(long, help_heading = "Issue types")]
        unresolved_catalog_references: bool,

        /// Only report unused package-manager dependency overrides.
        #[arg(long, help_heading = "Issue types")]
        unused_dependency_overrides: bool,

        /// Only report misconfigured package-manager dependency overrides.
        #[arg(long, help_heading = "Issue types")]
        misconfigured_dependency_overrides: bool,

        /// Also run duplication analysis and cross-reference clone groups with dead code.
        #[arg(long, help_heading = "Issue types")]
        include_dupes: bool,

        /// Trace why an export is used or unused (format: `FILE:EXPORT_NAME`).
        #[arg(long, value_name = "FILE:EXPORT", help_heading = "Tracing")]
        trace: Option<String>,

        /// Trace all imports, exports, and importers for a file.
        #[arg(long, value_name = "PATH", help_heading = "Tracing")]
        trace_file: Option<String>,

        /// Trace where a package dependency is used.
        #[arg(long, value_name = "PACKAGE", help_heading = "Tracing")]
        trace_dependency: Option<String>,

        /// Compute the impact closure for a file: transitive affected files and
        /// coordination gaps along reverse dependencies and re-export chains.
        /// `fallow inspect` reports the same closure.
        #[arg(long, value_name = "PATH", help_heading = "Tracing")]
        impact_closure: Option<String>,

        /// Compute callers, affected files, and targeted tests for an exported symbol.
        #[arg(long, value_name = "FILE:EXPORT", help_heading = "Tracing")]
        symbol_impact: Option<String>,

        /// Only report findings in the specified files (repeatable). Fallow
        /// still builds the full project graph and filters only the reported
        /// findings. Useful for lint-staged pre-commit hooks.
        #[arg(long, value_name = "PATH", help_heading = "Scope")]
        file: Vec<std::path::PathBuf>,

        /// Only report findings matching these `finding_id` values (repeatable
        /// or comma-separated). IDs remain stable across filters. JSON output
        /// adds `finding_id_query`, where a missing ID means resolved only if
        /// `conclusive` is true.
        #[arg(
            long = "finding-id",
            value_name = "ID",
            value_delimiter = ',',
            help_heading = "Scope"
        )]
        finding_id: Vec<String>,

        /// Show only the top N findings per category in human output. JSON,
        /// SARIF, and CodeClimate outputs always include every finding because
        /// they control exit codes and CI baselines.
        #[arg(long, help_heading = "Output")]
        top: Option<usize>,

        /// Limit reported findings to this file or directory (default: whole project).
        /// Fallow still builds the full project graph and narrows only the reported findings.
        #[arg(value_name = "PATH")]
        path: Option<std::path::PathBuf>,
    },

    /// Check import cycles, boundaries, and policy rules after editing.
    ///
    /// Run `fallow guard <files>` before editing to see which rules apply to
    /// those files.
    Architecture {
        /// List direct writes to imported bindings and custom global accesses.
        #[arg(long, help_heading = "Sections")]
        shared_state: bool,
        /// Only report import cycles: circular dependencies, re-export cycles,
        /// and package cycles.
        #[arg(long, help_heading = "Issue types")]
        cycles: bool,

        /// Only report boundary violations, boundary coverage, and forbidden calls.
        #[arg(long, help_heading = "Issue types")]
        boundaries: bool,

        /// Only report rule-pack policy violations.
        #[arg(long, help_heading = "Issue types")]
        policy: bool,

        #[command(flatten)]
        rules: ArchitectureRules,
        /// Only report findings in the specified files (repeatable). Fallow
        /// still builds the full project graph and filters only the reported
        /// findings.
        #[arg(long, value_name = "PATH", help_heading = "Scope")]
        file: Vec<std::path::PathBuf>,

        /// Only report findings matching these `finding_id` values (repeatable
        /// or comma-separated).
        #[arg(
            long = "finding-id",
            value_name = "ID",
            value_delimiter = ',',
            help_heading = "Scope"
        )]
        finding_id: Vec<String>,

        /// Limit reported findings to this file or directory (default: whole project).
        /// Fallow still builds the full project graph and narrows only the reported findings.
        #[arg(value_name = "PATH")]
        path: Option<std::path::PathBuf>,
    },

    /// Watch for file changes and re-run analysis.
    Watch {
        /// Do not clear the terminal between runs.
        #[arg(long)]
        no_clear: bool,
    },

    /// Manage optional TypeScript type-aware analysis.
    TypeAware {
        #[command(subcommand)]
        subcommand: TypeAwareCli,
    },

    /// Diagnose project setup without running analysis or modifying files.
    ///
    /// Checks the project root, config resolution, workspace discovery,
    /// external plugins, and optional type-aware analysis. Performs local reads
    /// only, with no cache writes, telemetry, network requests, or third-party
    /// execution. Supports human and JSON output.
    #[command(override_help = doctor::HELP)]
    Doctor,

    /// Find semantically similar functions using a pinned local model (opt-in).
    ///
    /// Results are unverified candidates: the similarity score is not a
    /// probability, gate, vulnerability verdict, or refactor approval. Model
    /// setup is explicit, and project source stays local and offline during
    /// analysis.
    SimilarCode {
        #[command(subcommand)]
        subcommand: Option<similar_code_cli::SimilarCodeSubcommand>,
        /// Minimum cosine similarity score for a candidate pair.
        #[arg(long, value_name = "0..1")]
        threshold: Option<f64>,
        /// Minimum source lines per extracted function.
        #[arg(long, value_name = "N")]
        min_lines: Option<usize>,
        /// Maximum number of candidate pairs to display.
        #[arg(long, value_name = "N")]
        top: Option<usize>,
        /// Only report pairs involving these project-relative files (repeatable).
        #[arg(long, value_name = "PATH")]
        file: Vec<PathBuf>,

        /// Limit reported findings to this file or directory (default: whole project).
        /// Fallow still builds the full project graph and narrows only the reported findings.
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
    },

    /// Measure how well tests detect changes in your code (opt-in).
    ///
    /// Introduces small code changes (mutants) and runs your test suite against
    /// each one; a mutant that passes all tests survives. By default, scopes to
    /// changed code against the base ref like `fallow audit`. `--plan` and
    /// `inspect` run no tests. Fallow does not modify project files, and
    /// reports any paths that your tests modify.
    #[command(disable_help_subcommand = true)]
    Mutation {
        #[command(subcommand)]
        subcommand: Option<mutation_cli::MutationSubcommand>,
        #[command(flatten)]
        args: mutation_cli::MutationArgs,
    },

    /// Inspect a file or exported symbol with bundled evidence.
    Inspect {
        /// File path to inspect.
        #[arg(
            long,
            value_name = "PATH",
            conflicts_with = "symbol",
            required_unless_present = "symbol"
        )]
        file: Option<String>,

        /// Exported symbol to inspect, formatted as `FILE:EXPORT`.
        #[arg(long, value_name = "FILE:EXPORT", conflicts_with = "file")]
        symbol: Option<String>,

        /// Include a best-effort syntactic call chain (`fallow trace`) in the
        /// `symbol_chain` section. Applies only to `--symbol` targets. Off by
        /// default.
        #[arg(long)]
        symbol_chain: bool,

        /// Include git churn metrics for the target file. Off by default to
        /// avoid git-history latency.
        #[arg(long)]
        churn: bool,

        /// Include Fallow Cloud runtime coverage for a `--file` target (calls,
        /// errors, CPU, and unexecuted branches per function). Uses
        /// `$FALLOW_API_KEY` or the key saved by `fallow cloud login`. A
        /// missing key, plan limit, or unreachable API is reported in the
        /// section status without failing the run.
        #[arg(long, conflicts_with = "symbol")]
        cloud: bool,

        /// Fallow Cloud repository for `--cloud`. Precedence: this flag, then
        /// `$FALLOW_REPO`, then the `origin` git remote.
        #[arg(long, value_name = "OWNER/REPO", requires = "cloud")]
        repo: Option<String>,
    },

    /// Connect this machine to Fallow Cloud.
    ///
    /// `login` runs the device flow, shows a code and URL, and saves a
    /// read-only API key in the OS keychain (`fallow-cloud`), or in
    /// `~/.config/fallow/credentials` (mode 0600) if no keychain is available.
    /// `--api-key` and `$FALLOW_API_KEY` override the stored key. `logout`
    /// removes the stored key.
    Cloud {
        #[command(subcommand)]
        subcommand: CloudCli,
    },

    /// Trace a symbol's call chain or the shortest import path between two
    /// modules (best-effort, syntactic).
    ///
    /// Walks callers (modules that import the symbol) and callees (imported
    /// symbols and local calls) through the module graph up to `--depth`.
    /// Because analysis is syntactic, both resolved and unresolved callees are
    /// reported. This command is separate from the ranked review brief and
    /// does not affect the focus map.
    ///
    /// `--path <FROM> <TO>` finds the shortest import chain from one module to
    /// another. Type-only hops are included, and an unreachable pair reports
    /// `reachable: false` instead of failing.
    Trace {
        /// Target symbol formatted as `FILE:SYMBOL` (for example
        /// `src/utils.ts:formatDate`). Omit if using `--path` or `--dependency`.
        #[arg(
            value_name = "FILE:SYMBOL",
            required_unless_present_any = ["path", "dependency"]
        )]
        symbol: Option<String>,

        /// Report how the codebase uses each imported name from a package: file
        /// and call counts, one hop through local wrappers, and unresolved uses.
        ///
        /// Use `--sites`, `--specifier`, `--limit`, and `--cursor` to page
        /// usage sites. Pass `--callers --depth N` to include files that import
        /// the callers.
        #[arg(
            long,
            value_name = "PACKAGE",
            conflicts_with_all = ["symbol", "path", "callees"],
            help_heading = "Tracing",
        )]
        dependency: Option<String>,

        /// With `--dependency`, filter to these imported names (repeatable or
        /// comma-separated). Enables paged usage sites.
        #[arg(
            long,
            value_name = "NAME",
            value_delimiter = ',',
            requires = "dependency",
            help_heading = "Scope"
        )]
        specifier: Vec<String>,

        /// With `--dependency`, list usage sites with file, line, and column.
        #[arg(long, requires = "dependency", help_heading = "Output")]
        sites: bool,

        /// With `--dependency`, maximum usage sites per page (1 to 500,
        /// default: 50). Enables paged usage sites.
        #[arg(
            long,
            value_name = "N",
            requires = "dependency",
            value_parser = clap::value_parser!(u16).range(1..=500),
            help_heading = "Output",
        )]
        limit: Option<u16>,

        /// With `--dependency`, pagination token from `next_cursor` of the
        /// previous page. Enables paged usage sites.
        #[arg(
            long,
            value_name = "TOKEN",
            requires = "dependency",
            help_heading = "Output"
        )]
        cursor: Option<String>,

        /// Find the shortest import path between two files (for example
        /// `--path src/app.ts src/db.ts`). Conflicts with the symbol target and
        /// call-chain flags.
        #[arg(
            long,
            num_args = 2,
            value_names = ["FROM", "TO"],
            conflicts_with_all = ["symbol", "callers", "callees", "depth"],
            help_heading = "Tracing",
        )]
        path: Vec<String>,

        /// With `--path`, follow only static value imports so the path shows
        /// why `TO` loads before `FROM` runs. Excludes `import()`, lazy globs,
        /// worker loads, and `import type`.
        #[arg(long, requires = "path", help_heading = "Tracing")]
        eager_only: bool,

        /// Walk callers (modules that import the symbol). If neither
        /// `--callers` nor `--callees` is set, walks both directions.
        #[arg(long, help_heading = "Tracing")]
        callers: bool,

        /// Walk callees (imported symbols and unresolved call sites). If
        /// neither `--callers` nor `--callees` is set, walks both directions.
        #[arg(long, help_heading = "Tracing")]
        callees: bool,

        /// Maximum traversal depth in either direction (default: 2).
        #[arg(long, value_name = "N", help_heading = "Tracing")]
        depth: Option<u32>,
    },

    /// Resolve runtime stack-trace frames to project definitions (best-effort,
    /// syntactic).
    ///
    /// Reads a V8, Node.js, SpiderMonkey, or JavaScriptCore stack trace from a
    /// file or stdin, classifies each frame as in-project, `node_modules`, or
    /// outside the project, and looks up definitions for in-project frames.
    ///
    /// Frames matching multiple definitions report `ambiguous` with every
    /// match. Frames with no match report `not_found`, and skipped frames
    /// report `not_attempted`. All frames stay in input order, and `counts`
    /// lists totals per outcome. Source maps are not read, so frames in
    /// generated build output are flagged as build output instead of mapped
    /// with a potentially stale source map.
    #[command(name = "trace-error")]
    TraceError {
        /// Stack trace file, or `-` to read from stdin (default: stdin).
        /// Relative paths resolve against the project root.
        #[arg(value_name = "FILE")]
        trace_file: Option<String>,
    },

    /// Auto-fix safe findings: remove unused exports, dependencies, and enum
    /// members, and add duplicate-export rules to the config file.
    ///
    /// Outside a monorepo workspace, if no config file exists, Fallow creates
    /// `.fallowrc.json` using the same defaults as `fallow init` and adds the
    /// duplicate-export rules. Inside a monorepo workspace, Fallow stops and
    /// points to the workspace root. Pass `--no-create-config` to skip config
    /// creation (recommended for pre-commit hooks, CI bots, and `fallow watch`).
    ///
    /// Pass `--dry-run` to preview source and config edits without writing.
    Fix {
        /// Preview planned edits without modifying files.
        ///
        /// For a fix that adds a config rule, the preview shows a unified diff
        /// of the config file. In JSON output, the fix entry holds this diff in
        /// `proposed_diff`.
        #[arg(long)]
        dry_run: bool,

        /// Skip the confirmation prompt (required in non-TTY environments such
        /// as CI or coding agents).
        #[arg(long, alias = "force")]
        yes: bool,

        /// Do not create a new config file if none exists. Recommended for
        /// pre-commit hooks, CI bots, and `fallow watch`. Source-file edits
        /// still apply.
        ///
        /// When no config file exists, fallow skips the duplicate-export config
        /// rules and gives a `skip_reason`. An existing config file still gets
        /// the rules.
        #[arg(long)]
        no_create_config: bool,

        /// Limit planned and applied fixes to this file or directory (default:
        /// whole project). Fallow still builds the full project graph and
        /// narrows only the reported findings and edits.
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
    },

    /// Create a fallow config file, `AGENTS.md` guide, or Git pre-commit hook.
    ///
    /// Writes `.fallowrc.json` (or `.fallowrc.jsonc` for editor JSONC support;
    /// both extensions are auto-discovered). `--hooks` creates a Git pre-commit
    /// hook in `.git/hooks/` that runs fallow on changed files, equivalent to
    /// `fallow hooks install --target git`.
    Init {
        /// Generate `fallow.toml` instead of JSONC.
        #[arg(long)]
        toml: bool,

        /// Create a starter `AGENTS.md` guide for coding agents.
        ///
        /// Fills in only the commands that fallow can read from the project,
        /// and leaves the other lines blank. Does not overwrite an existing
        /// `AGENTS.md`.
        #[arg(long, conflicts_with_all = ["toml", "hooks", "branch"])]
        agents: bool,

        /// Install a Git pre-commit hook in `.git/hooks/` that runs fallow on
        /// changed files. Alias for `fallow hooks install --target git`.
        #[arg(long)]
        hooks: bool,

        /// Deprecated no-op. The pre-commit hook always runs `fallow audit
        /// --staged` against `HEAD`.
        #[arg(long, requires = "hooks", hide = true)]
        branch: Option<String>,

        /// Record that this project intentionally stays without a config file,
        /// suppressing setup prompts. Writes no config file and is idempotent.
        #[arg(long, conflicts_with_all = ["toml", "agents", "hooks", "branch"])]
        decline: bool,
    },

    /// Install or remove fallow-managed Git and coding-agent hooks.
    ///
    /// Use `fallow hooks install --target git` for a Git pre-commit hook, or
    /// `fallow hooks install --target agent` for a commit gate that blocks
    /// coding-agent `git commit` and `git push` commands until `fallow audit`
    /// passes.
    Hooks {
        #[command(subcommand)]
        subcommand: HooksCli,
    },

    /// Set up fallow for coding agents used in this project (`AGENTS.md`,
    /// skill, MCP server, and commit gate), or inspect and remove what is
    /// installed. `fallow init --agents` and
    /// `fallow hooks install --target agent` install individual pieces.
    Agent {
        #[command(subcommand)]
        subcommand: AgentCli,
    },

    /// Post and reconcile PR or MR comments, reviews, and check runs.
    Ci {
        #[command(subcommand)]
        subcommand: CiCli,
    },

    /// Print the JSON Schema for fallow config files.
    ConfigSchema,

    /// Print the JSON Schema for external plugin files.
    PluginSchema,

    /// Dry-run external plugins and report what each activates and seeds.
    PluginCheck,

    /// Print the JSON Schema for rule pack files.
    RulePackSchema,

    /// Manage declarative rule packs (policy-as-code).
    RulePack {
        #[command(subcommand)]
        subcommand: RulePackCli,
    },

    /// Show which architecture rules apply to files before editing them.
    Guard {
        /// File paths to check (root-relative or absolute; files do not need to exist yet).
        #[arg(required = true, num_args = 1..)]
        files: Vec<String>,
    },

    /// Show the resolved config and which config file was loaded.
    ///
    /// Searches upward from the project root for `.fallowrc.json`,
    /// `.fallowrc.jsonc`, `fallow.toml`, or `.fallow.toml`, resolves `extends`,
    /// and prints the final config as JSON. Pass `--path` to print only the
    /// config file path (exits with code 3 if no config file exists). The
    /// default view always exits 0, printing effective defaults on zero-config
    /// projects.
    ///
    /// Within one directory, precedence is `.fallowrc.json`, then
    /// `.fallowrc.jsonc`, then `fallow.toml`, then `.fallow.toml`, walking up
    /// to the workspace root. Both `.fallowrc.json` and `.fallowrc.jsonc`
    /// accept comments and trailing commas. If two config files exist in the
    /// same directory, Fallow loads the higher-precedence file and warns on
    /// stderr about the ignored file.
    Config(ConfigArgs),

    /// Recommend a project-tailored config file (read-only).
    ///
    /// Inspects frameworks, workspace layout, and tooling, then outputs what
    /// Fallow detected, a proposed config file, and decisions grouped into
    /// `auto` (from detection), `default` (overridable defaults), and `taste`
    /// (choices left to the team). Supports `--root` and `--format`.
    Recommend,

    /// List discovered entry points, files, plugins, boundaries, workspaces,
    /// startup import weight, and the tests that a diff affects.
    List {
        /// Show discovered entry points.
        #[arg(long, help_heading = "Sections")]
        entry_points: bool,

        /// Show all discovered files.
        #[arg(long, help_heading = "Sections")]
        files: bool,

        /// Show active plugins.
        #[arg(long, help_heading = "Sections")]
        plugins: bool,

        /// Show architecture boundary zones, rules, and file counts per zone.
        #[arg(long, help_heading = "Sections")]
        boundaries: bool,

        /// Show monorepo workspaces and discovery diagnostics (malformed
        /// `package.json`, unmatched globs, or missing `tsconfig` references).
        #[arg(long, help_heading = "Sections")]
        workspaces: bool,

        /// Show the startup import weight of each runtime entry point in source
        /// bytes (not bundle size).
        ///
        /// Reports modules and source bytes loaded eagerly before the entry
        /// point runs, modules behind `import()` or workers, packages on the
        /// startup path, and single imports that keep the most bytes eager.
        /// Source bytes include types and comments; imports without the `type`
        /// keyword count as eager even if TypeScript erases them at build time.
        ///
        /// With `--base <REF>`, the listing also compares the eager closure of
        /// each runtime entry with the merge base of REF and HEAD, by module
        /// path. Fallow then also analyzes that commit in a temporary git
        /// worktree, which adds the time of a second analysis and of the
        /// checkout.
        #[arg(long, help_heading = "Sections")]
        entry_weight: bool,

        /// List the test files that reach a file changed since `--base <REF>`
        /// through imports.
        ///
        /// A fast advisory subset for a local run or a pre-push check, not a
        /// replacement for the full suite in CI. Stdout gets one test path per
        /// line, for `vitest run`, `node --test`, or `bun test`. When the diff
        /// touches a lockfile, a `package.json`, a runner config, a setup file
        /// or a module that one of them imports, a `.env` file, a deleted
        /// source file, or a source file with an unresolved or computed import,
        /// stdout gets every test file and stderr names the reason. End-to-end specs (Playwright, Cypress, WebdriverIO) are never
        /// listed. Requires `--base`; the other listing flags are refused.
        ///
        /// With `--workspace <NAME>`, stdout gets only the test files of that
        /// package, relative to the package root, for a runner that starts in
        /// the package directory.
        #[arg(long, help_heading = "Sections", conflicts_with_all = ["entry_points", "files", "plugins", "boundaries", "workspaces", "entry_weight"])]
        affected_tests: bool,

        /// With `--affected-tests`, read only the commits from the merge base
        /// of `--base` to `HEAD`.
        ///
        /// Changes in the working tree and untracked files do not count. Use
        /// this flag in a pre-push hook that pushes `HEAD`: an edit that the
        /// push does not carry then does not change the selection. Fallow
        /// still reads the imports from the files on disk.
        #[arg(long, help_heading = "Sections", requires = "affected_tests")]
        committed_only: bool,

        /// Limit listed files, entry points, and entry weights to this file or
        /// directory (default: whole project). Fallow still builds the full
        /// project graph.
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
    },

    /// Show monorepo workspaces and discovery diagnostics.
    ///
    /// Equivalent to `fallow list --workspaces`, showing only workspace
    /// topology without other `list` sections.
    Workspaces,

    /// Find code duplication and clone groups across the project.
    ///
    /// `fallow duplication` is the v4 name of this command.
    #[command(visible_alias = "duplication")]
    Dupes {
        /// Detection mode: `strict`, `mild`, `weak`, or `semantic`. Defaults to
        /// the config file value, or `mild` if unset.
        #[arg(long, help_heading = "Detection")]
        mode: Option<DupesMode>,

        /// Enable function-scoped near-miss clone detection.
        #[arg(long, help_heading = "Detection")]
        near: bool,

        /// Minimum token count for a clone group. Defaults to the config file
        /// value, or `50` if unset.
        #[arg(long, help_heading = "Detection")]
        min_tokens: Option<usize>,

        /// Minimum line count for a clone group. Defaults to the config file
        /// value, or `5` if unset.
        #[arg(long, help_heading = "Detection")]
        min_lines: Option<usize>,

        /// Minimum number of instances before reporting a clone group. Raise
        /// this to skip pair-only clones and focus on wider duplication.
        /// Defaults to the config file value, or `2` if unset.
        #[arg(long, help_heading = "Detection", value_parser = parse_min_occurrences)]
        min_occurrences: Option<usize>,

        /// Report only the clone groups with instances in two or more directories.
        #[arg(long, help_heading = "Detection")]
        skip_local: bool,

        /// Enable cross-language detection by stripping TypeScript type
        /// annotations to match TS and JS files.
        #[arg(long, help_heading = "Detection")]
        cross_language: bool,

        /// Exclude imports, re-exports, and top-level static `require` bindings
        /// from clone detection (default). Pass `--no-ignore-imports` to
        /// include them.
        #[arg(long, help_heading = "Detection")]
        ignore_imports: bool,

        /// Include imports, re-exports and top-level static `require` bindings
        /// in clone detection, overriding the default exclusion.
        #[arg(long, help_heading = "Detection", conflicts_with = "ignore_imports")]
        no_ignore_imports: bool,

        /// Exclude clone instances whose path is a symlink or inside a
        /// symlinked directory. Clone groups with fewer than two remaining
        /// instances are omitted; without this flag, JSON output marks them
        /// with `is_symlink: true`.
        #[arg(long, help_heading = "Detection")]
        ignore_symlinks: bool,

        /// Include symlinked clone instances, overriding
        /// `duplicates.ignoreSymlinks: true` in the config file.
        #[arg(long, help_heading = "Detection", conflicts_with = "ignore_symlinks")]
        no_ignore_symlinks: bool,

        /// Show only the N highest-ranked clone groups, ranked by size,
        /// instance count, and spread. `clone_families[]` narrows to the
        /// remaining groups while `stats` still covers the full project
        /// (`clone_groups_shown` and `clone_groups_omitted` report the split).
        /// Rejected with exit code 2 alongside `--group-by`, which computes
        /// per-bucket stats over all clone groups.
        #[arg(long, help_heading = "Output")]
        top: Option<usize>,

        /// Omit verbatim source code from clone instances in `--format json`
        /// output. File paths and line and column ranges remain included,
        /// cutting payload size on large reports.
        #[arg(long, help_heading = "Output")]
        no_fragments: bool,

        /// Trace clone groups at a file location (`FILE:LINE`, such as
        /// `src/utils.ts:42`) or by handle (`dup:<fingerprint>`, such as
        /// `dup:f42424e8`).
        ///
        /// The trace of each group adds an extract-function suggestion and the
        /// estimated savings. A proposed function name is added when fallow can
        /// derive one.
        #[arg(long, help_heading = "Output")]
        #[arg(value_name = "FILE:LINE|dup:<fingerprint>")]
        trace: Option<String>,

        /// Fail if duplication exceeds this percentage. `0` disables the gate
        /// (use `--fail-on-issues` to fail on any clone group). Defaults to the
        /// config file value, or `0` if unset.
        #[arg(long, help_heading = "Gates")]
        threshold: Option<f64>,

        /// Limit reported findings to this file or directory (default: whole project).
        /// Fallow still builds the full project graph and narrows only the reported findings.
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
    },

    /// Analyze cyclomatic and cognitive complexity, maintainability, hotspots,
    /// and coverage gaps.
    ///
    /// Shows all default sections (health score, complexity findings, file
    /// scores, hotspots, and refactoring targets) unless one or more section
    /// flags are passed.
    Health {
        /// Maximum cyclomatic complexity threshold (overrides the config file).
        #[arg(long, help_heading = "Detection")]
        max_cyclomatic: Option<u16>,

        /// Maximum cognitive complexity threshold (overrides the config file).
        #[arg(long, help_heading = "Detection")]
        max_cognitive: Option<u16>,

        /// Maximum CRAP score threshold (overrides the config file; default:
        /// 30.0). Functions at or above this score are reported with complexity
        /// findings; pair with `--coverage` for measured scores.
        ///
        /// Without coverage data, fallow estimates the coverage of each
        /// function from the test reachability in the module graph.
        #[arg(long, help_heading = "Detection")]
        max_crap: Option<f64>,

        /// Maximum physical lines per file (overrides `health.maxFileLines`;
        /// default: `0`, off). Longer files are reported as complexity findings
        /// with `exceeded: "file_lines"`.
        #[arg(long, value_name = "LINES", help_heading = "Detection")]
        max_file_lines: Option<u32>,

        /// Show only complexity findings for functions exceeding thresholds. By
        /// default all sections are shown.
        ///
        /// A section flag selects what the report lists. The exit code does
        /// not depend on it: the gates judge every finding of the run.
        #[arg(long, help_heading = "Sections")]
        complexity: bool,

        /// Include per-decision-point complexity weights (`contributions[]`) on
        /// each complexity finding in `--format json` output. Lists each
        /// construct (`if`, `else if`, loop, boolean operator) and its
        /// cyclomatic and cognitive weight. Used by the VS Code inline
        /// breakdown; off by default to keep output small.
        #[arg(long, help_heading = "Output")]
        complexity_breakdown: bool,

        /// Show only the N most complex functions. Also limits file scores,
        /// hotspots and refactoring targets to N entries.
        ///
        /// The limit applies to the listed rows in every output format. The
        /// summary counts and the exit gates cover every finding.
        #[arg(long, help_heading = "Output")]
        top: Option<usize>,

        /// Sort complexity findings by `cyclomatic` (default), `cognitive`,
        /// `lines`, or `severity`.
        #[arg(long, default_value = "cyclomatic", help_heading = "Output")]
        sort: SortBy,

        /// Show only per-file health scores (fan-in, fan-out, dead-code ratio,
        /// and maintainability index), sorted by lowest maintainability index
        /// and highest CRAP risk first. `--sort` and `--baseline` apply to
        /// complexity findings only, not file scores.
        #[arg(long, help_heading = "Sections")]
        file_scores: bool,

        /// Show only static test coverage gaps: runtime files and exports with
        /// no import path from any test entry point.
        #[arg(long, help_heading = "Sections")]
        coverage_gaps: bool,

        /// Show only shallow directories whose public interface is as large as
        /// their internals. Advisory only; does not affect the health score.
        #[arg(long, help_heading = "Sections")]
        shallow_directories: bool,

        /// Show only hotspots: files that are both complex and frequently
        /// changed in Git history. Requires a Git repository.
        #[arg(long, help_heading = "Sections")]
        hotspots: bool,

        /// Include ownership metrics on hotspot entries: bus factor,
        /// contributor count, CODEOWNERS owner, and ownership drift. Implies
        /// `--hotspots` and requires a Git repository.
        ///
        /// In JSON output, a hotspot can get the actions `low-bus-factor`,
        /// `unowned-hotspot` and `ownership-drift`.
        #[arg(long, help_heading = "Sections")]
        ownership: bool,

        /// Privacy mode for author emails with `--ownership` (default:
        /// `handle`, local part only). Use `raw` for full addresses or
        /// `anonymized` for non-reversible pseudonyms. Implies `--ownership`.
        ///
        /// `hash` is an older name for `anonymized` and still works. Set the
        /// default in `health.ownership.emailMode`.
        #[arg(long, value_name = "MODE", value_enum, help_heading = "Sections")]
        ownership_emails: Option<EmailModeArg>,

        /// Show only ranked refactoring targets based on complexity, coupling,
        /// churn, and dead-code signals.
        ///
        /// In JSON output, the `evidence` object of a target can hold
        /// `direct_callers[]` and `clone_siblings[]`. A clone sibling has a
        /// `dup:` fingerprint for `fallow dupes --trace`.
        #[arg(long, help_heading = "Sections")]
        targets: bool,

        /// Show advisory public-signature type coupling between local modules.
        /// Requires type-aware analysis and does not affect the health score.
        #[arg(long, help_heading = "Sections")]
        type_coupling: bool,

        /// Include structural CSS metrics: specificity hotspots, `!important`
        /// density, complex selectors, deep nesting, and cleanup candidates.
        /// Standard CSS is parsed structurally; Sass and Less files are scanned
        /// conservatively.
        ///
        /// The analysis also gives `styling_health`, an A to F grade of the
        /// CSS. This grade is separate from the health score and never changes
        /// the exit code.
        #[arg(long, help_heading = "Sections")]
        css: bool,

        /// Filter refactoring targets by effort level (`low`, `medium`, or
        /// `high`). Implies `--targets`.
        #[arg(long, value_enum, help_heading = "Sections")]
        effort: Option<EffortFilter>,

        /// Show only the project health score (0 to 100) and letter grade (A to
        /// F). Included by default when no section flags are set.
        ///
        /// Plain `--score` leaves out the hotspot penalty, so it does not read
        /// the Git history. Add `--hotspots` or `--targets` to include the
        /// penalty. `--save-snapshot` and `--trend` always include it.
        #[arg(long, help_heading = "Sections")]
        score: bool,

        /// Fail if the health score is below this threshold (0 to 100). Implies
        /// `--score` and makes complexity findings informational so the exit
        /// code depends only on the score (and `--min-severity` if also set).
        ///
        /// Plain `fallow health` exits with code 1 on any complexity finding;
        /// to gate only newly introduced complexity, use
        /// `fallow audit --gate new-only`.
        #[arg(long, value_name = "N", help_heading = "Gates")]
        min_score: Option<f64>,

        /// Fail only on findings at or above this severity (for example
        /// `--min-severity critical` to ignore moderate and high findings).
        /// Combines with `--min-score` (fails if either gate trips). Rules set
        /// to `warn` never fail the run regardless of severity.
        #[arg(long, value_name = "LEVEL", value_enum, help_heading = "Gates")]
        min_severity: Option<HealthSeverityCli>,

        /// Print the health score and findings without failing the run (always
        /// exits 0). Conflicts with `--min-score` and `--min-severity`.
        #[arg(long, help_heading = "Gates")]
        report_only: bool,

        /// Fail when a `health.thresholdOverrides` entry is out of date.
        ///
        /// `no-match` (the default value) fails on an entry that matches no
        /// analyzed file or function. `stale` also fails on an entry that
        /// changes no result for one of its threshold dimensions. Write the
        /// value with `=`, for example `--fail-on-stale-threshold-override=stale`.
        /// The `stale-threshold-override` entry of `gate_outcomes` reports the
        /// result. A run that analyzes part of the project (`--changed-since`,
        /// `--workspace`, a diff, or production mode) skips the gate. Also
        /// configurable via `health.failOnStaleThresholdOverride`.
        #[arg(
            long,
            value_enum,
            value_name = "LEVEL",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "no-match",
            help_heading = "Gates"
        )]
        fail_on_stale_threshold_override: Option<StaleThresholdOverrideLevelArg>,

        /// Turn the stale-threshold-override gate off for this run, also when
        /// the config sets `health.failOnStaleThresholdOverride`.
        #[arg(
            long,
            help_heading = "Gates",
            conflicts_with = "fail_on_stale_threshold_override"
        )]
        no_fail_on_stale_threshold_override: bool,

        /// Git history window for hotspot analysis (default: `6m`). Accepts
        /// durations (`6m`, `90d`, `1y`, `2w`) or ISO dates (`2025-06-01`).
        ///
        /// Has no effect with `--churn-file`.
        #[arg(long, value_name = "DURATION", help_heading = "Detection")]
        since: Option<String>,

        /// Minimum number of commits for a file to appear in hotspot rankings (default: 3).
        #[arg(long, value_name = "N", help_heading = "Detection")]
        min_commits: Option<u32>,

        /// Save a health snapshot for trend tracking. Defaults to
        /// `.fallow/snapshots/{timestamp}.json` (adding `-2`, `-3` on
        /// collisions), or writes to a given path inside the project root, its
        /// Git work tree, the CI workspace, or a temp directory. Forces
        /// file-score, hotspot, and health-score computation.
        #[expect(
            clippy::option_option,
            reason = "clap pattern: None=not passed, Some(None)=flag only, Some(Some(path))=with value"
        )]
        #[arg(long, value_name = "PATH", num_args = 0..=1, default_missing_value = "", help_heading = "Output")]
        save_snapshot: Option<Option<String>>,

        /// Compare current metrics against the most recent saved snapshot in
        /// `.fallow/snapshots/`. Implies `--score`.
        #[arg(long, help_heading = "Sections")]
        trend: bool,

        /// Compare current metrics against a specific snapshot file instead of
        /// the newest file in `.fallow/snapshots/`. Useful for restoring a
        /// baseline from external storage in CI. With `--group-by`, compares
        /// matching group keys if the snapshot uses the same grouping. Implies
        /// `--trend`.
        #[arg(long, value_name = "PATH", help_heading = "Sections")]
        trend_from: Option<PathBuf>,

        /// Path to Istanbul (`coverage-final.json` or its directory) or raw V8
        /// coverage (`NODE_V8_COVERAGE` directory or single JSON file) for
        /// measured per-function CRAP scores. Also configurable via
        /// `FALLOW_COVERAGE`.
        ///
        /// Transpiled V8 scripts map back to source files via embedded source
        /// maps; scripts that differ from disk without a source map keep
        /// estimated coverage. Use `--coverage-root` if coverage was generated
        /// in another checkout path (CI or Docker). Affects CRAP scores only,
        /// not `--coverage-gaps`. A relative path resolves against `--root`.
        /// Without this flag, fallow reads `FALLOW_COVERAGE`, then
        /// `health.coverage`, then looks for coverage files in the project.
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        coverage: Option<PathBuf>,

        /// Absolute path prefix to strip from coverage file paths before
        /// joining with the project root. Use this if coverage was generated in
        /// another environment (for example
        /// `--coverage-root /home/runner/work/myapp`).
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        coverage_root: Option<PathBuf>,

        /// Which coverage evidence can raise a CRAP finding when a coverage
        /// map is loaded (overrides `health.crapCoverage`; default:
        /// `estimate`). With `measured`, a function that the map does not
        /// match gets no CRAP finding, and the JSON report lists it in
        /// `crap_unmatched`. Without a coverage map, this flag has no effect.
        #[arg(long, value_name = "MODE", value_enum, help_heading = "Coverage")]
        crap_coverage: Option<CrapCoverageArg>,

        /// Fail when the coverage map does not match a function whose
        /// estimated CRAP score reaches `--max-crap`, or when no coverage map
        /// is loaded. Also configurable via `health.failOnUnmatchedCoverage`.
        #[arg(long, help_heading = "Gates")]
        fail_on_unmatched_coverage: bool,

        /// File or directory containing runtime coverage input (a V8 coverage
        /// directory, a single V8 JSON file, or an Istanbul
        /// `coverage-final.json`). A single local capture is free; continuous
        /// or multi-capture monitoring requires a license (see
        /// `fallow license`).
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        runtime_coverage: Option<PathBuf>,

        /// Path to a saved `fallow mutation --format json` report (such as
        /// `.fallow/mutation/last-report.json`). Displays each complexity
        /// finding's mutation score next to its CRAP score without changing
        /// CRAP or the health score. Skips files modified since the mutation
        /// run and runs no tests.
        #[arg(long, value_name = "FILE", help_heading = "Coverage")]
        mutation_report: Option<PathBuf>,

        /// Minimum invocation count to classify a function as a hot path.
        /// Applies only with `--runtime-coverage`.
        #[arg(long, default_value_t = 100, help_heading = "Coverage")]
        min_invocations_hot: u64,

        /// Minimum total trace volume required before runtime coverage reports
        /// high-confidence `safe_to_delete` or `review_required` verdicts
        /// (default 5000). Below this volume, confidence is capped at `medium`
        /// to avoid overconfident verdicts on low-traffic services.
        #[arg(long, value_name = "N", help_heading = "Coverage")]
        min_observation_volume: Option<u32>,

        /// Fraction of total traces below which an invoked function is
        /// classified as `low_traffic` instead of `active`, as a decimal
        /// (default 0.001, or 0.1%).
        #[arg(long, value_name = "RATIO", help_heading = "Coverage")]
        low_traffic_threshold: Option<f64>,

        /// Limit reported findings to this file or directory (default: whole project).
        /// Fallow still builds the full project graph and narrows only the reported findings.
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
    },

    /// Detect feature flag usage patterns in the codebase (opt-in).
    ///
    /// Identifies environment variable flags (`process.env.FEATURE_*`), common
    /// SDK calls, and config object patterns. Reports flag locations,
    /// confidence, and dead-code cross-references.
    Flags {
        /// Include a retirement report listing each flag and the reasons it can
        /// be retired. Advisory only; modifies nothing.
        #[arg(long, help_heading = "Sections")]
        retirement: bool,

        /// Keep only retirement rows matching this reason code (repeatable).
        #[arg(
            long = "reason",
            value_name = "CODE",
            requires = "retirement",
            help_heading = "Sections"
        )]
        reasons: Vec<flags::RetirementReasonArg>,

        /// Sort order for retirement rows.
        #[arg(
            long,
            value_name = "KEY",
            requires = "retirement",
            default_value = "age",
            help_heading = "Sections"
        )]
        sort: flags::RetirementSortArg,

        /// How to measure flag age: `blame` (fast lower bound), `pickaxe`
        /// (first commit adding the name, slower), or `off`.
        #[arg(
            long,
            value_name = "MODE",
            requires = "retirement",
            default_value = "blame",
            help_heading = "Detection"
        )]
        flag_age: flags::FlagAgeArg,

        /// Keep only retirement rows for flags at least this many days old.
        #[arg(
            long,
            value_name = "DAYS",
            requires = "retirement",
            help_heading = "Sections"
        )]
        min_age: Option<u64>,

        /// Path to an offline vendor flag export JSON file, enabling
        /// `fully-rolled-out`, `archived-in-vendor`, `missing-in-vendor`, and
        /// `vendor-only` reasons.
        #[arg(
            long,
            value_name = "FILE",
            requires = "retirement",
            help_heading = "Detection"
        )]
        flag_state: Option<std::path::PathBuf>,

        /// Show only the top N flags.
        #[arg(long, help_heading = "Output")]
        top: Option<usize>,

        /// Exit with code 1 if any flag in scope is older than this many days.
        /// Requires flag age to be enabled.
        #[arg(
            long,
            value_name = "DAYS",
            requires = "retirement",
            help_heading = "Gates"
        )]
        max_flag_age: Option<u64>,
    },

    /// List active `fallow-ignore` suppression markers (read-only).
    ///
    /// Lists every `fallow-ignore-next-line`, `fallow-ignore-file`, and
    /// `fallow-ignore-start`/`fallow-ignore-end` marker in analyzed files with
    /// line, kind, level, and reason, plus project totals and a stale
    /// cross-reference. `summary.stale` counts markers checked by the dead-code
    /// stale pass; marker kinds that pass skips (such as `code-duplication`,
    /// `complexity`, or dependency kinds, where `fallow dupes` checks
    /// `code-duplication`) and core kinds with unverified type-aware groups
    /// appear in `summary.stale_unchecked_kinds`. Exits 0 on normal inventory
    /// output; exits 2 on invalid input or when `--type-aware-require complete`
    /// fails. Supports `--root`, `--format` (`human` or `json`), `--workspace`,
    /// `--changed-workspaces`, `--changed-since`, `--type-aware`,
    /// `--no-type-aware`, `--type-aware-project`, `--type-aware-require`, and
    /// `--quiet`.
    Suppressions {
        /// Only list suppressions in the specified files (repeatable).
        #[arg(long, value_name = "PATH")]
        file: Vec<std::path::PathBuf>,
    },

    /// Explain an issue type without running analysis.
    ///
    /// Prints the rationale, an example, fix guidance, and the docs URL.
    /// Accepts names such as `unused-export`, `fallow/unused-export`,
    /// `unused exports`, or `code duplication`.
    Explain {
        /// Issue type, label, or rule ID to explain.
        #[arg(required = true, num_args = 1.., value_name = "ISSUE_TYPE")]
        issue_type: Vec<String>,
    },

    /// Audit changed files for dead code, complexity, duplication, and styling.
    ///
    /// Runs dead-code, complexity, duplication, and styling checks on changed
    /// files and returns a verdict (`pass`, `warn`, or `fail`).
    ///
    /// `fallow audit` gates CI by exiting with code 1 on a `fail` verdict.
    /// `fallow review` (or `--brief`) runs the same analysis as a deterministic
    /// review brief and exits 0, unless a `--type-aware-require complete` gate
    /// fails. `--format` works with both modes. If
    /// `--changed-since` (or `--base`) is unset, the base ref is the git
    /// merge-base against the branch's upstream or remote default
    /// (`origin/HEAD`, `origin/main`, or `origin/master`), or
    /// `FALLOW_AUDIT_BASE` if set. By default, only findings introduced by the
    /// changeset affect the verdict; inherited findings are still shown and
    /// marked `introduced: false` in JSON output. The default gate also reports
    /// unused files and exports outside the changed files if the change removed
    /// their last use. Pass `--gate all` (or `audit.gate = "all"`) to gate on
    /// every finding in changed files without running a base snapshot.
    ///
    /// Global `--baseline` and `--save-baseline` are rejected on `audit`; use
    /// `--dead-code-baseline`, `--health-baseline`, and `--dupes-baseline`
    /// instead because each analysis uses its own baseline format.
    #[command(visible_alias = "review")]
    Audit {
        /// Run dead-code analysis in production mode for this audit.
        #[arg(long = "production-dead-code", help_heading = "Scope")]
        production_dead_code: bool,

        /// Run health analysis in production mode for this audit.
        #[arg(long = "production-health", help_heading = "Scope")]
        production_health: bool,

        /// Run duplication analysis in production mode for this audit.
        #[arg(long = "production-dupes", help_heading = "Scope")]
        production_dupes: bool,

        /// Compare dead-code findings against a saved baseline (created by
        /// `fallow dead-code --save-baseline`).
        ///
        /// Dead-code findings in the baseline do not count toward the verdict.
        #[arg(long, help_heading = "Baselines")]
        dead_code_baseline: Option<PathBuf>,

        /// Compare health findings against a saved baseline (created by
        /// `fallow health --save-baseline`).
        ///
        /// Health findings in the baseline do not count toward the verdict.
        #[arg(long, help_heading = "Baselines")]
        health_baseline: Option<PathBuf>,

        /// Compare clone groups against a saved baseline (created by
        /// `fallow dupes --save-baseline`).
        ///
        /// Clone groups in the baseline do not count toward the verdict.
        #[arg(long, help_heading = "Baselines")]
        dupes_baseline: Option<PathBuf>,

        /// Maximum CRAP score threshold (overrides the config file; default:
        /// 30.0). Functions at or above this score fail the audit; pair with
        /// `--coverage` for measured scores.
        #[arg(long, help_heading = "Coverage")]
        max_crap: Option<f64>,

        /// Path to Istanbul (`coverage-final.json`) or raw V8 coverage
        /// (`NODE_V8_COVERAGE` directory or single JSON file) for measured CRAP
        /// scores. Also configurable via `FALLOW_COVERAGE` or
        /// `health.coverage`.
        ///
        /// A relative path resolves against `--root`.
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        coverage: Option<PathBuf>,

        /// Absolute path prefix to strip from coverage file paths before
        /// matching. Use this if coverage was generated under a different
        /// checkout root in CI or Docker; also configurable via
        /// `FALLOW_COVERAGE_ROOT` or `health.coverageRoot`.
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        coverage_root: Option<PathBuf>,

        /// Run only these analyses (comma-separated: `dead-code`,
        /// `architecture`, `dupes`, `health`), replacing `audit.deadCode`,
        /// `audit.health`, and `audit.dupes`. Review briefs (`--brief` or
        /// `fallow review`) always run every analysis.
        #[arg(
            long,
            visible_alias = "only-analyses",
            value_delimiter = ',',
            conflicts_with = "skip",
            help_heading = "Scope"
        )]
        only: Vec<AnalysisKind>,

        /// Skip these analyses (comma-separated: `dead-code`, `architecture`,
        /// `dupes`, `health`) in addition to the `audit.*` config settings.
        #[arg(
            long,
            visible_alias = "skip-analyses",
            value_delimiter = ',',
            help_heading = "Scope"
        )]
        skip: Vec<AnalysisKind>,

        /// Disable styling analytics in `audit`.
        #[arg(long = "no-css", help_heading = "Scope")]
        no_css: bool,

        /// Enable project-wide styling reachability narrowed to changed files
        /// (on by default). Overrides `audit.cssDeep = false` in the config
        /// file.
        #[arg(long, help_heading = "Scope")]
        css_deep: bool,

        /// Disable project-wide CSS reachability while keeping local styling
        /// analytics enabled.
        #[arg(long = "no-css-deep", help_heading = "Scope")]
        no_css_deep: bool,

        /// Which findings affect the audit verdict: `new-only` (default, fail
        /// only on findings introduced by this change) or `all` (fail on every
        /// finding in changed files and skip base-snapshot comparison).
        ///
        /// With `new-only`, fallow also checks unused files and unused exports
        /// outside the changed files. Such a finding gates only when the base
        /// does not report it.
        #[arg(long, value_enum, help_heading = "Gates")]
        gate: Option<AuditGateArg>,

        /// How a worsened complexity finding affects the audit verdict (`warn`,
        /// `error`, or `off`). Overrides `audit.worsened` in the config file
        /// and has no effect with `--gate all`.
        ///
        /// A finding is worsened if it existed in the base snapshot and its
        /// cyclomatic, cognitive, or CRAP score increased, or its line count
        /// (including comments and blank lines) grew by at least 5 lines.
        /// `warn` (default) raises the verdict to at least `warn` without
        /// failing; `error` treats it like an introduced finding; `off` warns
        /// only when an already-exceeded metric grows.
        #[arg(long, value_enum, help_heading = "Gates")]
        worsened: Option<AuditWorsenedArg>,

        /// Fail the audit on a `warn` finding that the gate counts. Overrides
        /// `audit.failOnWarnings` in the config file.
        ///
        /// A counted `warn` dead-code, complexity or clone-group finding then
        /// fails the verdict with exit code 1. Each finding keeps its
        /// configured severity. Diff-risk findings and worsened findings that
        /// the gate does not count stay `warn`. Use with `--only dead-code` to
        /// gate on new dead code only.
        #[arg(long, help_heading = "Gates")]
        fail_on_warnings: bool,

        /// Keep `warn` findings advisory for this run, also when the config
        /// sets `audit.failOnWarnings`.
        #[arg(long, help_heading = "Gates", conflicts_with = "fail_on_warnings")]
        no_fail_on_warnings: bool,

        /// Fail the audit with exit code 1 when the change weakens a
        /// guardrail. Overrides `audit.failOnWeakening` in the config file.
        ///
        /// Without a value or with `all`, every kind fails the run. With a
        /// list, only the listed kinds fail it, for example
        /// `--fail-on-weakening=test-weakened,threshold-lowered`. The
        /// `guardrail-weakening` entry of `gate_outcomes` reports the result.
        /// The gate is independent of the audit verdict. The review brief
        /// never applies it.
        #[arg(
            long,
            value_enum,
            value_name = "KINDS",
            num_args = 0..,
            value_delimiter = ',',
            require_equals = true,
            default_missing_value = "all",
            help_heading = "Gates"
        )]
        fail_on_weakening: Option<Vec<WeakeningKindArg>>,

        /// Turn the guardrail-weakening gate off for this run, also when the
        /// config sets `audit.failOnWeakening`.
        #[arg(long, help_heading = "Gates", conflicts_with = "fail_on_weakening")]
        no_fail_on_weakening: bool,

        /// Gate complexity findings in test files like findings in other
        /// files. Overrides `audit.gateTestFiles` in the config file.
        ///
        /// A complexity finding in a test file then has no `gate_exemption`,
        /// and the gate rules for findings in other files apply to it.
        #[arg(long, help_heading = "Gates")]
        gate_test_files: bool,

        /// Keep complexity findings in test files out of the gate for this
        /// run, also when the config sets `audit.gateTestFiles`.
        #[arg(long, help_heading = "Gates", conflicts_with = "gate_test_files")]
        no_gate_test_files: bool,

        /// Path to runtime coverage input (a V8 directory, a single V8 JSON
        /// file, or an Istanbul `coverage-final.json`). Adds an informational
        /// `hot-path-touched` signal alongside audit findings without changing
        /// the exit code. A single local capture is free; continuous or
        /// multi-capture monitoring requires a license (see `fallow license`).
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        runtime_coverage: Option<PathBuf>,

        /// Minimum invocation count to classify a function as a hot path when
        /// `--runtime-coverage` is set.
        #[arg(long, default_value_t = 100, help_heading = "Coverage")]
        min_invocations_hot: u64,

        /// Path to a saved `fallow mutation --format json` report (such as
        /// `.fallow/mutation/last-report.json`). Used only by the review brief
        /// to count surviving mutants on added lines in the `mutation` focus
        /// score. Skips files modified since the mutation run and runs no
        /// tests.
        #[arg(long, value_name = "FILE", help_heading = "Coverage")]
        mutation_report: Option<PathBuf>,

        #[command(flatten)]
        gate_run: AuditGateRunArgs,

        /// Render the deterministic review brief instead of the gating audit
        /// report. The brief reports the verdict informationally and exits 0,
        /// unless a `--type-aware-require complete` gate fails. Implied by
        /// `fallow review` and compatible with any `--format`.
        #[arg(long, help_heading = "Review")]
        brief: bool,

        /// Maximum number of structural decisions shown in the review brief
        /// (default: 4; clamped to 3..=5). Applies only to review briefs.
        #[arg(
            long,
            value_name = "N",
            default_value_t = audit_decision_surface::DEFAULT_DECISION_CAP,
            help_heading = "Review",
        )]
        max_decisions: usize,

        /// Emit a review walkthrough guide for a coding agent: the current
        /// digest, review instructions, expected JSON schema, and a
        /// graph-snapshot hash. Built strictly from the code graph (never PR
        /// text) to resist prompt injection. Implies `--brief` and exits 0,
        /// unless a `--type-aware-require complete` gate fails; pass the
        /// resulting judgment JSON back via `--walkthrough-file`.
        #[arg(long, conflicts_with_all = ["walkthrough_file", "walkthrough"], help_heading = "Review")]
        walkthrough_guide: bool,

        /// Verify a coding agent's judgment JSON against the current code
        /// graph. Rejects unknown `signal_id` values, stale graph-snapshot
        /// hashes, and actions outside `block`, `address`, `consider`, or
        /// `fyi`. Implies `--brief` and exits 0, unless a
        /// `--type-aware-require complete` gate fails; agent text and action
        /// labels are advisory and never gate or auto-post.
        #[arg(long, value_name = "PATH", help_heading = "Review")]
        walkthrough_file: Option<PathBuf>,

        /// Render a staged review walkthrough in the terminal (Stage 1 key
        /// changes, Stage 2 mechanical changes), or as Markdown with
        /// `--format markdown`. Implies `--brief` and exits 0, unless a
        /// `--type-aware-require complete` gate fails. With
        /// `--format json`, emits the same guide JSON as `--walkthrough-guide`.
        #[arg(long, conflicts_with_all = ["walkthrough_guide", "walkthrough_file"], help_heading = "Review")]
        walkthrough: bool,

        /// Mark one or more changed files as viewed in
        /// `.fallow/walkthrough-state.json` before rendering the walkthrough
        /// (repeatable). Already-viewed unchanged files collapse into the
        /// Cleared panel; stale entries from earlier edits are ignored on
        /// render. Applies only with `--walkthrough`.
        #[arg(long, value_name = "PATH", help_heading = "Review")]
        mark_viewed: Vec<PathBuf>,

        /// Expand the Cleared panel in the walkthrough output to list every
        /// deprioritized and already-viewed file. Applies only with
        /// `--walkthrough`.
        #[arg(long, help_heading = "Review")]
        show_cleared: bool,

        /// Expand deprioritized files in the human focus map of the review
        /// brief (`--brief` or `fallow review`). JSON output always includes
        /// the `deprioritized` list.
        #[arg(long, help_heading = "Review")]
        show_deprioritized: bool,

        /// Compare the eager startup closure of this entry module on base and
        /// head (repeatable). The review brief lists the project modules that
        /// the change made eager, each with one import chain, and the modules
        /// that left the closure. The path is relative to the project root;
        /// a path without an extension also matches `main.ts` or `main.js`.
        /// Needs `--brief` or `fallow review`.
        #[arg(long, value_name = "PATH", help_heading = "Review")]
        critical_entry: Vec<String>,

        /// Limit reported findings to this file or directory (default: whole project).
        /// Fallow still builds the full project graph and narrows only the reported findings.
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
    },

    /// Maintain reusable audit base-snapshot caches.
    AuditCache {
        #[command(subcommand)]
        subcommand: AuditCacheCli,
    },

    /// Maintain committed baseline files configured in the project.
    Baselines {
        #[command(subcommand)]
        subcommand: BaselinesCli,
    },

    /// List the top structural decisions introduced by a change, each framed as
    /// a review question with a suggested reviewer domain.
    ///
    /// Reports 3 to 5 ranked decisions across coupling and boundaries, public
    /// API contracts, and dependencies. Runs the same changed-code analysis as
    /// `fallow review` and outputs only the decisions. Coupling and public API
    /// decisions can be suppressed with `// fallow-ignore`; dependency
    /// decisions anchor on `package.json` and cannot be suppressed. Exits 0
    /// on success, 1 when `--type-aware-require complete` finds an incomplete
    /// type-aware analysis, and 2 on invalid input such as `--baseline`. Use
    /// `--base` or `--changed-since` to pick the base ref.
    DecisionSurface {
        /// Maximum number of decisions to report (default: 4; clamped to 3..=5).
        #[arg(
            long,
            value_name = "N",
            default_value_t = audit_decision_surface::DEFAULT_DECISION_CAP
        )]
        max_decisions: usize,
    },

    /// Show local fallow impact: findings tracked, trend since the last run,
    /// and commits blocked then cleared by the pre-commit gate.
    ///
    /// Local-only and opt-in: enable per project with `fallow impact enable`,
    /// or globally with `fallow impact default on`. History is stored in your
    /// user config directory (never in the repository), disabled in CI, never
    /// uploaded, and never changes exit codes.
    Impact {
        #[command(subcommand)]
        subcommand: Option<ImpactCli>,
        /// Aggregate metrics across all tracked projects in your user config
        /// directory. Ignores `--root` and cannot be combined with a
        /// subcommand.
        #[arg(long)]
        all: bool,
        /// Sort order for `--all` rows (default: most recently recorded first).
        #[arg(long, value_enum, default_value_t = ImpactSortCli::Recent)]
        sort: ImpactSortCli,
        /// Maximum number of `--all` rows to print. Totals still include all
        /// tracked projects.
        #[arg(long)]
        limit: Option<usize>,
    },

    /// Find local security candidates for verification (opt-in).
    ///
    /// Runs three checks: (1) `client-server-leak`, flagging `"use client"`
    /// files that transitively import a module reading a non-public
    /// `process.env` or `import.meta.env` variable; (2) `tainted-sink`,
    /// matching syntactic sink sites against a CWE matcher catalogue
    /// (including XSS, command, code, SQL, NoSQL, SSRF, path traversal, open
    /// redirect, weak crypto, prototype pollution, and related categories);
    /// and (3) `hardcoded-secret`, an opt-in check for provider-prefix
    /// literals and high-entropy literals assigned to secret-named variables.
    ///
    /// All findings are candidates to verify, not confirmed vulnerabilities.
    /// Security findings appear only under `fallow security`, never under bare
    /// `fallow` or `fallow audit`. Build-config and test files are excluded,
    /// and public prefixes such as `NEXT_PUBLIC_` and `VITE_` are ignored.
    /// Supports `--root`, `--format` (`human`, `json`, `sarif`),
    /// `--changed-since`, `--file`, `--gate`, `--diff-file`, `--diff-stdin`,
    /// `--workspace`, `--changed-workspaces`, `--ci`, `--fail-on-issues`,
    /// `--sarif-file`, `--summary`, `--explain`, and `--surface`.
    Security {
        #[command(subcommand)]
        subcommand: Option<SecuritySubcommand>,
        /// Path to runtime coverage input (a V8 directory, a single V8 JSON
        /// file, or an Istanbul `coverage-final.json`). Adds runtime execution
        /// state to `tainted-sink` candidates as a ranking signal. A single
        /// local capture is free; continuous or multi-capture monitoring
        /// requires a license (see `fallow license`).
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        runtime_coverage: Option<PathBuf>,
        /// Minimum invocation count to classify a function as a hot path when
        /// `--runtime-coverage` is set.
        #[arg(long, default_value_t = 100, help_heading = "Coverage")]
        min_invocations_hot: u64,
        /// Only report security candidates in or reachable from the specified
        /// files (repeatable). Fallow still builds the full project graph and
        /// scopes output to matching anchors or trace hops.
        #[arg(long, value_name = "PATH", help_heading = "Scope")]
        file: Vec<std::path::PathBuf>,
        /// Opt-in regression gate: exit with code 8 when the change adds a
        /// security-sink candidate (`new`) or makes one reachable from an entry
        /// point (`newly-reachable`).
        ///
        /// `new` needs a diff source (`--changed-since`, `--diff-file`, or
        /// `--diff-stdin`) and checks changed lines only. `newly-reachable`
        /// compares with the base tree of `--changed-since <ref>`; a diff-only
        /// input exits with code 2. On failure, human output says `REVIEW
        /// REQUIRED`, JSON adds a `gate` block, and SARIF sets
        /// `run.properties.fallowGate`.
        #[arg(long, value_name = "MODE", help_heading = "Gates")]
        gate: Option<security::SecurityGateArg>,
        /// Include the attack-surface inventory in JSON output.
        #[arg(long, help_heading = "Output")]
        surface: bool,
        #[command(flatten)]
        rules: SecurityRules,
        /// Limit reported findings to this file or directory (default: whole project).
        /// Fallow still builds the full project graph and narrows only the reported findings.
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
    },

    /// Render a saved `--format json` results file in another output format
    /// without re-running analysis. Supports GitHub annotations and summary,
    /// CodeClimate, SARIF, Markdown, and GitHub or GitLab PR-comment and review
    /// formats.
    Report {
        /// Path to a JSON results file produced by `--format json`
        /// (`dead-code`, `architecture`, `dupes`, `health`, `audit`,
        /// `security`, or bare combined mode).
        #[arg(long, value_name = "PATH")]
        from: PathBuf,
        /// Path to a saved `fallow mutation --format json` report (or
        /// failed-run JSON error output) to include in the rendered report.
        /// Supported by `pr-comment`, `review`, `github-summary`,
        /// `github-annotations`, and `codeclimate` formats. Paths in the report
        /// must be relative to the same `--root`.
        #[arg(long, value_name = "PATH")]
        mutation_report: Option<PathBuf>,
        /// Reason why mutation testing did not run in this job, shown in the
        /// rendered report. Supported by the same formats as
        /// `--mutation-report`.
        #[arg(long, value_name = "REASON", conflicts_with = "mutation_report")]
        mutation_not_run: Option<MutationNotRunArg>,
    },
    /// Dump fallow's capability manifest (commands, flags, issue types, MCP
    /// tools, plugins, and environment variables) as JSON. Always outputs JSON
    /// regardless of `--format`.
    Schema(crate::schema::SchemaArgs),

    /// Report a Fallow problem as a GitHub issue.
    ///
    /// Without `--yes`, prints a preview and a prefilled URL without sending
    /// anything. With `--yes`, uses the GitHub CLI (`gh`) to open a public
    /// issue on `fallow-rs/fallow` containing your text plus the Fallow version
    /// and OS (pass `--no-diagnostics` or set `DO_NOT_TRACK=1` to omit
    /// diagnostics).
    Feedback(crate::feedback::FeedbackArgs),

    /// Print or vendor CI integration templates.
    ///
    /// Run `fallow ci-template gitlab` to print the GitLab CI template, or
    /// `fallow ci-template gitlab --vendor` to write the template and helper
    /// scripts locally so pipelines do not download scripts at runtime.
    CiTemplate {
        #[command(subcommand)]
        subcommand: CiTemplateCli,
    },

    /// Upgrade a Fallow config or import a knip, jscpd, or stylelint config.
    #[command(args_conflicts_with_subcommands = true)]
    Migrate {
        #[command(subcommand)]
        upgrade: Option<crate::migrate::v4::Upgrade>,

        /// Generate `fallow.toml` instead of JSONC.
        #[arg(long, conflicts_with = "jsonc")]
        toml: bool,

        /// Write `.fallowrc.jsonc` instead of `.fallowrc.json`. Both contain
        /// the same JSONC with comments, while `.jsonc` helps editors enable
        /// comment highlighting. By default, Fallow mirrors the source
        /// extension (`knip.jsonc` writes `.fallowrc.jsonc`; `knip.json` writes
        /// `.fallowrc.json`).
        #[arg(long)]
        jsonc: bool,

        /// Preview the generated config file without writing it.
        #[arg(long)]
        dry_run: bool,

        /// Path to the source config file (auto-detected if omitted).
        #[arg(long, value_name = "PATH")]
        from: Option<PathBuf>,
    },

    /// Manage the license for continuous or cloud runtime coverage.
    ///
    /// Verified offline against an embedded Ed25519 public key. Stored at
    /// `~/.fallow/license.jwt` (or `$FALLOW_LICENSE_PATH`); `$FALLOW_LICENSE`
    /// takes precedence and is recommended for shared CI runners.
    License {
        #[command(subcommand)]
        subcommand: LicenseCli,
    },

    /// Manage opt-in product telemetry.
    ///
    /// Off by default. Never collects repository names, paths, package names,
    /// source code, config values, raw errors, or raw agent detection data. Run
    /// `fallow telemetry inspect --example` to view the payload schema, or
    /// prefix a command with `FALLOW_TELEMETRY=inspect` to print its exact
    /// payload without sending it.
    Telemetry {
        #[command(subcommand)]
        subcommand: TelemetryCli,
    },

    /// Set up or analyze runtime coverage.
    ///
    /// `setup` runs the resumable first-run flow: license check, runtime
    /// coverage add-on install, capture recipe, and analysis.
    Coverage {
        #[command(subcommand)]
        subcommand: CoverageCli,
    },

    /// Deprecated: install or remove a coding-agent commit gate hook for
    /// `git commit` and `git push`.
    ///
    /// Use `fallow agent install` (full setup) or
    /// `fallow hooks install --target agent` (commit gate only) instead. Writes
    /// `.claude/settings.json` and `.claude/hooks/fallow-gate.sh` for Claude
    /// Code, or `.codex/hooks.json`, `.codex/hooks/fallow-gate.sh`, and an
    /// `AGENTS.md` block for Codex. For a Git pre-commit hook in
    /// `.git/hooks/`, use `fallow hooks install --target git`.
    SetupHooks {
        /// Target coding agent (default: auto-detect).
        #[arg(long, value_enum)]
        agent: Option<setup_hooks::HookAgentArg>,

        /// Print what would be written or removed without modifying the filesystem.
        #[arg(long)]
        dry_run: bool,

        /// Overwrite an edited hook script or invalid `settings.json`, or
        /// remove an edited script during uninstall.
        #[arg(long)]
        force: bool,

        /// Write to the user's home directory instead of the project root.
        #[arg(long)]
        user: bool,

        /// Append `.claude/` to the project's `.gitignore`.
        #[arg(long)]
        gitignore_claude: bool,

        /// Remove the fallow-gate handler, hook script, and managed `AGENTS.md`
        /// block instead of installing them. Idempotent if nothing is
        /// installed.
        #[arg(long)]
        uninstall: bool,
    },

    /// Generate an interactive HTML map of the codebase.
    Viz {
        /// Output file path (default: `fallow-viz.html` in the project root).
        #[arg(long = "out", value_name = "PATH")]
        output: Option<PathBuf>,

        /// Do not open the output file in a browser.
        #[arg(long)]
        no_open: bool,

        /// Visualization output format.
        #[arg(long = "viz-format", default_value = "html")]
        viz_format: viz::VizFormat,
    },
}

/// Baseline kind selected by `fallow baselines prune --only`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, clap::ValueEnum)]
pub enum BaselineKindArg {
    /// Dead-code baseline (`baselines.deadCode`).
    DeadCode,
    /// Health baseline (`baselines.health`).
    Health,
    /// Duplication baseline (`baselines.dupes`).
    #[value(alias = "duplication")]
    Dupes,
}

impl From<BaselineKindArg> for fallow_engine::baseline::BaselineKind {
    fn from(kind: BaselineKindArg) -> Self {
        match kind {
            BaselineKindArg::DeadCode => Self::DeadCode,
            BaselineKindArg::Health => Self::Health,
            BaselineKindArg::Dupes => Self::Dupes,
        }
    }
}

#[derive(clap::Subcommand)]
pub enum BaselinesCli {
    /// Remove baseline entries that match no current finding and tighten
    /// downgraded health severity buckets.
    ///
    /// Reads the files configured under `baselines.deadCode`,
    /// `baselines.health`, and `baselines.dupes` (falling back to
    /// `audit.deadCodeBaseline`, `audit.healthBaseline`, and
    /// `audit.dupesBaseline` if unset), runs a full-project analysis
    /// (respecting `--production` and the config file), removes entries that
    /// match no current finding, and tightens health severity slots down to the
    /// lower severities they cover. Use `--only` to select specific baseline
    /// kinds when other configured baselines use another mode. Never adds
    /// entries; use `fallow <command> --save-baseline` to record new findings.
    ///
    /// Exit codes: 0 if pruned or already clean, 1 with `--check` if stale or
    /// tightenable entries exist, and 2 if a file cannot be read or pruned.
    /// Files using an older key format or a different mode (`--production` or
    /// `--include-entry-exports`) are skipped with the command to re-run.
    Prune {
        /// Report entries that would be removed or tightened without modifying any baseline file.
        #[arg(long, help_heading = "Gates")]
        check: bool,

        /// Prune only these baseline kinds (`dead-code`, `health`, `dupes`).
        /// Repeatable or comma-separated. `--only-analyses` is the version 4 name.
        #[arg(
            long,
            visible_alias = "only-analyses",
            value_enum,
            value_delimiter = ',',
            help_heading = "Scope"
        )]
        only: Vec<BaselineKindArg>,

        /// Dead-code baseline file to prune. Overrides `baselines.deadCode`.
        #[arg(long, value_name = "PATH", help_heading = "Baselines")]
        dead_code_baseline: Option<PathBuf>,

        /// Health baseline file to prune. Overrides `baselines.health`.
        #[arg(long, value_name = "PATH", help_heading = "Baselines")]
        health_baseline: Option<PathBuf>,

        /// Duplication baseline file to prune. Overrides `baselines.dupes`.
        #[arg(long, value_name = "PATH", help_heading = "Baselines")]
        dupes_baseline: Option<PathBuf>,

        /// Coverage input for CRAP scores, matching `fallow health --coverage`.
        /// Pass the same input used when saving the health baseline.
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        coverage: Option<PathBuf>,

        /// Absolute path prefix to strip from coverage file paths before
        /// joining with the project root.
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        coverage_root: Option<PathBuf>,
    },
}

#[path = "cli_args_conversions.rs"]
mod conversions;
#[path = "cli_args_rules.rs"]
mod rules_args;
pub use rules_args::{ArchitectureRules, DeadCodeRules, SecurityRules};
#[path = "cli_args_health.rs"]
mod health_args;
pub use health_args::*;
#[path = "cli_args_telemetry.rs"]
mod telemetry_args;
pub use telemetry_args::TelemetryCli;
#[path = "cli_args_cloud.rs"]
mod cloud_args;
#[path = "cli_args_rule_pack.rs"]
mod rule_pack_args;

pub use cloud_args::*;
pub use rule_pack_args::RulePackCli;

#[path = "cli_args_audit.rs"]
mod audit_args;
pub use audit_args::*;
#[path = "cli_args_ci.rs"]
mod ci_args;
pub use ci_args::*;
#[path = "cli_args_coverage.rs"]
mod coverage_args;
pub use coverage_args::CoverageCli;
#[path = "cli_args_report.rs"]
mod report_args;
pub use report_args::*;

#[path = "cli_args_security.rs"]
mod cli_args_security;
pub use cli_args_security::SecuritySubcommand;
#[path = "config_args.rs"]
mod config_args;
pub use config_args::{ConfigArgs, ForCommand};
#[path = "cli_args_type_aware.rs"]
mod type_aware_args;
pub use type_aware_args::{TypeAwareCli, TypeAwareRequireArg};

#[cfg(test)]
#[path = "cli_args_report_tests.rs"]
mod report_flag_tests;
