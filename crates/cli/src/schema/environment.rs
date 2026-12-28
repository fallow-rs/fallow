//! User-facing environment variables listed in the `fallow schema` output.

/// One user-facing environment variable.
pub(super) struct EnvironmentVariable {
    pub name: &'static str,
    /// A short stable label, one of the group constants of this module.
    pub group: &'static str,
    /// The value that the code uses when the variable is unset.
    pub default: Option<&'static str>,
    pub description: &'static str,
}

const fn var(
    name: &'static str,
    group: &'static str,
    default: Option<&'static str>,
    description: &'static str,
) -> EnvironmentVariable {
    EnvironmentVariable {
        name,
        group,
        default,
        description,
    }
}

const ANALYSIS: &str = "analysis";
const CACHE: &str = "cache";
const CI: &str = "ci";
const CLOUD: &str = "cloud";
const COMMIT_GATE: &str = "commit-gate";
const COVERAGE: &str = "coverage";
const LSP: &str = "lsp";
const MCP: &str = "mcp";
const OUTPUT: &str = "output";
const TELEMETRY: &str = "telemetry";
const TYPE_AWARE: &str = "type-aware";

/// Every group label. A test checks that each variable uses one of them and
/// that each label is in use.
#[cfg(test)]
pub(super) const ENVIRONMENT_GROUPS: &[&str] = &[
    ANALYSIS,
    CACHE,
    CI,
    CLOUD,
    COMMIT_GATE,
    COVERAGE,
    LSP,
    MCP,
    OUTPUT,
    TELEMETRY,
    TYPE_AWARE,
];

