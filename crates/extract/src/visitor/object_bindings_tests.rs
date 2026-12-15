use super::{MAX_EXPORTED_OBJECT_INSTANCE_PROPERTY_FACTS, MAX_OBJECT_BINDING_TARGETS};
use crate::SemanticFact;
use crate::visitor::DirectBindingTarget;
use crate::visitor::{MAX_DIRECT_OBJECT_BINDING_MEMBER_ACCESSES, ModuleInfoExtractor};
use oxc_allocator::Allocator;
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::SourceType;
use rustc_hash::FxHashSet;

#[test]
fn loop_update_observation_limits_do_not_replay_partial_state() {
    use std::fmt::Write as _;

    for capture in [false, true] {
        for (label, prefix, replay) in [
            ("admitted", "opaque.other=0,".to_string(), true),
            (
                "observation limit",
                "holder.property.read(),".repeat(MAX_DIRECT_OBJECT_BINDING_MEMBER_ACCESSES),
                false,
            ),
            (
                "overwrite limit",
                (0..=MAX_OBJECT_BINDING_TARGETS).fold(String::new(), |mut source, index| {
                    let _ = write!(source, "opaque.p{index}=0,");
                    source
                }),
                false,
            ),
        ] {
            let source = format!(
                "import {{Alpha,Gamma}} from './services';const holder={{property:new Alpha()}};function mutate(){{for(let i=0;i<1;({prefix}holder.property.read(),i++)){{holder.property=new Gamma();}}}}mutate();"
            );
            let allocator = Allocator::default();
            let parsed = Parser::new(&allocator, &source, SourceType::ts()).parse();
            assert!(parsed.diagnostics.is_empty());
            let mut extractor = ModuleInfoExtractor::new();
            extractor.flags = extractor.flags.with_value(
                crate::visitor::VisitorFlags::CAPTURE_SUBCLASS_PROVENANCE,
                capture,
            );
            extractor.visit_program(&parsed.program);
            assert!(
                extractor
                    .member_accesses
                    .iter()
                    .any(|a| a.object == "Alpha" && a.member == "read"),
                "ordinary traversal remains admitted"
            );
            assert_eq!(
                extractor
                    .member_accesses
                    .iter()
                    .any(|a| a.object == "Gamma" && a.member == "read"),
                replay,
                "{label}, capture={capture}"
            );
            assert!(extractor.loop_update_observations.is_empty());
        }
    }
}

/// A single object literal with far more identifier-valued properties than
/// the per-module cap must not grow `object_binding_candidates` past the cap.
/// Mirrors `tainted_binding_recording_is_bounded_on_dense_source`: the
/// object-binding channel has the same super-linear failure mode (an O(n^2)
/// fixpoint resolver over an unbounded candidate set) on dense machine-
/// generated source, and the cap degrades over-cap files to module-level
/// reachability rather than OOMing. See issue #1843 follow-up.
#[test]
fn object_binding_candidate_recording_is_bounded_on_dense_source() {
    use std::fmt::Write as _;

    let over_cap = MAX_OBJECT_BINDING_TARGETS + 1000;
    let mut props = String::new();
    for k in 0..over_cap {
        // Each identifier-valued property seeds one object-binding candidate.
        let _ = write!(props, "k{k}: v{k}, ");
    }
    let source = format!("const big = {{ {props} }};");

    let allocator = Allocator::default();
    let parser_return = Parser::new(&allocator, &source, SourceType::ts()).parse();
    let mut extractor = ModuleInfoExtractor::new();
    extractor.visit_program(&parser_return.program);

    // The cap must engage (input deterministically exceeds it) but never
    // zero out recording.
    assert!(
        !extractor.object_binding_candidates.is_empty(),
        "the cap must not zero out object-binding recording"
    );
    assert!(
        extractor.object_binding_candidates.len() <= MAX_OBJECT_BINDING_TARGETS,
        "object-binding candidate recording must stay bounded at the \
         per-module cap on dense source (got {})",
        extractor.object_binding_candidates.len()
    );
}

