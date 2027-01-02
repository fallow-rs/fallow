import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { runGate } from "./lib/gate-pass.mjs";
import { rustInputMatcher } from "./lib/rust-inputs.mjs";
import { commandsForMode } from "./verify-repo.mjs";

const SCRIPT = fileURLToPath(new URL("./hook-rust-push.mjs", import.meta.url));
const REPO = resolve(dirname(SCRIPT), "..");
const HK_PKL = readFileSync(join(REPO, "hk.pkl"), "utf8");
const WORKFLOW = readFileSync(join(REPO, ".github/workflows/ci.yml"), "utf8");
const ZERO = "0".repeat(40);
const CHECK = ["sh", "check.sh"];
const COPIED = [
  "hk.pkl",
  ".github/workflows/ci.yml",
  "scripts/hook-rust-push.mjs",
  "scripts/lib/gate-pass.mjs",
  "scripts/lib/rust-inputs.mjs",
  "scripts/lib/rust-source.mjs",
  "scripts/lib/windows-path-filter.mjs",
];

const stepsOf = (hook) => {
  const block = new RegExp(`^ {2}\\["${hook}"\\] \\{$(.*?)^ {2}\\}$`, "msu").exec(HK_PKL)[1];
  return [...block.matchAll(/^ {6}\["([^"]+)"\]/gmu)].map(([, step]) => step);
};

/** The command that hk.pkl gives to `rustPush` for a pre-push step. */
const rustCommand = (step) =>
  new RegExp(`^ {6}\\["${step}"\\] = rustPush\\("([^"]+)"\\)$`, "mu").exec(HK_PKL)?.[1];

const write = (root, path, text) => {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), text);
};

// A repository with the hook script. origin/main is the first commit. The check
// adds one line to `runs`, a file outside the repository. The tools are stubs
// that print TOOL_VERSION.
const createRepo = (t) => {
  const work = realpathSync(mkdtempSync(join(tmpdir(), "hook-rust-push-")));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const root = join(work, "repo");
  const bin = join(work, "bin");
  const runs = join(work, "runs");
  mkdirSync(bin, { recursive: true });
  for (const tool of ["rustc", "cargo"]) {
    writeFileSync(join(bin, tool), `#!/bin/sh\necho "${tool} $TOOL_VERSION $*"\n`);
    chmodSync(join(bin, tool), 0o755);
  }
  const env = {};
  for (const [name, value] of Object.entries(process.env))
    if (!/^(?:GIT_|GATE_|CARGO|RUST)/u.test(name)) env[name] = value;
  Object.assign(env, {
    HOME: work,
    TOOL_VERSION: "1",
    PATH: `${bin}${delimiter}${process.env.PATH}`,
    GIT_CONFIG_GLOBAL: join(work, "gitconfig"),
    GIT_CONFIG_NOSYSTEM: "1",
  });
  writeFileSync(
    env.GIT_CONFIG_GLOBAL,
    "[user]\n\tname = Test\n\temail = test@example.invalid\n[commit]\n\tgpgsign = false\n[tag]\n\tgpgsign = false\n",
  );
  for (const path of COPIED) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    cpSync(join(REPO, path), join(root, path));
  }
  write(root, "check.sh", `echo run >>"${runs}"\neval "\${CHECK_BODY:-true}"\n`);
  write(root, "crates/a/src/lib.rs", "fn a() {}\n");
  write(root, "docs/a.md", "a\n");
  write(root, ".gitignore", ".cargo/*\ncrates/a/rustfmt.toml\nhidden.rs\ntarget/\n");
  const git = (...args) =>
    execFileSync("git", args, { cwd: root, env, encoding: "utf8", stdio: "pipe" }).trim();
  const commit = (path, text) => {
    write(root, path, text);
    git("add", "--all");
    git("commit", "--quiet", "-m", path);
  };
  git("init", "--quiet");
  git("add", "--all");
  git("commit", "--quiet", "-m", "main");
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  const line = (ref, remoteRef = "refs/heads/work") =>
    `${ref} ${git("rev-parse", ref)} ${remoteRef} ${ZERO}\n`;
  const count = () => (existsSync(runs) ? readFileSync(runs, "utf8").split("\n").length - 1 : 0);
  /** Runs the hook script. `ran` tells if the check started. */
  const push = (input = line("HEAD"), more = {}, command = CHECK) => {
    const before = count();
    const args = [join(root, relative(REPO, SCRIPT)), ...command];
    const result = spawnSync(process.execPath, args, {
      cwd: root,
      env: { ...env, ...more },
      input,
      encoding: "utf8",
    });
    return { ...result, ran: count() > before };
  };
  const forget = () => rmSync(join(root, ".git/gate-passes"), { recursive: true, force: true });
  return { work, root, env, git, commit, line, push, count, forget };
};

