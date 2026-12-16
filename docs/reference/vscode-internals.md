# VS Code internals

Use this reference for extension activation, binary lifecycle, configuration,
views, and LSP client behavior.

## Ownership

- `editors/vscode/src/extension.ts`: activation, lifecycle, commands, and view
  wiring.
- `editors/vscode/src/client.ts`: LSP client setup and middleware.
- `editors/vscode/src/commands.ts`: CLI subprocess requests.
- `editors/vscode/src/configKeys.ts`: restart, reanalysis, and render-only
  configuration groups.
- `editors/vscode/src/diagnosticFilter.ts`: client-side diagnostic filtering
  and severity projection.
- `editors/vscode/src/download.ts`: managed binary download and verification.
- `editors/vscode/package.json`: commands, settings, views, menus, and engine
  compatibility.
- `editors/vscode/src/generated/`: generated shared contracts. Never hand-edit
  these files.

Use `package.json` and `configKeys.ts` for the current configuration inventory.
Do not duplicate the full setting list in durable prose.

## Invariants

- Activation events match root files or a language only. Do not add a
  `workspaceContains` glob with `**`: VS Code then searches the full
  workspace tree at startup. A source language of the LSP document selector
  needs an `onLanguage` event, so that a monorepo folder with no root
  `package.json` starts the extension when a source file opens.
  `test/package-manifest.test.ts` and the activation integration suite check
  this.
- Binary resolution follows the documented priority: explicit user path,
  workspace dependency, system path, managed binary, then auto-download.
- `src/binarySession.ts` checks the CLI and language server before activation
  starts analysis and when the server restarts. A shared multicall executable
  needs one probe. Commands use the selected CLI until the next restart.
  Both executables must meet the 4.0.0 minimum. The v3 command aliases do
  not provide the v4 report envelope or rule codes. With automatic downloads
  enabled, an unsupported global install yields to managed storage. An explicit
  path or workspace pin always wins.
- Development hosts enforce the same minimum, including for local builds.
  The real-process test host checks the source build's schema and passes its
  version in `FALLOW_TEST_SOURCE_VERSION` so it can exercise v4 before the
  release version bump. Only VS Code test mode accepts this override.
- Validate managed downloads before execution.
- Managed downloads select the release asset for the host C library. On Linux,
  `src/libc.ts` reports musl when `/etc/alpine-release` exists or when the Node
  diagnostic report has no `header.glibcVersionRuntime`. A musl host gets the
  `linux-<cpu>-musl` binaries. Each download records its asset target in a
  `<binary>.target` file. A binary without that file comes from a version that
  downloaded only glibc binaries on Linux. A binary for another target does not
  count as installed, so an Alpine host replaces an earlier glibc binary.
- A managed download is complete only once its file descriptor is closed.
  Stream completion is not enough: Unix refuses to execute a file that any
  process still holds open for writing, and the extension chmods, renames,
  and spawns what it just downloaded.
- A managed binary needs a valid Ed25519 signature (`<binary>.sig`). When a
  `<binary>.mldsa65.sig` file exists, its ML-DSA-65 signature must also
  verify. The extension bundles `@noble/post-quantum` for that check, because
  the Node.js of VS Code may lack ML-DSA. Any release with a known version
  without an ML-DSA-65 signature asset is refused. An installed binary also
  needs a `.mldsa65.sig` file when its version marker exists. Without a version
  marker, the Ed25519 signature alone is enough.
- A version mismatch is not a trust failure. A managed binary that passed
  signature verification but reports another version stays on disk
  until a download of the matching version replaces it atomically; only a
  failed verification purges. The extension downloads from the GitHub Release
  of its own version, and that release is created after the VSIX is public,
  so while the release endpoint answers HTTP 404 the extension keeps serving
  a compatible installed binary, says so once per session without a modal, and, when
  `fallow.autoDownload` is on, retries in the background with a bounded
  backoff and offers `fallow.restart` when the new version has landed. With
  `fallow.autoDownload` off no unattended download is scheduled, and a retry
  already scheduled stops when the setting is turned off. The next activation
  retries on its own because the version check keeps failing until then.
  Without an installed binary the download prompt still appears and names the
  missing release.
