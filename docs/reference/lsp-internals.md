# LSP internals

Use this reference for diagnostics, code actions, code lenses, hover, and LSP
lifecycle behavior.

## Ownership

- `crates/lsp/src/main.rs` is a thin binary delegator.
- `crates/lsp/src/lib.rs` owns the language server and request lifecycle.
- `crates/lsp/src/analysis.rs` calls the editor session and assembles an LSP
  snapshot.
- `crates/lsp/src/editor/mod.rs` defines analysis sessions and editor results.
- `crates/lsp/src/diagnostics/` maps issue families to diagnostics.
- `crates/lsp/src/code_actions/`, `code_lens.rs`, and `hover.rs` own their
  protocol features.
- `crates/lsp/src/protocol.rs` owns Fallow-specific notifications and issue
  metadata projection.
- `crates/lsp/src/server_capabilities.rs` is the source of truth for advertised
  capabilities.
- `crates/types/src/finding_meta.rs` owns the shared issue catalogue.

## Invariants

- Keep analysis and fix semantics in shared APIs. The LSP adapts typed results
  to protocol objects.
- Analysis runs in `spawn_blocking` and on the global Rayon pool, not inside
  `ProgrammaticAnalysisContext::install`. `runtime.rs` gives both the analysis
  worker stack (`fallow_engine::thread_pool::WORKER_STACK_SIZE`), because the
  default 2 MiB stack overflows on deeply nested sources. The stack probe
  runs in a child process to isolate a stack overflow.