test("Clippy runs in the pre-push hook and in CI, and not in the pre-commit hook", () => {
  assert.ok(!stepsOf("pre-commit").includes("cargo-clippy"));
  assert.ok(stepsOf("pre-commit").includes("cargo-fmt"));
  assert.deepEqual(stepsOf("pre-push"), [
    "cargo-fmt",
    "cargo-clippy",
    "cargo-fallow",
    "file-length",
    "js-lint",
  ]);
  const clippy = "cargo clippy --workspace --all-targets -- -D warnings";
  assert.equal(rustCommand("cargo-clippy"), clippy);
  assert.ok(WORKFLOW.includes(`run: ${clippy}\n`));
  assert.ok(WORKFLOW.includes("run: cargo doc --workspace --no-deps --document-private-items\n"));
});

// A recorded pass counts only for the same command, so a changed command in one
// of the two files would silently stop the reuse.
test("verify:fast records a pass for the exact command of each Rust push step", () => {
  const recorded = commandsForMode("fast")
    .filter(({ recordsPass }) => recordsPass)
    .map(({ command, args }) => [command, ...args].join(" "));
  assert.deepEqual(recorded, ["cargo-fmt", "cargo-clippy", "cargo-fallow"].map(rustCommand));
});

test("the path rule covers the Rust filter of CI and the Rust inputs of hk.pkl", () => {
  const isRustInput = rustInputMatcher({ hkPkl: HK_PKL, workflow: WORKFLOW });
  for (const path of [
    "crates/cli/src/main.rs",
    "crates/cli/data/tooling.toml",
    "tools/instrument/src/lib.rs",
    "fuzz/Cargo.toml",
    "Cargo.lock",
    ".cargo/config.toml",
    ".rustfmt.toml",
    ".clippy.toml",
    "rust-toolchain.toml",
    "cargo-fallow-baseline.json",
    "docs/output-schema.json",
    "tests/fixtures/a/package.json",
    "hk.pkl",
    "mise.toml",
    "rust-toolchain",
    "crates/a/rustfmt.toml",
    ".cargo/audit.toml",
  ])
    assert.equal(isRustInput(path), true, path);
  for (const path of [
    "docs/development/quality-gates.md",
    "scripts/ship-wait-checks.mjs",
    "editors/vscode/src/extension.ts",
    ".github/workflows/codeql.yml",
    "README.md",
    "tools/a/notCargo.toml",
  ])
    assert.equal(isRustInput(path), false, path);
  const unknown = HK_PKL.replace('"Cargo.lock"', '"Cargo.{lock,toml}"');
  assert.throws(() => rustInputMatcher({ hkPkl: unknown, workflow: WORKFLOW }), /glob form/u);
  assert.throws(() => rustInputMatcher({ hkPkl: "", workflow: WORKFLOW }), /no rustInputs/u);
  // A pattern in another quote style must not disappear from the list.
  const partialPkl = HK_PKL.replace('"Cargo.lock"', '#"Cargo.lock"#');
  assert.throws(() => rustInputMatcher({ hkPkl: partialPkl, workflow: WORKFLOW }), /known layout/u);
  const partialFilter = WORKFLOW.replace("- 'crates/**'", '- "crates/**"');
  assert.throws(
    () => rustInputMatcher({ hkPkl: HK_PKL, workflow: partialFilter }),
    /known layout/u,
  );
});