- Keep LSP analysis, health, audit, security, and runtime coverage as separate
  lazy workflows unless a measured UX change justifies combining them.
- The Health, Security Candidates and Runtime Coverage views load through
  `createLazyView` in `src/lazyView.ts`. The loader applies a result only when
  the run is the newest one, the feature is still enabled and the input key
  did not change. `healthInputKey` and `securityInputKey` in `src/commands.ts`
  build the key from the values that build the CLI arguments. Add a new
  argument to the input reader, and the view reloads when it changes.
- Configuration changes restart only the surfaces whose initialization state
  changed. Reanalysis and render-only settings must not cause unnecessary LSP
  restarts.
- Diagnostic filtering applies only to diagnostics with
  `source: "fallow"`.
- Generated issue metadata, output contracts, and initialization options stay
  synchronized with Rust sources.
- Multi-root workspace selection remains explicit and paths stay scoped to the
  selected project.
- The extension runs as a workspace extension. Local and remote extension hosts
  therefore select binaries and platform-specific VSIX payloads for the machine
  that owns the workspace, not the VS Code UI machine.
- `editors/vscode/scripts/vsix-targets.mjs` is the closed source of truth for
  VSIX targets and their TypeScript backend packages. Target packages contain
  one matching backend; the untargeted universal fallback contains all
  supported backends.
- `dist/` is generated for packaging and remains untracked.
- Release CI derives the extension version from the release tag. Do not manually
  bump `editors/vscode/package.json` for a release.
- `fallow/analysisComplete` notifications update editor status without requiring
  another CLI analysis. Keep this notification contract synchronized with LSP.
- The extension shows one status bar item (`fallow.status`), owned by
  `src/statusBar.ts`. `src/statusBar-model.ts` renders its text, hover,
  accessibility label, background and click menu from one pure model, so unit
  tests cover each state without a VS Code host. The audit, license, workspace
  picker and diagnostic filter modules update that model; they own no status
  bar item. The item reads `fallow.health.statusBar`,
  `fallow.audit.statusBar.enabled`, `fallow.license.showStatusBar` and
  `fallow.changedSince` on each render.
- The status bar count must equal the sidebar count. The LSP total of
  `fallow/analysisComplete` counts every finding of the whole project.
  `alignWithSidebarCount` sets the categories that `fallow.rules` turns
  off to zero, and sums the categories of `COUNTED_FINDING_KEYS`, the list that
  the sidebar count uses. The LSP must send a count field for each category of
  that list; `statusBar-utils.test.ts` reads `crates/lsp/src/protocol.rs` to
  check it. With a workspace scope, an LSP notification does not change the
  count after the first scoped CLI run, so the count follows the sidebar and
  changes on the next CLI run.
- The two counts can only agree when both runs analyze the same thing.
  Drift invariant I15 (`docs/development/drift-contract.md`) runs the real
  `fallow-lsp` and the sidebar CLI run on generated projects and on a
  type-aware control, and compares each category count.
- After each LSP run, a loaded and visible sidebar starts a quiet CLI run:
  window progress, no "found N issues" notification, and the failure backoff
  of automatic runs. A failed quiet run shows no message
  (`RunAnalysisOptions.silent`), keeps the last good count in the status
  bar, and writes the failure to the output channel. A hidden sidebar marks
  itself stale and refreshes when it shows again. The single-flight queue
  coalesces the runs of a burst of saves. A manual run that starts a run
  keeps its notification. Without this refresh, each save changed the status
  bar and left the sidebar on its last count.
- The sidebar CLI run drops the variables that the language server does not
  read (`EDITOR_IGNORED_ENV_VARS` in `src/analysisBackoff.ts`, checked by a
  Rust test in `env_policy.rs`): `FALLOW_PRODUCTION*`, `FALLOW_DIFF_FILE`
  and `FALLOW_TYPE_AWARE`, `_PROJECTS` and `_REQUIRE`. The editor settings
  decide instead. `fallow.typeAware.timeoutSeconds` reaches the CLI runs and
  the server as `FALLOW_TYPE_AWARE_TIMEOUT_SECS`.
