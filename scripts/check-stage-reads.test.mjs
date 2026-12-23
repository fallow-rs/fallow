import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";

import { findStageReads, scanStage } from "./check-stage-reads.mjs";
import { makeTempDir } from "./lib/temp-dir.mjs";

test("each form of a direct call counts", () => {
  for (const call of [
    "std::fs::read(path)",
    "fs::metadata(path)",
    "File::open(path)",
    "path.is_file()",
    "path\n    .canonicalize()",
    "paths.find(|path| path.exists())",
    "paths.filter(Path::is_dir)",
    "dunce::canonicalize(path)",
    "WalkBuilder::new(root)",
    "PackageJson::load(path)",
    "fallow_config::read_pnpm_workspace(root)",
  ]) {
    assert.equal(findStageReads(`fn f() { let _ = ${call}; }`).length, 1, call);
  }
});

test("comments, strings, test items, parsers and allowed lines do not count", () => {
  const source = [
    "// path.is_file() in a comment",
    'const DOC: &str = "path.is_file()";',
    "fn f() { let _ = PackageJson::parse(text); }",
    "fn g() { let _ = kind.is_dir(); } // stage-reads: allow, the listing gave this type",
    "#[cfg(test)]",
    "mod tests {",
    "    fn t() { std::fs::write(path, text); }",
    "}",
  ].join("\n");
  assert.deepEqual(findStageReads(source), []);
});

test("only the plugin and script folders are in scope", () => {
  const root = makeTempDir("fallow-stage-reads-");
  for (const relative of ["plugins/jest.rs", "scripts/ci.rs", "discover/walk.rs"]) {
    const file = path.join(root, "crates/core/src", relative);
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, "fn f(path: &Path) -> bool {\n    path.is_file()\n}\n");
  }
  assert.deepEqual(scanStage(root).toSorted(), [
    "crates/core/src/plugins/jest.rs:2: .is_file()",
    "crates/core/src/scripts/ci.rs:2: .is_file()",
  ]);
});
