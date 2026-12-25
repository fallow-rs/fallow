//! Re-exports shared JavaScript runtime discovery from `fallow-process`.

pub use fallow_process::js_runtime::{JsRuntime, RuntimeKind, discover_runtime};

#[cfg(all(test, unix))]
pub use fallow_process::js_runtime::find_kinds_on_path;
