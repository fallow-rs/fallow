//! Svelte `$store` auto-subscription remapping for `<script>` blocks.
//!
//! In Svelte components, `$store` reads the wrapped value of a `svelte/store`
//! binding. Remapping `$store.member` accesses onto the underlying store
//! binding (or its local class target) lets member analysis credit class
//! members accessed through auto-subscription while leaving direct store
//! protocol calls (`store.subscribe`, `store.set`, `store.update`) uncredited
//! on the wrapped class (issue #7382).

use fallow_types::extract::MemberAccess;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::ModuleInfo;

/// Whether `member` is part of the Svelte store contract rather than a member
/// of the wrapped value.
#[must_use]
pub fn is_svelte_store_protocol_method(member: &str) -> bool {
    matches!(member, "subscribe" | "set" | "update")
}

/// Remap Svelte `$store` member reads in `<script>` blocks onto the underlying
/// store binding (or its local class target) so member analysis credits class
/// members accessed via auto-subscription (issue #7382).
pub fn remap_svelte_script_store_reads(
    combined: &mut ModuleInfo,
    visible_imports: &FxHashSet<String>,
    visible_bound_targets: &FxHashMap<String, String>,
) {
    let mut additions = Vec::new();
    let mut used_imports: FxHashSet<String> = FxHashSet::default();
    let mut store_roots: FxHashSet<String> = FxHashSet::default();

    for access in combined.member_accesses.iter() {
        let Some(rest) = access.object.strip_prefix('$') else {
            continue;
        };
        let (root, suffix) = rest
            .split_once('.')
            .map_or((rest, None), |(r, s)| (r, Some(s)));
        if let Some(target) = visible_bound_targets.get(root) {
            store_roots.insert(root.to_owned());
            let object = match suffix {
                Some(suffix) => format!("{target}.{suffix}"),
                None => target.clone(),
            };
            additions.push(MemberAccess {
                object,
                member: access.member.clone(),
            });
        } else if visible_imports.contains(root) {
            store_roots.insert(root.to_owned());
            used_imports.insert(root.to_owned());
            additions.push(MemberAccess {
                object: rest.to_owned(),
                member: access.member.clone(),
            });
        }
    }

    if !additions.is_empty() {
        let mut member_accesses = std::mem::take(&mut combined.member_accesses).to_vec();
        // Drop direct store-protocol calls (`queue.set(...)`, `queue.update(...)`,
        // `queue.subscribe(...)`) on bindings confirmed as Svelte stores before
        // appending the remapped `$queue.*` reads, so calling the store API does
        // not credit methods of the same name on the wrapped class.
        member_accesses.retain(|access| {
            !(store_roots.contains(&access.object)
                && is_svelte_store_protocol_method(&access.member))
        });
        member_accesses.extend(additions);
        combined.member_accesses = member_accesses.into();
    }
    if !used_imports.is_empty() {
        combined
            .unused_import_bindings
            .retain(|binding| !used_imports.contains(binding));
    }
}
