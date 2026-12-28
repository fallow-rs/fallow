# Environment variables

Use environment variables to override defaults without editing a config file or
passing flags. CLI flags take precedence over matching environment variables.
Environment variables take precedence over corresponding config-file fields
unless noted otherwise.

The same user-facing list is emitted as a machine-readable manifest by
`fallow schema` (under `environment_variables`) and by
`fallow schema --cli-reference`, so agents and tooling can
discover these without parsing this page. Variables set by the bundled CI
integrations rather than by users (such as `FALLOW_MAX_COMMENTS`) are
documented here for completeness but stay out of the manifest.

## Output

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_FORMAT` | Default output format (`json`, `human`, `sarif`, `compact`, `markdown`, `codeclimate`, `gitlab-codequality`, `pr-comment-github`, `pr-comment-gitlab`, `review-github`, `review-gitlab`, `badge`, `github-annotations`, `github-summary`). The `--format` flag overrides it. | `human` | `FALLOW_FORMAT=json` |
| `FALLOW_QUIET` | Set to `1` or `true` to suppress progress output. The `--quiet` flag overrides it. Like `--quiet`, it also hides the stderr warnings that repeat a `workspace_diagnostics[]` entry. An explicit `RUST_LOG` shows them again. | unset (off) | `FALLOW_QUIET=1` |
| `FALLOW_SUGGESTIONS` | Set to `off`/`0`/`false`/`no`/`disabled` to suppress the `next_steps[]` array in JSON output and the human `Next:` line. Useful for CI consumers that snapshot-diff raw `--format json`. With suggestions off, fallow also starts no `git` probe for the next steps. | `on` | `FALLOW_SUGGESTIONS=off` |
| `FALLOW_CLAUDE_CODE_HINT` | Set to `off`/`0`/`false`/`no`/`disabled` to suppress the Claude Code plugin hint. Fallow writes one `<claude-code-hint />` line to stderr only when all of these are true: a Claude Code session marker (`CLAUDECODE` or `CLAUDE_CODE_CHILD_SESSION`) is set, the output format is `human`, `--quiet` is off, the run is not in CI, `FALLOW_SUGGESTIONS` is not off, and the project has no Fallow plugin or skill for Claude Code. Claude Code shows the install prompt only for plugins in an official marketplace. | unset (on) | `FALLOW_CLAUDE_CODE_HINT=off` |
| `FALLOW_UPDATE_CHECK` | Set to `off`/`0`/`false`/`disabled`/`no` to disable the human-TTY upgrade nudge and its background version check. | unset (on) | `FALLOW_UPDATE_CHECK=off` |

## Caching

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_CACHE_DIR` | Directory for fallow's persistent analysis cache. The CLI, the language server, the MCP server and the Node bindings read it. It wins over the `cache.dir` config field, and `--no-cache` turns the cache off. Relative paths resolve from the project root. | `.fallow` | `FALLOW_CACHE_DIR=.cache/fallow` |
| `FALLOW_CACHE_MAX_SIZE` | Extraction cache size cap in megabytes. The CLI, the language server, the MCP server and the Node bindings read it. It wins over the `cache.maxSizeMb` config field. | `256` | `FALLOW_CACHE_MAX_SIZE=512` |
| `FALLOW_PACKAGE_BASELINES` | Set to `false`, `0`, `no` or `off` (in any case) to ignore `workspaces.changedSince` for every run of the process, like `--no-package-baselines`. Other values keep the map. The CLI, the language server, the MCP server and the Node bindings read it. | unset | `FALLOW_PACKAGE_BASELINES=false` |
| `FALLOW_MAX_FILE_SIZE` | Per-file size ceiling in megabytes for source discovery; `0` means no limit. The `--max-file-size` flag overrides it. | `5` | `FALLOW_MAX_FILE_SIZE=10` |
| `FALLOW_EXTENDS_TIMEOUT_SECS` | Timeout in seconds after a host explicitly permits `https://` config inheritance. This does not enable remote extends; use `--allow-remote-extends` or the typed library option. | `5` | `FALLOW_EXTENDS_TIMEOUT_SECS=15` |
| `FALLOW_CODE_CONFIG` | Execution policy for JavaScript and TypeScript code configs (`fallow.config.{ts,mts,js,mjs}`): `allow` or `deny`. The `--code-config` flag overrides it on the CLI. When unset, the CLI skips discovered code configs with a notice and refuses an explicit `--config` code path; the MCP server defaults to `deny`. The language server, Node API, and Rust API do not read this variable. | unset (`deny` on MCP) | `FALLOW_CODE_CONFIG=allow` |

### One cache directory for several projects

A relative `FALLOW_CACHE_DIR`, `cache.dir` and the default `.fallow` resolve
inside each project root. An absolute `FALLOW_CACHE_DIR` outside the root is
one directory for every project. A `cache.dir` in a config file must stay
inside the project, because the config file can come from the analyzed
repository: fallow ignores a value outside the root with a warning. The hosts
use an absolute `FALLOW_CACHE_DIR` in these ways:

