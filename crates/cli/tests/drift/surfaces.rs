//! Runners that drive one analysis through each surface: the CLI binary, the
//! `fallow-mcp` server over stdio (typed path and CLI-fallback path), and
//! `fallow_engine` in-process.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use crate::common::{CommandOutput, fallow_bin};
use crate::keys::{KeySet, dead_code_keys, duplication_keys, health_keys, mcp_result_envelope};

/// How long one MCP request may take before the harness gives up.
const MCP_TIMEOUT: Duration = Duration::from_mins(3);

/// Environment variables the harness passes through to child processes even
/// though they start with `FALLOW_`.
const KEPT_FALLOW_VARS: &[&str] = &["FALLOW_BIN"];

/// The analyses the harness compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Analysis {
    DeadCode,
    Duplication,
    Health,
    Architecture,
}

impl Analysis {
    /// The analyses that each have a section in bare `fallow` and a baseline.
    pub const ALL: [Self; 3] = [Self::DeadCode, Self::Duplication, Self::Health];
    /// [`Self::ALL`] plus `architecture`, which shares the dead-code section
    /// and the dead-code baseline.
    pub const WITH_ARCHITECTURE: [Self; 4] = [
        Self::DeadCode,
        Self::Duplication,
        Self::Health,
        Self::Architecture,
    ];

    pub const fn cli_command(self) -> &'static str {
        match self {
            Self::DeadCode => "dead-code",
            Self::Duplication => "duplication",
            Self::Health => "health",
            Self::Architecture => "architecture",
        }
    }

    /// Whether the findings of this analysis have a `finding_id` (I10).
    pub const fn has_finding_ids(self) -> bool {
        matches!(self, Self::DeadCode | Self::Architecture)
    }

    /// Reduce an envelope of this analysis to its key set.
    pub fn keys(self, envelope: &Value) -> KeySet {
        match self {
            Self::DeadCode | Self::Architecture => dead_code_keys(envelope),
            Self::Duplication => duplication_keys(envelope),
            Self::Health => health_keys(envelope),
        }
    }
}

/// Scope flags of one run. Invariant I8 compares them across surfaces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    pub changed_since: Option<String>,
    pub diff_file: Option<PathBuf>,
    pub workspace: Option<String>,
    pub changed_workspaces: Option<String>,
    pub production: bool,
    pub no_baseline: bool,
    pub no_package_baselines: bool,
}

impl Scope {
    fn cli_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(reference) = &self.changed_since {
            args.extend(["--changed-since".to_string(), reference.clone()]);
        }
        if let Some(diff_file) = &self.diff_file {
            args.extend(["--diff-file".to_string(), diff_file.display().to_string()]);
        }
        if let Some(workspace) = &self.workspace {
            args.extend(["--workspace".to_string(), workspace.clone()]);
        }
        if let Some(changed_workspaces) = &self.changed_workspaces {
            args.extend([
                "--changed-workspaces".to_string(),
                changed_workspaces.clone(),
            ]);
        }
        if self.production {
            args.push("--production".to_string());
        }
        if self.no_baseline {
            args.push("--no-baseline".to_string());
        }
        if self.no_package_baselines {
            args.push("--no-package-baselines".to_string());
        }
        args
    }
}

/// A child process environment without the `FALLOW_*` variables of the
/// developer shell, so every surface reads the same inputs.
pub fn scrub_environment(command: &mut Command) {
    for (name, _) in std::env::vars_os() {
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with("FALLOW_") && !KEPT_FALLOW_VARS.contains(&name) {
            command.env_remove(name);
        }
    }
    command
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
}

/// Run the CLI with `args` against `root` and capture the output.
///
/// # Panics
///
/// Panics when the binary cannot start.
pub fn run_cli(root: &Path, args: &[String]) -> CommandOutput {
    run_cli_format(root, args, "json")
}

/// Run the CLI with `args` against `root` in the output `format`.
///
/// # Panics
///
/// Panics when the binary cannot start.
pub fn run_cli_format(root: &Path, args: &[String], format: &str) -> CommandOutput {
    let mut command = Command::new(fallow_bin());
    scrub_environment(&mut command);
    command
        .args(args)
        .arg("--root")
        .arg(root)
        .args(["--format", format, "--quiet", "--no-cache"]);
    let output = command.output().expect("run the fallow binary");
    CommandOutput::from_process(output)
}

/// Parse a CLI run as a JSON envelope, with the exit-code rule for findings.
///
/// # Panics
///
/// Panics on an exit code other than 0 or 1, or on output that is not JSON.
pub fn cli_envelope(output: &CommandOutput) -> Value {
    assert!(
        output.code == 0 || output.code == 1,
        "fallow exited with {} (0 or 1 expected)\nstdout:\n{}\nstderr:\n{}",
        output.code,
        output.stdout,
        output.stderr
    );
    crate::common::parse_analysis(output)
}