// A file that Rust code includes at build time can break Clippy.
test("the path rule covers each file that Rust code includes from outside the crates", () => {
  const isRustInput = rustInputMatcher({ hkPkl: HK_PKL, workflow: WORKFLOW });
  const sources = execFileSync("git", ["ls-files", "-z", "crates/*.rs"], {
    cwd: REPO,
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });
  const included = new Set();
  for (const source of sources.split("\0").filter(Boolean)) {
    const text = readFileSync(join(REPO, source), "utf8");
    for (const [, argument] of text.matchAll(/\binclude(?:_str|_bytes)?!\s*\(([^;]*?)\)/gsu)) {
      const path = [...argument.matchAll(/"([^"]*)"/gu)].map(([, part]) => part).join("");
      if (!path.includes("../")) continue;
      const fromCrate = path.startsWith("CARGO_MANIFEST_DIR");
      const base = fromCrate ? source.split("/").slice(0, 2).join("/") : dirname(source);
      included.add(join(base, path.replace("CARGO_MANIFEST_DIR", ".")));
    }
  }
  assert.ok(included.has("contracts/options.json"));
  assert.deepEqual(
    [...included].filter((path) => existsSync(join(REPO, path)) && !isRustInput(path)),
    [],
  );
});

test("a push without a Rust change skips the check", (t) => {
  const repo = createRepo(t);
  repo.commit("docs/a.md", "b\n");
  repo.commit("scripts/a.mjs", "export {};\n");
  const marker = join(repo.work, "marker");
  const result = repo.push(undefined, { GATE_NOT_RUN: marker });
  assert.deepEqual([result.status, result.ran, result.stdout], [0, false, ""]);
  const reason = "no Rust input changed against origin/main";
  assert.equal(result.stderr, `pre-push: ${reason}; skipping: sh check.sh\n`);
  assert.ok(existsSync(marker));
  assert.equal(readFileSync(`${marker}.note`, "utf8"), `${reason}\n`);
});

test("a push with a Rust change runs the check, also for a deleted or moved file", (t) => {
  const repo = createRepo(t);
  const main = repo.git("rev-parse", "HEAD");
  const changes = {
    edit: () => repo.commit("crates/a/src/lib.rs", "fn b() {}\n"),
    delete: () => repo.git("rm", "--quiet", "crates/a/src/lib.rs"),
    move: () => {
      mkdirSync(join(repo.root, "notes"));
      repo.git("mv", "crates/a/src/lib.rs", "notes/lib.txt");
    },
    "edit before a docs change": () => {
      repo.commit("Cargo.lock", "x\n");
      repo.commit("docs/a.md", "c\n");
    },
  };
  for (const [name, change] of Object.entries(changes)) {
    repo.git("reset", "--quiet", "--hard", main);
    change();
    repo.git("commit", "--quiet", "--allow-empty", "-m", name);
    repo.forget();
    assert.equal(repo.push().ran, true, name);
  }
});

