//! Test registrations in files that a runner selects without a name marker.

use fallow_types::extract::{ImportedName, ModuleInfo};

/// A runner can select a whole directory. A helper in that directory can
/// import assertions or install hooks without declaring a test.
pub(super) fn declares_tests(module: &ModuleInfo) -> bool {
    module.callee_uses.iter().any(|call| {
        if call.is_new || call.root_local {
            return false;
        }
        let mut parts = call.callee_path.split('.');
        let Some(root) = parts.next() else {
            return false;
        };
        let binding = module
            .imports
            .iter()
            .find(|import| !import.is_type_only && import.local_name() == root);
        let name = match binding {
            Some(import) if is_runner(&import.source) => match import.imported_name() {
                ImportedName::Named(name) => name,
                ImportedName::Default if import.source == "ava" => "test",
                ImportedName::Namespace | ImportedName::Default => parts.next().unwrap_or_default(),
                ImportedName::SideEffect => return false,
            },
            _ => root,
        };
        is_registration(name) && parts.all(is_modifier)
    })
}

fn is_runner(source: &str) -> bool {
    matches!(
        source,
        "vitest" | "vite-plus/test" | "@jest/globals" | "mocha" | "ava" | "node:test" | "bun:test"
    )
}

fn is_registration(name: &str) -> bool {
    matches!(
        name,
        "it" | "test"
            | "describe"
            | "context"
            | "suite"
            | "specify"
            | "fit"
            | "fdescribe"
            | "xit"
            | "xtest"
            | "xdescribe"
            | "xcontext"
            | "xspecify"
            | "xsuite"
    )
}

fn is_modifier(name: &str) -> bool {
    matches!(
        name,
        "each"
            | "for"
            | "only"
            | "skip"
            | "skipIf"
            | "runIf"
            | "todo"
            | "concurrent"
            | "sequential"
            | "shuffle"
            | "fails"
            | "failing"
            | "serial"
            | "cb"
    )
}