/// The exit codes of a CLI run that reached a verdict: pass, a failed gate,
/// and a failed `security --gate`.
const VERDICT_EXIT_CODES: &[i32] = &[0, 1, 8];

/// Parse a CLI run as a JSON envelope for a verdict comparison. Unlike
/// [`cli_envelope`], it also accepts exit 8, the code of `security --gate`.
///
/// # Panics
///
/// Panics on an exit code that no gate gives, or on output that is not JSON.
pub fn cli_verdict_envelope(output: &CommandOutput) -> Value {
    assert!(
        VERDICT_EXIT_CODES.contains(&output.code),
        "fallow exited with {} ({VERDICT_EXIT_CODES:?} expected)\nstdout:\n{}\nstderr:\n{}",
        output.code,
        output.stdout,
        output.stderr
    );
    crate::common::parse_analysis(output)
}

/// Run the CLI in the human format and check that it reached a verdict.
///
/// # Panics
///
/// Panics on an exit code that no gate gives.
pub fn cli_human_verdict_code(root: &Path, args: &[String]) -> i32 {
    let human = run_cli_format(root, args, "human");
    assert!(
        VERDICT_EXIT_CODES.contains(&human.code),
        "the human run of {args:?} exited with {}\nstderr:\n{}",
        human.code,
        human.stderr
    );
    human.code
}

/// Save the dead-code finding counts of `root` as a regression baseline at
/// `target`.
pub fn cli_save_regression_baseline(root: &Path, target: &Path) {
    let args = vec![
        "dead-code".to_string(),
        "--save-regression-baseline".to_string(),
        target.display().to_string(),
    ];
    cli_envelope(&run_cli(root, &args));
    assert!(
        target.is_file(),
        "--save-regression-baseline wrote no file at {}",
        target.display()
    );
}

/// Run one analysis through the CLI and reduce it to keys.
pub fn cli_keys(analysis: Analysis, root: &Path, scope: &Scope, baseline: Option<&Path>) -> KeySet {
    analysis.keys(&cli_analysis_envelope(analysis, root, scope, baseline))
}

/// Run one analysis through the CLI and return its envelope.
pub fn cli_analysis_envelope(
    analysis: Analysis,
    root: &Path,
    scope: &Scope,
    baseline: Option<&Path>,
) -> Value {
    let mut args = vec![analysis.cli_command().to_string()];
    args.extend(scope.cli_args());
    if let Some(baseline) = baseline {
        args.extend(["--baseline".to_string(), baseline.display().to_string()]);
    }
    cli_envelope(&run_cli(root, &args))
}

/// Run bare `fallow` through the CLI with one baseline per analysis, and
/// return its envelope.
pub fn cli_combined(root: &Path, baselines: Option<&[PathBuf; 3]>) -> Value {
    let Some([dead_code, duplication, health]) = baselines else {
        return cli_envelope(&run_cli(root, &[]));
    };
    let files = tempfile::tempdir_in(root).expect("baseline directory");
    let mut settings = json!({});
    if root.join(".fallowrc.json").is_file() {
        settings["extends"] = json!("../.fallowrc.json");
    }
    for (name, path) in [
        ("dead_code", dead_code),
        ("duplication", duplication),
        ("health", health),
    ] {
        let local = files.path().join(format!("{name}.json"));
        std::fs::copy(path, &local).expect("copy baseline");
        settings["baselines"][name] = json!(local);
    }
    let config = files.path().join("config.json");
    std::fs::write(&config, settings.to_string()).expect("write baseline config");
    cli_envelope(&run_cli(
        root,
        &["--config".into(), config.display().to_string()],
    ))
}

/// Run one analysis through the CLI with `--save-baseline` into `target`.
pub fn cli_save_baseline(analysis: Analysis, root: &Path, target: &Path) {
    let args = vec![
        analysis.cli_command().to_string(),
        "--save-baseline".to_string(),
        target.display().to_string(),
    ];
    cli_envelope(&run_cli(root, &args));
    check_baseline(target);
}

pub fn check_baseline(path: &Path) {
    let content = std::fs::read_to_string(path).expect("read saved baseline");
    fallow_engine::baseline::BaselineFile::parse(&content)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
}

/// Members of a saved baseline that identify the file, not its entries.
const BASELINE_HEADER_MEMBERS: &[&str] = &["settings", "scope_reasons", "analysis_identity"];