#[test]
fn exported_object_instance_property_facts_are_bounded() {
    use std::fmt::Write as _;

    let mut exports = String::new();
    for index in 0..=MAX_EXPORTED_OBJECT_INSTANCE_PROPERTY_FACTS {
        let _ = writeln!(exports, "export {{ holder as alias{index} }};");
    }
    let source = format!(
        "import * as NS from './services';\nconst holder = {{ service: new NS.Service() }};\n{exports}"
    );

    let allocator = Allocator::default();
    let parser_return = Parser::new(&allocator, &source, SourceType::ts()).parse();
    let mut extractor = ModuleInfoExtractor::new();
    extractor.visit_program(&parser_return.program);
    extractor.resolve_pending_local_export_specifiers();
    extractor.record_exported_direct_object_binding_facts();

    let fact_count = extractor
        .semantic_facts
        .iter()
        .filter(|fact| matches!(fact, SemanticFact::ExportedObjectInstanceProperty(_)))
        .count();
    assert_eq!(fact_count, MAX_EXPORTED_OBJECT_INSTANCE_PROPERTY_FACTS);
    assert!(
        extractor
            .direct_object_binding_whole_object_uses
            .contains("NS.Service"),
        "cap exhaustion must conservatively credit every possible qualified class"
    );
}

#[test]
fn direct_object_binding_target_recording_is_bounded_on_dense_source() {
    use std::fmt::Write as _;

    let over_cap = MAX_OBJECT_BINDING_TARGETS + 1000;
    let mut props = String::new();
    for k in 0..over_cap {
        let _ = write!(props, "k{k}: new Service(), ");
    }
    let source = format!("const big = {{ {props} }};");

    let allocator = Allocator::default();
    let parser_return = Parser::new(&allocator, &source, SourceType::ts()).parse();
    let mut extractor = ModuleInfoExtractor::new();
    extractor.visit_program(&parser_return.program);

    assert_eq!(
        extractor.direct_object_binding_target_count, MAX_OBJECT_BINDING_TARGETS,
        "the direct target cap should engage on dense source"
    );
    assert!(
        extractor.module_direct_object_binding_targets.len() <= MAX_OBJECT_BINDING_TARGETS,
        "direct object binding targets must keep the scope map bounded"
    );
}

#[test]
fn direct_object_binding_associations_are_bounded_on_repeated_path() {
    use std::fmt::Write as _;

    let over_cap = MAX_OBJECT_BINDING_TARGETS + 1000;
    let mut assignments = String::new();
    for k in 0..over_cap {
        let _ = writeln!(assignments, "holder.property = new Service{k}();");
    }
    let source = format!("const holder = {{ property: new InitialService() }};\n{assignments}");

    let allocator = Allocator::default();
    let parser_return = Parser::new(&allocator, &source, SourceType::ts()).parse();
    let mut extractor = ModuleInfoExtractor::new();
    extractor.visit_program(&parser_return.program);

    assert_eq!(
        extractor.direct_object_binding_target_count, MAX_OBJECT_BINDING_TARGETS,
        "the direct target cap should include repeated-path associations"
    );
    assert!(
        extractor
            .module_direct_object_binding_targets
            .get("holder.property")
            .is_some_and(|targets| targets.len() <= MAX_OBJECT_BINDING_TARGETS),
        "a repeated path must not accumulate unbounded class targets"
    );

    extractor.record_direct_object_binding_target(
        "holder",
        "holder.property".to_string(),
        "ServiceAfterCap".to_string(),
        super::DirectObjectBindingScope::BindingOwner,
    );
    assert!(
        extractor
            .direct_object_binding_whole_object_uses
            .contains("ServiceAfterCap"),
        "an over-cap target must receive conservative whole-object credit"
    );
}

