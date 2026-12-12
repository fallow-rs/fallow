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

/// The plan of a change, with pack files `(path, base, head)`.
fn plan_of(
    base: &[(&str, &str)],
    head: &[(&str, &str)],
    packs: &[(&str, Option<&str>, Option<&str>)],
) -> Option<PolicyPlan> {
    let (base, head) = (chain(base), chain(head));
    // `head` picks the head text of a pack, else the base text.
    let text = |head: bool, abs: &Path| {
        packs
            .iter()
            .find(|pack| Path::new(pack.0) == abs)
            .and_then(|pack| if head { pack.2 } else { pack.1 })
            .map(str::to_owned)
    };
    plan(
        &PlanInput {
            base: &base,
            head: &head,
            root: Path::new("/r"),
            git_root: Path::new("/r"),
            packages_changed: false,
        },
        &mut |abs| text(false, abs),
        &mut |abs| text(true, abs),
    )
}

fn root(text: &str) -> [(&'static str, &str); 1] {
    [("/r/.fallowrc.json", text)]
}

fn evidence(plan: &PolicyPlan) -> Vec<&str> {
    plan.changes
        .iter()
        .map(|change| change.evidence.as_str())
        .collect()
}

#[test]
fn a_base_without_a_policy_gives_no_plan() {
    let head = root(r#"{"bannedDependencies": {"moment": "large"}}"#);
    assert!(plan_of(&root("{}"), &head, &[]).is_none());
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
    assert!(plan_of(&base, &base, &[]).is_none());
    let head = [
        (
            "/r/.fallowrc.json",
            r#"{"extends": "./shared.json", "boundaries": {"rules": [{"from": "ui", "allow": ["db"]}]}}"#,
        ),
        shared,
    ];
    let plan = plan_of(&base, &head, &[]).expect("plan");
    assert_eq!(evidence(&plan), ["boundaries: boundaries.rules edited"]);
    let merged = plan.changes[0].base.value.as_ref().expect("value");
    assert!(merged.get("zones").is_some() && merged.get("rules").is_some());
}

#[test]
fn a_pack_edit_counts_and_a_format_change_does_not() {
    let config = root(r#"{"rulePacks": ["policy.json"]}"#);
    let pack = r#"{"name": "p", "rules": []}"#;
    let pretty = "{\n  \"name\": \"p\",\n  \"rules\": []\n}\n";
    assert!(
        plan_of(
            &config,
            &config,
            &[("/r/policy.json", Some(pack), Some(pretty))]
        )
        .is_none()
    );
    let edited = r#"{"name": "p", "rules": [{"id": "x"}]}"#;
    let plan = plan_of(
        &config,
        &config,
        &[("/r/policy.json", Some(pack), Some(edited))],
    )
    .expect("plan");
    assert_eq!(evidence(&plan), ["rulePacks: `policy.json` edited"]);
    // The base text of the pack goes into the copy of the base files.
    assert!(
        plan.base_files
            .iter()
            .any(|(abs, text)| abs == Path::new("/r/policy.json") && text == pack)
    );
}

#[test]
fn a_changed_opaque_source_makes_a_set_policy_change() {
    let base = root(r#"{"extends": "npm:@acme/a", "bannedDependencies": {"x": "y"}}"#);
    let head = root(r#"{"extends": "npm:@acme/b", "bannedDependencies": {"x": "y"}}"#);
    let plan = plan_of(&base, &head, &[]).expect("plan");
    assert_eq!(plan.changes.len(), 3, "{:?}", evidence(&plan));
    assert!(!plan.changes[0].base.known);
    // The copy of the base config cannot read the base content of the
    // package, so no evaluation runs.
    assert!(plan.opaque_changed);
    let records = evaluate(&plan, None);
    assert!(
        records
            .iter()
            .all(|change| change.classification == PolicyChangeClassification::Unknown)
    );
}

fn site(family: SiteFamily, path: &str, line: u32, error: bool) -> PolicySite {
    PolicySite {
        family,
        path: path.to_owned(),
        line,
        col: 0,
        detail: format!("site {line}"),
        error,
    }
}

fn changed(keys: &[&'static str]) -> PolicyPlan {
    PolicyPlan {
        changes: keys
            .iter()
            .map(|key| KeyChange {
                key,
                base: KeySide {
                    known: true,
                    value: Some(Value::Bool(true)),
                    file: Some(PathBuf::from("/r/.fallowrc.json")),
                },
                head: KeySide {
                    known: true,
                    value: Some(Value::Bool(false)),
                    file: Some(PathBuf::from("/r/.fallowrc.json")),
                },
                evidence: format!("{key}: edited"),
            })
            .collect(),
        base_files: Vec::new(),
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
fn a_site_that_another_policy_family_still_reports_is_no_loss() {
    let plan = changed(&["bannedDependencies"]);
    let base = [site(SiteFamily::BannedDependency, "src/a.ts", 2, true)];
    let head = [site(SiteFamily::RulePack, "src/a.ts", 2, true)];
    let records = records(&plan, &base, &head);
    assert_eq!(classes(&records), [("bannedDependencies", "edited")]);
    assert!(records[0].witness.is_none());
}

#[test]
fn a_lost_site_and_a_lower_severity_relax_with_the_first_site() {
    let plan = changed(&["boundaries", "rulePacks"]);
    let base = [
        site(SiteFamily::BoundaryImport, "src/b.ts", 4, true),
        site(SiteFamily::BoundaryImport, "src/a.ts", 9, true),
        site(SiteFamily::RulePack, "src/c.ts", 1, true),
    ];
    let head = [site(SiteFamily::RulePack, "src/c.ts", 1, false)];
    let records = records(&plan, &base, &head);
    assert_eq!(
        classes(&records),
        [("boundaries", "relaxed"), ("rulePacks", "relaxed")]
    );
    let witness = records[0].witness.as_ref().expect("witness");
    assert_eq!((witness.path.as_str(), witness.line), ("src/a.ts", 9));
    assert_eq!(witness.sites, 2);
    assert_eq!(witness.head_severity, None);
    let lowered = records[1].witness.as_ref().expect("witness");
    assert_eq!(lowered.base_severity, "error");
    assert_eq!(lowered.head_severity.as_deref(), Some("warn"));
}

#[test]
fn a_rule_pack_loss_from_a_zone_change_belongs_to_the_boundaries() {
    let plan = changed(&["boundaries"]);
    let base = [site(SiteFamily::RulePack, "src/a.ts", 1, true)];
    let records = records(&plan, &base, &[]);
    assert_eq!(classes(&records), [("boundaries", "relaxed")]);
    assert_eq!(
        records[0]
            .witness
            .as_ref()
            .map(|witness| witness.rule.as_str()),
        Some("policy-violation")
    );
}

#[test]
fn a_higher_severity_or_a_new_site_is_no_loss() {
    let plan = changed(&["rulePacks"]);
    let base = [site(SiteFamily::RulePack, "src/a.ts", 1, false)];
    let head = [
        site(SiteFamily::RulePack, "src/a.ts", 1, true),
        site(SiteFamily::RulePack, "src/b.ts", 1, true),
    ];
    assert_eq!(
        classes(&records(&plan, &base, &head)),
        [("rulePacks", "edited")]
    );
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