/// Keep entry `i` of the saved baseline when `mask[i % len]` is set. Entries
/// are array items and object members below the header.
pub fn subset_baseline(saved: &Value, mask: &[bool]) -> Value {
    let mut counter = 0usize;
    let mut keep = || {
        let kept = mask.is_empty() || mask[counter % mask.len()];
        counter += 1;
        kept
    };
    let mut out = saved.clone();
    let Some(map) = out.as_object_mut() else {
        return out;
    };
    for (member, value) in map
        .values_mut()
        .filter_map(Value::as_object_mut)
        .flat_map(|section| section.iter_mut())
    {
        if member == "anchors" || BASELINE_HEADER_MEMBERS.contains(&member.as_str()) {
            continue;
        }
        match value {
            Value::Array(items) => items.retain(|_| keep()),
            Value::Object(entries) => entries.retain(|_, _| keep()),
            _ => {}
        }
    }
    // A health anchor belongs to the identity that the mask selects.
    if let Some(health) = map.get_mut("health").and_then(Value::as_object_mut)
        && let Some(mut anchors) = health.remove("anchors")
    {
        let identities = &health["identity_finding_counts"];
        anchors
            .as_object_mut()
            .expect("health anchors")
            .retain(|key, _| identities.get(key).is_some());
        health.insert("anchors".into(), anchors);
    }
    out
}

/// The `fallow-mcp` binary next to the `fallow` binary under test.
///
/// # Panics
///
/// Panics with a build instruction when the binary is missing or older than
/// one of its sources. The harness never skips the MCP surface.
pub fn mcp_bin() -> PathBuf {
    sibling_bin("fallow-mcp")
}

/// The binary `name` of package `name` next to the `fallow` binary under
/// test, checked to be current.
///
/// # Panics
///
/// Panics with a build instruction when the binary is missing or older than
/// one of its sources.
pub fn sibling_bin(name: &str) -> PathBuf {
    let path = fallow_bin().with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "the drift harness needs the {name} binary at {}. Run `cargo build -p {name}` first, \
         then run the harness again.",
        path.display()
    );
    assert_bin_current(name, &path);
    path
}

/// Fail when a source file of the binary `name` is newer than the binary.
///
/// `cargo test -p fallow-cli` does not rebuild `fallow-mcp` or `fallow-lsp`,
/// so an old binary would run old `fallow_engine` code. The list of sources
/// comes from the dep-info file that cargo writes next to the binary. It is the
/// list cargo itself compares against, so a rebuild always clears the failure.
/// A crate outside the dependency graph of the binary never triggers it.
fn assert_bin_current(name: &str, binary: &Path) {
    let dep_info = binary.with_extension("d");
    let listing = std::fs::read_to_string(&dep_info).unwrap_or_else(|err| {
        panic!(
            "cannot read {} ({err}). Run `cargo build -p {name}`, then run the harness again.",
            dep_info.display()
        )
    });
    let built = modified(binary).unwrap_or_else(|| panic!("read the {name} modification time"));
    let newest = dep_info_sources(&listing)
        .into_iter()
        .filter_map(|source| modified(&source).map(|time| (time, source)))
        .max();
    if let Some((time, source)) = newest
        && time > built
    {
        panic!(
            "{name} at {} is older than {}. Run `cargo build -p {name}`, then run the \
             harness again.",
            binary.display(),
            source.display()
        );
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

/// The prerequisites of a make-style dep-info file. Each line has the form
/// `target: source source`, and a backslash escapes a space inside a path.
fn dep_info_sources(listing: &str) -> Vec<PathBuf> {
    let mut sources = Vec::new();
    for line in listing.lines() {
        let Some((_, prerequisites)) = line.split_once(": ") else {
            continue;
        };
        let mut current = String::new();
        let mut chars = prerequisites.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' if chars.peek() == Some(&' ') => {
                    current.push(' ');
                    chars.next();
                }
                ' ' | '\t' => {
                    if !current.is_empty() {
                        sources.push(PathBuf::from(std::mem::take(&mut current)));
                    }
                }
                _ => current.push(ch),
            }
        }
        if !current.is_empty() {
            sources.push(PathBuf::from(current));
        }
    }
    sources
}

/// A `fallow-mcp` server driven over stdio JSON-RPC.
pub struct McpServer {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
}

impl McpServer {
    /// Start the server with `FALLOW_BIN` set to the CLI binary under test, so
    /// the CLI-fallback path runs the same build.
    ///
    /// # Panics
    ///
    /// Panics when the binary is missing or the handshake fails.
    pub fn start() -> Self {
        Self::start_with_cli(&fallow_bin())
    }

    /// Start a server whose `FALLOW_BIN` names a file that does not exist.
    /// Every call it answers took the typed path: a CLI fallback cannot start.
    pub fn start_typed_only() -> Self {
        let missing = std::env::temp_dir().join("fallow-drift-no-cli-fallback");
        assert!(
            !missing.exists(),
            "{} must not exist, so a CLI fallback fails",
            missing.display()
        );
        Self::start_with_cli(&missing)
    }

