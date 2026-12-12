//! The type tests of Vitest: the files of `test.typecheck.include`.

use std::path::Path;

use super::VITEST_DEFAULT_TYPECHECK_INCLUDE;
use crate::plugins::config_parser;

/// The type test globs of one config. Vitest runs the files of
/// `test.typecheck.include` when `test.typecheck.enabled` is true, or when a
/// script passes `--typecheck`. A config `typecheck.include` replaces the
/// default include. A config that sets that include therefore gives its globs
/// without `enabled`. A config that sets only `enabled: true` gives the
/// default include. `enabled: false` and an empty include select no file.
pub(super) fn typecheck_includes(source: &str, config_path: &Path) -> Vec<String> {
    if !source.contains("typecheck") {
        return Vec::new();
    }
    let selects_nothing = config_parser::extract_from_source(source, config_path, |program| {
        let typecheck = config_parser::find_config_object(program)
            .and_then(|config| config_parser::property_object(config, "test"))
            .and_then(|test| config_parser::property_object(test, "typecheck"))?;
        let disabled = config_parser::property_expr(typecheck, "enabled")
            .is_some_and(config_parser::is_disabled_expression);
        let empty_include = config_parser::property_expr(typecheck, "include")
            .and_then(config_parser::array_expression)
            .is_some_and(|include| include.elements.is_empty());
        Some(disabled || empty_include)
    });
    if selects_nothing == Some(true) {
        return Vec::new();
    }
    let includes = config_parser::extract_config_string_array(
        source,
        config_path,
        &["test", "typecheck", "include"],
    );
    if !includes.is_empty() {
        return includes;
    }
    if config_parser::extract_config_truthy_bool_or_object(
        source,
        config_path,
        &["test", "typecheck", "enabled"],
    ) {
        return vec![VITEST_DEFAULT_TYPECHECK_INCLUDE.to_string()];
    }
    Vec::new()
}
