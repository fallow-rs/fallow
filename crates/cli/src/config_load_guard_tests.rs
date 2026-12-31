//! The CLI resolves each command through `fallow_engine::resolved_run`. A
//! production file that loads the config itself, or that opens a session
//! from a config without a resolved run, can decide the production mode or a
//! setting by another rule. This test counts each such call in the
//! production code of `crates/cli/src`, outside `#[cfg(test)]` items and test
//! files.
//!
//! The calls are `load_config`, `load_config_for_analysis`,
//! `load_config_file`, `AnalysisSession::from_resolved_config` and the
//! `config_for_project*` functions. [`OPEN_SITES`] holds the sites that still call them, each with
//! the exact count, so a new call fails and a removed call asks for a smaller
//! count.

use rustc_hash::FxHashMap;
use syn::visit::{self, Visit};

use super::selection_key_guard_tests::is_cfg_test;

/// A production file that still loads the config outside the resolver.
struct OpenSite {
    path: &'static str,
    calls: usize,
    why: &'static str,
}

const OPEN_SITES: &[OpenSite] = &[
    OpenSite {
        path: "crates/cli/src/runtime_support.rs",
        calls: 2,
        why: "the shared file load of the sites below, and `loaded_config` for one \
              optional setting",
    },
    OpenSite {
        path: "crates/cli/src/audit_cache.rs",
        calls: 1,
        why: "the fingerprint of the config file in the audit cache key",
    },
    OpenSite {
        path: "crates/cli/src/cli_report.rs",
        calls: 1,
        why: "the load check of the `--config` file of a saved report",
    },
    OpenSite {
        path: "crates/cli/src/agent_install/guardrails.rs",
        calls: 1,
        why: "`setup agent` reads the gate keys of the config file that it edits, \
              and runs no analysis",
    },
    OpenSite {
        path: "crates/cli/src/config.rs",
        calls: 1,
        why: "`fallow config show` prints the config file as the loader gives it",
    },
];

/// The functions that load a config or open a session without a run.
fn is_load_call(name: &str) -> bool {
    matches!(
        name,
        "load_config"
            | "load_config_for_analysis"
            | "load_config_file"
            | "load_config_file_with_trust"
            | "from_resolved_config"
    ) || name.starts_with("config_for_project")
}

#[derive(Default)]
struct LoadCallVisitor {
    calls: usize,
}

impl<'ast> Visit<'ast> for LoadCallVisitor {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if !is_cfg_test(item_attrs(item)) {
            visit::visit_item(self, item);
        }
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        let skip = matches!(item, syn::ImplItem::Fn(function) if is_cfg_test(&function.attrs));
        if !skip {
            visit::visit_impl_item(self, item);
        }
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if path
            .path
            .segments
            .last()
            .is_some_and(|segment| is_load_call(&segment.ident.to_string()))
        {
            self.calls += 1;
        }
        visit::visit_expr_path(self, path);
    }
}

fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Fn(item) => &item.attrs,
        syn::Item::Mod(item) => &item.attrs,
        syn::Item::Impl(item) => &item.attrs,
        syn::Item::Const(item) => &item.attrs,
        syn::Item::Static(item) => &item.attrs,
        syn::Item::Struct(item) => &item.attrs,
        syn::Item::Enum(item) => &item.attrs,
        syn::Item::Use(item) => &item.attrs,
        _ => &[],
    }
}

pub(super) fn may_match(source: &str) -> bool {
    ["load_config", "from_resolved_config", "config_for_project"]
        .iter()
        .any(|needle| source.contains(needle))
}

pub(super) fn load_calls_in_file(file: &syn::File) -> usize {
    let mut visitor = LoadCallVisitor::default();
    visitor.visit_file(file);
    visitor.calls
}

pub(super) fn verify_open_sites(found: &FxHashMap<String, usize>) -> Vec<String> {
    let mut mismatches = Vec::new();
    for (path, calls) in found {
        match OPEN_SITES.iter().find(|site| site.path == path) {
            Some(site) if site.calls == *calls => {}
            Some(site) => mismatches.push(format!(
                "{path}: {calls} calls, OPEN_SITES allows {} ({})",
                site.calls, site.why
            )),
            None => mismatches.push(format!(
                "{path}: {calls} calls; resolve the run with fallow_engine::resolved_run"
            )),
        }
    }
    for site in OPEN_SITES {
        if !found.contains_key(site.path) {
            mismatches.push(format!(
                "{}: no call is left; remove the site from OPEN_SITES",
                site.path
            ));
        }
    }
    mismatches.sort();
    mismatches
}

#[test]
fn the_visitor_counts_config_loads_in_production_code_only() {
    let source = r"
        fn load() {
            let _ = load_config();
            let _ = AnalysisSession::from_resolved_config(cfg);
            let _ = config_for_project_with_root(root);
        }
        #[cfg(test)]
        fn in_test() {
            let _ = load_config_file();
        }
    ";
    assert!(may_match(source));
    let file = syn::parse_file(source).expect("parse");
    assert_eq!(load_calls_in_file(&file), 3);
}