test("a push of tags on main skips the check, and another ref in the push does not", (t) => {
  const repo = createRepo(t);
  repo.git("tag", "-a", "v1.0.0", "-m", "release");
  repo.commit("crates/a/src/lib.rs", "fn b() {}\n");
  repo.git("tag", "-a", "v2.0.0", "-m", "not on main");
  const tag = repo.line("refs/tags/v1.0.0", "refs/tags/v1.0.0");
  const ahead = repo.line("refs/tags/v2.0.0", "refs/tags/v2.0.0");
  const deletion = `(delete) ${ZERO} refs/heads/old ${repo.git("rev-parse", "HEAD")}\n`;
  const cases = [
    ["a release tag", tag, false],
    ["a deleted branch", deletion, false],
    ["a tag with a Rust change that main does not have", ahead, true],
    ["a tag, then a branch", tag + repo.line("HEAD"), true],
    ["a branch, then a tag", repo.line("HEAD") + tag, true],
    ["a deleted branch and a branch", deletion + repo.line("HEAD"), true],
  ];
  for (const [name, input, ran] of cases) {
    repo.forget();
    assert.equal(repo.push(input).ran, ran, name);
  }
  // HEAD has a Rust change, so its ledger line must not say that nothing is needed.
  repo.forget();
  const marker = join(repo.work, "marker");
  assert.equal(repo.push(tag, { GATE_NOT_RUN: marker }).ran, false);
  assert.equal(existsSync(`${marker}.note`), false);
});

test("the check runs when the script cannot prove that no Rust input changed", (t) => {
  const repo = createRepo(t);
  repo.commit("docs/a.md", "b\n");
  assert.equal(repo.push().ran, false);
  const cases = {
    "a push without lines": () => "",
    "an unknown commit": () => `HEAD ${"1".repeat(40)} refs/heads/work ${ZERO}\n`,
    "a line without a commit": () => "garbage\n",
    "a line that ends too early": () => "HEAD 0\n",
    "a good line and a bad line": () => `${repo.line("HEAD")}HEAD 0\n`,
    "no common history": () => {
      const tree = repo.git("rev-parse", "HEAD^{tree}");
      repo.git("update-ref", "refs/remotes/origin/main", repo.git("commit-tree", tree, "-m", "x"));
      return repo.line("HEAD");
    },
    "no main ref": () => {
      repo.git("update-ref", "-d", "refs/remotes/origin/main");
      return repo.line("HEAD");
    },
  };
  for (const [name, input] of Object.entries(cases)) {
    repo.forget();
    assert.equal(repo.push(input()).ran, true, name);
  }
  repo.git("update-ref", "refs/remotes/upstream/main", "HEAD~1");
  repo.forget();
  assert.equal(repo.push().ran, false, "upstream/main is a base too");
  repo.commit(".github/workflows/ci.yml", "jobs: {}\n");
  const broken = repo.push();
  assert.equal(broken.ran, true);
  assert.match(broken.stderr, /missing rust block; running the check/u);
});

const rustRepo = (t) => {
  const repo = createRepo(t);
  repo.commit("crates/a/src/lib.rs", "fn b() {}\n");
  return repo;
};

test("a second push of the same tree reuses the pass, also after a new message", (t) => {
  const repo = rustRepo(t);
  assert.equal(repo.push().ran, true);
  repo.git("commit", "--quiet", "--amend", "-m", "another message");
  const marker = join(repo.work, "marker");
  const again = repo.push(undefined, { GATE_NOT_RUN: marker });
  assert.deepEqual([again.status, again.ran], [0, false]);
  const tree = repo.git("rev-parse", "HEAD^{tree}").slice(0, 12);
  assert.match(
    again.stderr,
    new RegExp(`^pre-push: tree ${tree} passed at \\S+ .*skipping: sh check\\.sh\n$`, "u"),
  );
  assert.equal(readFileSync(`${marker}.note`, "utf8"), `reused the pass of tree ${tree}\n`);
  assert.equal(existsSync(marker), false, "a reused pass counts as a pass in the ledger");
});

test("a pass of HEAD does not count for another push", (t) => {
  const repo = rustRepo(t);
  const head = repo.git("rev-parse", "HEAD");
  repo.commit("crates/a/src/lib.rs", "fn c() {}\n");
  repo.git("branch", "other");
  repo.git("reset", "--quiet", "--hard", head);
  assert.equal(repo.push().ran, true);
  const other = repo.line("other", "refs/heads/other");
  const inputs = {
    "another branch": other,
    "HEAD and another branch": repo.line("HEAD") + other,
    "an unknown commit": `HEAD ${"1".repeat(40)} refs/heads/work ${ZERO}\n`,
    "a line with another layout": `${repo.line("HEAD")}garbage\n`,
    "no line": "",
  };
  for (const [name, input] of Object.entries(inputs))
    assert.equal(repo.push(input).ran, true, name);
  assert.equal(repo.push().ran, false, "HEAD again");
  repo.git("update-ref", "-d", "refs/remotes/origin/main");
  assert.deepEqual([repo.push().ran, repo.push().ran], [true, true], "no main ref");
});

