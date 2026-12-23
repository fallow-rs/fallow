//! Dynamic `import()` call facts.

use oxc_span::Span;

/// A dynamic `import()` call.
#[derive(Debug, Clone)]
pub struct DynamicImportInfo {
    /// The import specifier.
    pub source: String,
    /// Source span of the `import()` expression.
    pub span: Span,
    /// Names destructured from the dynamic import result.
    /// Non-empty means `const { a, b } = await import(...)` -> Named imports.
    /// Empty means simple `import(...)` or `const x = await import(...)` -> Namespace.
    pub destructured_names: Vec<String>,
    /// `(exported_name, local_name)` pairs for destructured bindings with plain
    /// identifier targets, such as `const { default: El } = await import(...)`
    /// or `import(...).then(({ El: LocalEl }) => ...)`.
    pub destructured_locals: Vec<(String, String)>,
    /// The local variable name for `const x = await import(...)`.
    /// Used for namespace import narrowing via member access tracking.
    pub local_name: Option<String>,
    /// True when this dynamic import was synthesised by fallow rather than appearing in user source.
    pub is_speculative: bool,
    /// True when the value of an `import()` without a binding escapes, for
    /// example as a return value, a call argument, or an array element.
    /// The consumer can then read any export, so the edge credits the whole
    /// module namespace. False for a discarded `import()` statement, which
    /// only loads the module.
    pub value_escapes: bool,
}

/// The marker of a local name that belongs to one client script of a component
/// file. A JavaScript identifier cannot start with a hash.
const SCRIPT_SCOPE_PREFIX: &str = "#script-";

/// Give `name` a form that is unique to the script at `script_offset`. Two
/// scripts of one file can bind equal names to different modules.
#[must_use]
pub fn scope_script_local(script_offset: usize, name: &str) -> String {
    format!("{SCRIPT_SCOPE_PREFIX}{script_offset}-{name}")
}

/// The spelling of a local name in the source file: the inverse of
/// [`scope_script_local`]. Another name stays as it is. Use this before a local
/// name goes into an output.
#[must_use]
pub fn source_local_name(local: &str) -> &str {
    local
        .strip_prefix(SCRIPT_SCOPE_PREFIX)
        .and_then(|scoped| scoped.split_once('-'))
        .map_or(local, |(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::{scope_script_local, source_local_name};

    #[test]
    fn a_scoped_script_local_keeps_its_source_spelling() {
        assert_eq!(
            source_local_name(&scope_script_local(147, "$page")),
            "$page"
        );
        assert_eq!(source_local_name("page"), "page");
        assert_eq!(source_local_name(""), "");
    }
}
