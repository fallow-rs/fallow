use super::common::{copy_fixture, parse_analysis, run_fallow_in_root};

#[test]
fn unused_return_keys_require_opt_in_and_manual_review() {
    let dir = copy_fixture("unused-return-key");
    let run = |options: &[&str]| {
        let mut args = vec!["--format", "json", "--quiet"];
        args.extend_from_slice(options);
        run_fallow_in_root("dead-code", dir.path(), &args)
    };
    let default = run(&[]);
    assert_eq!(default.code, 0, "{}", default.stderr);
    assert!(
        parse_analysis(&default)["summary"]
            .get("unused_return_keys")
            .is_none()
    );

    let enabled = run(&["--only-rules=unused-return-key"]);
    assert_eq!(enabled.code, 0, "{}", enabled.stderr);
    let report = parse_analysis(&enabled);
    let keys = report["unused_return_keys"]
        .as_array()
        .expect("return keys");
    assert_eq!(report["summary"]["unused_return_keys"], 2);
    assert_eq!(keys.len(), 2);
    for (key, (path, function, name, line)) in keys.iter().zip([
        ("src/stats.ts", "getStats", "sorted", 6),
        ("src/table.ts", "createTable", "getRows", 5),
    ]) {
        assert_eq!(key["path"], path);
        assert_eq!(key["function_name"], function);
        assert_eq!(key["key_name"], name);
        assert_eq!(key["line"], line);
        assert!(
            key["finding_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("dc1:unused-return-key:"))
        );
        let actions = key["actions"].as_array().expect("actions");
        assert!(actions.iter().all(|action| action["auto_fixable"] == false));
        assert!(
            actions
                .iter()
                .any(|action| action["comment"] == "// fallow-ignore-next-line unused-return-key")
        );
    }
}