- The CLI, the MCP server and the Node bindings write `cache.bin` and
  `graph-cache.bin` directly into the directory. The parse cache keys on paths
  relative to the root, so a CI job still gets parse cache hits when the
  checkout path changes. The graph cache belongs to one root path and is
  built again after a path change. One directory holds the cache of one
  project. When two projects use the same directory, each run replaces the
  cache of the other project.
- The duplication detector writes its token cache into the subdirectory
  `cache/duplication-tokens-v<N>`, where `<N>` is the version of the format.
  Sharded `cache-00.bin` through `cache-31.bin` files hold the tokens of the
  selected mode. `exact-copies-00.bin` through `exact-copies-31.bin` hold
  the tokens of the exact comparison and exist only for `structural` mode.
  A project below `duplication.minCorpusSizeForTokenCache` files has no token
  cache. `FALLOW_CACHE_MAX_SIZE` applies only to the parse cache.
- The language server writes into one subdirectory for each project root. The
  subdirectory name is the folder name of the root and a hash of the full
  root path, for example `web-3f2a9c1d8e7b6a50`. Two editor windows on two
  projects can thus share one `FALLOW_CACHE_DIR` and keep both caches.

`fallow audit` analyzes the base commit in a temporary worktree. With an
absolute cache directory, the base run and the head run share the parse cache,
which helps because most files are the same. The graph cache belongs to one
root, so the two runs can replace the graph cache of each other.

## Production mode

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_PRODUCTION` | Override production mode for all analyses (`true`/`false`/`1`/`0`/`yes`/`no`/`on`/`off`). | unset | `FALLOW_PRODUCTION=true` |
| `FALLOW_PRODUCTION_DEAD_CODE` | Override production mode for dead-code analysis only. | unset | `FALLOW_PRODUCTION_DEAD_CODE=false` |
| `FALLOW_PRODUCTION_HEALTH` | Override production mode for health analysis only. | unset | `FALLOW_PRODUCTION_HEALTH=true` |
| `FALLOW_PRODUCTION_DUPLICATION` | Override production mode for duplication analysis only. | unset | `FALLOW_PRODUCTION_DUPLICATION=false` |

The CLI checks `--production` or `--no-production` first, then the variable
for the analysis, then `FALLOW_PRODUCTION`, then the `production` config field.
For example, `FALLOW_PRODUCTION=0` overrides `production: true`, and an explicit
`--production` overrides both.

These commands read the variables.

- The bare `fallow` run, `audit`, `dead-code`, `architecture`, `duplication`,
  `health`, `fix`, `watch`, `viz`, `flags` and `inspect`.
- `project info` (except `--affected-tests`, which needs test files),
  `project workspaces`, `project boundaries` and `project suppressions`.
- `trace FILE:SYMBOL`, `trace --path`, `trace error` and `trace --dependency`.
- `coverage analyze`, `coverage upload-inventory` and
  `coverage upload-static-findings`.
- `config baselines prune`, `config rule-pack test`, `config plugins` and
  `config show --resolved` for the selected analysis.
- `mutation` (including `--plan`), `mutation test-run` and `mutation verify-tests`.
  Production mode can exclude changed test files and change the exit code of
  `mutation verify-tests`.

MCP uses the same order on the corresponding routes. A `production` parameter
of `false` has the effect of `--no-production`, including on `coverage` with
`kind = cloud-context`. The `mutation` plan accepts the same
parameter for JavaScript and TypeScript projects. The Rust API and Node bindings
use explicit options and config. The language server uses the
`fallow.production` editor setting.

## Licensing

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_LICENSE` | License JWT (full string) for Fallow Cloud, the paid product; intended for shared CI runners. | unset | `FALLOW_LICENSE=eyJhbGci...` |
| `FALLOW_LICENSE_PATH` | File path containing the license JWT. | unset | `FALLOW_LICENSE_PATH=/etc/fallow/license.jwt` |
| `FALLOW_LICENSE_SKEW_TOLERANCE_SECONDS` | Clock-skew tolerance applied to the license JWT's `iat` claim. Unset/empty/invalid values fall back to the default. | `86400` | `FALLOW_LICENSE_SKEW_TOLERANCE_SECONDS=3600` |

