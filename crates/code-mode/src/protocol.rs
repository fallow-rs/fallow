//! NDJSON wire protocol between `fallow-code-mode` and `fallow-code-worker.mjs`.

use std::io::{self, BufRead};
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Current wire protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

/// Maximum allowed size of a single protocol frame (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Maximum time to wait for `ready` after spawning the worker.
pub const READY_TIMEOUT: Duration = Duration::from_secs(5);

/// Maximum time to wait for `eval_config` to finish.
pub const EVAL_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum time to wait for `run_rules` to finish.
pub const RULES_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum number of `host_query` frames allowed during one `run_rules` call.
pub const MAX_HOST_QUERY_FRAMES: usize = 256;

/// Maximum number of queries allowed in a single `host_query` frame.
pub const MAX_QUERIES_PER_FRAME: usize = 64;

/// Grace period after sending `shutdown` before terminating the process tree.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// Workspace summary passed into `ctx.workspaces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceHint {
    pub name: String,
    pub root: String,
}

/// Target `(namespace, id)` pair sent in `run_rules`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleTarget {
    pub namespace: String,
    pub id: String,
}

/// Request frames sent from the Rust host to the JS worker.
#[derive(Debug, Serialize)]
pub struct HostEnvelope<'a> {
    pub n: &'a str,
    #[serde(flatten)]
    pub payload: HostPayload<'a>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HostPayload<'a> {
    Hello {
        protocol: u32,
        fallow_version: &'a str,
    },
    EvalConfig {
        id: u64,
        config_path: &'a str,
        root: &'a str,
        fallow_version: &'a str,
        workspaces: &'a [WorkspaceHint],
        fallback_roots: &'a [String],
    },
    RunRules {
        id: u64,
        rules: &'a [RuleTarget],
    },
    HostResult {
        id: u64,
        results: &'a [serde_json::Value],
    },
    Shutdown,
}

/// Runtime metadata reported by the worker in `ready`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerRuntimeInfo {
    pub name: String,
    pub version: String,
}

/// Metadata for a custom rule extracted from `customRules`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerRuleMeta {
    pub namespace: String,
    pub id: String,
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

/// Manifest of code-only extensions returned alongside the static config JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerManifest {
    #[serde(default)]
    pub rules: Vec<WorkerRuleMeta>,
}

/// A local file read or module loaded by the config, with its read-time SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerFileInput {
    pub path: PathBuf,
    pub sha256: Option<String>,
}

/// A `ctx.fs.glob` query recorded during config evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerGlobInput {
    pub pattern: String,
    pub sha256: String,
}

/// An environment variable read via `ctx.env.get` during config evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerEnvInput {
    pub name: String,
    pub sha256: Option<String>,
}

/// All tracked inputs read during config evaluation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerInputs {
    #[serde(default)]
    pub modules: Vec<WorkerFileInput>,
    #[serde(default)]
    pub files: Vec<WorkerFileInput>,
    #[serde(default)]
    pub globs: Vec<WorkerGlobInput>,
    #[serde(default)]
    pub env: Vec<WorkerEnvInput>,
    #[serde(default)]
    pub bare_imports: bool,
}

/// One graph or facts query sent by a custom rule inside a `host_query` batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostQueryItem {
    pub op: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

/// One raw finding returned by a custom rule inside `rules_result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerCustomFinding {
    pub namespace: String,
    pub id: String,
    pub path: String,
    #[serde(default = "default_one")]
    pub line: u32,
    #[serde(default)]
    pub col: u32,
    #[serde(default)]
    pub matched: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

const fn default_one() -> u32 {
    1
}

/// Execution telemetry for one custom rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerRuleStat {
    pub namespace: String,
    pub id: String,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub queries: u64,
}

/// Source location reported on a worker error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireErrorLocation {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
}

/// Response frames sent from the JS worker to the Rust host.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerPayload {
    Ready {
        protocol: u32,
        runtime: WorkerRuntimeInfo,
        #[serde(default)]
        load_hook: bool,
    },
    EvalResult {
        id: u64,
        config: serde_json::Value,
        #[serde(default)]
        manifest: WorkerManifest,
        #[serde(default)]
        inputs: WorkerInputs,
    },
    HostQuery {
        id: u64,
        request: u64,
        #[serde(default)]
        queries: Vec<HostQueryItem>,
    },
    RulesResult {
        id: u64,
        #[serde(default)]
        findings: Vec<WorkerCustomFinding>,
        #[serde(default)]
        stats: Vec<WorkerRuleStat>,
    },
    Error {
        code: String,
        message: String,
        #[serde(default)]
        hint: Option<String>,
        #[serde(default)]
        location: Option<WireErrorLocation>,
        #[serde(default)]
        inputs: Option<WorkerInputs>,
    },
    Log {
        level: String,
        message: String,
    },
}

