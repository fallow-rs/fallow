//! Typed global option overrides shared by command dispatch.
use super::*;

impl Cli {
    /// Tri-state CLI override for type-aware analysis: `Some(true)` for
    /// `--type-aware`, `Some(false)` for `--no-type-aware`, `None` when
    /// neither flag was passed (environment and config decide).
    pub const fn type_aware_override(&self) -> Option<bool> {
        if self.global.no_type_aware {
            Some(false)
        } else if self.global.type_aware {
            Some(true)
        } else {
            None
        }
    }
}