    fn start_with_cli(cli: &Path) -> Self {
        let mut command = Command::new(mcp_bin());
        scrub_environment(&mut command);
        let mut child = command
            .env("FALLOW_BIN", cli)
            .env("FALLOW_MCP_ALLOW_ANY_ROOT", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn fallow-mcp");
        let stdin = child.stdin.take().expect("fallow-mcp stdin");
        let stdout = child.stdout.take().expect("fallow-mcp stdout");
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        let mut server = Self {
            child,
            stdin,
            lines,
            next_id: 1,
        };
        let response = server.request(
            "initialize",
            &json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "fallow-drift-harness", "version": "0"}
            }),
        );
        assert!(
            response["result"]["serverInfo"].is_object(),
            "initialize must return server info: {response}"
        );
        server.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        server
    }

    fn send(&mut self, message: &Value) {
        let line = serde_json::to_string(message).expect("serialize JSON-RPC message");
        writeln!(self.stdin, "{line}").expect("write to fallow-mcp");
        self.stdin.flush().expect("flush fallow-mcp stdin");
    }

    pub(super) fn request(&mut self, method: &str, params: &Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let line = self
                .lines
                .recv_timeout(MCP_TIMEOUT)
                .unwrap_or_else(|err| panic!("no fallow-mcp response to {method} ({err})"));
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message["id"] == id {
                return message;
            }
        }
    }

    /// Call one tool and return its parsed envelope.
    pub fn call_tool(&mut self, tool: &str, arguments: &Value) -> Value {
        let response = self.request("tools/call", &json!({"name": tool, "arguments": arguments}));
        mcp_result_envelope(&response["result"])
    }

    /// Call one tool and return the JSON of its text content, also when the
    /// tool reports an error.
    ///
    /// # Panics
    ///
    /// Panics when the result has no JSON text content.
    pub fn call_tool_allowing_error(&mut self, tool: &str, arguments: &Value) -> Value {
        let response = self.request("tools/call", &json!({"name": tool, "arguments": arguments}));
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("MCP result has no text content: {response}"));
        serde_json::from_str(text)
            .unwrap_or_else(|err| panic!("MCP result text is not JSON ({err}): {text}"))
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Which MCP code path a call must take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpPath {
    /// In-process `fallow_engine` inside the server.
    Typed,
    /// The CLI reads an empty baseline and reports its age.
    CliFallback,
}

/// Whether the MCP tool for `analysis` accepts every flag in `scope`.
pub const fn mcp_supports(analysis: Analysis, scope: &Scope) -> bool {
    if scope.diff_file.is_some() || scope.changed_workspaces.is_some() {
        return false;
    }
    if matches!(analysis, Analysis::Duplication) && scope.production {
        return false;
    }
    if scope.no_package_baselines
        && (matches!(analysis, Analysis::Health)
            || (analysis.has_finding_ids() && scope.changed_since.is_some()))
    {
        return false;
    }
    true
}