test("the first main ref decides, also when upstream/main holds the change", (t) => {
  const repo = rustRepo(t);
  repo.git("update-ref", "refs/remotes/upstream/main", "HEAD");
  assert.equal(repo.push().ran, true);
});

test("the pushed commit gives the path lists, not the working copy", (t) => {
  const repo = createRepo(t);
  repo.commit("crates/a/data.json", "{}\n");
  const filter = join(repo.root, ".github/workflows/ci.yml");
  writeFileSync(filter, readFileSync(filter, "utf8").replace("              - 'crates/**'\n", ""));
  assert.equal(repo.push().ran, true);
});

test("an edit while the script reads the tool versions stops the reuse", (t) => {
  const repo = rustRepo(t);
  assert.equal(repo.push().ran, true);
  const source = join(repo.root, "crates/a/src/lib.rs");
  // The stub of rustc also edits a source, and its output stays the same.
  writeFileSync(
    join(repo.work, "bin/rustc"),
    `#!/bin/sh\necho x >>"${source}"\necho "rustc $TOOL_VERSION $*"\n`,
  );
  assert.equal(repo.push().ran, true);
});

test("a skip without a note still counts as not run", (t) => {
  const repo = createRepo(t);
  repo.commit("docs/a.md", "b\n");
  const marker = join(repo.work, "marker");
  mkdirSync(`${marker}.note`);
  assert.equal(repo.push(undefined, { GATE_NOT_RUN: marker }).ran, false);
  assert.ok(existsSync(marker));
});

test("a change of any input makes the pass unusable", (t) => {
  const repo = rustRepo(t);
  repo.commit("crates/a/src/lib.rs", "fn z() {}\n");
  const source = "crates/a/src/lib.rs";
  const edit = () => write(repo.root, source, "fn c() {}\n");
  const restore = () => repo.git("reset", "--quiet", "--hard");
  const remove = (path) => () => rmSync(join(repo.work, path));
  const changes = {
    "an unstaged edit": { make: edit, undo: restore },
    "a staged edit": {
      make: () => {
        edit();
        repo.git("add", "--all");
      },
      undo: restore,
    },
    "an untracked file": {
      make: () => write(repo.root, "crates/a/src/new.rs", ""),
      undo: remove("repo/crates/a/src/new.rs"),
    },
    "an edit that an index flag hides": {
      make: () => {
        repo.git("update-index", "--assume-unchanged", source);
        edit();
      },
      undo: () => {
        repo.git("update-index", "--no-assume-unchanged", source);
        restore();
      },
    },
    "the Cargo config of a parent folder": {
      make: () => write(repo.work, ".cargo/config.toml", "[build]\n"),
      undo: remove(".cargo/config.toml"),
    },
    "a Cargo config that git ignores": {
      make: () => write(repo.root, ".cargo/config", "[build]\n"),
      undo: remove("repo/.cargo/config"),
    },
    "the merge base": {
      make: () => repo.git("update-ref", "refs/remotes/origin/main", "HEAD~1"),
      undo: () => repo.git("update-ref", "refs/remotes/origin/main", "HEAD~2"),
    },
    "a rustfmt config that git ignores": {
      make: () => write(repo.root, "crates/a/rustfmt.toml", "hard_tabs = true\n"),
      undo: remove("repo/crates/a/rustfmt.toml"),
    },
    "a source file that git ignores": {
      make: () => write(repo.root, "crates/a/src/bin/hidden.rs", "fn main() {}\n"),
      undo: remove("repo/crates/a/src/bin/hidden.rs"),
    },
    "the toolchain": { env: { TOOL_VERSION: "2" } },
    RUSTFLAGS: { env: { RUSTFLAGS: "-Dwarnings" } },
    CARGO_BUILD_TARGET: { env: { CARGO_BUILD_TARGET: "x" } },
    "a Clippy config folder": { env: { CLIPPY_CONF_DIR: "/x" } },
    "the command": { command: ["sh", "./check.sh"] },
  };
  assert.equal(repo.push().ran, true);
  const passes = join(repo.root, ".git/gate-passes");
  const saved = join(repo.work, "saved-passes");
  cpSync(passes, saved, { recursive: true });
  for (const [name, { make, undo, env, command }] of Object.entries(changes)) {
    make?.();
    assert.equal(repo.push(undefined, env, command).ran, true, name);
    undo?.();
    cpSync(saved, passes, { recursive: true });
  }
  write(repo.root, "crates/a/target/debug/out", "");
  assert.equal(repo.push().ran, false, "the same inputs again");
  repo.commit("docs/a.md", "b\n");
  assert.equal(repo.push().ran, true, "a new commit");
});