#[test]
fn direct_object_binding_member_access_emission_is_bounded_and_deduplicated() {
    let mut extractor = ModuleInfoExtractor::new();
    let classes = (0..128).map(|index| format!("Service{index}")).collect();
    extractor
        .module_direct_object_binding_targets
        .insert("holder.property".to_string(), classes);

    for index in 0..128 {
        assert!(
            extractor.record_walk_order_member_access("holder.property", &format!("member{index}"))
        );
    }
    assert_eq!(
        extractor.member_accesses.len(),
        MAX_DIRECT_OBJECT_BINDING_MEMBER_ACCESSES,
        "direct member access emission should stop at its module cap"
    );

    assert!(
        extractor.record_walk_order_member_access("holder.property", "member128"),
        "the direct receiver should remain resolved after reaching the cap"
    );
    assert_eq!(
        extractor.member_accesses.len(),
        MAX_DIRECT_OBJECT_BINDING_MEMBER_ACCESSES,
        "an over-cap access must not grow the emitted vector"
    );
    assert_eq!(
        extractor.direct_object_binding_whole_object_uses.len(),
        128,
        "cap exhaustion should conservatively abstain every possible class"
    );
}

#[test]
fn repeated_multi_target_member_access_uses_generation_cache() {
    let mut extractor = ModuleInfoExtractor::new();
    let classes = (0..2048).map(|index| format!("Service{index}")).collect();
    extractor
        .module_direct_object_binding_targets
        .insert("holder.property".to_string(), classes);

    for _ in 0..2048 {
        assert!(extractor.record_walk_order_member_access("holder.property", "run"));
    }

    assert_eq!(
        extractor.member_accesses.len(),
        2048,
        "an unchanged repeated access should emit each class association once"
    );
    assert_eq!(
        extractor
            .direct_object_binding_access_generations
            .get("holder.property")
            .and_then(|members| members.get("run")),
        Some(&0),
        "the processed generation should be cached for constant-time repeats"
    );
}

#[test]
fn repeated_dynamic_member_access_uses_generation_cache() {
    let mut extractor = ModuleInfoExtractor::new();
    extractor.module_direct_object_binding_paths_by_root.insert(
        "holder".to_string(),
        FxHashSet::from_iter(["holder.primary".to_string(), "holder.secondary".to_string()]),
    );
    extractor.module_direct_object_binding_targets.insert(
        "holder.primary".to_string(),
        FxHashSet::from_iter(["Primary".to_string()])
            .into_iter()
            .collect(),
    );
    extractor.module_direct_object_binding_targets.insert(
        "holder.secondary".to_string(),
        FxHashSet::from_iter(["Secondary".to_string()])
            .into_iter()
            .collect(),
    );

    for _ in 0..2048 {
        assert!(extractor.record_dynamic_direct_object_binding_member_access("holder", "run"));
    }

    assert_eq!(extractor.member_accesses.len(), 2);
    assert_eq!(
        extractor
            .dynamic_direct_object_binding_access_generations
            .get(&("holder".to_string(), "run".to_string())),
        Some(&0),
        "the effective dynamic receiver generation should be cached"
    );
}

