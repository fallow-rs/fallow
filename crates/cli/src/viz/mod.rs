//! Built-in visualization and benchmark entry points.
mod command;
mod format;

pub use command::{benchmark_viz_html, dispatch};
pub use format::VizFormat;