/// Make an empty baseline with the production setting of the request.
pub fn fallback_baseline(analysis: Analysis, scratch: &Path, production: bool) -> PathBuf {
    let dir = tempfile::tempdir_in(scratch).expect("baseline project");
    std::fs::write(dir.path().join("package.json"), r#"{"name":"empty"}"#).expect("package");
    let file = scratch.join(format!(
        "empty-{}-{production}.json",
        analysis.cli_command()
    ));
    if !file.exists() {
        let mut args = vec![
            analysis.cli_command().to_string(),
            "--save-baseline".into(),
            file.display().to_string(),
        ];
        if production {
            args.push("--production".into());
        }
        cli_envelope(&run_cli(dir.path(), &args));
        check_baseline(&file);
    }
    file
}

/// Run one analysis through the MCP server and return its envelope.
///
/// # Panics
///
/// Panics if the tool fails or takes a different route.
pub fn mcp_envelope(
    server: &mut McpServer,
    path: McpPath,
    analysis: Analysis,
    root: &Path,
    scope: &Scope,
    scratch: &Path,
) -> Value {
    let mut arguments = json!({"root": root.display().to_string(), "no_cache": true});
    arguments["kind"] = json!(if matches!(analysis, Analysis::Duplication) {
        "duplication"
    } else {
        analysis.cli_command()
    });
    if let Some(reference) = &scope.changed_since {
        arguments["changed_since"] = json!(reference);
    }
    if let Some(workspace) = &scope.workspace {
        arguments["workspace"] = json!(workspace);
    }
    if scope.production {
        arguments["production"] = json!(true);
    }
    if scope.no_baseline {
        arguments["no_baseline"] = json!(true);
    }
    if scope.no_package_baselines {
        arguments["no_package_baselines"] = json!(true);
    }
    if path == McpPath::CliFallback {
        arguments["baseline"] = json!(fallback_baseline(analysis, scratch, scope.production));
    }
    let envelope = server.call_tool("analyze", &arguments);
    // The test reader restores the health baseline to the summary. A
    // configured baseline can also appear on the typed route.
    let baseline = if analysis == Analysis::Health {
        &envelope["summary"]["baseline_staleness"]
    } else {
        &envelope["baseline_staleness"]
    };
    assert_eq!(
        baseline["source"] == "flag",
        path == McpPath::CliFallback,
        "unexpected route: {envelope}"
    );
    envelope
}

/// The `fallow architecture` envelope of every surface, labelled for a diff:
/// the CLI, `fallow_engine::programmatic::run_architecture`, and the MCP `analyze` architecture
/// tool on its typed path and on its CLI fallback.
///
/// The fallback path is proved by a `baseline` with no entries, which only the
/// CLI reads: `empty_baseline` is a dead-code baseline of an empty project.
///
/// # Panics
///
/// Panics when a surface fails or returns another root `kind`.
pub fn architecture_envelopes(
    server: &mut McpServer,
    root: &Path,
    empty_baseline: &Path,
    workspace: Option<&str>,
) -> Vec<(String, Value)> {
    let mut args = vec!["architecture".to_string()];
    let mut arguments = json!({"root": root.display().to_string(), "no_cache": true});
    if let Some(name) = workspace {
        args.extend(["--workspace".to_string(), name.to_string()]);
        arguments["workspace"] = json!(name);
    }
    let cli = cli_envelope(&run_cli(root, &args));
    let api = fallow_engine::programmatic::run_architecture(
        &fallow_engine::programmatic::ArchitectureOptions {
            analysis: fallow_engine::programmatic::AnalysisOptions {
                root: Some(root.to_path_buf()),
                workspace: workspace.map(|name| vec![name.to_string()]),
                no_cache: true,
                explain: true,
                ..fallow_engine::programmatic::AnalysisOptions::default()
            },
            ..fallow_engine::programmatic::ArchitectureOptions::default()
        },
    )
    .and_then(fallow_engine::programmatic::serialize_architecture_programmatic_json)
    .map_or_else(
        |err| panic!("fallow_engine run_architecture failed: {err:?}"),
        crate::common::analysis,
    );
    arguments["kind"] = json!("architecture");
    let typed = server.call_tool("analyze", &arguments);
    let mut fallback_arguments = arguments;
    fallback_arguments["baseline"] = json!(empty_baseline.display().to_string());
    let fallback = server.call_tool("analyze", &fallback_arguments);
    assert!(
        fallback.get("baseline_staleness").is_some(),
        "the MCP architecture call with a baseline did not take the CLI path: {fallback}"
    );
    let envelopes = vec![
        ("CLI".to_string(), cli),
        ("fallow_engine".to_string(), api),
        ("MCP Typed".to_string(), typed),
        ("MCP CliFallback".to_string(), fallback),
    ];
    for (label, envelope) in &envelopes {
        assert_eq!(
            envelope["kind"], "architecture",
            "{label} returned another root kind: {envelope}"
        );
    }
    envelopes
}

/// The finding keys of each labelled `fallow architecture` envelope.
pub fn architecture_keys(envelopes: &[(String, Value)]) -> Vec<(String, KeySet)> {
    envelopes
        .iter()
        .map(|(label, envelope)| (label.clone(), dead_code_keys(envelope)))
        .collect()
}

/// Run one analysis through `fallow_engine` in this process and reduce it to keys.
///
/// # Panics
///
/// Panics when the programmatic run fails.
pub fn api_keys(analysis: Analysis, root: &Path, scope: &Scope) -> KeySet {
    analysis.keys(&api_envelope(analysis, root, scope))
}

/// Run one analysis through `fallow_engine` in this process and return its
/// programmatic envelope. See [`api_keys`].
pub fn api_envelope(analysis: Analysis, root: &Path, scope: &Scope) -> Value {
    let options = fallow_engine::programmatic::AnalysisOptions {
        root: Some(root.to_path_buf()),
        no_cache: true,
        production: scope.production,
        production_override: scope.production.then_some(true),
        changed_since: scope.changed_since.clone(),
        diff_file: scope.diff_file.clone(),
        workspace: scope.workspace.clone().map(|workspace| vec![workspace]),
        changed_workspaces: scope.changed_workspaces.clone(),
        no_baseline: scope.no_baseline,
        no_package_baselines: scope.no_package_baselines,
        explain: true,
        ..fallow_engine::programmatic::AnalysisOptions::default()
    };
    match analysis {
        Analysis::DeadCode => fallow_engine::programmatic::run_dead_code(
            &fallow_engine::programmatic::DeadCodeOptions {
                analysis: options,
                ..fallow_engine::programmatic::DeadCodeOptions::default()
            },
        )
        .and_then(fallow_engine::programmatic::serialize_dead_code_programmatic_json),
        Analysis::Duplication => fallow_engine::programmatic::run_duplication(
            &fallow_engine::programmatic::DuplicationOptions {
                analysis: options,
                ..fallow_engine::programmatic::DuplicationOptions::default()
            },
        )
        .and_then(fallow_engine::programmatic::serialize_duplication_programmatic_json),
        Analysis::Health => fallow_engine::programmatic::run_health(
            &fallow_engine::programmatic::ComplexityOptions {
                analysis: options,
                ..fallow_engine::programmatic::ComplexityOptions::default()
            },
        )
        .and_then(fallow_engine::programmatic::serialize_health_programmatic_json),
        Analysis::Architecture => fallow_engine::programmatic::run_architecture(
            &fallow_engine::programmatic::ArchitectureOptions {
                analysis: options,
                ..fallow_engine::programmatic::ArchitectureOptions::default()
            },
        )
        .and_then(fallow_engine::programmatic::serialize_architecture_programmatic_json),
    }
    .map_or_else(
        |err| panic!("fallow_engine {analysis:?} failed: {err:?}"),
        crate::common::analysis,
    )
}

/// Run `fallow_engine` dead-code analysis with a saved dead-code baseline and
/// return its programmatic envelope.
///
/// # Panics
///
/// Panics when the programmatic run fails.
pub fn api_dead_code_envelope_with_baseline(root: &Path, baseline: &Path) -> Value {
    let options = fallow_engine::programmatic::DeadCodeOptions {
        analysis: fallow_engine::programmatic::AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            explain: true,
            ..fallow_engine::programmatic::AnalysisOptions::default()
        },
        ..fallow_engine::programmatic::DeadCodeOptions::default()
    };
    fallow_engine::programmatic::run_dead_code_with_baseline(&options, Some(baseline))
        .and_then(fallow_engine::programmatic::serialize_dead_code_programmatic_json)
        .map_or_else(
            |err| panic!("fallow_engine dead-code with a baseline failed: {err:?}"),
            crate::common::analysis,
        )
}

