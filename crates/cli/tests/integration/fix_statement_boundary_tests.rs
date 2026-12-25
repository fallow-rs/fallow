#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow fix` keeps two statements apart when it removes the statement
//! between them in code without semicolons (issue #7393).

use std::path::Path;

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Each file, its text, and the text that the fix must write.
const FILES: &[(&str, &str, &str)] = &[
    (
        "src/list.js",
        "const other = { x: 1 }\nexport const list = [\"n1\", \"n2\"]\nexport { other }\n[1, 0].forEach(i => list.push(i))\n",
        "const other = { x: 1 }\nexport const list = [\"n1\", \"n2\"]\n;[1, 0].forEach(i => list.push(i))\n",
    ),
    (
        "src/call.ts",
        "const x = 1\nexport const call = String\nexport { x }\n// Run at load.\n(() => console.log(\"load\"))()\n",
        "const x = 1\nexport const call = String\n// Run at load.\n;(() => console.log(\"load\"))()\n",
    ),
    (
        "src/types.ts",
        "export const types = String\nexport type { T } from \"./b\"\n`load`.trim()\n",
        "export const types = String\n;`load`.trim()\n",
    ),
    (
        "src/whole.ts",
        "export const whole = [1]\nexport enum Gone {\n  A,\n}\n[1, 0].forEach(i => whole.push(i))\n",
        "export const whole = [1]\n;[1, 0].forEach(i => whole.push(i))\n",
    ),
    (
        "src/closed.ts",
        "const x = 1\nexport const closed = [1];\nexport { x }\n[1, 0].forEach(i => closed.push(i))\n",
        "const x = 1\nexport const closed = [1];\n[1, 0].forEach(i => closed.push(i))\n",
    ),
    (
        "src/block.ts",
        "const x = 1\nexport function block() {}\nexport { x }\n[1, 0].forEach(i => console.log(i))\n",
        "const x = 1\nexport function block() {}\n[1, 0].forEach(i => console.log(i))\n",
    ),
];

#[test]
fn a_removed_statement_does_not_join_its_neighbours() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "name": "no-semicolons", "version": "1.0.0", "type": "module", "main": "src/index.ts" }"#,
    );
    write(
        root,
        "src/index.ts",
        "import { list } from \"./list.js\"\nimport { call } from \"./call\"\nimport { types } from \"./types\"\nimport { whole } from \"./whole\"\nimport { closed } from \"./closed\"\nimport { block } from \"./block\"\nimport type { T } from \"./b\"\nconst t: T = 1\nconsole.log(list, call, types, whole, closed, block, t)\n",
    );
    write(root, "src/b.ts", "export type T = number\n");
    for (path, before, _) in FILES {
        write(root, path, before);
    }

    let applied = crate::common::apply_fix_plan(root, &["--format", "json", "--quiet"]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);

    for (path, _, expected) in FILES {
        let after = std::fs::read_to_string(root.join(path)).unwrap();
        assert_eq!(after, *expected, "{path}\n{}", applied.stdout);
    }
}