test("a run that does not prove the commit records no pass", (t) => {
  const repo = rustRepo(t);
  const source = join(repo.root, "crates/a/src/lib.rs");
  const marker = join(repo.work, "marker");
  const home = { CARGO_HOME: join(repo.work, "home") };
  write(repo.work, "home/config.toml", 'include = ["other.toml"]\n');
  const cases = {
    "a failure": { first: { CHECK_BODY: "exit 3" }, status: 3 },
    "a step without its tool": {
      first: { CHECK_BODY: 'mkdir "$GATE_NOT_RUN"', GATE_NOT_RUN: marker },
    },
    "a step without its tool, outside hk": {
      first: { CHECK_BODY: 'mkdir "$GATE_NOT_RUN"' },
    },
    "an edit during the run": { first: { CHECK_BODY: `echo x >>"${source}"` } },
    "an edit that somebody reverts during the run": {
      first: { CHECK_BODY: `echo x >>"${source}"; git checkout --quiet -- crates` },
    },
    "a Cargo config that names other files": { first: home, second: home },
  };
  for (const [name, { first, second, status = 0 }] of Object.entries(cases)) {
    repo.forget();
    const result = repo.push(undefined, first);
    assert.deepEqual([result.status, result.ran], [status, true], name);
    repo.git("checkout", "--quiet", "--", "crates");
    assert.equal(repo.push(undefined, second).ran, true, `${name}: next push`);
  }
});

test("a failure removes an older pass", (t) => {
  const repo = rustRepo(t);
  const context = { root: repo.root, env: repo.env };
  assert.equal(repo.push().ran, true);
  const failed = runGate(CHECK, context, { reuse: false, run: () => 1 });
  assert.deepEqual(failed, { status: 1, checked: true, pass: null });
  assert.equal(repo.push().ran, true);
});

test("a push reuses a pass of verify:fast, which always runs the check itself", (t) => {
  const repo = rustRepo(t);
  const context = { root: repo.root, env: repo.env };
  for (const expected of [1, 2]) {
    assert.deepEqual(runGate(CHECK, context, { reuse: false }), {
      status: 0,
      checked: true,
      pass: null,
    });
    assert.equal(repo.count(), expected);
  }
  assert.equal(repo.push().ran, false);
});

test("the script keeps the exit status and refuses a missing command", (t) => {
  const repo = rustRepo(t);
  assert.equal(repo.push("", { CHECK_BODY: "exit 3" }).status, 3);
  assert.equal(repo.push("", { CHECK_BODY: "kill -TERM $$" }).status, 143);
  assert.equal(repo.push("", {}, ["no-such-command-here"]).status, 127);
  assert.equal(repo.push("", {}, []).status, 2);
});