- A category label of the sidebar counts findings, not rows. An unlisted
  dependency, an unlisted binary and a duplicate export have one row for
  each site. The total counts a component health finding (prop drilling,
  thin wrapper, duplicate prop shape) only at `error` severity, as the CLI
  `total_findings` does (`ENFORCED_ONLY_FINDING_KEYS`). Its category shows
  `advisory` when the total counts none of its findings, and `N counted`
  when the total counts some. The hover breakdown has a line for each field
  of `COUNTED_PARAMS_FIELDS`, and `buildParamsFromCli` derives its fields
  from the same keys. The hover also says that the Problems panel lists each
  location, so its count can be higher than the total.
- A click on the item runs `fallow.showStatusMenu`. Each menu row runs an
  existing command (`fallow.analyze`, `fallow.fix`,
  `fallow.toggleAllDiagnostics`, `fallow.audit`, `fallow.selectWorkspace`,
  the license commands, `fallow.showOutput` and `fallow.openSettings`). Do
  not rename these command ids. The menu offers each action of the hover
  (`HOVER_ACTIONS`), so a user who clicks finds the same actions as a user
  who hovers.
- Both fix commands show the edits from `fallow fix --dry-run --format json`.
  The editor keeps the original response in memory. After confirmation it
  passes that response to `fallow fix --plan -` with the same binary,
  workspace, scope and policy. A partial preview allows navigation only.
  Unsaved changes stop the apply. A stale plan requires a new review.
- A `fallow fix` run, apply or preview, shows a progress notification while
  the CLI runs, the same as a manual analysis. After an apply run, the window
  status area shows progress while the language server restarts. Then the
  analysis shows its own notification.
- A failed audit (`fail` or a failed run) gives the error background. A
  `warn` verdict or a blocked license (`hard_fail`) gives the warning
  background. The error background wins when both apply.
- The item text shows the license only when it expires within 14 days, has
  expired, or is not valid (`missing` while license material is present). The
  hover and the menu offer a refresh also when the CLI sets
  `refresh_suggested`. A machine with no license material shows no license
  state.
- Hidden findings always show the closed-eye icon, also next to a progress,
  error or warning icon.
- In a multi-root window the hover names the first folder: the CLI and the
  LSP analyze that folder.
- The status bar shows `package baselines` for a mixed package scope and lists
  each workspace root and ref in its tooltip. A global `fallow.changedSince`
  setting takes precedence, including when its ref is dropped. The Set Baseline
  at HEAD command explains that its workspace-wide setting overrides package
  refs before changing that setting, when the last analysis applied package
  baselines. `fallow.packageBaselines: false` turns the map off: the LSP gets
  `packageBaselines: false` in its initialization options, and the sidebar run
  gets the `--no-package-baselines` flag. The setting restarts
  the server and re-runs the sidebar analysis. A CLI sidebar refresh reads scope
  provenance from the combined report root, while LSP notifications carry
  their own status; neither display path reuses the other's scope. Health and
  security are separate reports with their own scope controls.
- CLI output buffers accommodate large monorepos; preserve the limits in
  `commands.ts` when changing subprocess handling.

## Verification

```bash
pnpm --dir editors/vscode run lint
pnpm --dir editors/vscode run check:contracts
pnpm --dir editors/vscode run build
pnpm --dir editors/vscode run test:packaging
```

Run focused editor tests for command, configuration, download, or diagnostic
changes. Release packaging uses `package:variants` to build the universal
fallback and every platform target from one build into an explicit output
directory. Verify extracted artifacts with `verify:vsix` and the matching
`--target` value.

For a change to the watched-file events, the analysis scheduler or the stderr
log of the server, start the `VS Code Watch Loop` workflow by hand. It runs
`editors/vscode/scripts/watch-loop-harness.mjs` in a real VS Code on Linux
and Windows. To run the harness on a local machine:

```bash
cargo build -p fallow-cli -p fallow-lsp --bin fallow --bin fallow-lsp
pnpm --dir editors/vscode run bundle
node editors/vscode/scripts/watch-loop-harness.mjs --bin target/debug \
  --out /tmp/watch-loop --touch 1000 --max-runs 2 --max-cancels 0 --max-error-lines 0
```

The harness copies the workspace (`--workspace`, the small fixture by
default) before the run. On Linux, start it under `xvfb-run -a`.
