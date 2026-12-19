import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { createShipRepo } from "./ship-test-repo.mjs";

const SCRIPT = fileURLToPath(new URL("./check-version-bumps.mjs", import.meta.url));
const CACHE_FILE = "crates/extract/src/cache/types.rs";

const cacheSource = (version) => `pub const CACHE_VERSION: u32 = ${version};\n`;
const schemaSource = (version) =>
  `pub const RUNTIME_COVERAGE_SCHEMA_VERSION: &str = "${version}";\n`;

// `main` and `feat` fork from one commit. `onMain` and `onBranch` each
// add the commits of that side. The clone stays on `main`.
const forkRepo = (t, { base, onMain, onBranch }) => {
  const repo = createShipRepo("check-version-bumps-");
  t.after(repo.cleanup);
  repo.commit("chore: start", base);
  repo.git("switch", "--quiet", "-c", "feat");
  onBranch(repo);
  repo.git("switch", "--quiet", "main");
  onMain(repo);
  return repo;
};

/** Start the script in the clone and return `{ status, output }`. */
const runCheck = (repo, args) => {
  const result = spawnSync(process.execPath, [SCRIPT, ...args], {
    cwd: repo.work,
    env: repo.env,
    encoding: "utf8",
  });
  return { status: result.status, output: `${result.stdout}${result.stderr}` };
};

const check = (repo) => runCheck(repo, ["--base", "main", "--head", "feat"]);

test("a cache bump that the base already made fails the check", (t) => {
  const repo = forkRepo(t, {
    base: { [CACHE_FILE]: cacheSource(372) },
    onMain: (r) => r.commit("perf: main cache change", { [CACHE_FILE]: cacheSource(373) }),
    onBranch: (r) => r.commit("perf: branch cache change", { [CACHE_FILE]: cacheSource(373) }),
  });

  const result = check(repo);

  assert.equal(result.status, 1, result.output);
  assert.match(
    result.output,
    /Version bumps of the branch that no longer change the value on main:\n\s+crates\/extract\/src\/cache\/types\.rs: CACHE_VERSION 372 -> 373/u,
  );
});

test("a merge of the base into the branch keeps the equal bump visible", (t) => {
  const repo = forkRepo(t, {
    base: { [CACHE_FILE]: cacheSource(372) },
    onMain: (r) => r.commit("perf: main cache change", { [CACHE_FILE]: cacheSource(373) }),
    onBranch: (r) => r.commit("perf: branch cache change", { [CACHE_FILE]: cacheSource(373) }),
  });
  repo.git("switch", "--quiet", "feat");
  repo.git("merge", "--quiet", "--no-edit", "main");
  repo.git("switch", "--quiet", "main");

  const result = check(repo);

  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /types\.rs: CACHE_VERSION 372 -> 373/u);
});

// A sync merges a token cache bump from the old branch into the branch
// that renamed the constant. The merge resolution sets the final version.
const checkTokenCacheSync = (t, version) => {
  const tokens = (name, value) => ({ [CACHE_FILE]: `pub const ${name}: u32 = ${value};\n` });
  const repo = forkRepo(t, {
    base: tokens("DUPES_CACHE_VERSION", 35),
    onMain: (r) =>
      r.commit("refactor: rename token cache", tokens("DUPLICATION_CACHE_VERSION", 37)),
    onBranch: (r) => r.commit("perf: bump token cache", tokens("DUPES_CACHE_VERSION", 36)),
  });
  repo.git("switch", "--quiet", "-c", "sync");
  repo.git("merge", "--quiet", "--no-commit", "-Xours", "feat");
  repo.commit("chore: sync token cache", tokens("DUPLICATION_CACHE_VERSION", version));
  return runCheck(repo, ["--base", "main", "--head", "sync"]);
};

test("a sync that advances the renamed token cache passes", (t) => {
  const result = checkTokenCacheSync(t, 38);
  assert.equal(result.status, 0, result.output);
});