## Audit & impact

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_AUDIT_BASE` | Pins the `fallow audit` comparison base ref when no `--base`/`--changed-since` is passed. Audit compares with the merge base of this ref and `HEAD`. The MCP `audit` and `decision_surface` tools and the audit of the Rust API read it when the call names no base, before the detected base. A malformed value is a hard error. | auto-detected | `FALLOW_AUDIT_BASE=upstream/main` |
| `FALLOW_AUDIT_CACHE_MAX_AGE_DAYS` | GC threshold in days for reusable audit base-snapshot caches and for the base-snapshot files in the project cache directory (audit also keeps only the newest 32 of those files); `0` disables the age-based sweep. Wins over the `audit.cacheMaxAgeDays` config field; invalid values log a warning and fall back to config / default. The first audit sweep in each hour also reclaims abandoned cache entries minted under other repo identities (deleted or moved repos, other git worktrees) once they age past this threshold; entries whose recorded owner root still exists are skipped and stay governed by that repo's own setting, so its `0` (never sweep) cannot be defeated from the outside. `fallow config cache prune` applies the same policy on demand and reports per-entry decisions; its `--max-age-days` flag overrides this variable for one invocation. | `30` | `FALLOW_AUDIT_CACHE_MAX_AGE_DAYS=7` |
| `FALLOW_AUDIT_CACHE_MAX_SIZE_MB` | Size cap in MiB for the reusable audit base-snapshot caches of one repository. After the age-based sweep, audit keeps the most recently used entries of the repository that fit the cap and removes the others with the `over-capacity` reason. The entry of the current run always stays, and entries of other repositories never count. Each entry records its size in a `.size` sidecar when audit builds it. `0` disables the size cap. Wins over the `audit.cacheMaxSizeMb` config field; invalid values log a warning and fall back to config / default. The `--max-size-mb` flag of `fallow config cache prune` overrides this variable for one invocation. | `10240` | `FALLOW_AUDIT_CACHE_MAX_SIZE_MB=2048` |
| `FALLOW_IMPACT_STORE_MAX_AGE_DAYS` | Expiry threshold in days for per-project `fallow project impact` stores. An expired store keeps an explicit enable, disable or declined opt-in and loses its history. Unset/`0` keeps every store forever. | unset | `FALLOW_IMPACT_STORE_MAX_AGE_DAYS=90` |
| `FALLOW_CLOCK_EPOCH` | Reference instant, in unix seconds, that the run measures commit recency and ownership staleness against. Fallow otherwise reads HEAD's committer timestamp, so two runs over one commit already agree; set this to compare two checkouts against one fixed instant, or to pin churn-derived numbers in a project whose history is imported with `--churn-file` rather than read from git. An empty or non-numeric value is ignored with a warning. | HEAD committer timestamp | `FALLOW_CLOCK_EPOCH=1788782400` |

## Runtime coverage

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_COVERAGE` | Path to Istanbul coverage data (`coverage-final.json`) for accurate per-function CRAP scores. The `--coverage` flag overrides it; it wins over the `health.coverage` config field. Honored by the `health`, bare `fallow`, `audit`, and `viz` CLI commands and by MCP `audit` and `analyze` with `kind: "health"`, where the explicit `coverage` parameter overrides it. `viz` reads it through the same precedence and has no coverage flag of its own. | unset | `FALLOW_COVERAGE=coverage/coverage-final.json` |
| `FALLOW_COVERAGE_ROOT` | Absolute coverage-data path prefix for rebasing Istanbul paths in CI or containers. The `--coverage-root` flag overrides it; it wins over the `health.coverageRoot` config field. Honored by the `health`, bare `fallow`, `audit`, and `viz` CLI commands and by MCP `audit` and `analyze` with `kind: "health"`, where the explicit `coverage_root` parameter overrides it. `viz` reads it through the same precedence and has no coverage flag of its own. | unset | `FALLOW_COVERAGE_ROOT=/ci/workspace` |
| `FALLOW_COV_BIN` | Explicit path override for the `fallow-cov` runtime-coverage sidecar binary. | discovered | `FALLOW_COV_BIN=/usr/local/bin/fallow-cov` |
| `FALLOW_COV_BINARY_PATH` | Secondary path override for the sidecar, checked after `FALLOW_COV_BIN` (air-gapped installs, distro-packaged sidecars, shared Docker images). | discovered | `FALLOW_COV_BINARY_PATH=/opt/fallow/fallow-cov` |
| `FALLOW_TYPE_AWARE` | Enable or disable TypeScript semantic (type-aware) analysis for the run. Accepts `true`/`false`/`1`/`0`/`yes`/`no`/`on`/`off`, without case and outer spaces. Sits mid-chain in the precedence: the `--type-aware`/`--no-type-aware` CLI flags win over it, and it wins over the `audit.typeAware` config field, which wins over `typeAware.enabled`. Each CLI command that reads type-aware settings (`dead-code`, `health`, bare `fallow`, `audit`, `inspect`, `fix`, `watch`) stops with exit code 2 for another value or for a value that is not valid UTF-8, also when a flag decides the setting. The MCP server, Node and Rust APIs reject invalid values. `fallow doctor` reports it as a failed `type-aware` check. The language server does not read it. | unset | `FALLOW_TYPE_AWARE=false` |
| `FALLOW_TYPE_AWARE_BACKEND` | Experimental. Selects the type-checker backend of the semantic sidecar. `typescript-go` is the default. `tsrs` uses the Rust port of the TypeScript 7 checker and needs a `tsrs` version in one of the `supported_ranges` of `crates/engine/type-aware-protocol.json`, installed where `fallow-type-aware` can resolve it. An unknown value makes the type-aware pass unavailable, and `type-aware status` names the known values. | `typescript-go` | `FALLOW_TYPE_AWARE_BACKEND=tsrs` |
| `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE` | Set to `true`, `1`, `yes`, or `on` (without case and outer spaces) to let trusted type-aware runs on `tsrs` execute TypeScript content mappers (`runExternalCode`, for example `@vue/content-mapper`). Disabled by default. Never configurable from repository config files (`.fallowrc.json`, `fallow.toml`, `fallow.config.ts`, `package.json`) and never exposed as an MCP tool parameter. Non-`tsrs` backends ignore it. `--type-aware-run-external-code` overrides a falsy value on the CLI. `fallow mutation --typecheck` honors this variable (env-only, no CLI flag). MCP, LSP, Node, and Rust API hosts inherit this variable for every trusted root they analyze; VS Code strips it in Restricted Mode and restarts the language server when Workspace Trust is granted. Commands that read type-aware settings exit with code 2 on an invalid or non-UTF-8 value, `fallow doctor` reports it as a failed `type-aware` check, and commands that read no type-aware setting (such as `duplication`) ignore it. | `false` | `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE=1` |
| `FALLOW_TYPE_AWARE_BIN` | Trusted executable override for the TypeScript semantic refinement sidecar used by `dead-code --type-aware`. Relative paths resolve from the caller's working directory before `--root` is applied. Fallow intentionally does not search project `node_modules` or `PATH`. The `fallow` npm launcher sets this itself when a version-matched `fallow-type-aware` npm package is installed, marking that wiring with the internal `FALLOW_TYPE_AWARE_BIN_SOURCE=npm-wrapper` variable so `type-aware status` reports `npm-wrapper` instead of `environment-override`. On macOS and Linux, a binary from Homebrew, `cargo install`, or a release archive needs this variable to use a global companion: `FALLOW_TYPE_AWARE_BIN="$(npm prefix --global)/bin/fallow-type-aware"`. Set it in the environment that starts Fallow, for example the shell profile or the editor process. | sibling of active Fallow executable | `FALLOW_TYPE_AWARE_BIN=./node_modules/.bin/fallow-type-aware` |
| `FALLOW_TYPE_AWARE_PROJECTS` | The TypeScript project configs of type-aware analysis, separated by the path separator of the platform (`:` on macOS and Linux, `;` on Windows). An explicit project list wins over it, and it wins over `typeAware.projects`. The CLI, MCP server, Node and Rust APIs read it. | unset | `FALLOW_TYPE_AWARE_PROJECTS=tsconfig.app.json:tsconfig.lib.json` |
| `FALLOW_TYPE_AWARE_REQUIRE` | The completeness policy of type-aware analysis: `best-effort` or `complete`. An explicit policy wins over it, and it wins over `typeAware.require`. The CLI, MCP server, Node and Rust APIs read it. A CLI command that reads type-aware settings stops with exit code 2 for another value, and `fallow doctor` reports it as a failed `type-aware` check. | unset | `FALLOW_TYPE_AWARE_REQUIRE=complete` |
| `FALLOW_TYPE_AWARE_SCOPE_ROOT` | Internal. The CLI sets it for the type-aware companion process. It names the directory that the companion may read files from: the Git work tree of the project root, or the project root itself (see `crates/io/src/read_scope.rs`). The companion accepts it only when it is the root or a directory above the root. Users do not set it, and the CLI replaces a value from the environment. | set by the CLI | not applicable |
| `FALLOW_TYPE_AWARE_BASE_SNAPSHOT` | Internal. The CLI sets it for the type-aware companion process only when the project root is inside an audit base snapshot. The value is JSON with two parts. `links` lists each `node_modules` or generated-context directory of the snapshot with the checkout directory that it links to. It also lists each workspace package directory of the snapshot that links an ignored checkout path, such as `packages/lib/dist`, with that checkout package directory. `tree` is the directory of the snapshot that stands for the read scope base of the checkout, with that base. The snapshot looks like a checkout of the base commit with its dependencies installed. When a `node_modules` directory of the checkout holds a link to a workspace package, the snapshot gets a real directory with one link for each entry. A workspace package links to the package in the snapshot, and each other entry links to the checkout entry. A workspace package that only the head adds gets no entry. The companion reads the checkout paths of `links`. It maps a resolved path below such a checkout path back to its path in the snapshot when the snapshot path resolves to the same file. It maps another resolved path of the checkout to the file at the same relative path in the snapshot, which is the base version. The companion refuses a path outside the snapshot, outside the checkout paths of `links` and outside the directories of the compiler and its library files. Users do not set it, and the CLI replaces a value from the environment. | set by the CLI | not applicable |
| `FALLOW_TYPE_AWARE_TIMEOUT_SECS` | Wall clock in seconds allowed for one semantic sidecar request. A semantic query scans the whole TypeScript program, so a very large program (or a slower sidecar transport, such as the named pipe used on Windows) can need more than the default. Unset, `0`, or a non-numeric value keeps the default. When the request does exceed the limit and `typeAware.require` is `best-effort`, the run continues with the conservative syntactic findings instead of failing. | `120` | `FALLOW_TYPE_AWARE_TIMEOUT_SECS=600` |
| `FALLOW_RUNTIME_COVERAGE_SOURCE` | Set to `cloud` to select cloud runtime coverage in `fallow coverage analyze` without passing `--cloud`. | local | `FALLOW_RUNTIME_COVERAGE_SOURCE=cloud` |

