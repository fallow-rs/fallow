use super::common::{parse_analysis, run_fallow_in_root};

fn write_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    for (rel, content) in files {
        let path = dir.path().join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, content).expect("write file");
    }
    dir
}

#[test]
fn unused_frozen_object_member_requires_opt_in_and_reports_unread_keys() {
    let dir = write_project(&[
        ("package.json", r#"{"name":"repro-frozen","private":true}"#),
        (".fallowrc.json", r#"{"entry":["src/main.ts"]}"#),
        (
            "src/lib.ts",
            "export const palette = Object.freeze({\n  accent: 'blue',\n  divider: 'gray',\n});\n",
        ),
        (
            "src/main.ts",
            "import { palette } from './lib';\nconsole.log(palette.accent);\n",
        ),
    ]);

    // Default off.
    let default = run_fallow_in_root("dead-code", dir.path(), &["--format", "json", "--quiet"]);
    assert_eq!(default.code, 0, "{}", default.stderr);
    assert!(
        parse_analysis(&default)["summary"]
            .get("unused_frozen_object_members")
            .is_none()
    );

    // Opt-in via --only-rules.
    let enabled = run_fallow_in_root(
        "dead-code",
        dir.path(),
        &[
            "--format",
            "json",
            "--quiet",
            "--only-rules=unused-frozen-object-member",
        ],
    );
    assert_eq!(enabled.code, 0, "{}", enabled.stderr);
    let report = parse_analysis(&enabled);
    assert_eq!(report["summary"]["unused_frozen_object_members"], 1);
    let members = report["unused_frozen_object_members"]
        .as_array()
        .expect("unused_frozen_object_members");
    assert_eq!(members.len(), 1);
    let finding = &members[0];
    assert_eq!(finding["path"], "src/lib.ts");
    assert_eq!(finding["parent_name"], "palette");
    assert_eq!(finding["member_name"], "divider");
    assert_eq!(finding["kind"], "frozen_object_member");
    assert_eq!(finding["line"], 3);
    let actions = finding["actions"].as_array().expect("actions");
    assert!(actions.iter().all(|a| a["auto_fixable"] == false));
    assert_eq!(actions[0]["type"], "review-unused-frozen-object-member");
    assert!(
        actions
            .iter()
            .any(|a| a["comment"] == "// fallow-ignore-next-line unused-frozen-object-member")
    );
}

#[test]
fn unused_frozen_object_member_respects_bailouts_and_overrides() {
    let dir = write_project(&[
        (
            "package.json",
            r#"{"name":"frozen-bailouts","private":true}"#,
        ),
        (
            ".fallowrc.json",
            r#"{"entry":["src/main.ts"],"overrides":[{"files":["src/lib.ts"],"rules":{"unused-frozen-object-member":"warn"}}]}"#,
        ),
        (
            "src/lib.ts",
            "\
export const reported = Object.freeze({ accent: 'blue', divider: 'gray' });
export const enumerated = Object.freeze({ a: 1, b: 2 });
export const inherited = Object.freeze({ a: 1, b: 2 });
export const called = Object.freeze({ run: () => 1, b: 2 });
export const mutated = Object.freeze({ a: 1, b: 2 });
export const typedAlias = Object.freeze({ a: 1, b: 2 });
export const asserted = Object.freeze({ a: 1, b: 2 });
export const keyofUsed = Object.freeze({ a: 1, b: 2 });
export const dynamicKey = Object.freeze({ a: 1, b: 2 });
export const localEscape = Object.freeze({ a: 1, b: 2 });
export const keys = Object.keys(localEscape);
export const suppressed = Object.freeze({
  a: 1,
  // fallow-ignore-next-line unused-frozen-object-member
  b: 2,
});
",
        ),
        (
            "src/type_queried.ts",
            "export const map = Object.freeze({ a: 1, b: 2 });\n",
        ),
        (
            "src/main.ts",
            "\
import {
  reported,
  enumerated,
  inherited,
  called,
  mutated,
  typedAlias,
  asserted,
  keyofUsed,
  dynamicKey,
  localEscape,
  keys,
  suppressed,
} from './lib';
import { map } from './type_queried';

type Contract = { a: number; b: number };
type QueryMod = typeof import('./type_queried');
type K = keyof typeof keyofUsed;

const q: Contract = typedAlias;
const k: string = 'a';
console.log(
  reported?.accent,
  enumerated.a,
  Object.keys(enumerated),
  inherited.a,
  inherited.hasOwnProperty('a'),
  called.run(),
  ((mutated as unknown as Record<string, number>), (mutated.a = 2)),
  q.a,
  (asserted as Contract).a,
  keyofUsed.a,
  dynamicKey[k],
  localEscape.a,
  keys,
  suppressed.a,
  map.a,
);
export type Keep = QueryMod | K;
",
        ),
    ]);

    let run = run_fallow_in_root("dead-code", dir.path(), &["--format", "json", "--quiet"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let report = parse_analysis(&run);
    let members = report["unused_frozen_object_members"]
        .as_array()
        .expect("unused_frozen_object_members");
    let reported_pairs: Vec<(&str, &str)> = members
        .iter()
        .map(|m| {
            (
                m["parent_name"].as_str().unwrap_or(""),
                m["member_name"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(reported_pairs, vec![("reported", "divider")]);
}

#[test]
fn unused_frozen_object_member_bails_out_on_typed_destructure_standalone_satisfies_jsdoc_and_templates()
 {
    let dir = write_project(&[
        (
            "package.json",
            r#"{"name":"frozen-extra-bailouts","private":true,"dependencies":{"vue":"^3.5.0"}}"#,
        ),
        (
            ".fallowrc.json",
            r#"{"entry":["src/main.ts","src/Comp.vue"],"rules":{"unused-frozen-object-member":"warn"}}"#,
        ),
        (
            "src/lib.ts",
            "\
export const destructuredTyped = Object.freeze({ a: 1, b: 2 });
export const standaloneSatisfies = Object.freeze({ a: 1, b: 2 });
export const jsdocSatisfies = /** @satisfies {{ a: number; b: number }} */ (Object.freeze({ a: 1, b: 2 }));
export const jsdocParam = Object.freeze({ a: 1, b: 2 });
export const templateTarget = Object.freeze({ run: () => 1, b: 2 });
",
        ),
        (
            "src/Comp.vue",
            "\
<script setup lang=\"ts\">
import { templateTarget } from './lib';
</script>
<template>{{ templateTarget.run() }}</template>
",
        ),
        (
            "src/main.ts",
            "\
import {
  destructuredTyped,
  standaloneSatisfies,
  jsdocSatisfies,
  jsdocParam,
} from './lib';

type C = { a: number; b: number };
const { a }: C = destructuredTyped;
standaloneSatisfies satisfies C;
/** @param {keyof typeof jsdocParam} k */
function accept(k: string) { return k; }
console.log(a, standaloneSatisfies.a, jsdocSatisfies.a, jsdocParam.a, accept('a'));
",
        ),
    ]);

    let run = run_fallow_in_root("dead-code", dir.path(), &["--format", "json", "--quiet"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let report = parse_analysis(&run);
    assert!(
        report["summary"]
            .get("unused_frozen_object_members")
            .is_none(),
        "expected zero findings, got: {}",
        report["unused_frozen_object_members"]
    );
}
