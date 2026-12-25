//! The MCP server of `fallow` for TypeScript and JavaScript codebases.
//!
//! User documentation for the MCP server is on [fallow.tools](https://fallow.tools/docs/integrations/mcp/):
//!
//! - [MCP server](https://fallow.tools/docs/integrations/mcp/)
//! - [Agent skills](https://fallow.tools/docs/integrations/agent-skills/)

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests use unwrap and expect to keep fixture setup concise"
    )
)]

use std::process::ExitCode;

use rmcp::ServiceExt;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

mod nearest;
mod outside_config;
mod params;
mod resources;
mod root_scope;
mod routes;
pub mod schemas;
mod scope;
mod server;
mod skills;
mod stdio;
mod tasks;
mod tool_guides;
mod tools;
mod warm_session;

#[cfg(all(test, windows))]
mod test_support {
    /// Serializes the Windows process-tree lifecycle tests. Each one spawns a
    /// nested PowerShell tree; running them concurrently on a loaded CI runner
    /// multiplies process-spawn latency past the fixture timeouts and they
    /// contend on the shared kill-target registry (issue #2112). A tokio mutex
    /// is used so async tests can hold the guard across await points. Nextest
    /// starts a process for each test, so a test that takes this lock also
    /// needs the `windows-process-tree` group in `.config/nextest.toml`.
    pub static PROCESS_TREE_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
}

/// Run the MCP stdio server and return the process exit code.
///
/// The standalone `fallow-mcp` binary and the multicall `fallow mcp-server`
/// subcommand both delegate here, so the runtime construction, stdio wiring,
/// and version-probe semantics stay identical regardless of entry point. A
/// dedicated multi-threaded runtime is built here (rather than via
/// `#[tokio::main]`) so the synchronous CLI can call this without an ambient
/// async context.
///
/// The arguments of the process can narrow the advertised tools. An argument
/// that the server does not know ends it with exit code 2.
pub fn run_stdio_server() -> ExitCode {
    let args_os: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if let Some((provider, provider_args)) = tools::bundled_provider_invocation(&args_os) {
        return tools::run_bundled_provider(provider, provider_args);
    }
    run_stdio_server_with_args(
        args_os
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect(),
    )
}

/// [`run_stdio_server`] with `args` in place of the process arguments, for a
/// host process whose own arguments are not server arguments. `args` does not
/// hold the program name.
pub fn run_stdio_server_with_args(args: Vec<String>) -> ExitCode {
    let args_os: Vec<std::ffi::OsString> = args.iter().map(std::ffi::OsString::from).collect();
    if let Some((provider, provider_args)) = tools::bundled_provider_invocation(&args_os) {
        return tools::run_bundled_provider(provider, provider_args);
    }
    // The server starts itself again with this flag to run one Code Mode
    // snippet in a process that it can kill.
    if args.iter().any(|arg| arg == tools::CODE_MODE_WORKER_FLAG) {
        return tools::run_code_mode_worker();
    }

    // Honor `--version` / `-V` / `-v` before starting the stdio server, so a
    // version probe gets a parseable `<bin> <version>` line instead of the
    // server hanging on an absent MCP handshake. Matches the CLI's clap shape.
    // The multicall entry passes argv as `fallow mcp-server --version`, which
    // still matches here because the scan covers every argument.
    if args
        .iter()
        .any(|arg| arg == "--version" || arg == "-V" || arg == "-v")
    {
        #[expect(
            clippy::print_stdout,
            reason = "version query writes to stdout by design"
        )]
        {
            println!("fallow-mcp {}", env!("CARGO_PKG_VERSION"));
        }
        return ExitCode::SUCCESS;
    }

    let scope = match scope::ServerScope::from_process_env(args) {
        Ok(scope) => scope,
        Err(error) => {
            #[expect(
                clippy::print_stderr,
                reason = "a configuration error writes to stderr by design"
            )]
            {
                eprintln!("fallow-mcp: {error}");
            }
            return ExitCode::from(2);
        }
    };

    // Tool calls run analysis on per-call worker pools. A blocking thread
    // that reaches a parse another way still gets the worker stack.
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(fallow_engine::thread_pool::WORKER_STACK_SIZE)
        .on_thread_start(|| {
            fallow_engine::thread_pool::register_thread_stack(
                fallow_engine::thread_pool::WORKER_STACK_SIZE,
            );
        })
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            #[expect(
                clippy::print_stderr,
                reason = "startup failure diagnostic writes to stderr by design"
            )]
            {
                eprintln!("fallow-mcp: failed to start tokio runtime: {error}");
            }
            return ExitCode::FAILURE;
        }
    };

    match runtime.block_on(serve_stdio(scope)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            #[expect(
                clippy::print_stderr,
                reason = "server failure diagnostic writes to stderr by design"
            )]
            {
                eprintln!("fallow-mcp: {error}");
            }
            ExitCode::FAILURE
        }
    }
}

/// The tracing filter from `RUST_LOG`: `target=level` and `level` directives.
/// A directive that does not parse, such as a span or field filter, is
/// skipped. An unset or empty variable logs errors only.
fn rust_log_filter(rust_log: Option<&str>) -> Targets {
    let readable: Vec<&str> = rust_log
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|directive| !directive.is_empty() && directive.parse::<Targets>().is_ok())
        .collect();
    if readable.is_empty() {
        return Targets::new().with_default(LevelFilter::ERROR);
    }
    readable.join(",").parse().unwrap_or_default()
}

/// Serve the MCP tool router over stdin/stdout until the client disconnects.
/// Split out of [`run_stdio_server`] so runtime construction stays synchronous.
async fn serve_stdio(scope: scope::ServerScope) -> Result<(), Box<dyn std::error::Error>> {
    // The builder alone keeps INFO and above. The target filter decides.
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .finish()
        .with(rust_log_filter(std::env::var("RUST_LOG").ok().as_deref()))
        .init();

    warm_session::install_from_env();
    if scope.is_restricted() {
        tracing::info!(tools = ?scope.enabled_tools(), "the server configuration restricts the tools");
    }
    let server = server::FallowMcp::with_scope(scope);
    let tasks = server.task_store();
    let (stdin, stdout) = rmcp::transport::stdio();
    let service = server
        .serve(stdio::StdioTransport::new(stdin, stdout))
        .await?;
    let waited = service.waiting().await;
    tasks.shutdown().await;
    waited?;
    Ok(())
}
