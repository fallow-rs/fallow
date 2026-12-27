//! Shared subprocess lifecycle management for Fallow.
//!
//! Protocol adapters and analysis facades use the same registered child
//! handles and operating-system process-tree primitives. This keeps timeout
//! cleanup and signal cleanup identical without introducing dependencies on
//! the CLI crate.
//!
//! The optional `tokio` feature adds async command setup and bounded cleanup
//! while preserving the same operating-system tree owner.
//!
//! User documentation for the `fallow` command line is in the [CLI reference](https://fallow.tools/docs/cli/).

mod cleanup_paths;
#[cfg(feature = "extension")]
pub mod extension;
mod host_paths;
mod inherited_fds;
pub mod js_runtime;
#[cfg(target_os = "linux")]
mod proc_state;
mod process_tree;
mod registry;
mod scoped_child;
mod shell_command;
mod spawn_retry;

use std::sync::atomic::{AtomicBool, Ordering};

pub use cleanup_paths::{create_cleanup_paths, deregister_cleanup_paths, is_cleanup_registered};
pub use host_paths::{HostPaths, without_bun_node_dirs};
pub use inherited_fds::close_inherited_descriptors;
pub use process_tree::{ChildCleanup, ProcessTree, cleanup_std_child, configure_std_command};
#[cfg(feature = "tokio")]
pub use process_tree::{cleanup_tokio_child, configure_tokio_command};
pub use scoped_child::{
    BoundedOutput, ProcessTreeTerminator, ScopedChild, TimedOutOutput, output, output_with_timeout,
    status,
};
pub use shell_command::{
    ShellCommandOptions, ShellCommandOutcome, ShellCommandOutput, run_shell_command,
};
pub use spawn_retry::spawn_retrying_busy_executable;
#[cfg(feature = "tokio")]
pub use spawn_retry::spawn_tokio_retrying_busy_executable;

/// Terminate every registered child or process tree and wait for bounded
/// cleanup.
pub fn drain_and_kill() {
    registry::drain_and_kill();
}

/// Like [`drain_and_kill`], but skip the cleanup when another thread holds
/// the registry lock. Use it from a panic hook, where a blocking lock can
/// deadlock.
pub fn try_drain_and_kill() {
    registry::try_drain_and_kill();
}

/// True after a signal cleanup or a panic cleanup began. The cleanup kills
/// each registered child, so a child that ends after this point can end from
/// the kill. Its result is then no evidence about the child itself.
#[must_use]
pub fn stop_requested() -> bool {
    registry::is_draining()
}

/// True after [`report_on_signal`]: the main thread prints a report when a
/// signal stops the command.
static REPORT_ON_SIGNAL: AtomicBool = AtomicBool::new(false);

/// Marks that the main thread prints a report of its finished work when a
/// signal stops the command. The signal handler then waits for the main
/// thread before it ends the process. Call it only on a path that returns
/// soon after [`stop_requested`] becomes true.
pub fn report_on_signal() {
    REPORT_ON_SIGNAL.store(true, Ordering::SeqCst);
}

/// True after [`report_on_signal`].
#[must_use]
pub fn reports_on_signal() -> bool {
    REPORT_ON_SIGNAL.load(Ordering::SeqCst)
}
