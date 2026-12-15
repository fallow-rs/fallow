use super::*;
use crate::diff_risk::config_chain::ConfigRead;

fn chain(files: &[(&str, &str)]) -> ConfigChain {
    let files: FxHashMap<PathBuf, String> = files
        .iter()
        .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
        .collect();
    let mut read = |abs: &Path| match files.get(abs) {
        Some(text) => ConfigRead::Content(text.clone()),
        None => ConfigRead::Missing,
    };
    ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut read).expect("chain")
}

/// The plan of a change of the config files only.
fn plan_of(base: &[(&str, &str)], head: &[(&str, &str)]) -> Option<PolicyPlan> {
    let (base, head) = (chain(base), chain(head));
    plan(
        &PlanInput {
            base: &base,
            head: &head,
            root: Path::new("/r"),
            git_root: Path::new("/r"),
            changed_files: &FxHashSet::default(),
            packages_changed: false,
        },
        &mut |_| None,
    )
}

fn root(text: &str) -> [(&'static str, &str); 1] {
    [("/r/.fallowrc.json", text)]
}

/// `(key, added, evidence)` of each change.
fn changes(plan: &PolicyPlan) -> Vec<(&str, bool, &str)> {
    plan.changes
        .iter()
        .map(|change| (change.key, change.added, change.evidence.as_str()))
        .collect()
}

#[test]
fn a_policy_that_the_base_does_not_set_is_an_edit_without_a_pass() {
    let head = root(r#"{"bannedDependencies": {"moment": "large"}}"#);
    let plan = plan_of(&root("{}"), &head).expect("plan");
    assert_eq!(
        changes(&plan),
        [(
            "bannedDependencies",
            true,
            "bannedDependencies: bannedDependencies added"
        )]
    );
    // No evaluator is needed: the record is an edit.
    let records = evaluate(&plan, None);
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].classification,
        PolicyChangeClassification::Edited
    );
    assert!(plan_of(&root("{}"), &root("{}")).is_none());
}

#[test]
fn an_inherited_policy_merges_key_by_key() {
    let shared = (
        "/r/shared.json",
        r#"{"boundaries": {"zones": [{"name": "ui", "patterns": ["src/ui/**"]}]}}"#,
    );
    let base = [
        (
            "/r/.fallowrc.json",
            r#"{"extends": "./shared.json", "boundaries": {"rules": []}}"#,
        ),
        shared,
    ];
    assert!(plan_of(&base, &base).is_none());
    let head = [
        (
            "/r/.fallowrc.json",
            r#"{"extends": "./shared.json", "boundaries": {"rules": [{"from": "ui", "allow": ["db"]}]}}"#,
        ),
        shared,
    ];
    let plan = plan_of(&base, &head).expect("plan");
    assert_eq!(
        changes(&plan),
        [("boundaries", false, "boundaries: boundaries.rules edited")]
    );
    let merged = plan.changes[0].base.value.as_ref().expect("value");
    assert!(merged.get("zones").is_some() && merged.get("rules").is_some());
}