- A watched-file event starts a run only when the content of the file
  changed. `disk_fingerprints.rs` keeps the length and a hash of the last
  content that a save or an event reported. An event for the same content
  starts no run, also the event of a save that `didSave` reported before. A
  file watcher reports timestamp and attribute changes too, and a steady
  stream of them otherwise starts a run each `MAX_WAIT` (#5278). A created
  or deleted file, an unreadable file, a file over 8 MiB, and a batch of more
  than `MAX_COMPARED_EVENTS` events always count. A deleted path also forgets
  the records below it, because a client can report one event for a deleted
  directory. The server logs the files of each counted batch, and the number
  of skipped events at most once per 10 seconds.
- The server writes only WARN and ERROR tracing lines to stderr, because
  editors show stderr as error output. `RUST_LOG` selects more detail.
- Convert paths through the LSP path helpers. Never construct document URIs by
  string concatenation.
- The results of a run go onto a document, or are served for it, only when
  its buffer has the content that the run read. See "Diagnostic metadata and
  document staleness".
- Every map that the server keys by document uses
  `document_state::document_key`: the URI that `Uri::from_file_path` gives
  for the path of the file. Each message to the client about an open
  document uses the URI spelling of the client
  (`DocumentState::client_uri`).
- Push and pull diagnostic clients must receive one coherent diagnostic set,
  including clears for stale findings.
- A code lens carries a client command (`fallow.showReferences`,
  `fallow.noop`) only when the client lists that command in the
  `experimental.commands.commands` array of its `initialize` capabilities.
  Another client gets the same title with an empty command identifier. The
  VS Code extension lists its commands in `editors/vscode/src/client.ts`, so
  add a new lens command there and in `LensCommands` of `code_lens.rs`.
- `publish.rs` decides what a run sends, and the server and the
  `lsp_save_publish` lab bench share it. A run skips a document when its
  filtered diagnostics, its document version and its content hash equal the
  pull-cache entry. The
  `workspace/diagnostic/refresh` request goes out only when the cache changed.
  `didClose` marks the cache entry of the URI as not pushed, because the
  server clears the push diagnostics of an open document for a pull client.
  The next run then pushes the diagnostics of the closed file again.
- Diagnostics keep stable codes, `source: "fallow"`, actionable messages, and
  project-relative evidence where appropriate.
- `initializationOptions.mutedCategories` accepts exact diagnostic codes from
  the shared issue catalogue. Known string codes are unioned with diagnostics
  disabled through `rules: false`; unknown and non-string entries are
  ignored so older servers remain permissive with newer clients.
- Initialization options are read once during `initialize`. Clients must
  restart the language server after changing `mutedCategories` or
  `health.inlineComplexity`.
- `health.inlineComplexity` is opt-in and supplies threshold-exceeding function
  complexity to Code Lens. It is not a project Health report or an editor-owned
  Health view. A lens applies `health.thresholdOverrides`, and the
  `high-cyclomatic-complexity` and `high-cognitive-complexity` rules with
  `overrides[].rules` for the file. A function whose cyclomatic and cognitive
  kinds are all `off` has no lens. A lens covers only these two kinds: it has
  no CRAP score, so a function that the health report flags only through
  CRAP (or through `high-crap-score` while the other two rules are `off`) has
  a health finding but no lens.
- `run_inputs.rs` is the one translator of the initialization options to
  `RunInputs`: `configPath`, `allowRemoteExtends`, `production`,
  `packageBaselines: false` and `typeAware` with `enabled: true`, with
  `Surface::Lsp`, `CommandKind::Editor` and the environment snapshot of the
  server process. The snapshot has the project root as its current
  directory, so a relative `configPath` resolves from the root. For each
  project root, `load_project_session` calls `fallow_engine::resolved_run::resolve_run`
  once and opens the session with `EditorAnalysisSession::open`. The
  duplication options and `changedSince` apply per run and are not run
  inputs.
- The resolved run decides type-aware analysis as for the CLI run of the
  extension: the `typeAware` option, then `typeAware.enabled` of the config.
  The editor session reads no `FALLOW_TYPE_AWARE*` variable.
  `EditorAnalysisSession::open` writes the decision into the session config
  and calls `ResolvedConfig::apply_type_aware_rule_defaults`, the function
  that the CLI commands and the API also call. A type-aware session thus
  reports `private-type-leaks` at `warn` unless the config sets the rule.
  `EditorAnalysisSession::type_aware_options` gives the refinement options,
  and a session without type-aware analysis runs no refinement. The server
  once read only the `typeAware` option and never applied the rule default,
  so the VS Code status bar counted fewer findings than the sidebar (#5321).
  Drift invariant I15 compares the counts of the server with the CLI.
- The run plans dead code and duplication, never health. Duplication
  follows `duplication.enabled`: when the plan skips it, the session does no
  duplication work. Inline complexity reads the config of the dead-code
  session, so it uses the dead-code production mode.
- The `fallow.production` setting (`initializationOptions.production`) acts
  as `--production` or `--no-production`. The resolver decides the
  production mode before config resolution, so the rules that production
  mode turns off, such as `unused-dev-dependencies`, are off in the editor
  too. Without the setting, a per-analysis `production` config such as
  `{"deadCode": true, "duplication": false}` gives the session the dead-code mode.
  The engine session then walks the files of the duplication mode for the
  duplication pass, so the clone diagnostics match `fallow duplication`.
- A discovered config that fails to load, to validate (an external plugin,
  a boundary or a rule pack) or to give workspace metadata gives the default
  config with the editor settings, `fallow.production` included. The run
  logs one warning (`config error for <root>: ...`). The store does not keep
  a fallback session, so each run reports the error until the config
  loads. An explicit `configPath` that fails stops the refresh: the
  diagnostics stay as they were. The resolver puts a cache directory outside
  the root in a subdirectory for the root, so two editor roots do not write
  the same cache files.
- Security candidate diagnostics remain opt-in through the project config.
  Enable individual codes or set the `security-sinks` and `server-leaks`
  groups. The LSP publishes each match at information severity using the
  individual rule code. Only the dedicated command and visualization give
  unset security rules a default severity of `warn`.
- Component health rules default to `off`. Prop-drilling, thin-wrapper and
  duplicate-prop-shape diagnostics retain hint severity for editor refactoring
  guidance. This editor policy is separate from CI severity: explicitly
  enforced prop-drilling chains gate CI and appear in native CI reports while
  their source-anchored editor diagnostic remains a hint.
- A config pattern that matched nothing (`ignoreFindings`,
  `ignoreDependencies`) is an information diagnostic with the `unnecessary`
  tag on the entry in the config file that declares the list. The code is the
  `workspace_diagnostics[]` kind and the message is the entry `message`.
  `FallowConfig::locate_list_entry` finds the entry through the `extends`
  merge order. A pattern without a local entry (for example from a remote
  `extends` config) goes to the output log, once per changed set.
- The `workspace/didChangeWatchedFiles` registration derives its config-file
  globs from `fallow_config::CONFIG_FILE_NAMES`, the list the loader itself
  reads, and from `fallow_config::UNRECOGNIZED_CONFIG_FILE_NAMES`, the
  near-miss names such as `fallow.jsonc`. `session_input_file` and
  `type_aware_resolution_file` match both lists through
  `fallow_config::config_file_name`. Add a name in `crates/types`, not in
  `crates/lsp`. The near-miss names stay watched for two reasons: a run
  reports a `config-file-name-unrecognized` notice for them, and
  `initializationOptions.configPath` can still name a JSON file with such a
  name.
- Code actions must be safe, scoped, and derived from the current issue.
- The remove-export quick fix parses the live document text with
  `fallow_engine::source_edits::SourceEditIndex`. It offers the edit only for an
  export statement that the parser finds, and only when each name that the
  `export` keyword of the statement exports is an unused finding. A document
  with a syntax error gets no remove-export quick fix.
- Initialization options and issue metadata stay aligned with generated VS
  Code contracts.
- Shutdown must prevent late publication and clean up owned subprocess work.
- `schedule.rs` decides when a run starts and when a run is cancelled. Saves,
  watched-file changes and configuration changes start a run after 200 ms
  without a new event, or 2 s after the first uncovered event. At most one
  debounce task waits for the analysis slot. It stays armed until it holds
  the slot, and it checks the deadline again there. An event during
  a run cancels it through the engine cancellation token, but after a
  cancelled run the next run always finishes. A finished run publishes even
  when newer events arrived during it, because the per-URI staleness check
  protects edited buffers. A cancelled run never publishes and returns its
  type-aware changes to the pending set. A project root stops before its
  type-aware pass, never during it, so a run cancelled in its first root
  returns the changes as they were and the next run stays incremental. A
  failed run, or a run cancelled after an earlier root finished, returns
  them as a full invalidation. The first `didOpen` still starts the startup
  run at once.
- `session_store.rs` keeps one `EditorAnalysisSession` for each project root
  between runs, for a client that registers watched files. A run takes the
  session out of the store, walks the project again, and parses only the
  files whose fingerprint changed. When the file set changed, the session
  writes its modules to the persisted parse cache and parses through that
  cache. A finished or cancelled run puts the session back. A failed run
  drops it. `didChangeConfiguration`, and a watched-file event or a save for
  a config input (`session_input_file`), mark the store stale, and the next
  run loads each session again. `SESSION_INPUT_FILE_NAMES` feeds both
  `session_input_file` and the watched-file globs, so the two lists cannot
  drift. A kept session also keeps its `ConfigSources`: the resolved run of
  the session. `ResolvedRun::sources_changed` compares the bytes of the
  config file and of each local `extends` target, which the engine loader
  read before and after the parse, and the other inputs that config
  resolution read (`fallow_config::ConfigInputs`): the external plugin
  files (`plugins` paths, `.fallow/plugins/`, root `fallow-plugin-*`), the
  rule packs, and the child folders of each `autoDiscover` folder, read
  just before config resolution. A change during the load also counts. A
  run compares them with the disk and loads the session again when one
  differs,
  because a `configPath` file, an `extends` target, a configured plugin file
  or a rule pack can have any name and no watched glob covers it. The
  default plugin locations are also watched session inputs. A session that
  puts the estimated memory of all kept sessions over 512 MB (the estimate
  and limit of the MCP warm parse store) is not kept, so each run for that
  root loads its session. The key of a kept session is the set of run
  inputs without the environment snapshot (`SessionKey::of`). A session kept
  for other settings goes back to
  the caller, which writes its parse cache outside the store lock. An
  incremental parse records the read failures and parse degradations of the
  whole project again, so a fixed file loses its entry. A kept session writes its
  incremental parses to the persisted cache when the store drops it and at
  shutdown. Shutdown turns the store off, so a run in flight writes its own
  session. The cache entry of a module keeps the fingerprint that was read
  before its parse, so a later edit misses the cache. When a cached
  fingerprint has no ctime (Windows), `refresh_discovery` drops the modules,
  and the run parses through the persisted cache, which compares content
  hashes. A cached fingerprint that is not three seconds older than the read
  of its parse can belong to a same-length write in the same timestamp tick.
  The next run reads that file and compares its content hash with the kept
  module. `FALLOW_LSP_REUSE_SESSION=0` turns reuse off.
- `initializationOptions.requireConfigFile` (off by default) stops each run
  while the workspace root has no `configPath` and
  `find_config_file` of the engine finds no config file. A stopped run
  clears the published findings and the kept results, sends an empty
  `fallow/analysisComplete` when it cleared results, and the first one logs
  the reason. The check looks only at the root and its parents, as the
  config load of the run does. A watched config file event starts a new run, so a created
  config file starts the diagnostics. The prewarm also checks the option.
- `initializationOptions.prewarm` (off by default) parses the project at
  `initialized` into the kept sessions, so the first run parses nothing. It
  runs only when sessions are kept and the workspace root has a
  `package.json`. The prewarm holds the analysis slot, so the first run waits
  for it. It publishes nothing and leaves the startup gate armed: the first
  `didOpen` still starts the first run. The shutdown flag stops the parse,
  and a stopped prewarm keeps no session.

## Diagnostic metadata and document staleness

`diagnostic_filter::attach_changed_since_data` adds `changedSince` only when
the filter was applied. It merges into an existing object instead of erasing
metadata such as `circularDependency: { cycleId, fileCount }`. Circular
findings share a cycle identifier and use each import edge for their ranges;
legacy results without edges retain the first-file fallback.

The initialization option `packageBaselines: false` sets
`ChangeScopeRequest::no_package_baselines`, so no project reads the map.
Each project resolves one `ChangeScope` after workspace discovery, with the
engine rule that the CLI and the programmatic API use. When
`workspaces.changedSince` is configured and no global editor ref was requested,
that scope holds the package baselines. `EditorAnalysisSession::apply_change_scope`
narrows dead-code findings and clone groups after the type-aware pass, and
inline complexity uses the same scope. Each published document receives its owning package's ref in
`data.changedSince`; a document in an unlisted package or at the project root
receives no ref. A cross-package finding can therefore appear in documents
with different metadata. `fallow/analysisComplete` reports the configured
`packageBaselines` in stable path order using the output contract's
`workspace_root` and `reference` row. A global editor ref keeps its existing
applied or dropped status and suppresses package resolution, even when the
global ref is invalid.

Each dead-code diagnostic sets `data.findingId` to the `finding_id` of its
finding. The value has the form `dc1:<rule-token>:<16 hex digits>`, with a
`~k` suffix for findings that share a subject. It is the same value as the
`finding_id` field of the JSON output, so an editor client can join a
diagnostic to a CLI, MCP or CI report. Use `diagnostics::finding_data` for a new producer and
`diagnostics::with_finding_id` when the producer already sets `data`: both
merge the key into the object and keep the other keys. A finding without an
id keeps `data` absent. The id does not depend on the line or column, so it
stays the same when code above the finding moves. A change to the identity
parts of a rule changes the `dc1` scheme and is a breaking change. One finding
can give more than one diagnostic (for example one per cycle member), and each
of them carries the same id.

Each security diagnostic also sets `data.findingId`, next to the `security`
object. The value is the security `finding_id`: 16 hex digits of an FNV-1a
digest of `rule:path:line:column`. It is the same value as the `finding_id`
field of `fallow security --format json` and the SARIF `fallowSecurity/v2`
fingerprint. The engine pipeline stamps it once, directly after detection, with
`fallow_security::stamp_security_finding_ids`. The CLI, MCP and the LSP
all read that value. This id depends on the line and column, so it
changes when code above the finding moves.

### Document identity

A client can spell the URI of one file in more than one valid way. The `url`
crate, which Zed and Helix use, leaves `(`, `)`, `+` and `@` as they are, and
`Uri::from_file_path` percent-encodes them. VS Code sends a lower-case drive
letter on Windows (`file:///c%3A/`), and `Uri::from_file_path` gives the upper
case. `Uri` compares as a string. `document_state::document_key` therefore
converts a `file` URI to its path and back with `Uri::from_file_path`, which
is also the function that every diagnostic producer uses. The open documents,
the pull cache, the set of documents with diagnostics and the run evidence
all use this key. A URI of another scheme is its own key and has no file
path. The path of a key equals the path that the analysis reports, so code
actions, code lenses and hovers compare paths through the key.

A `textDocument/publishDiagnostics` carries the spelling of the last
`didOpen` of the document, because a client may not recognise another
spelling, and a client that keys diagnostics by the URI string shows two
spellings of one file as two sets. The server keeps that spelling after the
close (`ClientSpellings`), until the closed file has no diagnostics left.
`publish_to_client` reads the spelling when a message goes out. A file that
the client never opened gets the key.
When a `didOpen` brings a spelling that differs from the one the server used
so far, `adopt_client_spelling` clears the diagnostics under the old
spelling. A push client gets them again under the new spelling: at once when
the cache entry belongs to the content of the buffer, else from the next run.
The edits of a code action use the URI of the request.
Locations of other files in `relatedInformation` and in a reference lens use
`Uri::from_file_path`.

### Document staleness

The analysis reads files from disk. Its results belong to a document only
when the buffer has the content that the analysis read. The check compares
content hashes, never document versions: a client starts the version again on
each open, and a buffer that the user edited and restored has a new version
and the old content.

`DocumentState::content_hash` is `crate::editor::editor_source_hash` of the
buffer. `RunEvidence::content(key)` is the hash of the content that the
results of a run belong to, or `None` when the run does not prove one
content:

- A source file that the analysis parsed: the `content_hash` of its module,
  the hash of the bytes that the parse read (or that a cache entry recorded
  for the module that the run used).
  `EditorDeadCodeAnalysisOutput::source_hashes` carries it out of
  `EditorAnalysisSession::analyze_project_with_changed_files`. When the
  document was open at the start of the run, the disk content at that moment
  must have the same hash.
- A file that the analysis reads without a parse, such as a `package.json`,
  a config file or a `pnpm-workspace.yaml`: the server reads the file after
  the run. That content counts only when the file did not change during the
  run: the disk had the same content at the start of the run, or, for a
  file that the server did not read then, the timestamps of the file are
  settled before the start of the run (`SourceFingerprint::is_settled_before`,
  the three-second rule of the parse cache). At the start of a run the
  server reads each open document, and each file with diagnostics that is
  not open and that the last run read without a parse (`RunStart::closed`).
  So from the second run on, such a file needs no timestamp, which matters on
  a file system without a change time.

`document_state::uri_is_stale` uses it for publishing:

- an open document is stale unless `RunEvidence::proves` its buffer;
- a document that was open at the start of the run and is closed now is
  stale, and the next run publishes for the closed file;
- a file that was never open is not stale. Its diagnostics describe the file
  on disk, for example a `package.json` with an unlisted dependency.

`didClose` starts a run when the server holds diagnostics for the file and the
file is gone from the disk. A client without watched files reports the
deletion in no other way.

A stale document gets no publish and keeps its last cache entry. A publish
for an open document carries the version of the buffer at publish time. The
withdrawal of every finding under `requireConfigFile` does not depend on the
content of a file, so no document is stale for it.

The same check gates each request that puts a position of the last run onto
a buffer. `LspAnalysisSnapshot::evidence` keeps the evidence of the run:

- code lenses and hovers answer nothing for a buffer that the evidence does
  not prove;
- the suppress actions (absent props, constant parameters, namespace escapes,
  test-only exports, low-signal tests and security candidates) are offered
  only for an open document that the evidence proves
  (`CodeActionInput::with_current_source`). The remove-export quick fix
  parses the live buffer, so it has no gate.

Two notifications start a run, because nothing else would give the document
the diagnostics that it lacks:

- `didOpen`, when the server has diagnostics for the file, or withheld some,
  and they do not belong to the content of the buffer. An example is a
  `package.json` whose content the first run could not prove. A pull for
  that buffer gets no diagnostics until the run ends.
- `didChange`, when the buffer has the content that the last run read
  again, and the document did not get the results of that run because its
  buffer differed when the run published.

A run makes the `didChange` check itself for every open document after it
stored its evidence (`open_document_lacks_last_run`), because a `didChange`
that arrives while the run publishes compares with the evidence of the run
before. The run that these checks start either gives the document its
results or reads other content, so the checks start no second run for the
same buffer.

The `didOpen` check also starts a run for a buffer that differs from the
file, for example a restored unsaved tab. That run changes nothing for the
document. The server cannot tell the two cases apart without a disk read in
the notification handler.

What the evidence does not prove:

- The duplication pass and the type-aware sidecar read a file at another
  moment of the run than the parse. A file that changes between these reads
  and has, at the parse, the content of the buffer and of the start of the
  run (content A, then B, then A again within one run) can get a clone range
  or a refined finding of content B.
- For a file without a parse, the two disk reads of the server stand in for
  the read of the analysis. The same A, B, A change within one run is not
  seen. The timestamp rule also trusts the clock and the timestamps of the
  filesystem.
- The findings of a file depend on other files, such as the importers of an
  export. The check is about the positions in the file, not about the
  content of the other files.

The disk read of the server and `PositionMapper` drop the leading UTF-8 byte
order mark, as the parse does, because the editor buffer and the analysis
byte columns do not count the mark. A second leading U+FEFF is text.

At the start of a run the server reads the file of each open document.
`DocumentState::known_clean` saves that read: it is set by `didSave` and by a
disk read that confirms the match for the content of the buffer. An edit
makes a new state without the flag, and a watched-file event for the document
clears it. The server trusts the flag only for a client that registered a
file watcher. A client without one never reports that another tool rewrote a
file, so each run reads the file of each open document. The reads run on the
blocking pool after the documents lock is dropped. A watched-file event bumps
a disk generation under the documents write lock, and the run compares that
generation under the same lock before it sets the flag. So a read that is
older than a watched-file event never marks a buffer clean.

### Pull diagnostics

Each cache entry holds the hash of the content that its diagnostics were
computed for, and a revision that changes when the diagnostic list changes.
The `resultId` of a `textDocument/diagnostic` report is
`<generation>-<revision>`. A document without an entry has no finding, with
the revision `0`. `DiagnosticCache::pull` answers a request:

| Buffer | `previousResultId` | Report |
|---|---|---|
| has the content of the entry, or the document is not open | the `resultId` of the entry | `unchanged` |
| has the content of the entry, or the document is not open | other or none | `full` with the diagnostics and the `resultId` |
| has other content | the revision of the entry, with any generation | `unchanged`, with the `resultId` that the client sent |
| has other content | other or none | `full` with no diagnostics and no `resultId` |

For a buffer with other content, the server has no range that is valid. A
client that holds the cached result keeps it and moves its markers with the
edits, as a push client does with the last published diagnostics. A client
that holds nothing gets nothing, as a push client gets no publish for a
buffer that no run has read. The server never sends the ranges of other
content as a new result. The next run that reads the content of the buffer
changes the entry, and the `workspace/diagnostic/refresh` request makes the
client pull again.

The generation is one counter for the whole cache. `fallow/refreshDiagnostics`
bumps it before it sends `workspace/diagnostic/refresh`. A client sends that
request after it changed what it shows for the same server result: the VS
Code extension filters muted diagnostic codes in its pull middleware, and
the middleware can filter a `full` report only. With a new generation no
`previousResultId` matches, so every pull after the request gets a `full`
report. A buffer with other content is the exception: the server has no
range for it, so the client keeps its result and its old `resultId`, and gets
the `full` report with the first pull after the buffer has the content of the
entry again.

## Editor parity boundary

Editor analysis resolves configured rule severities through the same engine pass
as the CLI. `EditorAnalysisSession` applies
`fallow_engine::dead_code::apply_rule_severities` to every project slice it
analyzes, and again after type-aware refinement because reconciliation can add
findings. Per-path `overrides[].rules` therefore reach inline diagnostics, the
CLI, and the sidebar identically, and each project root is filtered with its own
config before a multi-root session merges the outputs. Do not reintroduce rule
filtering in `crates/lsp`; the session hands back an already-resolved result set.
The programmatic runtime behind MCP resolves severities at the same two points,
so every reporting surface narrows to the same set.

The shared LSP owns diagnostics, hover, quick fixes, Code Lens, and their
initialization contract. Host-specific sidebars, status items, full Health
reports, and full Security reports are outside that protocol. Editors without
custom UI contribution points should expose the shared LSP features and direct
users to a separately installed `fallow` CLI for the complete project reports.

When documenting CLI invocation from an editor, preserve the process contract:
run from the project root, treat exit `1` as a successful analysis with
findings, and treat exit `2` as a configuration, input, or execution error.
`fallow security` is advisory unless `--fail-on-findings`, an error-severity
security rule, or an explicit security gate changes its exit behavior.

## Verification

```bash
cargo test -p fallow-lsp
pnpm --dir editors/vscode run check:contracts
npm run verify:fast
```

Add protocol-level coverage for capability, URI, versioning, or push/pull
changes.
