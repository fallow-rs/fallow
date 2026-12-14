/// Output format for the `viz` command (`--viz-format`).
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum VizFormat {
    /// Interactive HTML map (default)
    Html,
    /// Graphviz DOT format
    Dot,
    /// Mermaid diagram format
    Mermaid,
}

#[cfg(not(feature = "viz"))]
#[path = "command.rs"]
mod command;
#[cfg(not(feature = "viz"))]
pub use command::dispatch;
