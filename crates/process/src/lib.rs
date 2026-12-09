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
mod host_paths;
#[cfg(target_os = "linux")]
mod proc_state;
mod process_tree;
mod registry;
mod scoped_child;
mod spawn_retry;

pub use cleanup_paths::{create_cleanup_paths, deregister_cleanup_paths, is_cleanup_registered};
pub use host_paths::HostPaths;
pub use process_tree::{ChildCleanup, ProcessTree, cleanup_std_child, configure_std_command};
#[cfg(feature = "tokio")]
pub use process_tree::{cleanup_tokio_child, configure_tokio_command};
pub use scoped_child::{
    BoundedOutput, ProcessTreeTerminator, ScopedChild, TimedOutOutput, output, output_with_timeout,
    status,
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
