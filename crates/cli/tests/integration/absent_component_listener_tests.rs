use super::common::{parse_analysis, run_fallow_in_root};

const APP: &str = "<script setup lang=\"ts\">\nimport Notice from \"./Notice.vue\";\n</script>\n\n<template>\n  <Notice />\n</template>\n";
const NOTICE: &str = "<script setup lang=\"ts\">\nconst emit = defineEmits<{\n  reset: [];\n}>();\n</script>\n\n<template>\n  <button @click=\"emit('reset')\">Clear</button>\n</template>\n";

#[test]
fn absent_component_listeners_require_opt_in_and_accept_a_line_suppression() {
    let dir = tempfile::tempdir().expect("project");
    let write = |path: &str, source: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, source).expect("fixture");
    };
    write(
        "package.json",
        r#"{"name":"events","private":true,"dependencies":{"vue":"3"}}"#,
    );
    write(".fallowrc.json", r#"{"entry":["src/App.vue"]}"#);
    write("src/App.vue", APP);
    write("src/Notice.vue", NOTICE);
    let run = |options: &[&str]| {
        let mut args = vec!["--format", "json", "--quiet"];
        args.extend_from_slice(options);
        parse_analysis(&run_fallow_in_root("dead-code", dir.path(), &args))
    };
    assert!(
        run(&[])["summary"]
            .get("absent_component_listeners")
            .is_none()
    );

    let report = run(&["--only-rules=absent-component-listener"]);
    assert_eq!(report["summary"]["absent_component_listeners"], 1);
    let listener = &report["absent_component_listeners"][0];
    assert_eq!(listener["path"], "src/Notice.vue");
    assert_eq!(listener["component_name"], "Notice");
    assert_eq!(listener["framework"], "vue");
    assert_eq!(listener["emit_name"], "reset");
    assert_eq!(listener["line"], 3);
    assert_eq!(listener["col"], 2);
    assert_eq!(
        listener["inspected_call_sites"],
        serde_json::json!([{"path": "src/App.vue", "line": 6, "col": 2}])
    );
    let actions = listener["actions"].as_array().expect("actions");
    assert!(actions.iter().all(|action| action["auto_fixable"] == false));
    let comment = actions
        .iter()
        .find_map(|action| action["comment"].as_str())
        .expect("suppression comment");

    write(
        "src/Notice.vue",
        &NOTICE.replace("  reset", &format!("  {comment}\n  reset")),
    );
    let suppressed = run(&["--only-rules=absent-component-listener"]);
    assert!(
        suppressed["summary"]
            .get("absent_component_listeners")
            .is_none(),
        "{suppressed}"
    );
}
