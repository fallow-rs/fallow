//! Check returned objects before the parameter rule excludes single callers.

use fallow_types::extract::FunctionContract;
use fallow_types::suppress::Rule;
use rustc_hash::FxHashMap;

use super::{FnId, Gate, byte_offset_to_line_col, facts};
use crate::results::{UnusedReturnKey, UnusedReturnKeyFinding};
use crate::suppress::SuppressionContext;

impl Gate<'_> {
    pub(super) fn unused_return_keys(
        &self,
        suppressions: &SuppressionContext<'_>,
    ) -> Vec<UnusedReturnKeyFinding> {
        let mut findings = Vec::new();
        let offsets = self.input.line_offsets_by_file;
        for module in self.input.modules {
            let file = module.file_id;
            let Some(node) = self
                .input
                .graph
                .module(file)
                .filter(|node| node.is_runtime_reachable())
            else {
                continue;
            };
            let Some(facts) = facts(module) else { continue };
            for (index, contract) in facts.declarations.iter().enumerate() {
                let Ok(index) = u32::try_from(index) else {
                    break;
                };
                let Some(reads) = self.return_reads((file, index), contract) else {
                    continue;
                };
                let (function_line, _) =
                    byte_offset_to_line_col(offsets, file, contract.span_start);
                if suppressions.is_suppressed(file, function_line, Rule::UnusedReturnKey) {
                    continue;
                }
                let unread = contract
                    .return_keys
                    .iter()
                    .filter(|key| !key.read_by_method && !reads.contains_key(key.name.as_str()));
                for key in unread {
                    let (line, col) = byte_offset_to_line_col(offsets, file, key.span_start);
                    if suppressions.is_suppressed(file, line, Rule::UnusedReturnKey) {
                        continue;
                    }
                    let mut finding = UnusedReturnKeyFinding::with_actions(UnusedReturnKey {
                        path: node.path.clone(),
                        function_name: contract.binding_name.to_string(),
                        key_name: key.name.clone(),
                        line,
                        col,
                    });
                    finding.spelling.clone_from(&key.spelling);
                    findings.push(finding);
                }
            }
        }
        findings
    }

    /// One unsupported use anywhere invalidates the whole set. A method
    /// read protects its key but cannot supply the required caller read.
    fn return_reads(&self, id: FnId, contract: &FunctionContract) -> Option<FxHashMap<&str, bool>> {
        if contract.return_keys.is_empty() || self.blocked.contains_key(&id) {
            return None;
        }
        let mut names = FxHashMap::default();
        for (_, group) in self.results.get(&id)? {
            let reads = group.return_keys.as_ref()?;
            if contract.is_async && reads.requires_sync {
                return None;
            }
            for read in &reads.names {
                *names.entry(read.name.as_str()).or_default() |= read.invokes;
            }
        }
        let mut has_read = false;
        for key in &contract.return_keys {
            if let Some(invokes) = names.get(key.name.as_str()) {
                if key.opaque_method && *invokes {
                    return None;
                }
                has_read = true;
            }
        }
        has_read.then_some(names)
    }
}
