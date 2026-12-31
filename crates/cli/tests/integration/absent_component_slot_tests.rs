use super::common::{parse_analysis, run_fallow_in_root};

const APP: &str = "<script setup lang=\"ts\">\nimport Notice from \"./Notice.vue\";\n</script>\n\n<template>\n  <Notice />\n</template>\n";
const NOTICE: &str =
    "<template>\n  <article>\n    <slot name=\"footer\">End</slot>\n  </article>\n</template>\n";

#[test]
fn absent_component_slots_require_opt_in_and_a_markup_suppression() {
    let dir = tempfile::tempdir().expect("project");
    let write = |path: &str, source: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, source).expect("fixture");
    };
    write(
        "package.json",
        r#"{"name":"slots","private":true,"dependencies":{"vue":"3"}}"#,
    );
    write(".fallowrc.json", r#"{"entry":["src/App.vue"]}"#);
    write("src/App.vue", APP);
    write("src/Notice.vue", NOTICE);
    let run = |options: &[&str]| {
        let mut args = vec!["--format", "json", "--quiet"];
        args.extend_from_slice(options);
        parse_analysis(&run_fallow_in_root("dead-code", dir.path(), &args))
    };
    assert!(run(&[])["summary"].get("absent_component_slots").is_none());

    let report = run(&["--only-rules=absent-component-slot"]);
    assert_eq!(report["summary"]["absent_component_slots"], 1);
    let slot = &report["absent_component_slots"][0];
    assert_eq!(slot["path"], "src/Notice.vue");
    assert_eq!(slot["component_name"], "Notice");
    assert_eq!(slot["slot_name"], "footer");
    assert_eq!(
        slot["outlets"],
        serde_json::json!([{"line": 3, "col": 4, "has_fallback": true}])
    );
    assert_eq!(
        slot["inspected_call_sites"],
        serde_json::json!([{"path": "src/App.vue", "line": 6, "col": 2}])
    );
    let actions = slot["actions"].as_array().expect("actions");
    assert!(actions.iter().all(|action| action["auto_fixable"] == false));
    let comment = actions
        .iter()
        .find_map(|action| action["comment"].as_str())
        .expect("suppression comment");

    write(
        "src/Notice.vue",
        &NOTICE.replace("    <slot", &format!("    {comment}\n    <slot")),
    );
    let suppressed = run(&["--only-rules=absent-component-slot"]);
    assert!(
        suppressed["summary"]
            .get("absent_component_slots")
            .is_none(),
        "{suppressed}"
    );
}