## Cloud API

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_API_URL` | Base URL override for Fallow Cloud API calls (license refresh, trial, coverage uploads). Trailing slashes are trimmed. | `https://api.fallow.cloud` | `FALLOW_API_URL=https://staging.fallow.cloud` |
| `FALLOW_API_KEY` | Fallow Cloud bearer token for coverage upload commands, and the fallback bearer for fallow license refresh when the stored license JWT is missing or too stale. | unset | `FALLOW_API_KEY=fk_live_...` |
| `FALLOW_API_RETRIES` | Maximum HTTP attempts for review-comment reconciliation API calls and for each Fallow Cloud upload (`coverage upload-inventory`, `upload-static-findings`, `upload-test-intelligence`, `upload-source-maps`). `1` turns off the retry. See `fallow coverage upload-inventory --help` for the failures that each upload retries. | `3` | `FALLOW_API_RETRIES=5` |
| `FALLOW_API_RETRY_DELAY` | Delay in seconds before the first HTTP retry. Review-comment calls use it as a floor and override it with `Retry-After` on 429. A Fallow Cloud upload doubles it for each later retry and uses a valid `Retry-After` in its place. Each delay is capped at 60 seconds. | `2` | `FALLOW_API_RETRY_DELAY=5` |
| `FALLOW_CA_BUNDLE` | Path to a PEM certificate bundle for Fallow Cloud and provider HTTP calls; replaces the default WebPKI roots. Relative paths resolve from the process cwd. | unset | `FALLOW_CA_BUNDLE=/etc/ssl/corp-bundle.pem` |
| `FALLOW_CREDENTIAL_STORE` | Credential store for the key that `fallow cloud login` writes: `auto` (the OS keychain, else `~/.config/fallow/credentials`), `file` (the credentials file only) or `none` (fallow reads and writes no stored key). | `auto` | `FALLOW_CREDENTIAL_STORE=file` |
| `FALLOW_REPO` | `owner/repo` fallback for `fallow coverage analyze --cloud` when `--repo` is not passed (otherwise parsed from the git origin remote). | git origin | `FALLOW_REPO=acme/widgets` |