/// Run `fallow security --candidates` through the CLI and return its envelope.
pub fn cli_security(root: &Path) -> Value {
    cli_envelope(&run_cli(
        root,
        &["security".to_string(), "--candidates".to_string()],
    ))
}

/// Run the MCP `security` tool. The tool has no typed path: it
/// always runs the CLI in a subprocess.
pub fn mcp_security(server: &mut McpServer, root: &Path) -> Value {
    server.call_tool(
        "security",
        &json!({"candidates":true,"root": root.display().to_string(), "no_cache": true}),
    )
}

/// Run `fallow_engine` dead-code analysis in this process and return its
/// security findings as `{ "security_findings": [...] }`, with root-relative
/// paths. The shared pipeline gives security findings to every run whose
/// config enables a security rule. The JSON envelope does not serialize them,
/// so this reads the typed results.
///
/// # Panics
///
/// Panics when the programmatic run fails.
pub fn api_security(root: &Path) -> Value {
    let options = fallow_engine::programmatic::DeadCodeOptions {
        analysis: fallow_engine::programmatic::AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..fallow_engine::programmatic::AnalysisOptions::default()
        },
        ..fallow_engine::programmatic::DeadCodeOptions::default()
    };
    let output = fallow_engine::programmatic::run_dead_code(&options)
        .unwrap_or_else(|err| panic!("fallow_engine dead-code failed: {err:?}"));
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let findings: Vec<Value> = output
        .output
        .results
        .security_findings
        .iter()
        .map(|finding| {
            let relative = finding
                .path
                .strip_prefix(&output.root)
                .or_else(|_| finding.path.strip_prefix(root))
                .or_else(|_| finding.path.strip_prefix(&canonical_root))
                .unwrap_or(&finding.path);
            let mut value = serde_json::to_value(finding).expect("security finding serializes");
            value["path"] = json!(relative.to_string_lossy().replace('\\', "/"));
            value
        })
        .collect();
    json!({ "security_findings": findings })
}

/// Run a dead-code finding-id query through the CLI and return its envelope.
pub fn cli_finding_id_query(root: &Path, ids: &[String], baseline_dir: Option<&Path>) -> Value {
    let mut args = vec!["dead-code".to_string()];
    if let Some(dir) = baseline_dir {
        let file = fallback_baseline(Analysis::DeadCode, dir, false);
        args.extend(["--baseline".to_string(), file.display().to_string()]);
    }
    for id in ids {
        args.extend(["--finding-id".to_string(), id.clone()]);
    }
    cli_envelope(&run_cli(root, &args))
}