#[test]
fn a_ban_list_of_a_parent_merges_with_the_ban_list_of_the_child() {
    let child = r#"{"extends": "./shared.json", "bannedDependencies": ["lodash"]}"#;
    let base = [
        ("/r/.fallowrc.json", child),
        ("/r/shared.json", r#"{"bannedDependencies": ["moment"]}"#),
    ];
    let head = [
        ("/r/.fallowrc.json", child),
        ("/r/shared.json", r#"{"bannedDependencies": []}"#),
    ];
    let plan = plan_of(&base, &head).expect("plan");
    assert_eq!(
        changes(&plan),
        [("bannedDependencies", false, "bannedDependencies: - moment")]
    );
}

#[test]
fn a_reorder_of_policy_overrides_counts_when_the_base_has_a_policy() {
    let config = |first: &str, second: &str| {
        format!(r#"{{"boundaries": {{"zones": []}}, "overrides": [{first}, {second}]}}"#)
    };
    let wide = r#"{"files": ["src/**"], "rules": {"boundary-violation": "warn"}}"#;
    let narrow = r#"{"files": ["src/ui/**"], "rules": {"boundary-violation": "error", "unused-files": "off"}}"#;
    let plan = plan_of(&root(&config(wide, narrow)), &root(&config(narrow, wide))).expect("plan");
    assert_eq!(
        changes(&plan),
        [("overrides", false, "overrides: overrides edited")]
    );
    // An override that sets no policy severity does not count.
    let other = r#"{"files": ["src/**"], "rules": {"unused-files": "off"}}"#;
    assert!(plan_of(&root(&config(wide, other)), &root(&config(other, wide))).is_none());
    // Without a base policy, a severity change cannot lose a finding.
    let no_policy = |rules: &str| format!(r#"{{"overrides": [{rules}]}}"#);
    assert!(plan_of(&root(&no_policy(wide)), &root(&no_policy(narrow))).is_none());
}

#[test]
fn a_changed_opaque_source_makes_a_set_policy_unknown() {
    let base = root(r#"{"extends": "npm:@acme/a", "bannedDependencies": {"x": "y"}}"#);
    let head = root(r#"{"extends": "npm:@acme/b", "bannedDependencies": {"x": "y"}}"#);
    let plan = plan_of(&base, &head).expect("plan");
    assert_eq!(plan.changes.len(), 3);
    assert!(plan.opaque_changed);
    // The copy of the base config cannot read the base content of the
    // package, so no evaluation runs.
    let records = evaluate(&plan, None);
    assert!(
        records
            .iter()
            .all(|change| change.classification == PolicyChangeClassification::Unknown)
    );
}

fn site(family: SiteFamily, path: &str, line: u32, target: &str, error: bool) -> PolicySite {
    PolicySite {
        family,
        path: path.to_owned(),
        line,
        col: 0,
        target: target.to_owned(),
        detail: format!("{target} at {line}"),
        error,
    }
}

fn changed(keys: &[&'static str]) -> PolicyPlan {
    let side = |value: bool| KeySide {
        known: true,
        value: Some(Value::Bool(value)),
        file: Some(PathBuf::from("/r/.fallowrc.json")),
        written: Some(Value::Bool(value)),
    };
    PolicyPlan {
        changes: keys
            .iter()
            .map(|key| KeyChange {
                key,
                base: side(true),
                head: side(false),
                evidence: format!("{key}: edited"),
                added: false,
            })
            .collect(),
        base_configs: Vec::new(),
        base_packs: BasePacks::default(),
        git_root: PathBuf::from("/r"),
        root: PathBuf::from("/r"),
        base_config: Some(PathBuf::from("/r/.fallowrc.json")),
        opaque_changed: false,
    }
}

fn classes(changes: &[PolicyChange]) -> Vec<(&str, &str)> {
    changes
        .iter()
        .map(|change| (change.key.as_str(), change.classification.as_str()))
        .collect()
}

#[test]
fn a_site_that_another_family_still_reports_is_no_loss() {
    let plan = changed(&["boundaries", "bannedDependencies"]);
    let base = [
        site(SiteFamily::BannedDependency, "src/a.ts", 2, "moment", true),
        site(SiteFamily::BoundaryCall, "src/b.ts", 1, "Date.now", true),
    ];
    let head = [
        site(SiteFamily::RulePack, "src/a.ts", 2, "moment", true),
        site(SiteFamily::RulePack, "src/b.ts", 1, "Date.now", true),
    ];
    assert_eq!(
        classes(&records(&plan, &base, &head)),
        [("boundaries", "edited"), ("bannedDependencies", "edited")]
    );
}

#[test]
fn another_target_at_the_same_site_does_not_hide_a_loss() {
    let plan = changed(&["rulePacks"]);
    // Two bindings of one `require` call share its position.
    let base = [
        site(SiteFamily::RulePack, "src/a.ts", 1, "Mesh", true),
        site(SiteFamily::RulePack, "src/a.ts", 1, "Group", true),
    ];
    let head = [site(SiteFamily::RulePack, "src/a.ts", 1, "Group", true)];
    let records = records(&plan, &base, &head);
    assert_eq!(classes(&records), [("rulePacks", "relaxed")]);
    assert_eq!(
        records[0].witness.as_ref().map(|witness| witness.sites),
        Some(1)
    );
}

#[test]
fn a_lost_site_and_a_lower_severity_relax_with_the_first_site() {
    let plan = changed(&["boundaries", "rulePacks"]);
    let base = [
        site(SiteFamily::BoundaryImport, "src/b.ts", 4, "../db", true),
        site(SiteFamily::BoundaryImport, "src/a.ts", 9, "../db", true),
        site(SiteFamily::RulePack, "src/c.ts", 1, "console.log", true),
    ];
    let head = [site(
        SiteFamily::RulePack,
        "src/c.ts",
        1,
        "console.log",
        false,
    )];
    let records = records(&plan, &base, &head);
    assert_eq!(
        classes(&records),
        [("boundaries", "relaxed"), ("rulePacks", "relaxed")]
    );
    let witness = records[0].witness.as_ref().expect("witness");
    assert_eq!((witness.path.as_str(), witness.line), ("src/a.ts", 9));
    // The pack loss can come from a zone change, so it counts for both.
    assert_eq!(witness.sites, 3);
    let lowered = records[1].witness.as_ref().expect("witness");
    assert_eq!(lowered.base_severity, "error");
    assert_eq!(lowered.head_severity.as_deref(), Some("warn"));
}

#[test]
fn a_loss_of_a_key_that_did_not_change_goes_to_the_first_change() {
    let plan = changed(&["rulePacks"]);
    let base = [site(
        SiteFamily::BoundaryImport,
        "src/a.ts",
        1,
        "../db",
        true,
    )];
    assert_eq!(
        classes(&records(&plan, &base, &[])),
        [("rulePacks", "relaxed")]
    );
}

#[test]
fn a_severity_key_without_a_loss_gives_no_record() {
    let plan = changed(&["rules"]);
    let base = [site(SiteFamily::RulePack, "src/a.ts", 1, "x", false)];
    let head = [site(SiteFamily::RulePack, "src/a.ts", 1, "x", true)];
    assert!(records(&plan, &base, &head).is_empty());
}

#[test]
fn a_plan_without_an_evaluator_is_unknown() {
    let records = evaluate(&changed(&["boundaries"]), None);
    assert_eq!(classes(&records), [("boundaries", "unknown")]);
    assert_eq!(
        records[0].evidence,
        "boundaries: the surface does not evaluate the policy"
    );
}

#[test]
fn each_alias_of_a_policy_rule_counts() {
    for rule in POLICY_RULES {
        let names = super::super::rule_severity::key_names(rule);
        assert!(names.len() > 1, "{rule} has no alias");
        for name in names {
            let config = |severity: &str| {
                format!(r#"{{"boundaries": {{"zones": []}}, "rules": {{"{name}": "{severity}"}}}}"#)
            };
            let plan = plan_of(&root(&config("error")), &root(&config("warn")));
            assert!(
                plan.is_some_and(|plan| plan.changes[0].key == "rules"),
                "{name}"
            );
        }
    }
}
