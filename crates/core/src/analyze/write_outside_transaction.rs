//! Report database writes that run outside the transaction whose callback
//! contains them (issue #7816).
//!
//! Extraction decides which calls are such writes. This detector applies the
//! rule severity, leaves out test files and resolves the locations. A test
//! often uses a second connection on purpose, to look at a transaction from
//! the outside.

use fallow_config::Severity;
use fallow_types::extract::{ModuleInfo, OuterClientWriteFact, SemanticFact};
use fallow_types::output_dead_code::WriteOutsideTransactionFinding;
use fallow_types::results::WriteOutsideTransaction;

use crate::suppress::Rule;
use crate::test_side::TestSideMatcher;

use super::{DeadCodeDetectorInput, byte_offset_to_line_col};

pub(super) fn run_write_outside_transaction_detector(
    input: DeadCodeDetectorInput<'_>,
) -> Vec<WriteOutsideTransactionFinding> {
    let modules: Vec<&ModuleInfo> = input
        .modules
        .iter()
        .filter(|module| outer_client_writes(module).next().is_some())
        .collect();
    if modules.is_empty() {
        return Vec::new();
    }

    let test_side = TestSideMatcher::with_support_reach(input.config, input.graph);
    let mut findings = Vec::new();
    for module in modules {
        let Some(node) = input.graph.modules().get(module.file_id.0 as usize) else {
            continue;
        };
        let severity = input
            .config
            .resolve_rules_for_path(&node.path)
            .writes_outside_transaction;
        if severity == Severity::Off
            || test_side.is_production_test_importer(node)
            || test_side.is_test_side_path(node)
        {
            continue;
        }
        for fact in outer_client_writes(module) {
            let position = |offset| {
                byte_offset_to_line_col(input.line_offsets_by_file, module.file_id, offset)
            };
            let (line, col) = position(fact.span_start);
            if input
                .suppressions
                .is_suppressed(module.file_id, line, Rule::WriteOutsideTransaction)
            {
                continue;
            }
            findings.push(WriteOutsideTransactionFinding::with_actions(
                WriteOutsideTransaction {
                    path: node.path.clone(),
                    callee: fact.callee.clone(),
                    outer_client: fact.outer_client.clone(),
                    transaction_client: fact.transaction_client.clone(),
                    transaction_line: position(fact.transaction_start).0,
                    line,
                    col,
                },
            ));
        }
    }
    findings
}

fn outer_client_writes(module: &ModuleInfo) -> impl Iterator<Item = &OuterClientWriteFact> {
    module.semantic_facts.iter().filter_map(|fact| match fact {
        SemanticFact::OuterClientWrite(write) => Some(&**write),
        _ => None,
    })
}