#[test]
fn dynamic_member_cap_abstains_receiver_once() {
    let mut extractor = ModuleInfoExtractor::new();
    extractor.module_direct_object_binding_paths_by_root.insert(
        "holder".to_string(),
        FxHashSet::from_iter(["holder.primary".to_string(), "holder.secondary".to_string()]),
    );
    extractor.module_direct_object_binding_targets.insert(
        "holder.primary".to_string(),
        (0..MAX_DIRECT_OBJECT_BINDING_MEMBER_ACCESSES)
            .map(|index| format!("Primary{index}"))
            .collect(),
    );
    extractor.module_direct_object_binding_targets.insert(
        "holder.secondary".to_string(),
        FxHashSet::from_iter(["Secondary".to_string()])
            .into_iter()
            .collect(),
    );

    assert!(extractor.record_dynamic_direct_object_binding_member_access("holder", "run"));
    assert_eq!(
        extractor
            .dynamic_direct_object_binding_abstention_generations
            .get("holder"),
        Some(&0),
        "cap exhaustion should cache whole-receiver abstention"
    );
    assert!(
        extractor
            .direct_object_binding_whole_object_uses
            .contains("Secondary"),
        "every matching path must receive conservative whole-object credit"
    );

    let emitted = extractor.member_accesses.len();
    assert!(extractor.record_dynamic_direct_object_binding_member_access("holder", "other"));
    assert_eq!(
        extractor.member_accesses.len(),
        emitted,
        "an unchanged abstained receiver should not be enumerated again"
    );
}

#[test]
fn abstained_path_does_not_suppress_shadowed_raw_access() {
    let mut extractor = ModuleInfoExtractor::new();
    extractor.module_direct_object_binding_targets.insert(
        "holder.property".to_string(),
        DirectBindingTarget {
            names: FxHashSet::from_iter(["Alpha".to_string()]),
            ..Default::default()
        },
    );
    extractor
        .abstained_direct_object_binding_paths
        .insert("holder.property".to_string());
    extractor.push_direct_object_binding_scope(FxHashSet::from_iter(["holder".to_string()]));

    assert!(
        !extractor.record_walk_order_member_access("holder.property", "used"),
        "a nearer shadow without a direct target must preserve the legacy raw access"
    );
    extractor.pop_direct_object_binding_scope();
}

#[test]
fn scoped_abstention_credits_same_path_targets_in_outer_scopes() {
    let mut extractor = ModuleInfoExtractor::new();
    extractor.module_direct_object_binding_targets.insert(
        "holder.property".to_string(),
        DirectBindingTarget {
            names: FxHashSet::from_iter(["Alpha".to_string()]),
            ..Default::default()
        },
    );
    extractor.push_direct_object_binding_scope(FxHashSet::from_iter(["holder".to_string()]));
    extractor.scoped_direct_object_binding_targets[0].insert(
        "holder.property".to_string(),
        DirectBindingTarget {
            names: FxHashSet::from_iter(["Beta".to_string()]),
            ..Default::default()
        },
    );
    for index in 0..MAX_DIRECT_OBJECT_BINDING_MEMBER_ACCESSES {
        extractor
            .direct_object_binding_member_accesses
            .insert((format!("Used{index}"), "member".to_string()));
    }

    assert!(extractor.record_walk_order_member_access("holder.property", "used"));
    assert!(
        extractor
            .direct_object_binding_whole_object_uses
            .contains("Alpha")
            && extractor
                .direct_object_binding_whole_object_uses
                .contains("Beta"),
        "scope-global abstention must credit both visible and shadowed targets"
    );
    extractor.pop_direct_object_binding_scope();
    assert!(extractor.record_walk_order_member_access("holder.property", "used"));
}

#[test]
fn mixed_object_binding_targets_share_the_breadth_cap() {
    use std::fmt::Write as _;

    let over_cap = MAX_OBJECT_BINDING_TARGETS + 1000;
    let mut props = String::new();
    for k in 0..over_cap {
        if k % 2 == 0 {
            let _ = write!(props, "k{k}: new Service(), ");
        } else {
            let _ = write!(props, "k{k}: v{k}, ");
        }
    }
    let source = format!("const big = {{ {props} }};");

    let allocator = Allocator::default();
    let parser_return = Parser::new(&allocator, &source, SourceType::ts()).parse();
    let mut extractor = ModuleInfoExtractor::new();
    extractor.visit_program(&parser_return.program);

    assert_eq!(
        extractor.object_binding_target_count(),
        MAX_OBJECT_BINDING_TARGETS,
        "identifier candidates and direct targets must share one cap"
    );
}
