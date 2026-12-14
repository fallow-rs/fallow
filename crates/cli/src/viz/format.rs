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