test("a sync that leaves the renamed token cache at the base version fails", (t) => {
  const result = checkTokenCacheSync(t, 37);
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /DUPLICATION_CACHE_VERSION/u);
});

// A sync merges a security cache bump from the old branch into the branch
// that moved the constant to another crate.
const checkSecurityCacheSync = (t, version) => {
  const oldFile = "crates/cli/src/security.rs";
  const newFile = "crates/engine/src/programmatic/runtime/security.rs";
  const source = (value) => `const SECURITY_BASE_SNAPSHOT_CACHE_VERSION: u32 = ${value};\n`;
  const repo = forkRepo(t, {
    base: { [oldFile]: source(2) },
    onMain: (r) =>
      r.commit("refactor: move security cache", { [oldFile]: "\n", [newFile]: source(4001) }),
    onBranch: (r) => r.commit("fix: bump security cache", { [oldFile]: source(3) }),
  });
  repo.git("switch", "--quiet", "-c", "sync");
  repo.git("merge", "--quiet", "--no-commit", "-Xours", "feat");
  repo.commit("chore: sync security cache", { [oldFile]: "\n", [newFile]: source(version) });
  return runCheck(repo, ["--base", "main", "--head", "sync"]);
};

test("a sync that advances the moved security cache passes", (t) => {
  const result = checkSecurityCacheSync(t, 4002);
  assert.equal(result.status, 0, result.output);
});

test("a sync that leaves the moved security cache at the base version fails", (t) => {
  const result = checkSecurityCacheSync(t, 4001);
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /runtime\/security\.rs: SECURITY_BASE_SNAPSHOT_CACHE_VERSION/u);
});

// The branch resets the duplication schema, and a later commit renames the
// constant together with its file. Git reports the old constant as removed
// from the new path, so the reset stays recorded under the old path.
const checkRenamedSchema = (t, { mainVersion, version }) => {
  const oldFile = "crates/output/src/dupes.rs";
  const newFile = "crates/output/src/duplication.rs";
  const body = Array.from({ length: 20 }, (_, line) => `fn part_${line}() {}\n`).join("");
  const source = (name, value) => `${body}pub const ${name}: u32 = ${value};\n`;
  const repo = forkRepo(t, {
    base: { [oldFile]: source("DUPES_SCHEMA_VERSION", 10) },
    onMain: (r) => {
      if (mainVersion === null) {
        r.commit("fix: main change", { "src/other.rs": "fn main() {}\n" });
        return;
      }
      r.git("mv", oldFile, newFile);
      r.commit("refactor: rename schema on main", {
        [newFile]: source("DUPLICATION_SCHEMA_VERSION", mainVersion),
      });
    },
    onBranch: (r) => {
      r.commit("feat: reset schema", { [oldFile]: source("DUPES_SCHEMA_VERSION", 1) });
      r.git("mv", oldFile, newFile);
      r.commit("refactor: rename schema", {
        [newFile]: source("DUPLICATION_SCHEMA_VERSION", version),
      });
    },
  });
  return check(repo);
};

test("a schema reset under a renamed constant passes", (t) => {
  const result = checkRenamedSchema(t, { mainVersion: null, version: 1 });
  assert.equal(result.status, 0, result.output);
});

test("a renamed schema with the value of the base fails", (t) => {
  const result = checkRenamedSchema(t, { mainVersion: 1, version: 1 });
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /duplication\.rs: DUPLICATION_SCHEMA_VERSION 10 -> 1/u);
});

// A commit copies the constant to a new file, and a later commit empties the
// old file. Git then shows the constant as new in the first commit.
test("a move of an unchanged constant to a new file passes", (t) => {
  const repo = forkRepo(t, {
    base: { "crates/cli/src/setup.rs": schemaSource(1) },
    onMain: (r) => r.commit("fix: main change", { "src/other.rs": "fn main() {}\n" }),
    onBranch: (r) => {
      r.commit("refactor: copy setup", { "crates/engine/src/setup.rs": schemaSource(1) });
      r.git("rm", "--quiet", "crates/cli/src/setup.rs");
      r.git("commit", "--quiet", "-m", "refactor: drop old setup");
    },
  });

  const result = check(repo);

  assert.equal(result.status, 0, result.output);
});

