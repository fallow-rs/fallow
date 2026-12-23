//! Assertions and runtime helpers shared by the integration tests.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use fallow_coverage_extensions::{ExtensionError, ExtensionOptions};
use oxc_allocator::Allocator;
use oxc_coverage_instrument::{InstrumentOptions, InstrumentResult};
use oxc_parser::Parser;
use oxc_span::SourceType;

/// Instrument with the default [`InstrumentOptions`] and `extensions`.
pub fn instrument(
    source: &str,
    filename: &str,
    extensions: &ExtensionOptions,
) -> Result<InstrumentResult, ExtensionError> {
    fallow_coverage_extensions::instrument(
        source,
        filename,
        &InstrumentOptions::default(),
        extensions,
    )
}

const NODE_WORKER_SCRIPT: &str = r"
const readline = require('node:readline');
const util = require('node:util');
const vm = require('node:vm');

const REQUEST_TIMEOUT_MS = 10_000;
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
const queue = [];
let busy = false;
let closed = false;
let failCurrent = null;

const formatErr = (err) => (err && err.stack ? String(err.stack) : String(err));

process.on('unhandledRejection', (reason) => {
  if (failCurrent) {
    failCurrent(new Error('unhandledRejection: ' + formatErr(reason)));
  }
});
process.on('uncaughtException', (err) => {
  if (failCurrent) {
    failCurrent(new Error('uncaughtException: ' + formatErr(err)));
  }
});

async function runRequest(req) {
  const logs = [];
  const errs = [];
  const fmt = (...args) => util.format(...args);
  const sandbox = {
    console: {
      log: (...args) => logs.push(fmt(...args)),
      error: (...args) => errs.push(fmt(...args)),
      warn: (...args) => errs.push(fmt(...args)),
    },
    setTimeout,
    clearTimeout,
    setImmediate,
    clearImmediate,
    queueMicrotask,
    performance: { now: () => performance.now() },
  };
  const ctx = vm.createContext(sandbox);
  let timer = null;
  const asyncFailure = new Promise((_, reject) => {
    failCurrent = reject;
  });
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => {
      reject(new Error('node worker request timed out after ' + REQUEST_TIMEOUT_MS + 'ms'));
    }, REQUEST_TIMEOUT_MS);
    if (typeof timer.unref === 'function') timer.unref();
  });
  try {
    const res = vm.runInContext(req.code, ctx);
    if (res && typeof res.then === 'function') {
      await Promise.race([res, asyncFailure, timeout]);
    } else {
      await Promise.race([new Promise((resolve) => setImmediate(resolve)), asyncFailure, timeout]);
    }
    return { ok: true, stdout: logs.join('\n') + (logs.length ? '\n' : ''), stderr: errs.join('\n') };
  } catch (err) {
    const msg = formatErr(err);
    return { ok: false, stdout: logs.join('\n'), stderr: errs.length ? errs.join('\n') + '\n' + msg : msg };
  } finally {
    failCurrent = null;
    if (timer !== null) clearTimeout(timer);
  }
}

async function drain() {
  if (busy) return;
  busy = true;
  while (queue.length > 0) {
    const line = queue.shift();
    const res = await runRequest(JSON.parse(line));
    process.stdout.write(JSON.stringify(res) + '\n');
  }
  busy = false;
  if (closed) process.exit(0);
}

rl.on('line', (line) => {
  if (!line) return;
  queue.push(line);
  void drain();
});
rl.on('close', () => {
  closed = true;
  if (!busy) process.exit(0);
});
";

/// Output captured from a single isolated `vm.Context` evaluation in the shared
/// Node worker.
pub struct NodeEvalResult {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

struct NodeWorker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for NodeWorker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl NodeWorker {
    fn spawn() -> Self {
        let mut child = Command::new("node")
            .arg("--input-type=commonjs")
            .arg("--eval")
            .arg(NODE_WORKER_SCRIPT)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("node must be available");
        let stdin = child.stdin.take().expect("node stdin");
        let stdout = BufReader::new(child.stdout.take().expect("node stdout"));
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn eval(&mut self, code: &str) -> Result<NodeEvalResult, String> {
        let request = serde_json::json!({ "code": code }).to_string();
        writeln!(self.stdin, "{request}").map_err(|e| format!("write node worker request: {e}"))?;
        self.stdin
            .flush()
            .map_err(|e| format!("flush node worker request: {e}"))?;
        let mut line = String::new();
        let bytes = self
            .stdout
            .read_line(&mut line)
            .map_err(|e| format!("read node worker response: {e}"))?;
        if bytes == 0 {
            return Err("node worker exited before responding".to_string());
        }
        let response: serde_json::Value =
            serde_json::from_str(&line).map_err(|e| format!("bad worker JSON {line:?}: {e}"))?;
        Ok(NodeEvalResult {
            ok: response["ok"].as_bool().unwrap_or(false),
            stdout: response["stdout"].as_str().unwrap_or_default().to_string(),
            stderr: response["stderr"].as_str().unwrap_or_default().to_string(),
        })
    }
}

/// Evaluate JavaScript in a fresh `vm.Context` inside a shared Node worker.
///
/// Awaits the completion value (with a 10-second per-request deadline) and one
/// immediate turn for detached rejections; timers that outlive the completion
/// value are not awaited. Tests that depend on process-level hooks such as
/// `unhandledRejection`, ESM module loading, or hashbang file execution should
/// spawn `node` directly.
pub fn eval_in_node_worker(code: &str) -> NodeEvalResult {
    static WORKER: OnceLock<Mutex<Option<NodeWorker>>> = OnceLock::new();
    let mutex = WORKER.get_or_init(|| Mutex::new(None));
    let mut slot = mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !slot.as_mut().is_some_and(NodeWorker::is_alive) {
        *slot = Some(NodeWorker::spawn());
    }
    let result = slot.as_mut().expect("worker spawned").eval(code);
    match result {
        Ok(eval_result) => eval_result,
        Err(err) => {
            *slot = None;
            panic!("{err}");
        }
    }
}

/// Assert that `code` parses cleanly under the source type `filename` implies.
///
/// # Panics
///
/// Panics if `filename` has no extension `oxc_span` recognises.
pub fn assert_reparses(code: &str, filename: &str) {
    let allocator = Allocator::default();
    let source_type = SourceType::from_path(filename)
        .unwrap_or_else(|_| panic!("{filename}: unable to determine source type from path"));
    let parsed = Parser::new(&allocator, code, source_type).parse();
    let diagnostics = parsed
        .diagnostics
        .errors()
        .map(|error| format!("{error}"))
        .collect::<Vec<_>>();
    assert!(
        diagnostics.is_empty(),
        "{filename}: instrumented code has parse diagnostics: {}",
        diagnostics.join("; ")
    );
}