/// Run a dead-code finding-id query through `fallow_engine` in this process.
///
/// # Panics
///
/// Panics when the programmatic run fails.
pub fn api_finding_id_query(root: &Path, ids: &[String]) -> Value {
    let options = fallow_engine::programmatic::DeadCodeOptions {
        analysis: fallow_engine::programmatic::AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            explain: true,
            ..fallow_engine::programmatic::AnalysisOptions::default()
        },
        finding_ids: ids.to_vec(),
        ..fallow_engine::programmatic::DeadCodeOptions::default()
    };
    fallow_engine::programmatic::run_dead_code(&options)
        .and_then(fallow_engine::programmatic::serialize_dead_code_programmatic_json)
        .map_or_else(
            |err| panic!("fallow_engine finding-id query failed: {err:?}"),
            crate::common::analysis,
        )
}

/// Run a dead-code finding-id query through the MCP `analyze` tool on `path`.
///
/// # Panics
///
/// Panics when the call did not take `path`.
pub fn mcp_finding_id_query(
    server: &mut McpServer,
    path: McpPath,
    root: &Path,
    ids: &[String],
    scratch: &Path,
) -> Value {
    let mut arguments = json!({
        "root": root.display().to_string(),
        "no_cache": true,
        "kind":"dead-code",
        "finding_ids": ids,
    });
    if path == McpPath::CliFallback {
        arguments["baseline"] = json!(fallback_baseline(Analysis::DeadCode, scratch, false));
    }
    let envelope = server.call_tool("analyze", &arguments);
    assert_eq!(
        envelope.get("baseline_staleness").is_some(),
        path == McpPath::CliFallback,
        "unexpected route: {envelope}"
    );
    envelope
}

/// The base ref of every audit run: the base commit of a generated project.
pub const AUDIT_BASE_REF: &str = "HEAD~1";

/// Run `fallow audit` against the base commit and return its envelope.
pub fn cli_audit(root: &Path) -> Value {
    cli_audit_skipping(root, &[])
}

/// Run `fallow audit` with one `--skip-analyses` flag for each entry of `skip` against
/// the base commit, and return its envelope.
pub fn cli_audit_skipping(root: &Path, skip: &[&str]) -> Value {
    let mut args = vec![
        "audit".to_string(),
        "--base".to_string(),
        AUDIT_BASE_REF.to_string(),
    ];
    for analysis in skip {
        args.extend(["--skip-analyses".to_string(), (*analysis).to_string()]);
    }
    cli_envelope(&run_cli(root, &args))
}

/// Run the MCP `audit` tool against the base commit and return its envelope.
/// `server` must be a [`McpServer::start_typed_only`] server, so the result
/// comes from the typed path.
pub fn mcp_audit(server: &mut McpServer, root: &Path) -> Value {
    server.call_tool(
        "audit",
        &json!({
            "root": root.display().to_string(),
            "base": AUDIT_BASE_REF,
            "no_cache": true,
        }),
    )
}

/// Run the typed MCP audit with an explicit `skip_analyses` list.
pub fn mcp_audit_skipping(server: &mut McpServer, root: &Path, skip: &[&str]) -> Value {
    server.call_tool(
        "audit",
        &json!({
            "root": root.display().to_string(),
            "base": AUDIT_BASE_REF,
            "no_cache": true,
            "skip_analyses": skip,
        }),
    )
}

/// Run `fallow_engine::programmatic::run_audit` in this process against the base commit. The
/// gate stays unset, as in [`cli_audit`] and [`mcp_audit`], so `audit.gate`
/// in config decides it.
///
/// # Panics
///
/// Panics when the programmatic run fails.
pub fn api_audit(root: &Path) -> Value {
    api_audit_with_health(root, None)
}

/// [`api_audit`] with the `health` option set to `health`. `Some(false)`
/// skips the health domain, as `fallow audit --skip-analyses health` does.
///
/// # Panics
///
/// Panics when the programmatic run fails.
pub fn api_audit_with_health(root: &Path, health: Option<bool>) -> Value {
    let options = fallow_engine::programmatic::AuditOptions {
        analysis: fallow_engine::programmatic::AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            explain: true,
            ..fallow_engine::programmatic::AnalysisOptions::default()
        },
        base: Some(AUDIT_BASE_REF.to_string()),
        min_invocations_hot: 100,
        health,
        ..fallow_engine::programmatic::AuditOptions::default()
    };
    fallow_engine::programmatic::run_audit(&options)
        .and_then(fallow_engine::programmatic::serialize_audit_programmatic_json)
        .map_or_else(
            |err| panic!("fallow_engine audit failed: {err:?}"),
            crate::common::analysis,
        )
}

