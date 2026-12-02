use super::common::{create_config, fixture_path};
use fallow_config::{ScopedUsedClassMemberRule, UsedClassMemberRule};

#[test]
fn scoped_used_class_members_respect_class_heritage() {
    let root = fixture_path("scoped-used-class-members");
    let mut config = create_config(root);
    config.used_class_members = vec![
        UsedClassMemberRule::from("agInit"),
        UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
            extends: None,
            implements: Some("ICellRendererAngularComp".to_string()),
            members: vec!["refresh".to_string()],
        }),
        UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
            extends: Some("BaseCommand".to_string()),
            implements: None,
            members: vec!["execute".to_string()],
        }),
        UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
            extends: None,
            implements: Some("Authorizable".to_string()),
            members: vec!["authorize".to_string()],
        }),
        UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
            extends: Some("BaseCommand".to_string()),
            implements: Some("Authorizable".to_string()),
            members: vec!["hydrate".to_string()],
        }),
    ];

    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_members.contains(&"PriceCellRenderer.agInit".to_string()),
        "agInit should stay globally allowlisted: {unused_members:?}"
    );
    assert!(
        !unused_members.contains(&"PriceCellRenderer.refresh".to_string()),
        "refresh should be scoped to ICellRendererAngularComp: {unused_members:?}"
    );
    assert!(
        !unused_members.contains(&"DeployCommand.execute".to_string()),
        "execute should be scoped to BaseCommand subclasses: {unused_members:?}"
    );
    assert!(
        !unused_members.contains(&"SecureCommand.authorize".to_string()),
        "authorize should be scoped to Authorizable implementors: {unused_members:?}"
    );
    assert!(
        !unused_members.contains(&"SecureCommand.hydrate".to_string()),
        "hydrate should require both BaseCommand and CanActivate: {unused_members:?}"
    );

    assert!(
        unused_members.contains(&"DashboardComponent.refresh".to_string()),
        "refresh should still be flagged on unrelated classes: {unused_members:?}"
    );
    assert!(
        unused_members.contains(&"DashboardComponent.execute".to_string()),
        "execute should still be flagged on unrelated classes: {unused_members:?}"
    );
    assert!(
        unused_members.contains(&"DashboardComponent.authorize".to_string()),
        "authorize should still be flagged on unrelated classes: {unused_members:?}"
    );
    assert!(
        unused_members.contains(&"PriceCellRenderer.unusedHelper".to_string()),
        "scoped allowlists must not hide unrelated members: {unused_members:?}"
    );
    assert!(
        unused_members.contains(&"DeployCommand.cleanup".to_string()),
        "extends-scoped allowlist must not hide other members: {unused_members:?}"
    );
    assert!(
        unused_members.contains(&"SecureCommand.cleanup".to_string()),
        "combined scoped allowlist must not hide other members: {unused_members:?}"
    );
}

#[test]
fn scoped_used_class_members_support_glob_patterns() {
    let root = fixture_path("scoped-used-class-members");
    let mut config = create_config(root);
    config.used_class_members = vec![UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
        extends: Some("BaseCommand".to_string()),
        implements: None,
        members: vec![
            "enter*".to_string(),
            "exit*".to_string(),
            "*Handler".to_string(),
        ],
    })];

    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_members.contains(&"DeployCommand.enterDeploy".to_string()),
        "enter* should suppress matching BaseCommand subclass members: {unused_members:?}"
    );
    assert!(
        !unused_members.contains(&"DeployCommand.exitDeploy".to_string()),
        "exit* should suppress matching BaseCommand subclass members: {unused_members:?}"
    );
    assert!(
        !unused_members.contains(&"DeployCommand.deployHandler".to_string()),
        "*Handler should suppress matching BaseCommand subclass members: {unused_members:?}"
    );

    assert!(
        unused_members.contains(&"DashboardComponent.enterDeploy".to_string()),
        "scoped globs must not suppress unrelated classes: {unused_members:?}"
    );
    assert!(
        unused_members.contains(&"DashboardComponent.deployHandler".to_string()),
        "scoped globs must not suppress unrelated classes: {unused_members:?}"
    );
    assert!(
        unused_members.contains(&"DeployCommand.cleanup".to_string()),
        "scoped globs must not suppress unmatched members: {unused_members:?}"
    );
}

/// A scoped rule also matches a class whose project ancestor has the
/// `extends` or `implements` clause (issue #5576).
#[test]
fn scoped_used_class_members_match_project_ancestors() {
    let root = fixture_path("scoped-used-class-members-ancestors");
    let mut config = create_config(root);
    let scoped = |extends: Option<&str>, implements: Option<&str>, member: &str| {
        UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
            extends: extends.map(str::to_string),
            implements: implements.map(str::to_string),
            members: vec![member.to_string()],
        })
    };
    config.used_class_members = vec![
        scoped(Some("WorkerHost"), None, "process"),
        scoped(None, Some("Runner"), "start"),
        scoped(None, Some("Lifecycle"), "boot"),
        scoped(Some("WorkerHost"), Some("Runner"), "hydrate"),
        scoped(Some("WorkerHost"), None, "handle*"),
    ];

    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    for credited in [
        "AriProcessor.process",
        "SameFileProcessor.process",
        "ChildRunner.start",
        "GrandchildRunner.start",
        "Hooked.boot",
        "Mixed.hydrate",
        "BarrelProcessor.process",
        "BarrelProcessor.handleRetry",
        "default.process",
    ] {
        assert!(
            !unused_members.contains(&credited.to_string()),
            "{credited} should match a rule through a project ancestor: {unused_members:?}"
        );
    }
    for reported in [
        "AriProcessor.unusedHelper",
        "NotMixed.hydrate",
        "Plain.process",
        "Plain.start",
        "LoopA.process",
        "LoopB.process",
    ] {
        assert!(
            unused_members.contains(&reported.to_string()),
            "{reported} should stay reported: {unused_members:?}"
        );
    }
}

/// With the type-aware pass on, a built-in framework rule waits for the
/// semantic decision. A subclass whose project ancestor has the `implements`
/// clause gets the same treatment as a direct implementer (issue #5576).
#[test]
fn semantic_framework_rules_match_project_ancestors() {
    let root = fixture_path("scoped-used-class-members-ancestors-type-aware");
    let mut config = create_config(root);
    config.type_aware.enabled = true;

    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let candidate = |name: &str| {
        results
            .unused_class_members
            .iter()
            .find(|m| format!("{}.{}", m.member.parent_name, m.member.member_name) == name)
            .map(|m| m.semantic_only_candidate)
    };

    assert_eq!(candidate("DirectService.onModuleInit"), Some(true));
    assert_eq!(
        candidate("ChildService.onModuleInit"),
        candidate("DirectService.onModuleInit"),
        "a subclass of a project implementer should wait for the semantic decision"
    );
}
