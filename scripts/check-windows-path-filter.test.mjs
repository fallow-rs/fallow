import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";

import { findFilterGaps } from "./check-windows-path-filter.mjs";
import { makeTempDir } from "./lib/temp-dir.mjs";

const WINDOWS_CODE = "#[cfg(windows)]\nfn only_windows() {}\n";
const SHARED_CODE = "fn shared() {}\n";

const workflow = ({ paths, packages = ["fallow-a"] }) => `jobs:
  changes:
    steps:
      - with:
          filters: |
            windows-rust:
${paths.map((entry) => `              - '${entry}'\n`).join("")}            windows-type-aware:
              - 'crates/sidecar/**'
  windows-clippy:
    steps:
      - run: cargo clippy ${packages.map((name) => `-p ${name}`).join(" ")}
`;

const git = (root, ...args) => {
  const run = spawnSync("git", args, { cwd: root, encoding: "utf8" });
  assert.equal(run.status, 0, run.stderr);
};

const stage = (root, files) => {
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    writeFileSync(path.join(root, file), text);
  }
  git(root, "add", "-A");
};

const repository = () => {
  const root = makeTempDir("fallow-windows-path-filter-");
  git(root, "init", "-q");
  stage(root, {
    ".github/workflows/ci.yml": workflow({ paths: ["crates/a/src/listed.rs"] }),
    "crates/a/Cargo.toml": '[package]\nname = "fallow-a"\n',
    "crates/b/Cargo.toml": '[package]\nname = "fallow-b"\n',
    "crates/a/src/listed.rs": WINDOWS_CODE,
    "crates/a/src/other.rs": SHARED_CODE,
  });
  const identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
  const plain = ["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"];
  git(root, ...identity, ...plain, "commit", "-q", "-m", "base");
  return root;
};

test("a staged file with Windows code needs a filter entry", () => {
  const root = repository();
  stage(root, { "crates/a/src/listed.rs": `${WINDOWS_CODE}// edit\n` });
  assert.deepEqual(findFilterGaps(root), []);

  stage(root, { "crates/a/src/other.rs": WINDOWS_CODE });
  // The check reads the index, so an unstaged edit does not hide the gap.
  writeFileSync(path.join(root, "crates/a/src/other.rs"), SHARED_CODE);
  const gaps = findFilterGaps(root);
  assert.equal(gaps.length, 1);
  assert.match(gaps[0], /^crates\/a\/src\/other\.rs has Windows-specific code\. Add - '/u);
});

test("the staged workflow must keep each entry, crate and file name valid", () => {
  const root = repository();
  stage(root, {
    ".github/workflows/ci.yml": workflow({ paths: ["crates/a/src/gone.rs", "crates/b/**"] }),
    "crates/b/src/lib.rs": WINDOWS_CODE,
  });
  const gaps = findFilterGaps(root).join("\n");
  assert.match(gaps, /^crates\/a\/src\/listed\.rs has Windows-specific code/mu);
  assert.match(gaps, /^fallow-b has Windows-specific code\. Add -p fallow-b/mu);
  assert.match(gaps, /^crates\/a\/src\/gone\.rs does not exist/mu);

  const unlinted = repository();
  stage(unlinted, {
    ".github/workflows/ci.yml": workflow({ paths: ["crates/a/src/listed.rs"], packages: ["x"] }),
  });
  assert.match(findFilterGaps(unlinted).join("\n"), /^fallow-a has Windows-specific code/u);

  const renamed = repository();
  rmSync(path.join(renamed, "crates/a/src/listed.rs"));
  stage(renamed, { "crates/a/src/moved.rs": SHARED_CODE });
  assert.match(findFilterGaps(renamed).join("\n"), /listed\.rs does not exist/u);
});