/// Run `fallow_engine::programmatic::run_combined` in this process and return its programmatic
/// JSON envelope.
///
/// # Panics
///
/// Panics when the programmatic run fails.
pub fn api_combined(root: &Path) -> Value {
    let options = fallow_engine::programmatic::CombinedOptions {
        analysis: fallow_engine::programmatic::AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            explain: true,
            ..fallow_engine::programmatic::AnalysisOptions::default()
        },
        ..fallow_engine::programmatic::CombinedOptions::default()
    };
    fallow_engine::programmatic::run_combined(&options)
        .and_then(fallow_engine::programmatic::serialize_combined_programmatic_json)
        .map_or_else(
            |err| panic!("fallow_engine combined failed: {err:?}"),
            crate::common::analysis,
        )
}

/// Run `fallow_engine::programmatic::run_feature_flags` in this process and return its JSON
/// envelope.
///
/// # Panics
///
/// Panics when the programmatic run fails.
pub fn api_feature_flags(root: &Path) -> Value {
    let options = fallow_engine::programmatic::FeatureFlagsOptions {
        analysis: fallow_engine::programmatic::AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..fallow_engine::programmatic::AnalysisOptions::default()
        },
        ..fallow_engine::programmatic::FeatureFlagsOptions::default()
    };
    fallow_engine::programmatic::run_feature_flags(&options)
        .and_then(fallow_engine::programmatic::serialize_feature_flags_programmatic_json)
        .unwrap_or_else(|err| panic!("fallow_engine feature_flags failed: {err:?}"))
}

/// Run `fallow_engine::programmatic::run_decision_surface` in this process against the base
/// commit and return its JSON envelope.
///
/// # Panics
///
/// Panics when the programmatic run fails.
pub fn api_decision_surface(root: &Path) -> Value {
    let options = fallow_engine::programmatic::DecisionSurfaceOptions {
        analysis: fallow_engine::programmatic::AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..fallow_engine::programmatic::AnalysisOptions::default()
        },
        base: Some(AUDIT_BASE_REF.to_string()),
        max_decisions: None,
    };
    fallow_engine::programmatic::run_decision_surface(&options)
        .and_then(fallow_engine::programmatic::serialize_decision_surface_programmatic_json)
        .unwrap_or_else(|err| panic!("fallow_engine decision_surface failed: {err:?}"))
}

/// Run `fallow audit` against the base commit with an isolated temporary
/// directory and fresh cache directory (without `--no-cache`). When the CLI
/// takes the in-memory base replay path it creates no reusable worktree under
/// `temp_dir`; when it falls back to a worktree, `BaseWorktree::reuse_or_create`
/// writes a `fallow-audit-base-cache-*` entry under `temp_dir`.
pub fn cli_audit_with_isolated_env(root: &Path, temp_dir: &Path, cache_dir: &Path) -> Value {
    let mut command = Command::new(fallow_bin());
    scrub_environment(&mut command);
    command
        .env("TMPDIR", temp_dir)
        .env("TEMP", temp_dir)
        .env("TMP", temp_dir)
        .env("FALLOW_CACHE_DIR", cache_dir)
        .args([
            "audit",
            "--base",
            AUDIT_BASE_REF,
            "--format",
            "json",
            "--quiet",
        ])
        .arg("--root")
        .arg(root);
    let output = CommandOutput::from_process(command.output().expect("run the fallow binary"));
    cli_envelope(&output)
}

/// Run `fallow audit` against the base commit with additional CLI arguments.
pub fn cli_audit_with_args(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec![
        "audit".to_string(),
        "--base".to_string(),
        AUDIT_BASE_REF.to_string(),
    ];
    args.extend(extra.iter().map(|arg| (*arg).to_string()));
    cli_envelope(&run_cli(root, &args))
}

/// Run the MCP `audit` tool against the base commit with extra JSON parameters
/// merged into the call arguments.
pub fn mcp_audit_with_args(server: &mut McpServer, root: &Path, extra: &Value) -> Value {
    let mut args = json!({
        "root": root.display().to_string(),
        "base": AUDIT_BASE_REF,
        "no_cache": true,
    });
    if let (Some(target), Some(source)) = (args.as_object_mut(), extra.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    server.call_tool("audit", &args)
}

/// Run `fallow_engine::programmatic::run_audit` with explicit options.
///
/// # Panics
///
/// Panics when the programmatic run fails.
pub fn api_audit_with_options(options: &fallow_engine::programmatic::AuditOptions) -> Value {
    fallow_engine::programmatic::run_audit(options)
        .and_then(fallow_engine::programmatic::serialize_audit_programmatic_json)
        .map_or_else(
            |err| panic!("fallow_engine audit failed: {err:?}"),
            crate::common::analysis,
        )
}