#[derive(Debug, Deserialize)]
pub struct WorkerEnvelope {
    pub n: String,
    #[serde(flatten)]
    pub payload: WorkerPayload,
}

/// Result of reading one stdout line from the worker.
pub enum StdoutLine {
    /// A line within `MAX_FRAME_BYTES`.
    Line(String),
    /// A line that exceeded `MAX_FRAME_BYTES` and started with the nonce marker.
    OversizedFrame,
    /// A line that exceeded `MAX_FRAME_BYTES` without the nonce marker (discarded noise).
    OversizedNoise,
    /// EOF reached.
    Eof,
}

enum LineState {
    Collecting(Vec<u8>),
    Oversized { looks_like_frame: bool },
}

impl LineState {
    fn push_chunk(&mut self, chunk: &[u8], nonce_prefix: &str, max_bytes: usize) {
        let Self::Collecting(buf) = self else {
            return;
        };
        if buf.len().saturating_add(chunk.len()) <= max_bytes {
            buf.extend_from_slice(chunk);
            return;
        }
        let prefix_need = nonce_prefix.len().saturating_add(16);
        if buf.len() < prefix_need {
            let want = (prefix_need - buf.len()).min(chunk.len());
            buf.extend_from_slice(&chunk[..want]);
        }
        let looks_like_frame = String::from_utf8_lossy(buf).starts_with(nonce_prefix);
        *self = Self::Oversized { looks_like_frame };
    }

    fn finish(self, strip_cr: bool, eof: bool) -> StdoutLine {
        match self {
            Self::Oversized {
                looks_like_frame: true,
            } => StdoutLine::OversizedFrame,
            Self::Oversized {
                looks_like_frame: false,
            } => StdoutLine::OversizedNoise,
            Self::Collecting(mut buf) => {
                if eof && buf.is_empty() {
                    return StdoutLine::Eof;
                }
                if strip_cr && buf.last() == Some(&b'\r') {
                    buf.pop();
                }
                StdoutLine::Line(String::from_utf8_lossy(&buf).into_owned())
            }
        }
    }
}

/// Reads one newline-delimited record from `reader`, streaming and discarding
/// oversized non-nonce lines so stray user output cannot exhaust memory or break
/// protocol framing.
pub fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    nonce_prefix: &str,
    max_bytes: usize,
) -> io::Result<StdoutLine> {
    let mut state = LineState::Collecting(Vec::new());

    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(state.finish(false, true));
        }

        let newline_pos = available.iter().position(|&b| b == b'\n');
        let take = newline_pos.unwrap_or(available.len());
        state.push_chunk(&available[..take], nonce_prefix, max_bytes);

        let consume = newline_pos.map_or(take, |pos| pos + 1);
        reader.consume(consume);

        if newline_pos.is_some() {
            return Ok(state.finish(true, false));
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn discards_oversized_noise_and_reads_following_frame() {
        let nonce_prefix = r#"{"n":"abc123","#;
        let big_noise = "x".repeat(128);
        let frame = r#"{"n":"abc123","kind":"ready","protocol":1,"runtime":{"name":"node","version":"24.0.0"}}"#;
        let data = format!("{big_noise}\n{frame}\n");
        let mut cursor = Cursor::new(data.into_bytes());

        assert!(matches!(
            read_bounded_line(&mut cursor, nonce_prefix, 64).unwrap(),
            StdoutLine::OversizedNoise
        ));
        match read_bounded_line(&mut cursor, nonce_prefix, 256).unwrap() {
            StdoutLine::Line(line) => assert_eq!(line, frame),
            _ => panic!("expected frame line"),
        }
        assert!(matches!(
            read_bounded_line(&mut cursor, nonce_prefix, 256).unwrap(),
            StdoutLine::Eof
        ));
    }

    #[test]
    fn detects_oversized_protocol_frame() {
        let nonce_prefix = r#"{"n":"abc123","#;
        let big_frame = format!(
            r#"{nonce_prefix}"kind":"eval_result","pad":"{}"}}"#,
            "a".repeat(128)
        );
        let mut cursor = Cursor::new(format!("{big_frame}\n").into_bytes());
        assert!(matches!(
            read_bounded_line(&mut cursor, nonce_prefix, 64).unwrap(),
            StdoutLine::OversizedFrame
        ));
    }
}
