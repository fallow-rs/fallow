# Fallow for VS Code

Keep TypeScript and JavaScript codebases clean in your editor. Real-time diagnostics for dead code, duplication, architecture rule violations, import cycles, complexity hotspots, and styling drift, with optional production coverage via Fallow Cloud. Powered by [fallow](https://fallow.tools/docs/).

## Features

- **Real-time diagnostics** via the fallow LSP server: unused files, exports, types, dependencies, enum/class members, unresolved imports, unlisted deps, duplicate exports, circular dependencies, and code duplication
- **Component health hints** (opt-in): when you turn on the `prop-drilling`, `thin-wrapper` or `duplicate-prop-shape` rule in your Fallow config, each finding shows as a hint on the component and in the sidebar tree. The hints do not add to the finding count.
- **Config pattern checks**: an `ignoreDependencies` glob or an `ignoreFindings` pattern that matched nothing gets an information diagnostic on its entry in the config file (`.fallowrc.json`, `.fallowrc.jsonc`, `fallow.toml`, `.fallow.toml`, or the file in the `extends` chain that declares the list)
- **Quick-fix code actions**: remove unused exports, delete unused files
- **Refactor code actions**: extract duplicate code into a shared function
- **Code Lens**: the number of importing files above each used export declaration, with click-to-navigate (opens Peek References panel)
- **Hover information**: export usage status, unused status, and duplicate block locations
- **Tree views**: browse unused code by rule and duplication by clone family in the sidebar
- **Health view**: project health score and grade, complexity findings (click to open `file:line`), plus churn-and-complexity hotspot candidates and refactoring candidates (framed as heuristics to verify, not facts). Runs a separate `fallow health` analysis when the view is first opened.
- **Security Candidates view** (opt-in): surfaces local `client-server-leak` and tainted-sink CWE findings from `fallow security` as UNVERIFIED candidates for you or an AI agent to verify, never confirmed vulnerabilities. Off by default. When enabled, it runs a separate `fallow security` scan when the view is opened.
- **Runtime Coverage view**: point Fallow at a local runtime-coverage capture to see hot paths and cleanup candidates (safe-to-delete and review-required), framed as candidates to verify, not facts. Local-only and offline (cloud/continuous monitoring is never invoked). Requires the fallow-cov sidecar (and a runtime-coverage license or trial when a license is present): run `fallow coverage setup` first. Loads only when you point it at a capture.
- **Status bar**: one **Fallow** item shows the finding count and the health grade, for example `Fallow 9 · C`. Its hover shows the finding breakdown, duplication, health, the audit verdict, the license state, the active workspace and whether findings are visible in the editor. A click opens a menu: run the analysis, apply auto-fixes, hide or show findings in the editor, run the audit, switch the workspace, show the output, or open the settings.
- **Audit verdict** (on by default): run `Fallow: Audit Changed Files` to get a pass/warn/fail verdict for your current change set. The Fallow status bar item gets an error background on `fail` and a warning background on `warn`, and its hover shows the gating-candidate count and a per-category breakdown. Opt into re-running it on every JS/TS save with `fallow.audit.runOnSave`. The verdict is the CLI's own gate result; findings are static candidates to verify.
- **License management**: activate, refresh, or deactivate a Fallow license without leaving the editor. The hover of the Fallow status bar item shows your tier, seats, features and expiry, and offers a refresh when one is due. The item text shows the license only when it expires within 14 days, has expired, or is not valid. A license past its grace window (paid features blocked) also gives the item a warning background. The activation token travels only via the CLI's stdin (never the command line), and the indicator probes status passively, so it never blocks startup.
- **Auto-fix**: remove unused exports, dependencies, and enum members with one command
- **Auto-download**: the extension downloads managed `fallow-lsp` and `fallow` CLI binaries automatically

## Installation

### From the Marketplace

Search for "Fallow" in the VS Code extensions panel, or install from the command line:

```sh
code --install-extension fallow-rs.fallow-vscode
```

### Manual

1. Install the `fallow` npm package or the standalone `fallow` / `fallow-lsp` binaries (see [fallow installation](https://fallow.tools/docs/installation/))
2. Install the extension VSIX file: `code --install-extension fallow-vscode-*.vsix`

## Commands

| Command | Description |
|---------|-------------|
| `Fallow: Run Analysis` | Run full codebase analysis and update tree views. Clean runs show a scoped JS/TS summary and link to the Fallow output channel. |
| `Fallow: Set Baseline at HEAD` | Create the local lightweight `fallow-baseline` Git tag at the current commit, set `fallow.changedSince` in the single-folder workspace, and refresh analysis. The command confirms before mutation, never pushes, and refuses to move an existing tag. |
| `Fallow: Audit Changed Files` | Audit the current change set for a pass/warn/fail verdict, shown on the Fallow status bar item (or in an information message when `fallow.audit.statusBar.enabled` is off). Findings are static candidates to verify. |
| `Fallow: Show Status Menu` | Open the menu of the Fallow status bar item: run the analysis, apply auto-fixes, hide or show findings in the editor, run the audit, switch the workspace, show the output, or open the settings. A click on the item runs this command. |
| `Fallow: Reload Health` | Re-run the Health view analysis (score, complexity, hotspot and refactoring candidates) |
| `Fallow: Scan for Security Candidates` | Scan for local security candidates (`client-server-leak`, tainted-sink CWE findings) and populate the Security Candidates view. Requires `fallow.security.enabled`. Results are UNVERIFIED candidates to verify, never confirmed vulnerabilities. |
| `Fallow: Enable Security Candidates` | Set `fallow.security.enabled` to `true` in workspace settings (user settings when no folder is open). The Security Candidates welcome link runs this command. |
| `Fallow: Enable Health View` | Set `fallow.health.enabled` to `true` in workspace settings (user settings when no folder is open). The Health welcome link runs this command. |
| `Fallow: Load Runtime Coverage` | Analyze a local runtime-coverage capture and populate the Runtime Coverage view with hot paths and cleanup candidates. Prompts for a capture when `fallow.coverage.capturePath` is empty. Requires the fallow-cov sidecar (`fallow coverage setup`). |
| `Fallow: Reload Runtime Coverage` | Re-run the runtime-coverage analysis against the current capture |
| `Fallow: Clear Runtime Coverage` | Clear the Runtime Coverage view back to its empty state |
| `Fallow: Auto-Fix (unexport unused, remove unused deps)` | Review the proposed edits, then confirm to apply the selected plan |
| `Fallow: Preview Fixes (Dry Run)` | Inspect the proposed fixes or open the read-only JSON preview. You can apply the preview after confirmation |
| `Fallow: Restart Language Server` | Restart the fallow-lsp process |
| `Fallow: Show Output Channel` | Open the Fallow output panel for debugging |
| `Fallow: Toggle Hide Code-Duplication Findings` | Hide or restore Fallow's duplicate-code squiggles in the editor |
| `Fallow: Toggle Hide All Findings` | Hide or restore every Fallow finding in the editor |
| `Fallow: Manage Hidden Findings...` | Multi-select picker for individual categories |
| `Fallow: Show All Findings` | Restore all hidden findings |
| `Fallow: Activate License` | Activate a Fallow license by pasting a token, picking a file, or starting a 30-day trial. The token is passed to the CLI via stdin, never on the command line. |
| `Fallow: Show License Status` | Show the active license tier, seats, features, and days remaining |
| `Fallow: Refresh License` | Fetch a fresh license token from `api.fallow.cloud` and persist it locally |
| `Fallow: Deactivate License` | Remove the local license file |

### Copying a finding id

A dead-code squiggle has a **Quick Fix** "Copy Fallow finding id". It copies the stable `finding_id` of the finding (for example `dc1:unused-export:0123456789abcdef`) to the clipboard. The id is the same as the `finding_id` field in `fallow dead-code --format json`, so you can find the same finding in a report. The id does not change when code above the finding moves. A security candidate squiggle has the same Quick Fix. Its id is the `finding_id` field in `fallow security --format json` (16 hex digits). A security id contains the line and column, so it changes when code above the finding moves.

### Hide findings in the editor

Duplicate-code findings can span many lines and drown out TypeScript / ESLint diagnostics in the editor. Fallow gives these ways to mute them locally without disabling the underlying rule:

- A right-click **Quick Fix** on any Fallow squiggle: "Hide Fallow `<category>` findings in this workspace"
- The filter icon in the Fallow sidebar title bar opens the diagnostic mute manager.
- The four commands above; bind a keyboard shortcut to `fallow.toggleMuteDuplication` for one-keystroke noise control.
- **Hide findings in the editor** in the menu of the Fallow status bar item hides every Fallow squiggle with one click; the item then shows a closed-eye icon.
- The Fallow language status item (right gutter of the status bar) appears with a yellow indicator whenever anything is muted; click it to open the manage picker.

The editor saves hidden categories in the workspace. The language server applies the project rules and the `fallow.rules` setting. Fallow accepts `.fallowrc.json`, `.fallowrc.jsonc`, `fallow.toml` and `.fallow.toml` as project config files. The editor filter does not affect CI or `fallow dead-code`.

### Reviewing fixes

Both fix commands start with a dry run. Select a fix to open its location,
or select **Review JSON before applying** to see the full plan. Save your
files before you confirm. If a file changes after the preview, run the command
again and review the new plan. The extension sends only the preview you
approved to `fallow fix --plan -`.

## Settings

| Setting | Default | Description |
|---------|---------|-------------|
| `fallow.lspPath` | `""` | Path to the `fallow-lsp` binary. Leave empty for auto-detection. Machine/user setting only; workspace `.vscode/settings.json` overrides are ignored. |
| `fallow.allowRemoteExtends` | `false` | Allow `https://` config inheritance. Machine/user setting only; requires a trusted workspace. |
| `fallow.codeConfig` | `"deny"` | Execution policy (`"deny"` or `"allow"`) for JavaScript and TypeScript code configs. Machine/user setting only; requires a trusted workspace. |
| `fallow.configPath` | `""` | Path to a Fallow config file. Relative paths are resolved from the workspace root (the first folder, in multi-root workspaces). Mirrors the CLI's `--config`; empty uses config auto-discovery. |
| `fallow.autoDownload` | `true` | Automatically download managed `fallow-lsp` and `fallow` CLI binaries if not found. |
| `fallow.rules` | all shown | Show or hide the findings of each rule in the editor only. `false` hides a rule. `true` does not turn on an opt-in rule: set its severity in the `rules` section of the project config. |
| `fallow.duplication.threshold` | Unset | Set the maximum duplication percentage. Leave it unset to use the project config. `0` permits no duplication. |
| `fallow.duplication.minTokens` | `50` | Minimum token count for a clone before it can be reported as duplicated code. |
| `fallow.duplication.minLines` | `5` | Minimum line count for a clone before it can be reported as duplicated code. |
| `fallow.duplication.minOccurrences` | `2` | Minimum number of occurrences before a clone group is reported. Defaults to `2` (every duplicated pair). Raise to `3`+ to focus on widespread duplication and skip context-sensitive pairs. |
| `fallow.duplication.mode` | `"exact"` | Select `exact`, `structural` or `loose`. |
| `fallow.duplication.skipLocal` | `false` | Report only the clone groups with instances in two or more directories. |
| `fallow.duplication.crossLanguage` | `false` | Compare TypeScript and JavaScript files after stripping TypeScript type annotations. |
| `fallow.duplication.ignoreImports` | `true` | Exclude imports, re-exports and top-level static `require` bindings from duplicate-code detection. When unset, the project config decides. |
| `fallow.duplication.ignoreSymlinks` | `true` | Omit clone instances whose path is a symlink or lies under a symlinked directory. When unset, the project config decides. |
| `fallow.health.enabled` | `true` | Show the Fallow Health view (score and grade, complexity findings, hotspot candidates, refactoring candidates). When off, the Health view stays empty and no extra analysis runs. |
| `fallow.health.hotspots` | `true` | Show git churn hotspots in the Health view. Refactoring targets still use git history when this is disabled. Hotspots require a git repository. |
| `fallow.health.topFindings` | `20` | Maximum number of complexity findings shown in the Health view (passed to `fallow health --top`). |
| `fallow.health.statusBar` | `true` | Show the project health score and grade in the Fallow status bar item. |
| `fallow.health.inlineComplexity` | `true` | Show CodeLens above functions that exceed the cyclomatic or cognitive complexity threshold. |
| `fallow.security.enabled` | `false` | Show the Security Candidates view and surface local `client-server-leak` and tainted-sink CWE findings from `fallow security`. Off by default. Findings are UNVERIFIED candidates to verify, never confirmed vulnerabilities. When enabled, the scan runs only when the view is opened. |
| `fallow.coverage.capturePath` | `""` | Path to a local runtime-coverage capture (a file or directory) for the Runtime Coverage view. Relative paths resolve from the workspace root. Local-only and offline. Requires the fallow-cov sidecar (run `fallow coverage setup` first). Empty prompts you to pick a capture on first load. |
| `fallow.coverage.top` | `0` | Show only the top N hot paths and findings in the Runtime Coverage view (mirrors the CLI's `--top`). `0` (the default) means no limit. |
| `fallow.license.showStatusBar` | `true` | Show the license state on the Fallow status bar item when license material is present. Disable to remove it and skip the license status probe on activation. |
| `fallow.license.refreshOnStartup` | `false` | Probe license status once when the extension activates. When off, the indicator updates only when you run a Fallow license command. |
| `fallow.production` | `"auto"` | Use the project config with `auto`. Select `on` or `off` to override production mode for the sidebar and editor diagnostics. |
| `fallow.packageBaselines` | `true` | Apply the per-package refs of `workspaces.changedSince` from the Fallow config. Turn off to analyze every workspace package in full scope, mirroring the CLI's `--no-package-baselines`. `fallow.changedSince` takes precedence when set. |
| `fallow.changedSince` | `""` | Git ref (tag, branch, or SHA) to scope the Problems panel and sidebar to files changed since that ref, mirroring the CLI's `--changed-since`. Run **Fallow: Set Baseline at HEAD** in a trusted single-folder workspace to create and configure `fallow-baseline` safely. |
| `fallow.audit.gate` | `"new-only"` | Which findings affect the audit verdict. `new-only` fails only on findings introduced by the current change set (runs an extra base-snapshot pass); `all` fails on every finding in changed files. Mirrors `fallow audit --gate`. |
| `fallow.audit.worsened` | `"auto"` | How an inherited complexity finding that got worse affects the audit verdict. `auto` uses `audit.worsened` from the project config. `warn` makes the verdict at least warn, `error` counts the finding like an introduced finding, and `off` reports only growth of an exceeded metric as worsened. Mirrors `fallow audit --worsened`. |
| `fallow.audit.statusBar.enabled` | `true` | Show the audit verdict (pass/warn/fail) for the current change set on the Fallow status bar item. Toggling takes effect immediately, no window reload needed. |
| `fallow.audit.runOnSave` | `false` | Re-run the audit verdict automatically when a JS/TS file is saved. Off by default to avoid added latency; the **Fallow: Audit Changed Files** command and the status-bar item run it on demand. |
| `fallow.typeAware.timeoutSeconds` | `0` | Wall clock in seconds allowed for one semantic request when `fallow.typeAware.enabled` is on, forwarded to the CLI as `FALLOW_TYPE_AWARE_TIMEOUT_SECS`. A semantic query scans the whole TypeScript program, so a very large program can need more than the 120-second default. `0` keeps the CLI default and any value already set in the environment. |
| `fallow.trace.server` | `"off"` | LSP trace level: `off`, `messages`, or `verbose`. |

### Upgrade from version 3

Version 4 renames one setting and one command:

| Version 3 | Version 4 |
|-----------|-----------|
| `fallow.issueTypes` setting | `fallow.rules` setting |
| `fallow.toggleMuteDuplicates` command | `fallow.toggleMuteDuplication` command |

To update the setting, do these steps:

1. Open your user `settings.json` and the `.vscode/settings.json` file of the project.
2. Rename `fallow.issueTypes` to `fallow.rules`.
3. Change each key to its rule code. For example, change `unused-exports` to `unused-export`.
4. For `boundary-violation`, set `boundary-violation`, `boundary-coverage`, and `boundary-call-violation` to keep the same effect.

Until you rename the setting, the extension shows one warning per session and applies the old values. When `fallow.rules` is set, the extension ignores `fallow.issueTypes`.

If `keybindings.json` contains `fallow.toggleMuteDuplicates`, change it to `fallow.toggleMuteDuplication`. The old command no longer exists.

## Binary resolution

The extension requires **Fallow 4.0.0 or newer** for both the CLI and the language server. At activation it checks each selected executable before starting analysis. A project that pins an older version can update it with `npm install -D fallow@latest`. For a custom installation, update both binaries or change `fallow.lspPath`. Reload the VS Code window after updating.

With automatic downloads enabled, an unsupported global installation on `PATH` gives way to a managed binary. The extension always respects a custom path or project pin.

The extension looks for the `fallow-lsp` binary in this order:

1. `fallow.lspPath` setting (if configured)
2. Workspace platform package (including `fallow lsp-server`) or local `node_modules/.bin/fallow-lsp`
3. `fallow-lsp` in `PATH`
4. Previously downloaded binary in extension storage
5. Auto-download from GitHub releases (if `fallow.autoDownload` is enabled)

Tree views and fix commands also need the `fallow` CLI. The extension resolves it in this order:

1. `fallow` next to the configured `fallow.lspPath` binary
2. Workspace platform package or local `node_modules/.bin/fallow`
3. `fallow` in `PATH`
4. Previously downloaded CLI binary in extension storage
5. Auto-download from GitHub releases (if `fallow.autoDownload` is enabled)

## Development

```sh
cd editors/vscode
pnpm install
pnpm build           # Production build
pnpm watch           # Watch mode for development
pnpm lint            # Type check
pnpm test            # Unit + extension-host tests
pnpm package         # Package as .vsix
```