test("a new constant that the base also added fails the check", (t) => {
  const added = { "src/analyze.rs": schemaSource(1) };
  const repo = forkRepo(t, {
    base: { "src/other.rs": "fn main() {}\n" },
    onMain: (r) => r.commit("feat: main schema", added),
    onBranch: (r) => r.commit("feat: branch schema", added),
  });

  const result = check(repo);

  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /RUNTIME_COVERAGE_SCHEMA_VERSION \(new\) -> "1"/u);
});

test("the same removal on both sides passes the check", (t) => {
  const repo = forkRepo(t, {
    base: { "src/check.rs": `${schemaSource(1)}fn main() {}\n` },
    onMain: (r) => r.commit("refactor: main removal", { "src/check.rs": "fn main() {}\n" }),
    onBranch: (r) => r.commit("refactor: branch removal", { "src/check.rs": "fn main() {}\n" }),
  });

  assert.equal(check(repo).status, 0);
});

test("a bump that the branch reverts again passes the check", (t) => {
  const repo = forkRepo(t, {
    base: { [CACHE_FILE]: cacheSource(372) },
    onMain: (r) => r.commit("fix: main change", { "src/other.rs": "fn main() {}\n" }),
    onBranch: (r) => {
      r.commit("perf: branch cache change", { [CACHE_FILE]: cacheSource(373) });
      r.commit("revert: branch cache change", { [CACHE_FILE]: cacheSource(372) });
    },
  });

  assert.equal(check(repo).status, 0);
});

test("a string schema bump that the base already made fails the check", (t) => {
  const repo = forkRepo(t, {
    base: { "src/analyze.rs": schemaSource(1) },
    onMain: (r) => r.commit("feat: main schema change", { "src/analyze.rs": schemaSource(2) }),
    onBranch: (r) => r.commit("feat: branch schema change", { "src/analyze.rs": schemaSource(2) }),
  });

  const result = check(repo);

  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /src\/analyze\.rs: RUNTIME_COVERAGE_SCHEMA_VERSION "1" -> "2"/u);
});

test("a bump above the base value passes the check", (t) => {
  const repo = forkRepo(t, {
    base: { [CACHE_FILE]: cacheSource(372) },
    onMain: (r) => r.commit("perf: main cache change", { [CACHE_FILE]: cacheSource(373) }),
    onBranch: (r) => r.commit("perf: branch cache change", { [CACHE_FILE]: cacheSource(374) }),
  });

  const result = check(repo);

  assert.equal(result.status, 0, result.output);
  assert.match(result.output, /each bump still changes the value on main/u);
});

test("a bump that the base did not make passes the check", (t) => {
  const repo = forkRepo(t, {
    base: { [CACHE_FILE]: cacheSource(372), "src/other.rs": "fn main() {}\n" },
    onMain: (r) => r.commit("fix: main change", { "src/other.rs": "fn main() { }\n" }),
    onBranch: (r) => r.commit("perf: branch cache change", { [CACHE_FILE]: cacheSource(373) }),
  });

  assert.equal(check(repo).status, 0);
});

test("a branch with no version bump passes when the base bumps", (t) => {
  const repo = forkRepo(t, {
    base: { [CACHE_FILE]: cacheSource(372), "src/other.rs": "fn main() {}\n" },
    onMain: (r) => r.commit("perf: main cache change", { [CACHE_FILE]: cacheSource(373) }),
    onBranch: (r) => r.commit("fix: branch change", { "src/other.rs": "fn main() { }\n" }),
  });

  assert.equal(check(repo).status, 0);
});

test("the check needs --base", (t) => {
  const repo = createShipRepo("check-version-bumps-");
  t.after(repo.cleanup);

  const result = runCheck(repo, []);

  assert.equal(result.status, 2);
  assert.match(result.output, /Usage: node scripts\/check-version-bumps\.mjs/u);
});
