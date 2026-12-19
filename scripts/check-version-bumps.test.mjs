import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { MOVED_VERSIONS } from "./check-version-bumps.mjs";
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

// The body makes Git report the move of a constant as a rename.
const MOVED_BODY = Array.from({ length: 20 }, (_, line) => `fn part_${line}() {}\n`).join("");

// One renamed constant and one with the same name. Every entry uses the same code.
const MOVED_CASES = MOVED_VERSIONS.filter(([old, moved]) => old.file !== moved.file).slice(0, 2);

for (const places of MOVED_CASES) {
  const [old, moved] = places;
  const source = (name, value) => `${MOVED_BODY}pub const ${name}: u32 = ${value};\n`;
  const atOld = (value) => ({ [old.file]: source(old.name, value) });
  const atNew = (value) => ({ [moved.file]: source(moved.name, value) });
  const other = (r) => r.commit("fix: other change", { "src/other.rs": "fn main() {}\n" });
  // Copy first and remove later, so one commit shows the constant as new.
  const move = (r, value) => {
    r.commit("refactor: copy the constant", atNew(value));
    r.git("rm", "--quiet", old.file);
    r.git("commit", "--quiet", "-m", "refactor: drop the old file");
  };
  const cases = [
    ["passes after a move without a bump", other, (r) => move(r, 10), 0],
    [
      "passes after a reset and a move",
      other,
      (r) => {
        r.commit("feat: reset", atOld(1));
        move(r, 1);
      },
      0,
    ],
    [
      "fails when the base made the same bump before the move",
      (r) => r.commit("feat: main bump", atOld(11)),
      (r) => {
        r.commit("feat: branch bump", atOld(11));
        move(r, 11);
      },
      1,
    ],
    [
      "passes when the base moved it and has another value",
      (r) => move(r, 1),
      (r) => r.commit("feat: branch bump", atOld(11)),
      0,
    ],
    [
      "fails when the base moved it and has the same value",
      (r) => move(r, 11),
      (r) => r.commit("feat: branch bump", atOld(11)),
      1,
    ],
  ];
  test(`${moved.name} fails when both branches add it and one moves it`, (t) => {
    const result = check(
      forkRepo(t, {
        base: { "src/other.rs": "fn main() {}\n" },
        onMain: (r) => r.commit("feat: main constant", atOld(1)),
        onBranch: (r) => {
          r.commit("feat: branch constant", atOld(1));
          move(r, 1);
        },
      }),
    );
    assert.equal(result.status, 1, result.output);
  });
  test(`${moved.name} passes when the branch returns to the value of the base`, (t) => {
    const repo = forkRepo(t, {
      base: atOld(2),
      onMain: (r) => r.commit("feat: main bump", atOld(3)),
      onBranch: (r) => move(r, 2),
    });
    repo.git("switch", "--quiet", "feat");
    repo.git("merge", "--quiet", "--no-commit", "-Xours", "-s", "ours", "main");
    repo.commit("chore: merge main", atNew(3));
    repo.commit("feat: bump", atNew(4));
    repo.commit("revert: bump", atNew(3));
    repo.git("switch", "--quiet", "main");
    const result = check(repo);
    assert.equal(result.status, 0, result.output);
  });
  for (const [outcome, onMain, onBranch, status] of cases) {
    test(`${moved.name} ${outcome}`, (t) => {
      const result = check(forkRepo(t, { base: atOld(10), onMain, onBranch }));
      assert.equal(result.status, status, result.output);
      if (status === 1) {
        assert.match(result.output, new RegExp(`${moved.name} 10 -> 11`, "u"));
      }
    });
  }
}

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
