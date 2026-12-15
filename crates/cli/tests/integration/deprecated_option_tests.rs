//! Migration errors for architecture selectors removed from dead code.

use crate::common::{parse_json, run_fallow_raw};

#[test]
fn removed_architecture_flags_name_the_replacement() {
    for (flag, replacement) in [
        ("--circular-deps", "--only-rules circular-dependency"),
        ("--re-export-cycles", "--only-rules re-export-cycle"),
        ("--package-cycles", "--only-rules package-cycle"),
        ("--boundary-violations", "--only-rules boundaries"),
        ("--policy-violations", "--only-rules policy-violation"),
    ] {
        let expected = format!("fallow architecture {replacement}");
        let human = run_fallow_raw(&["dead-code", flag]);
        assert_eq!(human.code, 2);
        assert!(human.stderr.contains(&expected), "{}", human.stderr);
        let machine = run_fallow_raw(&["--format", "json", "dead-code", "--quiet", flag]);
        assert_eq!(machine.code, 2);
        let error = parse_json(&machine);
        assert_eq!(error["exit_code"], 2);
        assert!(
            error["message"].as_str().unwrap().contains(&expected),
            "{error}"
        );
    }
}
