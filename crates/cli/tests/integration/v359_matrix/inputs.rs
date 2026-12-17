//! Source and saved reports for the clone and mutation commands.
use super::fixture::write;
use serde_json::json;
use std::path::Path;

pub(super) const CLONE: &str = "export function build(items: number[]): number {
  let total = 0;
  for (const item of items) {
    if (item > 10) {
      total += item * 2;
    } else if (item > 5) {
      total += item + 3;
    } else {
      total -= item;
    }
  }
  const scaled = total * 7;
  const shifted = scaled - 11;
  return shifted > 100 ? shifted / 2 : shifted * 3;
}
";

pub(super) fn mutation_inputs(root: &Path) {
    write(
        root,
        "src/mark.mjs",
        "export const same = (value) => value;\n",
    );
    write(
        root,
        "test/mark.test.mjs",
        "import {test} from 'node:test'; import assert from 'node:assert/strict'; import {same} from '../src/mark.mjs'; test('same',()=>assert.equal(same(1),1));\n",
    );
    write(root, "docs/spec.md", "The function returns its input.\n");
    let claims = json!({
        "schema_version":"1",
        "claims":[{
            "id":"same",
            "test":{"file":"test/mark.test.mjs","id":"test/mark.test.mjs::same"},
            "authority":{"file":"docs/spec.md","line":1,"text":"The function returns its input."},
            "control":{"ref":"HEAD"}
        }]
    });
    write(root, "claims.json", claims.to_string());
    let laws = json!({
        "schema_version":"1",
        "laws":[{
            "id":"same","target":{"file":"src/mark.mjs","export":"same"},
            "predicate":{"kind":"idempotent"},"cases":[{"id":"one","args":[1]}],
            "calibration":{"case":{"id":"two","args":[2]},"wrong":3}
        }]
    });
    write(root, "laws.json", laws.to_string());
    let mutants = json!({
        "kind":"mutation","schema_version":1,"id_epoch":2,
        "files":[{
            "path":"src/mark.mjs",
            "source_sha256":"e7d7eb6737e14ef758971a10dda1d1bd6f57205d4a1d08e621b188281bbf02b0",
            "static_test_files":["test/mark.test.mjs"]
        }],
        "completion":{"status":"complete","reasons":[]},
        "mutants":[{
            "mutant_id":"a95119edeb1e9ac4","file":"src/mark.mjs","line":1,"column":12,
            "span":[10,11],"operator":"relational-operator","function":"same",
            "status":"no_coverage","change":{"from":">","to":"!="}
        }]
    });
    write(root, "mutants.json", mutants.to_string());
}

/// The web package enables a plugin only through its test script. The page
/// has one test-only caller, so dropping tests changes the mutation plan.
pub(super) fn workspace_inputs(root: &Path) {
    for (name, fields) in [
        (
            "package.json",
            json!({"private":true,"devDependencies":{"route-kit":"1.0.0","vitest":"3.0.0"}}),
        ),
        (
            "packages/web/package.json",
            json!({"scripts":{"test":"route-kit test"}}),
        ),
    ] {
        let mut package: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join(name)).unwrap()).unwrap();
        package
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        write(root, name, package.to_string());
    }
    write(
        root,
        "node_modules/route-kit/package.json",
        r#"{"name":"route-kit","version":"1.0.0","bin":{"route-kit":"cli.js"}}"#,
    );
    write(
        root,
        "fallow-plugin-routes.jsonc",
        r#"{"name":"routes","enablers":["route-kit"],"manifestEntries":[{"manifests":"routes.json","entries":[{"path":"${entry}"}]}]}"#,
    );
    write(
        root,
        "packages/web/routes.json",
        r#"{"entry":"src/page.ts"}"#,
    );
    write(
        root,
        "packages/web/src/page.ts",
        "export function twice(n: number) { return n * 2; }\n",
    );
    write(
        root,
        "packages/web/src/page.test.ts",
        "import {test,expect} from 'vitest'; import {twice} from './page'; test('twice',()=>expect(twice(2)).toBe(4));\n",
    );
    write(
        root,
        "plan.cjs",
        r"const plan = process.env.FALLOW_MUTATION_TEST_RUN;
console.log(plan ? JSON.stringify(JSON.parse(require('node:fs').readFileSync(plan, 'utf8')).path_map) : 'no-plan');
",
    );
}

/// A changed Node test that passes on both revisions makes verify-tests
/// return 1, while excluding the test in production makes it return 0.
impl super::Fixture {
    pub(super) fn node_project() -> Self {
        use crate::common::{commit_all, git, git_capture};
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        git(root, &["init", "-b", "main"]);
        write(
            root,
            ".gitignore",
            ".fallow/\n.fallowrc.json\nchange.diff\n",
        );
        write(
            root,
            "package.json",
            r#"{"name":"ratio","private":true,"type":"module","scripts":{"test":"node --test test/"}}"#,
        );
        let source = "export const ratio = (a,b) => Math.max(a,b) / Math.min(a,b);\nexport const same = a => a;\n";
        let test = "import assert from 'node:assert/strict'; import { test } from 'node:test'; import { ratio } from '../src/ratio.mjs';\ntest('equal',()=>assert.equal(ratio(3,3),1));\n";
        write(root, "src/ratio.mjs", source);
        write(root, "test/ratio.test.mjs", test);
        commit_all(root, "baseline");
        write(
            root,
            "src/ratio.mjs",
            source.replace("Math.max(a,b) / Math.min(a,b)", "a / b"),
        );
        write(root, "test/ratio.test.mjs", test.replace("3,3", "4,4"));
        let patch = git_capture(root, &["diff", "HEAD"]);
        write(root, "change.diff", format!("{patch}\n"));
        Self {
            project,
            home: tempfile::tempdir().unwrap(),
        }
    }
}