## Change-scope & diff

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_CHANGED_SINCE` | git ref that scopes file discovery for analysis tools (MCP server). A ref that does not resolve does not fail the call: the analysis runs at full scope and `request_outcomes["changed-since"]` states the reason. `project_info` and `list_boundaries` carry no `request_outcomes`, so these two still fail on a bad ref. The `audit` and `decision_surface` tools use the `base` parameter, then `FALLOW_AUDIT_BASE`, then the detected base, and read this variable only when they detect no base. | unset | `FALLOW_CHANGED_SINCE=origin/main` |
| `FALLOW_DIFF_FILE` | Path to a unified diff that scopes all findings by changed line (MCP server). A file that cannot be read or placed does not fail the call: the analysis runs at full scope and `request_outcomes["diff-filter"]` states the reason, on the CLI route and the typed route alike. | unset | `FALLOW_DIFF_FILE=/tmp/pr.diff` |
| `FALLOW_DIFF_CONTEXT` | Line radius around changed diff lines when scoping findings to a diff in the review/PR-comment formats. | `3` | `FALLOW_DIFF_CONTEXT=5` |
| `FALLOW_ROOT` | Project root used by the `review-github`/`review-gitlab` renderers to read source for suggestion blocks, and for the note that replaces one on a finding carrying `reachability_caveats[]`. It does not follow `--root`, so set it alongside `--root` when rendering review formats outside the bundled CI integrations; without it a `--root` run renders neither the block nor the note. | working directory | `FALLOW_ROOT=/workspace/repo` |
| `FALLOW_CI_FINDINGS` | Private JSON analysis setting from the Action input `findings-gate` or GitLab variable `FALLOW_FINDINGS_GATE`. Use `--no-findings-gate` on the CLI to disable default gates in any format. Explicit gates stay active. | unset | `FALLOW_CI_FINDINGS=true` |
| `FALLOW_CI_BASELINE` | With `FALLOW_CI_FINDINGS` set, a combined run or audit loads the sections of this file for the selected analyses. | unset | `FALLOW_CI_BASELINE=baseline.json` |
| `FALLOW_CI_EMPTY_ANALYSIS` | With `FALLOW_CI_FINDINGS` set, require at least one source file in the analysis. The `empty-analysis` gate follows `--report-only`. | `false` | `FALLOW_CI_EMPTY_ANALYSIS=true` |
| `FALLOW_CI_EXCLUDE_UNTRACKED_PATHS_FILE` | With `FALLOW_CI_FINDINGS` set, path to a regular file that lists absolute paths of allowlisted Action output artifacts. Fallow excludes only those exact untracked files from changed-file discovery. Tracked changes and user files stay included. | unset | `FALLOW_CI_EXCLUDE_UNTRACKED_PATHS_FILE=/tmp/fallow-scope/action-artifacts.XXXXXX` |
| `FALLOW_MAX_COMMENTS` | Maximum number of inline review comments emitted by `review-github`/`review-gitlab`. CI-integration plumbing: the bundled GitHub Action sets it from its `max-comments` input and the GitLab template wires it through its job configuration, so you normally tune those surfaces instead of exporting this variable yourself. Sticky summary comments are not counted against this limit. | `50` | `FALLOW_MAX_COMMENTS=30` |
| `FALLOW_SUMMARY_SCOPE` | Summary scope for `pr-comment-github`/`pr-comment-gitlab`: `all` keeps project-level dependency/catalog/override findings outside the diff filter; `diff` applies the diff filter to them too. | `all` | `FALLOW_SUMMARY_SCOPE=diff` |
| `FALLOW_PR_COMMENT_LAYOUT` | Sticky PR comment layout: `default`, `compact`, `gate-only`, or `details`. Useful when teams prefer provider-native checks and want less Markdown in the PR conversation. | `default` | `FALLOW_PR_COMMENT_LAYOUT=gate-only` |
| `FALLOW_CONSOLIDATED_STATUS` | When `fallow ci post-check-run --split-gates` is used, truthy values add one aggregate `Fallow` check alongside the per-gate checks. | unset (off) | `FALLOW_CONSOLIDATED_STATUS=1` |
| `FALLOW_REVIEW_GUIDANCE` | Set to a truthy value (`1`/`true`/`yes`/`on`) to append collapsed guidance blocks to `review-github`/`review-gitlab` inline comment bodies. | unset (off) | `FALLOW_REVIEW_GUIDANCE=true` |
| `FALLOW_REVIEW_ID` | Stable identifier used to isolate inline comments when multiple Fallow review jobs target the same PR/MR. Accepts 1-64 ASCII letters, digits, dots, underscores, or hyphens. | unset (unscoped) | `FALLOW_REVIEW_ID=frontend` |
| `FALLOW_BOT_LOGIN` | Explicitly allowlisted posting username for Fallow-owned finding roots, resolution replies, and the sticky PR/MR comment of `ci post-pr-comment`. When set, ownership is narrowed to that exact username (an empty or whitespace-only value matches nobody). When unset, GitHub uses provider-native bot metadata, while GitLab also matches notes to the authenticated token owner returned by its current-user API. For the sticky comment on GitHub, an unset value also matches the login that `GET /user` returns for the token; `GITHUB_TOKEN` and app tokens cannot read it, so only bot metadata applies to them. This is an authorship control, not a lifecycle or deduplication token. | unset | `FALLOW_BOT_LOGIN=fallow-bot` |

## Agent / MCP

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_TIMEOUT_SECS` | MCP server tool timeout in seconds. Raise it for long runs like production coverage on large dumps. A call that runs as an MCP task has a default of 1800. | `120` | `FALLOW_TIMEOUT_SECS=300` |
| `FALLOW_MCP_MAX_OUTPUT_BYTES` | MCP server response cap in bytes for each tool call. A response over the cap is refused with `FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT` and a `narrow` list of the parameters that make the output smaller. A value that is not a positive integer gives the default. The highest value is 16 MiB (`16777216`), or `4000000` (minimum `1024`) for `code_execute`. The `max_output_bytes` parameter of a call can only lower this cap. | `1000000` | `FALLOW_MCP_MAX_OUTPUT_BYTES=4000000` |
| `FALLOW_MCP_ALLOW_ANY_ROOT` | MCP server: set to `1` or `true` to accept a `root` outside the allowed directories. By default, the server accepts a `root` only inside a root that the MCP client declares, or inside the working directory of the server when the client declares no root. A call without `root` uses the working directory and gets the same check. A call with another `root` fails with `FALLOW_MCP_ROOT_OUTSIDE_SCOPE`. When the client declares roots that the server cannot read, the call fails with `FALLOW_MCP_CLIENT_ROOTS_UNAVAILABLE`. Set this variable only when you analyze a sibling directory on purpose. | unset (off) | `FALLOW_MCP_ALLOW_ANY_ROOT=1` |
| `FALLOW_MCP_ALLOW_REMOTE_EXTENDS` | MCP server: set to `1` or `true` to allow tool calls and Code Mode host calls to enable `allow_remote_extends: true`. Without it, any call that sets `allow_remote_extends: true` fails with `FALLOW_MCP_REMOTE_EXTENDS_DISABLED` before any network request. Setting this variable permits the call parameter; it does not enable remote extends on its own. | unset (off) | `FALLOW_MCP_ALLOW_REMOTE_EXTENDS=1` |
| `FALLOW_MCP_SKILLS` | MCP server: set to `0`, `false`, `off` or `no` to stop serving the `fallow` and `fallow-setup` skills through the MCP skills extension. `fallow setup agent install` writes `off` into the MCP entry when it also installs the skills on disk, so a client does not show each skill twice. | on | `FALLOW_MCP_SKILLS=off` |
| `FALLOW_MCP_WARM_SESSION` | MCP server: set to `0`, `false`, `off` or `no` to stop typed tool calls from keeping parsed modules in memory between calls. With the store on, a call on an unchanged file list does no parse work. The store keeps at most 4 file lists and about 512 MiB of parsed modules. The memory is an estimate of 12 bytes for each source byte, so a project with more than about 40 MiB of source is not kept. This is a temporary opt-out: it goes away when the store is stable. | on | `FALLOW_MCP_WARM_SESSION=0` |
| `FALLOW_MCP_READ_ONLY` | MCP server: set to `1` or `true` (`0` or `false` disables) to remove write tools (`fix_apply` and `feedback`) from `tools/list`, server instructions, direct calls, and `code_execute`. Equivalent to `--read-only`. An invalid value exits with code 2 at startup. | unset (off) | `FALLOW_MCP_READ_ONLY=1` |
| `FALLOW_MCP_TOOLSETS` | MCP server: comma-separated list of toolsets (`all`, `analysis`, `trace`, `fix`, `introspection`, `mutation`, `similar`, `coverage`, `composition`, `feedback`) or individual tool names to expose. Toolset names take precedence over matching tool names (`trace` enables both `inspect` and `trace`). Equivalent to `--toolsets <csv>`; the CLI flag overrides this variable. Unknown names or an empty tool set exit with code 2 at startup. | unset (all tools) | `FALLOW_MCP_TOOLSETS=analysis,trace` |
| `FALLOW_AGENT_SOURCE` | Normalized agent vendor for telemetry classification (e.g. `claude_code`, `codex`, `grok_build`). Only read when telemetry is on. | unset | `FALLOW_AGENT_SOURCE=claude_code` |
| `FALLOW_INTEGRATION_SURFACE` | Telemetry `integration_surface` override for non-CLI surfaces (`mcp`/`lsp`/`vscode`/`napi`/`programmatic`). Set by the MCP server on the CLI it spawns. | auto-derived | `FALLOW_INTEGRATION_SURFACE=mcp` |
| `FALLOW_MCP_TOOL` | Telemetry `mcp_tool` dimension, validated against the MCP tool-name allowlist. Set by the MCP server alongside `FALLOW_INTEGRATION_SURFACE=mcp`. | unset | `FALLOW_MCP_TOOL=check_health` |

