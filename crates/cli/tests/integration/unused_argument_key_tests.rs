use super::common::{copy_fixture, parse_analysis, run_fallow_in_root};
use serde_json::json;

#[test]
fn unused_argument_keys_require_opt_in_and_name_each_argument_field() {
    let dir = copy_fixture("unused-argument-key");
    let run = |options: &[&str]| {
        let mut args = vec!["--format", "json", "--quiet"];
        args.extend_from_slice(options);
        run_fallow_in_root("dead-code", dir.path(), &args)
    };
    let default = run(&[]);
    assert_eq!(default.code, 0, "{}", default.stderr);
    assert!(
        parse_analysis(&default)["summary"]
            .get("unused_argument_keys")
            .is_none()
    );

    let enabled = run(&["--only-rules=unused-argument-key"]);
    assert_eq!(enabled.code, 0, "{}", enabled.stderr);
    let report = parse_analysis(&enabled);
    assert_eq!(report["summary"]["unused_argument_keys"], 2);
    let keys = report["unused_argument_keys"]
        .as_array()
        .expect("argument keys");
    let without_meta: Vec<_> = keys
        .iter()
        .map(|key| {
            let mut key = key.as_object().expect("finding").clone();
            let id = key.remove("finding_id").expect("id");
            assert!(id.as_str().unwrap().starts_with("dc1:unused-argument-key:"));
            let actions = key.remove("actions").expect("actions");
            let actions = actions.as_array().expect("actions");
            assert!(actions.iter().all(|action| action["auto_fixable"] == false));
            assert!(actions.iter().any(|action| {
                action["comment"] == "// fallow-ignore-next-line unused-argument-key"
            }));
            key.remove("effective_severity");
            serde_json::Value::Object(key)
        })
        .collect();
    assert_eq!(
        without_meta,
        [
            json!({
                "path": "src/lib.ts", "function_name": "describe", "parameter_name": "input",
                "parameter_index": 0, "key_name": "source", "line": 3, "col": 2,
                "call_site_count": 2, "argument_field_count": 2,
                "argument_fields": [
                    { "path": "src/main.ts", "line": 3, "col": 36 },
                    { "path": "src/main.ts", "line": 4, "col": 36 },
                ],
            }),
            json!({
                "path": "src/lib.ts", "function_name": "total",
                "parameter_index": 0, "key_name": "currency", "line": 10, "col": 46,
                "call_site_count": 2, "argument_field_count": 1,
                "argument_fields": [{ "path": "src/main.ts", "line": 5, "col": 30 }],
            }),
        ]
    );

    let human = run_fallow_in_root(
        "dead-code",
        dir.path(),
        &["--only-rules=unused-argument-key"],
    );
    assert!(
        human
            .stdout
            .contains(":3 describe(input.source) (2 of 2 calls pass it)"),
        "{}",
        human.stdout
    );
    assert!(
        human
            .stdout
            .contains("Passed at: src/main.ts:3, src/main.ts:4")
    );
}
