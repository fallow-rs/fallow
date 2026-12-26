//! `fallow_config::plan_run` decides whether a run executes duplication.
//! `DuplicationConfig::runs_by_default` reads the config only, so a caller
//! outside `fallow-config` can decide the duplication analysis by another
//! rule. This test counts each call of it in the production code of every
//! crate outside `fallow-config`, outside `#[cfg(test)]` items and test
//! files. Calls in macro bodies count too.
//!
//! The owner is `crates/engine/src/health/derived_sections.rs`: the health
//! score measures duplication when the config enables it, whatever analyses
//! one run selects. [`CALLERS`] also lists the CLI sites that still read the
//! config in place of the plan of the run, each with the exact count.

use proc_macro2::{TokenStream, TokenTree};
use rustc_hash::FxHashMap;
use syn::visit::{self, Visit};

use super::selection_key_guard_tests::is_cfg_test;

struct Caller {
    path: &'static str,
    calls: usize,
    why: &'static str,
}

const CALLERS: &[Caller] = &[
    Caller {
        path: "crates/engine/src/health/derived_sections.rs",
        calls: 1,
        why: "the health score does not depend on the analyses that one run selects",
    },
    Caller {
        path: "crates/cli/src/dispatch_audit_inputs.rs",
        calls: 1,
        why: "an audit whose config turns duplication off counts as a full audit",
    },
    Caller {
        path: "crates/cli/src/combined/impact.rs",
        calls: 1,
        why: "a bare run whose config turns duplication off counts as a whole-project run",
    },
];

const METHOD: &str = "runs_by_default";

#[derive(Default)]
struct CallVisitor {
    calls: usize,
}

impl<'ast> Visit<'ast> for CallVisitor {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        let attrs: &[syn::Attribute] = match item {
            syn::Item::Fn(item) => &item.attrs,
            syn::Item::Impl(item) => &item.attrs,
            syn::Item::Mod(item) => &item.attrs,
            syn::Item::Const(item) => &item.attrs,
            syn::Item::Static(item) => &item.attrs,
            _ => &[],
        };
        if !is_cfg_test(attrs) {
            visit::visit_item(self, item);
        }
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        let skip = matches!(item, syn::ImplItem::Fn(function) if is_cfg_test(&function.attrs));
        if !skip {
            visit::visit_impl_item(self, item);
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == METHOD {
            self.calls += 1;
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == METHOD)
        {
            self.calls += 1;
        }
        visit::visit_expr_path(self, path);
    }

    /// `syn` keeps a macro body as tokens, so a call in `assert!` or
    /// `matches!` is not an expression node.
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.count_tokens(mac.tokens.clone());
        visit::visit_macro(self, mac);
    }
}

impl CallVisitor {
    /// Count each `runs_by_default` token after a `.` or a `::`.
    fn count_tokens(&mut self, tokens: TokenStream) {
        let mut after_separator = false;
        for token in tokens {
            after_separator = match token {
                TokenTree::Group(group) => {
                    self.count_tokens(group.stream());
                    false
                }
                TokenTree::Ident(ident) => {
                    if after_separator && ident == METHOD {
                        self.calls += 1;
                    }
                    false
                }
                TokenTree::Punct(punct) => matches!(punct.as_char(), '.' | ':'),
                TokenTree::Literal(_) => false,
            };
        }
    }
}

pub(super) fn may_match(source: &str) -> bool {
    source.contains(METHOD)
}

pub(super) fn calls_in_file(file: &syn::File) -> usize {
    let mut visitor = CallVisitor::default();
    visitor.visit_file(file);
    visitor.calls
}

/// The number of `runs_by_default` calls in the production code of `source`.
fn calls_in_source(source: &str) -> syn::Result<usize> {
    let file = syn::parse_file(source)?;
    Ok(calls_in_file(&file))
}

pub(super) fn verify_callers(found: &FxHashMap<String, usize>) -> Vec<String> {
    let mut mismatches = Vec::new();
    for (path, calls) in found {
        match CALLERS.iter().find(|caller| caller.path == path) {
            Some(caller) if caller.calls == *calls => {}
            Some(caller) => mismatches.push(format!(
                "{path}: {calls} calls, CALLERS allows {} ({})",
                caller.calls, caller.why
            )),
            None => mismatches.push(format!(
                "{path}: {calls} calls; read the duplication slot of the resolved run"
            )),
        }
    }
    for caller in CALLERS {
        if !found.contains_key(caller.path) {
            mismatches.push(format!(
                "{}: no call is left; remove the site from CALLERS",
                caller.path
            ));
        }
    }
    mismatches.sort();
    mismatches
}

#[test]
fn the_visitor_counts_calls_in_code_and_macros_but_not_in_tests() {
    let source = r#"
        fn decide(config: &DuplicationConfig) -> bool {
            assert!(config.runs_by_default(), "duplication runs");
            let _ = matches!(config.runs_by_default(), true);
            let _ = format!("{}", DuplicationConfig::runs_by_default(config));
            let _ = vec![config.runs_by_default(); 2];
            let _ = matches!(config.runs_by_default(), on if on);
            config.runs_by_default()
        }
        #[cfg(test)]
        fn in_test(config: &DuplicationConfig) -> bool {
            config.runs_by_default()
        }
    "#;
    assert_eq!(calls_in_source(source).expect("parse"), 6);
}