/// User-facing environment variables, in display order. Insertion order is
/// preserved by `serde_json`'s `preserve_order` feature.
pub(super) const ENVIRONMENT_VARIABLES: &[EnvironmentVariable] = &[
    var(
        "FALLOW_FORMAT",
        OUTPUT,
        Some("human"),
        "Default output format: human, json, sarif, compact, markdown, codeclimate, gitlab-codequality, pr-comment-github, pr-comment-gitlab, review-github, review-gitlab, badge, github-annotations, or github-summary. Overridden by --format.",
    ),
    var(
        "FALLOW_QUIET",
        OUTPUT,
        None,
        "Set to 1 or true to suppress progress output. Overridden by --quiet.",
    ),
    var(
        "FALLOW_PRODUCTION",
        ANALYSIS,
        None,
        "Set to true or false to override production mode for all analyses.",
    ),
    var(
        "FALLOW_PRODUCTION_DEAD_CODE",
        ANALYSIS,
        None,
        "Set to true or false to override production mode for dead-code analysis.",
    ),
    var(
        "FALLOW_PRODUCTION_HEALTH",
        ANALYSIS,
        None,
        "Set to true or false to override production mode for health analysis.",
    ),
    var(
        "FALLOW_PRODUCTION_DUPLICATION",
        ANALYSIS,
        None,
        "Set to true or false to override production mode for duplication analysis.",
    ),
    var(
        "FALLOW_REVIEW_GUIDANCE",
        CI,
        None,
        "Set to true to append collapsed guidance blocks to inline comments in review-github and review-gitlab output.",
    ),
    var(
        "FALLOW_REVIEW_ID",
        CI,
        None,
        "Stable 1-64 character identifier that separates inline comments if multiple review jobs target the same PR or MR.",
    ),
    var(
        "FALLOW_SUMMARY_SCOPE",
        CI,
        Some("all"),
        "Summary scope for pr-comment-github and pr-comment-gitlab. With all (default), project-level dependency, catalog, and override findings stay outside the diff filter. With diff, the diff filter applies to them too. Inline review comments are unaffected.",
    ),
    var(
        "FALLOW_PR_COMMENT_LAYOUT",
        CI,
        Some("default"),
        "Sticky PR comment layout: default, compact, gate-only, or details.",
    ),
    var(
        "FALLOW_CONSOLIDATED_STATUS",
        CI,
        None,
        "If split PR gate check runs are enabled, set to a truthy value to add an aggregate Fallow check alongside the per-gate checks.",
    ),
    var(
        "FALLOW_DIFF_CONTEXT",
        CI,
        Some("3"),
        "Number of context lines around changed lines when scoping findings to a diff in review and PR-comment formats (default 3).",
    ),
    var(
        "FALLOW_BOT_LOGIN",
        CI,
        None,
        "Allowlisted username used to recognize fallow finding threads, resolution replies, and the sticky PR or MR comment. If set, only comments from that exact username match (an empty value matches nobody). If unset, fallow uses provider bot metadata and also matches the token user for the sticky comment. Controls authorship matching only.",
    ),
    var(
        "FALLOW_API_RETRIES",
        CI,
        Some("3"),
        "Maximum HTTP attempts for review-comment reconciliation API calls and for each Fallow Cloud upload (coverage upload-inventory, upload-static-findings, upload-test-intelligence, and upload-source-maps). 1 turns off the retry (default 3).",
    ),
    var(
        "FALLOW_API_RETRY_DELAY",
        CI,
        Some("2"),
        "Delay in seconds before the first HTTP retry (default 2). Review-comment calls use it as a floor, and a Retry-After header on a 429 response overrides it. A Fallow Cloud upload doubles it for each later retry and uses a valid Retry-After value in its place. Each delay is capped at 60 seconds.",
    ),
    var(
        "FALLOW_CACHE_DIR",
        CACHE,
        None,
        "Directory for fallow's persistent analysis cache. Overrides cache.dir; relative paths resolve from the project root.",
    ),
    var(
        "FALLOW_CACHE_MAX_SIZE",
        CACHE,
        Some("256"),
        "Analysis cache size limit in megabytes (default 256). Overrides cache.maxSizeMb. If the cache file grows past 80% of this limit, fallow drops the least recently used entries until the file is below 60%.",
    ),
    var(
        "FALLOW_PACKAGE_BASELINES",
        ANALYSIS,
        None,
        "Set to false, 0, no, or off to ignore workspaces.changedSince for every run in this process, equivalent to --no-package-baselines.",
    ),
    var(
        "FALLOW_EXTENDS_TIMEOUT_SECS",
        ANALYSIS,
        Some("5"),
        "Timeout in seconds for fetching https:// config files referenced in extends (default 5).",
    ),
    var(
        "FALLOW_CODE_CONFIG",
        ANALYSIS,
        None,
        "Execution policy for JavaScript and TypeScript code configs (fallow.config.{ts,mts,js,mjs}): allow or deny. Overridden by --code-config on the CLI; required on the MCP server to allow code configs inside allowed roots.",
    ),
    var(
        "FALLOW_COVERAGE",
        COVERAGE,
        None,
        "Path to Istanbul coverage data (coverage-final.json) or raw V8 coverage (a NODE_V8_COVERAGE directory or a V8 JSON file) for per-function CRAP scores. Overridden by --coverage; takes precedence over the health.coverage config field. Used by the health, bare fallow, audit, and viz CLI commands and by MCP audit and analyze with kind health (where the explicit coverage parameter overrides it). viz has no coverage flags of its own.",
    ),
    var(
        "FALLOW_COVERAGE_ROOT",
        COVERAGE,
        None,
        "Absolute path prefix for rebasing Istanbul or V8 coverage paths in CI or containers. Overridden by --coverage-root; takes precedence over the health.coverageRoot config field. Used by the health, bare fallow, audit, and viz CLI commands and by MCP audit and analyze with kind health (where the explicit coverage_root parameter overrides it). viz has no coverage flags of its own.",
    ),
    var(
        "FALLOW_MAX_FILE_SIZE",
        ANALYSIS,
        Some("5"),
        "Maximum file size in megabytes for source discovery (default 5; 0 disables the limit). Overridden by --max-file-size.",
    ),
    var(
        "FALLOW_TYPE_AWARE",
        TYPE_AWARE,
        None,
        "Enable or disable type-aware analysis for the run (true, false, 1, 0, yes, no, on, or off). Precedence: --type-aware or --no-type-aware, then FALLOW_TYPE_AWARE, then audit.typeAware, then typeAware.enabled.",
    ),
    var(
        "FALLOW_TYPE_AWARE_PROJECTS",
        TYPE_AWARE,
        None,
        "TypeScript project config files for type-aware analysis, separated by the platform path separator (: on Unix, ; on Windows). Overridden by --type-aware-project; takes precedence over typeAware.projects.",
    ),
    var(
        "FALLOW_TYPE_AWARE_REQUIRE",
        TYPE_AWARE,
        None,
        "Completeness policy for type-aware analysis: best-effort or complete. Overridden by --type-aware-require; takes precedence over typeAware.require.",
    ),
    var(
        "FALLOW_TYPE_AWARE_TIMEOUT_SECS",
        TYPE_AWARE,
        Some("120"),
        "Timeout in seconds for a single type-aware analysis request (default 120; unset, 0, or non-numeric values use the default). Raise this for large TypeScript programs where type queries scan the whole program.",
    ),
    var(
        "FALLOW_TYPE_AWARE_BACKEND",
        TYPE_AWARE,
        Some("typescript-go"),
        "Experimental. Type-checker backend for type-aware analysis: typescript-go (default) or tsrs. The tsrs backend requires a tsrs npm package within the supported version range that fallow-type-aware can resolve. Unknown values make type-aware analysis unavailable.",
    ),
    var(
        "FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE",
        TYPE_AWARE,
        Some("false"),
        "Set to true, 1, yes, or on to allow trusted type-aware runs on tsrs to execute TypeScript content mappers (runExternalCode). Disabled by default, never configurable from repository config files, and ignored by non-tsrs backends. Overridden by --type-aware-run-external-code.",
    ),
    var(
        "FALLOW_TYPE_AWARE_BIN",
        TYPE_AWARE,
        None,
        "Path to the type-aware analysis executable run by --type-aware. Defaults to the binary next to the active fallow executable. Relative paths resolve from the caller's working directory before --root is applied; fallow does not search project node_modules or PATH.",
    ),
    var(
        "FALLOW_AUDIT_BASE",
        ANALYSIS,
        None,
        "Default comparison base ref for fallow audit if neither --base nor --changed-since is passed (for example, upstream/main).",
    ),
    var(
        "FALLOW_AUDIT_CACHE_MAX_AGE_DAYS",
        CACHE,
        Some("30"),
        "Maximum age in days for cached audit base snapshots before cleanup (default 30; 0 disables cleanup). Fallow retains at most the 32 newest snapshot files per cache version.",
    ),
    var(
        "FALLOW_AUDIT_CACHE_MAX_SIZE_MB",
        CACHE,
        Some("10240"),
        "Size cap in MiB for the cached audit base snapshots of one repository (default 10240; 0 disables the size cap). After the age cleanup, fallow keeps the most recently used snapshots that fit the cap and removes the others.",
    ),
    var(
        "FALLOW_IMPACT_STORE_MAX_AGE_DAYS",
        CACHE,
        None,
        "Maximum age in days for per-project fallow impact history. Recorded runs prune history older than this while preserving explicit enable, disable, or declined opt-in choices. Unset or 0 retains history indefinitely.",
    ),
    var(
        "FALLOW_CLOCK_EPOCH",
        ANALYSIS,
        None,
        "Reference timestamp in Unix seconds for commit recency and ownership staleness (defaults to the HEAD committer timestamp). Set this to compare two checkouts against the same timestamp. Empty or non-numeric values are ignored with a warning.",
    ),
    var(
        "FALLOW_ROOT",
        CI,
        None,
        "Project root used by the review-github and review-gitlab formats to read source for suggestion blocks. Set this alongside --root when rendering review formats outside the bundled CI integrations.",
    ),
    var(
        "FALLOW_LICENSE",
        CLOUD,
        None,
        "Full Fallow Cloud license JWT string, intended for shared CI runners.",
    ),
    var(
        "FALLOW_LICENSE_PATH",
        CLOUD,
        None,
        "Path to a file containing the Fallow Cloud license JWT.",
    ),
    var(
        "FALLOW_LICENSE_SKEW_TOLERANCE_SECONDS",
        CLOUD,
        Some("86400"),
        "Clock-skew tolerance in seconds for the license JWT iat claim (default 86400).",
    ),
    var(
        "FALLOW_COV_BIN",
        COVERAGE,
        None,
        "Path to the runtime coverage binary (fallow-cov). Checked before all other search locations.",
    ),
    var(
        "FALLOW_COV_BINARY_PATH",
        COVERAGE,
        None,
        "Fallback path to the runtime coverage binary (fallow-cov), checked after FALLOW_COV_BIN (useful for air-gapped installs, distro packages, or shared Docker images).",
    ),
    var(
        "FALLOW_RUNTIME_COVERAGE_SOURCE",
        COVERAGE,
        None,
        "Set to cloud to select cloud runtime coverage in fallow coverage analyze without passing --cloud.",
    ),
    var(
        "FALLOW_REPO",
        CLOUD,
        None,
        "Default owner/repo for fallow coverage analyze --cloud and fallow inspect --cloud if --repo is omitted (otherwise inferred from the git origin remote).",
    ),
    var(
        "FALLOW_API_URL",
        CLOUD,
        Some("https://api.fallow.cloud"),
        "Base URL override for Fallow Cloud API calls (license refresh, trial, coverage uploads).",
    ),
    var(
        "FALLOW_API_KEY",
        CLOUD,
        None,
        "Fallow Cloud bearer token for coverage uploads and cloud read commands. Overrides the key stored by fallow cloud login, and is used as a fallback for fallow license refresh if the stored license JWT is missing or too stale.",
    ),
    var(
        "FALLOW_CREDENTIAL_STORE",
        CLOUD,
        Some("auto"),
        "Storage backend for keys saved by fallow cloud login: auto (default: OS keychain, falling back to ~/.config/fallow/credentials), file (credentials file only), or none (never read or write stored keys).",
    ),
    var(
        "FALLOW_CA_BUNDLE",
        CLOUD,
        None,
        "Path to a PEM certificate bundle for Fallow Cloud and provider HTTP calls (replaces the default WebPKI roots).",
    ),
    var(
        "FALLOW_UPDATE_CHECK",
        OUTPUT,
        Some("on"),
        "Set to off, 0, or false to disable the interactive upgrade notice and background version check.",
    ),
    var(
        "FALLOW_CLAUDE_CODE_HINT",
        OUTPUT,
        Some("on"),
        "Set to off, 0, false, no, or disabled to suppress the one-line Claude Code plugin hint on stderr (default on). Fallow prints the hint only inside a Claude Code session (CLAUDECODE or CLAUDE_CODE_CHILD_SESSION), in human output without --quiet, outside CI, and when no Fallow plugin or skill is installed for the project.",
    ),
    var(
        "FALLOW_SUGGESTIONS",
        OUTPUT,
        Some("on"),
        "Set to off, 0, false, no, or disabled to omit the next_steps[] array in JSON output and the Next: line in human output (default on). Useful in CI jobs that snapshot-diff raw --format json output.",
    ),
    var(
        "FALLOW_TELEMETRY",
        TELEMETRY,
        Some("off"),
        "Opt-in telemetry mode: off, on, or inspect (print the payload to stderr without sending). Any other value that is not empty counts as off. Telemetry is off by default.",
    ),
    var(
        "FALLOW_TELEMETRY_DISABLED",
        TELEMETRY,
        None,
        "Organization-wide kill switch for telemetry. Any value except empty, 0, false, no, or off disables telemetry and blocks fallow telemetry enable.",
    ),
    var(
        "FALLOW_TELEMETRY_DEBUG",
        TELEMETRY,
        None,
        "Set to a truthy value as an alias for FALLOW_TELEMETRY=inspect.",
    ),
    var(
        "FALLOW_AGENT_SOURCE",
        TELEMETRY,
        None,
        "Normalized coding agent vendor for telemetry classification (for example, claude_code, codex, grok_build). Read only if telemetry is enabled.",
    ),
    var(
        "DO_NOT_TRACK",
        TELEMETRY,
        None,
        "Highest-precedence telemetry kill switch (consoledonottrack.com convention). Any value except empty, 0, false, no, or off disables telemetry.",
    ),
    var(
        "FALLOW_TIMEOUT_SECS",
        MCP,
        Some("120"),
        "MCP server tool timeout in seconds (default 120, or 1800 for calls running as an MCP task). Raise this for long runs such as runtime coverage on large dumps.",
    ),
    var(
        "FALLOW_MCP_MAX_OUTPUT_BYTES",
        MCP,
        Some("1000000"),
        "MCP server: maximum response size in bytes per tool call (default 1000000, maximum 16777216). Larger responses fail with FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT and suggest parameters to narrow the output. A tool's max_output_bytes parameter can only lower this limit.",
    ),
    var(
        "FALLOW_MCP_ALLOW_ANY_ROOT",
        MCP,
        None,
        "MCP server: set to 1 or true to accept a tool-call root outside the roots that the MCP client declares (or outside the server working directory when the client declares no roots). Use it only to analyze a sibling directory on purpose.",
    ),
    var(
        "FALLOW_MCP_ALLOW_REMOTE_EXTENDS",
        MCP,
        None,
        "MCP server: set to 1 or true to permit tool calls and Code Mode host calls that pass allow_remote_extends: true. Without it, the server refuses allow_remote_extends: true with FALLOW_MCP_REMOTE_EXTENDS_DISABLED before any network request.",
    ),
    var(
        "FALLOW_DIFF_FILE",
        MCP,
        None,
        "MCP server: path to a unified diff file that scopes all findings to changed lines.",
    ),
    var(
        "FALLOW_CHANGED_SINCE",
        MCP,
        None,
        "MCP server: git ref that scopes file discovery for analysis tools.",
    ),
    var(
        "FALLOW_MCP_WARM_SESSION",
        MCP,
        Some("on"),
        "MCP server: set to 0, false, off, or no to disable keeping parsed modules in memory between in-process tool calls (default on).",
    ),
    var(
        "FALLOW_MCP_SKILLS",
        MCP,
        Some("on"),
        "MCP server: set to 0, false, off, or no to disable serving the fallow and fallow-setup skills through the MCP skills extension (default on). fallow setup agent install sets this to off when it installs the skills on disk.",
    ),
    var(
        "FALLOW_MCP_READ_ONLY",
        MCP,
        None,
        "MCP server: set to 1 or true to hide non-read-only tools (fix_apply and feedback) from tools/list, instructions, and tool execution. Overridden by --read-only.",
    ),
    var(
        "FALLOW_MCP_TOOLSETS",
        MCP,
        None,
        "MCP server: comma-separated list of toolsets (all, analysis, trace, fix, introspection, mutation, similar, coverage, composition, feedback) or individual tool names to expose. Toolset names take precedence over matching tool names (trace enables both inspect and trace). Overridden by --toolsets.",
    ),
    var(
        "FALLOW_INTEGRATION_SURFACE",
        TELEMETRY,
        None,
        "Telemetry integration_surface override for non-CLI integrations: mcp, lsp, vscode, napi, or programmatic. Set automatically by fallow-mcp on spawned CLI processes.",
    ),
    var(
        "FALLOW_MCP_OPERATION",
        TELEMETRY,
        None,
        "The MCP server sets this telemetry label to a known kind for FALLOW_MCP_TOOL.",
    ),
    var(
        "FALLOW_MCP_TOOL",
        TELEMETRY,
        None,
        "Telemetry mcp_tool label, validated against the MCP tool-name allowlist. Set automatically by fallow-mcp alongside FALLOW_INTEGRATION_SURFACE=mcp.",
    ),
    var(
        "FALLOW_LSP_REUSE_SESSION",
        LSP,
        Some("on"),
        "Language server: set to 0, false, off, or no to start a fresh project session on each analysis run (default on). By default, the server reuses a session per project root across saves and reparses only changed files.",
    ),
    var(
        "FALLOW_GATE_REPORT",
        COMMIT_GATE,
        Some(".fallow/gate-report.json"),
        "Commit gate (installed by fallow setup agent install): path where the commit gate writes the full JSON report when it blocks a commit or push (default .fallow/gate-report.json). Not read by the fallow binary.",
    ),
    var(
        "FALLOW_GATE_OUTPUT",
        COMMIT_GATE,
        None,
        "Commit gate (installed by fallow setup agent install): set to json to print the full JSON report to stderr instead of the compact block message. Not read by the fallow binary.",
    ),
    var(
        "FALLOW_GATE_MIN_VERSION",
        COMMIT_GATE,
        Some("2.85.0"),
        "Commit gate (installed by fallow setup agent install): minimum fallow version required by the commit gate. Set to an empty string to disable the version check. Not read by the fallow binary.",
    ),
    var(
        "FALLOW_GATE_DEBUG",
        COMMIT_GATE,
        None,
        "Commit gate (installed by fallow setup agent install): set to any non-empty value to log commands skipped by the commit gate because they are not git commit or push. Not read by the fallow binary.",
    ),
    var(
        "FALLOW_GATE_STRICT",
        COMMIT_GATE,
        None,
        "Commit gate (installed by fallow setup agent install): set to 1 to block git commit or push if the commit gate cannot run the audit (for example, if fallow is missing). Values 0, false, no, or off keep the fail-open default. Any non-empty value overrides the strict setting written by fallow setup agent install --strict. Not read by the fallow binary.",
    ),
    var(
        "FALLOW_GATE_LOCAL_ONLY",
        COMMIT_GATE,
        None,
        "Commit gate (installed by fallow setup agent install): set to 1 on a project-scope gate to run only the project's own fallow install (node_modules/.bin/fallow or Yarn PnP) and block if it is missing instead of falling back to PATH or npx. Values 0, false, no, or off allow falling back to PATH. Any non-empty value overrides the local-only setting written by fallow setup agent install --local-only. Not read by the fallow binary.",
    ),
];

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashSet;

    use super::{ENVIRONMENT_GROUPS, ENVIRONMENT_VARIABLES};

    /// The maintainer list of environment variables and the registry that
    /// `fallow schema` prints must agree. The variables that the bundled CI
    /// scripts set, and the internal variables that the CLI sets for a
    /// child process, stay out of the registry.
    #[test]
    fn environment_registry_matches_the_maintainer_list() {
        const SET_BY_CI_SCRIPTS: &[&str] = &[
            "FALLOW_CI_FINDINGS",
            "FALLOW_CI_BASELINE",
            "FALLOW_CI_EMPTY_ANALYSIS",
            "FALLOW_CI_EXCLUDE_UNTRACKED_PATHS_FILE",
            "FALLOW_MAX_COMMENTS",
        ];
        const SET_BY_THE_CLI: &[&str] = &[
            "FALLOW_TYPE_AWARE_SCOPE_ROOT",
            "FALLOW_TYPE_AWARE_BASE_SNAPSHOT",
        ];
        let doc = include_str!("../../../../docs/environment-variables.md");
        let registry: FxHashSet<&str> = ENVIRONMENT_VARIABLES
            .iter()
            .map(|variable| variable.name)
            .collect();
        for line in doc.lines() {
            let Some(rest) = line.strip_prefix("| `") else {
                continue;
            };
            let Some((name, _)) = rest.split_once('`') else {
                continue;
            };
            if name == "Variable"
                || SET_BY_CI_SCRIPTS.contains(&name)
                || SET_BY_THE_CLI.contains(&name)
            {
                continue;
            }
            assert!(
                registry.contains(name),
                "{name} is in docs/environment-variables.md but not in the schema registry"
            );
        }
        for name in ["FALLOW_CLOCK_EPOCH", "FALLOW_MCP_MAX_OUTPUT_BYTES"] {
            assert!(
                registry.contains(name),
                "{name} is missing from the registry"
            );
        }
    }

    #[test]
    fn every_variable_has_one_known_group_and_every_group_is_used() {
        for variable in ENVIRONMENT_VARIABLES {
            assert!(
                ENVIRONMENT_GROUPS.contains(&variable.group),
                "{} has the unknown group {}",
                variable.name,
                variable.group
            );
            assert!(
                variable.default.is_none_or(|value| !value.is_empty()),
                "{} has an empty default",
                variable.name
            );
        }
        for group in ENVIRONMENT_GROUPS {
            assert!(
                ENVIRONMENT_VARIABLES
                    .iter()
                    .any(|variable| variable.group == *group),
                "no variable uses the group {group}"
            );
        }
    }

    /// The gate script owns the version floor; the registry repeats it.
    #[test]
    fn gate_min_version_default_matches_the_gate_script() {
        let floor = crate::setup_hooks::FALLOW_GATE_SCRIPT
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("MIN_VERSION=\"${FALLOW_GATE_MIN_VERSION-")
                    .and_then(|value| value.strip_suffix("}\""))
            })
            .expect("the gate script sets a version floor");
        let default = ENVIRONMENT_VARIABLES
            .iter()
            .find(|variable| variable.name == "FALLOW_GATE_MIN_VERSION")
            .and_then(|variable| variable.default);
        assert_eq!(default, Some(floor));
    }
}