## Agent gate

The agent gate script that `fallow setup agent install` writes reads these variables. The fallow binary does not read them. See [backwards-compatibility.md](backwards-compatibility.md).

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_GATE_REPORT` | Path of the full JSON report that the gate writes on a block. A relative path resolves against the audited tree. | `.fallow/gate-report.json` | `FALLOW_GATE_REPORT=/tmp/gate.json` |
| `FALLOW_GATE_OUTPUT` | Set to `json` to print the full JSON report on stderr instead of the compact block message. | unset (compact message) | `FALLOW_GATE_OUTPUT=json` |
| `FALLOW_GATE_MIN_VERSION` | Lowest fallow version that the gate accepts. Set it to the empty string to disable the check. | `2.85.0` | `FALLOW_GATE_MIN_VERSION=` |
| `FALLOW_GATE_DEBUG` | Set to a non-empty value to log each command that the gate skips because it is not a git commit or push. | unset (off) | `FALLOW_GATE_DEBUG=1` |
| `FALLOW_GATE_STRICT` | Set to `1` to block a git commit or push when the gate cannot run the audit, for example when it finds no fallow binary. The values `0`, `false`, `no` and `off` (in any letter case) keep the default. Any other non-empty value turns on strict mode. A non-empty value overrides the strict mode that `fallow setup agent install --strict` wrote into the gate script. An empty or unset variable uses the value of the script. A fresh clone without an install of the project dependencies then blocks, and the block message names the install step. The first commit of a repository with no commit also blocks, because the audit finds no base branch. | unset (the value of the gate script; fail open without `--strict`) | `FALLOW_GATE_STRICT=1` |
| `FALLOW_GATE_LOCAL_ONLY` | Set to `1` on a project-scope gate to run only the project's own fallow (`node_modules/.bin/fallow` or Yarn PnP) and block with exit 2 when it is missing instead of falling back to `PATH` or `npx`. The values `0`, `false`, `no` and `off` (in any letter case) allow falling back to `PATH`. Any other non-empty value turns on local-only mode. A non-empty value overrides the setting that `fallow setup agent install --local-only` or `fallow setup hooks install --target agent --local-only` wrote into the gate script. An empty or unset variable uses the value of the script. `jq` stays allowed as a JSON reader. | unset (the value of the gate script; `PATH` fallback allowed without `--local-only`) | `FALLOW_GATE_LOCAL_ONLY=1` |

## Editor

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_LSP_REUSE_SESSION` | Language server: set to `0`, `false`, `off` or `no` to load a new project session on each analysis run. By default the server keeps one session for each project root between saves and parses only the changed files. | unset (on) | `FALLOW_LSP_REUSE_SESSION=0` |

## Telemetry

Telemetry is opt-in and off by default. See [telemetry.md](telemetry.md) for the full payload contract.

| Variable | Description | Default | Example |
| --- | --- | --- | --- |
| `FALLOW_TELEMETRY` | Telemetry mode: `off`, `on`, or `inspect` (print the payload to stderr without sending). Any other value that is not empty counts as `off`. Wins over the user config file. | `off` | `FALLOW_TELEMETRY=inspect` |
| `FALLOW_TELEMETRY_DISABLED` | Admin/fleet kill switch: any value except empty, `0`, `false`, `no` or `off` hard-disables telemetry and refuses `fallow telemetry enable`. | unset | `FALLOW_TELEMETRY_DISABLED=1` |
| `FALLOW_TELEMETRY_DEBUG` | Truthy values alias `FALLOW_TELEMETRY=inspect`. | unset | `FALLOW_TELEMETRY_DEBUG=1` |
| `DO_NOT_TRACK` | Top-precedence telemetry kill switch ([consoledonottrack.com](https://consoledonottrack.com) convention): any value except empty, `0`, `false`, `no` or `off` disables telemetry. | unset | `DO_NOT_TRACK=1` |

## Internal markers

Fallow sets the following variables itself (telemetry sentinels, error markers, test/probe gates, and bundled-CI plumbing); they are not user knobs and you should not set them: `FALLOW_SIMILAR_CODE_PROVIDER` (the `fallow` npm launcher passes the binary of the exact-version `fallow-similar-code` package; Fallow uses it only after it verifies the Ed25519 signature against the release key), `FALLOW_GITLAB_BASE_SHA`, `FALLOW_GITLAB_START_SHA`, `FALLOW_GITLAB_HEAD_SHA`, `FALLOW_COMMENT_ID`, `FALLOW_DIFF_FILTER` (set by the bundled Action/CI scripts), `FALLOW_PR_COMMENT_ENVELOPE_FILE`, `FALLOW_PR_DECISION_FILE`, `FALLOW_PR_DETAILS_FILE`, `FALLOW_GATE_SCRIPT`, `FALLOW_GATE_POSIX_SUFFIX`, `FALLOW_GATE_WINDOWS_SUFFIX`, `FALLOW_MUTUALLY_EXCLUSIVE_SCOPE`, `FALLOW_NODE_ERROR`, `FALLOW_CONFIG_LOAD_FAILED`, `FALLOW_CWD_UNAVAILABLE`, `FALLOW_CHANGED_FILES_FAILED`, `FALLOW_CHANGED_WORKSPACES_FAILED`, `FALLOW_DEAD_CODE_FAILED`, `FALLOW_THREAD_POOL_INIT_FAILED`, `FALLOW_INVALID_CONFIG_PATH`, `FALLOW_INVALID_COVERAGE_PATH`, `FALLOW_INVALID_COVERAGE_ROOT`, `FALLOW_INVALID_DIFF_FILE`, `FALLOW_INVALID_ROOT`, `FALLOW_INVALID_THREADS`, `FALLOW_INVALID_WORKSPACE_PATTERN`, `FALLOW_WORKSPACE_PATTERN_UNMATCHED`, `FALLOW_WORKSPACE_SCOPE_EMPTY`, `FALLOW_WORKSPACES_NOT_FOUND`, `FALLOW_GENERIC_ATTR_PROBE`, `FALLOW_DUPLICATION_ROLLING`, `FALLOW_OUTPUT_VARIANTS`, `FALLOW_STUB_MODE`, `FALLOW_TEST_SIGNAL_HELPER`, `FALLOW_MUTATION_E2E_REQUIRED` (see [quality-gates.md](development/quality-gates.md)), `FALLOW_RAYON_STACK_PROBE_CHILD`, and `FALLOW_PROGRAMMATIC_SHARED_DIFF_CHILD`.
