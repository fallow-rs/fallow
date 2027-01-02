import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { delimiter, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { makeTempDir } from "./lib/temp-dir.mjs";

const CARGO_FMT = fileURLToPath(new URL("./hook-cargo-fmt.mjs", import.meta.url));
const FILE_SIZE = fileURLToPath(new URL("./hook-file-size.mjs", import.meta.url));
const LONG_FILES = fileURLToPath(new URL("./changed-long-files.mjs", import.meta.url));
const REPO = resolve(dirname(CARGO_FMT), "..");
const HK_PKL = readFileSync(join(REPO, "hk.pkl"), "utf8");
const COPIED = [
  "_typos.toml",
  ".gitignore",
  "mise.toml",
  "scripts/cli-main.mjs",
  "scripts/lib/cli-entry.mjs",
  "scripts/fallow-file-length.json",
  "scripts/hook-file-length.sh",
  "scripts/hook-js-lint.sh",
  "scripts/js-lint-scopes.mjs",
  "scripts/hook-not-run.sh",
  "scripts/hook-tool-hint.sh",
  "scripts/hook-typos.sh",
  "scripts/lib/staged.mjs",
  ...[CARGO_FMT, FILE_SIZE, LONG_FILES].map((file) => relative(REPO, file)),
];
const MANIFEST = `[workspace.package]
version = "7.1.0"
edition = "2024"

[workspace.metadata.fallow.size]
max-file-lines = 3
`;
const LOG = 'printf "%s\\n" "${0##*/} $*" >>"$STUB_LOG"\n';
// Each stub logs its arguments. Like the real tool, `rustfmt --check` exits
// with 0 for a bad format on stdin. A bad format is two spaces in a row. The
// typos stub reports each file with the word MISSPELLED.
const STUBS = {
  cargo: `${LOG}exit "\${CARGO_STATUS:-0}"
`,
  "cargo-fallow": "exit 0\n",
  rustfmt: `${LOG}[ -f rustfmt.toml ] && exec cat
case "$*" in *--check*) echo "Diff in <stdin>:1:"; exit 0 ;; esac
input=$(cat; printf x)
case $input in *PARSE_ERROR*) echo "error in <stdin>" >&2; exit 1 ;; esac
printf %s "\${input%x}" | sed 's/  / /g'
`,
  typos: `${LOG}[ -f _typos.toml ] || exit 3
[ -d .git ] || [ -f .git ] || exit 4
if grep -rn --include='*.md' MISSPELLED .; then exit 2; fi
`,
  fallow: `${LOG}[ "$1" = --version ] && echo "fallow 7.0.0" && exit 0
exit "\${AUDIT_STATUS:-0}"
`,
};
const lines = (count) => "x\n".repeat(count);

const executable = (file, text) => {
  writeFileSync(file, text);
  chmodSync(file, 0o755);
};

/** A folder that holds only `tools`, as links to the tools of this machine. */
const onlyTools = (folder, tools) => {
  mkdirSync(folder);
  for (const tool of tools) {
    const target = execFileSync("sh", ["-c", `command -v ${tool}`], { encoding: "utf8" }).trim();
    executable(join(folder, tool), `#!/bin/sh\nexec "${target}" "$@"\n`);
  }
  return folder;
};

/** A repository with the hook scripts and stub tools. HEAD holds `files`. */
const createRepo = (files = {}) => {
  const work = makeTempDir("hook-staged-");
  const root = join(work, "repo");
  const bin = join(work, "bin");
  const temp = join(work, "tmp");
  const log = join(work, "log");
  mkdirSync(bin);
  mkdirSync(temp);
  for (const [name, body] of Object.entries(STUBS))
    executable(join(bin, name), `#!/bin/sh\n${body}`);
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([name]) => !/^(?:GIT_|GATE_|CARGO)/u.test(name)),
  );
  Object.assign(env, {
    GIT_CONFIG_GLOBAL: join(work, "gitconfig"),
    GIT_CONFIG_NOSYSTEM: "1",
    GATE_NOT_RUN: join(work, "not-run"),
    PATH: `${bin}${delimiter}${process.env.PATH}`,
    STUB_LOG: log,
    TMPDIR: temp,
  });
  writeFileSync(
    env.GIT_CONFIG_GLOBAL,
    "[user]\n\tname = Test\n\temail = test@example.invalid\n[commit]\n\tgpgsign = false\n",
  );
  const write = (path, text) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  for (const path of COPIED) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    cpSync(join(REPO, path), join(root, path));
  }
  write("Cargo.toml", MANIFEST);
  write("docs/a.md", "a\n");
  write("crates/a.rs", "fn a() {}\n");
  for (const [path, text] of Object.entries(files)) write(path, text);
  const git = (...args) => execFileSync("git", args, { cwd: root, env, encoding: "utf8" }).trim();
  const stage = (path, text) => {
    write(path, text);
    git("add", "--", path);
  };
  git("init", "--quiet");
  git("add", "--all");
  git("commit", "--quiet", "-m", "start");
  /** Runs a hook script. `calls` holds the tools that it started. */
  const run = (script, { args = [], ...more } = {}) => {
    rmSync(log, { force: true });
    rmSync(env.GATE_NOT_RUN, { recursive: true, force: true });
    const program = script.endsWith(".sh") ? "/bin/sh" : process.execPath;
    const result = spawnSync(program, [`scripts/${script}`, ...args], {
      cwd: root,
      env: { ...env, ...more },
      encoding: "utf8",
    });
    const calls = existsSync(log) ? readFileSync(log, "utf8").trim().split("\n") : [];
    return { ...result, calls, notRun: existsSync(env.GATE_NOT_RUN) };
  };
  return { work, root, temp, git, write, stage, run };
};

const FULL_FMT = "cargo fmt --all -- --check";

test("cargo-fmt gives only the staged Rust files to rustfmt", () => {
  const repo = createRepo({ "crates/old bad.rs": "fn  old() {}\n" });
  repo.stage("crates/a b.rs", "fn ab() {}\n");
  repo.stage("docs/a.md", "two  spaces\n");
  const result = repo.run("hook-cargo-fmt.mjs");
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.calls, ["rustfmt --edition 2024"]);
});

test("cargo-fmt fails on a staged file with a bad format and names it", () => {
  const repo = createRepo();
  repo.stage("crates/a b.rs", "fn  ab() {}\n");
  repo.stage("crates/c.rs", "PARSE_ERROR\n");
  const result = repo.run("hook-cargo-fmt.mjs");
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Diff in crates\/a b\.rs:1:/u);
  assert.match(result.stderr, /error in crates\/c\.rs/u);
});

test("cargo-fmt reads the staged content, not the working tree", () => {
  const repo = createRepo();
  repo.stage("crates/a.rs", "fn  a() {}\n");
  repo.write("crates/a.rs", "fn a() {}\n");
  assert.equal(repo.run("hook-cargo-fmt.mjs").status, 1);
  repo.stage("crates/a.rs", "fn a() { b() }\n");
  repo.write("crates/a.rs", "fn  a() {}\n");
  assert.equal(repo.run("hook-cargo-fmt.mjs").status, 0);
});

test("cargo-fmt follows a rename and skips a deleted file", () => {
  const repo = createRepo({ "crates/old.rs": "fn  old() {}\n" });
  repo.git("mv", "crates/old.rs", "crates/new.rs");
  const renamed = repo.run("hook-cargo-fmt.mjs");
  assert.equal(renamed.status, 1);
  assert.match(renamed.stderr, /crates\/new\.rs/u);
  repo.git("rm", "--quiet", "-f", "crates/new.rs", "crates/a.rs");
  const deleted = repo.run("hook-cargo-fmt.mjs");
  assert.equal(deleted.status, 0, deleted.stderr);
  assert.deepEqual(deleted.calls, []);
});

test("cargo-fmt checks the workspace when a config file is staged or deleted", () => {
  const rustInputs = /^local rustInputs = List\(\n(.*?)^\)$/msu.exec(HK_PKL)[1];
  for (const [path, pattern] of [
    [".cargo/config.toml", ".cargo/config.toml"],
    [".rustfmt.toml", "**/.rustfmt.toml"],
    ["Cargo.toml", "**/Cargo.toml"],
    ["crates/a/Cargo.toml", "**/Cargo.toml"],
    ["crates/a/rustfmt.toml", "**/rustfmt.toml"],
    ["rust-toolchain.toml", "**/rust-toolchain.toml"],
  ]) {
    assert.ok(rustInputs.includes(`"${pattern}"`), `hk starts the step for ${path}`);
    const repo = createRepo(path === "Cargo.toml" ? {} : { [path]: "a = 1\n" });
    repo.stage(path, `${MANIFEST}# more\n`);
    const staged = repo.run("hook-cargo-fmt.mjs", { CARGO_STATUS: "1" });
    assert.equal(staged.status, 1, path);
    assert.deepEqual(staged.calls, [FULL_FMT], path);
    repo.git("rm", "--quiet", "-f", path);
    if (path === "Cargo.toml") continue;
    assert.deepEqual(repo.run("hook-cargo-fmt.mjs").calls, [FULL_FMT], path);
  }
});

test("cargo-fmt keeps the staged verdict when a config file is also staged", () => {
  const repo = createRepo();
  repo.stage("Cargo.toml", `${MANIFEST}# more\n`);
  repo.stage("crates/a.rs", "fn  a() {}\n");
  repo.write("crates/a.rs", "fn a() {}\n");
  assert.equal(repo.run("hook-cargo-fmt.mjs").status, 1);
});

test("cargo-fmt checks the workspace when it cannot read the edition", () => {
  const repo = createRepo();
  repo.stage("Cargo.toml", "[workspace]\n");
  repo.git("commit", "--quiet", "-m", "no edition");
  repo.stage("crates/a.rs", "fn b() {}\n");
  assert.deepEqual(repo.run("hook-cargo-fmt.mjs").calls, [FULL_FMT]);
});

test("cargo-fmt accepts a symlink, a byte order mark and a newline in a path", () => {
  const repo = createRepo();
  repo.stage("crates/bom.rs", "\uFEFFfn b() {}\n");
  repo.stage("crates/a\nb.rs", "fn c() {}\n");
  symlinkSync("PARSE_ERROR  x", join(repo.root, "crates/link.rs"));
  repo.git("add", "--all");
  const result = repo.run("hook-cargo-fmt.mjs");
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.calls.length, 2);
  repo.stage("crates/bom.rs", "\uFEFFfn  b() {}\n");
  assert.equal(repo.run("hook-cargo-fmt.mjs").status, 1);
});

test("cargo-fmt uses the rustfmt config of the folder of the file", () => {
  const repo = createRepo({ "crates/b/rustfmt.toml": "hard_tabs = true\n" });
  repo.stage("crates/b/lib.rs", "fn  b() {}\n");
  const result = repo.run("hook-cargo-fmt.mjs");
  assert.equal(result.status, 0, result.stderr);
  // The folder of a staged file can be missing in the working tree.
  repo.stage("crates/c/lib.rs", "fn c() {}\n");
  rmSync(join(repo.root, "crates/c"), { recursive: true });
  assert.equal(repo.run("hook-cargo-fmt.mjs").status, 0);
});

test("cargo-fmt fails when rustfmt is missing", () => {
  const repo = createRepo();
  repo.stage("crates/a.rs", "fn b() {}\n");
  const bin = onlyTools(join(repo.work, "only-git"), ["git"]);
  const result = repo.run("hook-cargo-fmt.mjs", { PATH: bin });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /cargo-fmt: .*rustfmt/u);
});

const SIZE = "cargo fallow size --staged --fail-on-growth --quiet";
/** The number of starts of cargo-fallow. The script must give its exit status. */
const sizeRuns = (repo) => {
  const { calls, status, stderr } = repo.run("hook-file-size.mjs", { CARGO_STATUS: "7" });
  const count = calls.filter((call) => call === SIZE).length;
  assert.equal(status, count === 0 ? 0 : 7, stderr);
  return count;
};

test("file-size starts cargo-fallow only for a long file that grew", () => {
  const repo = createRepo({ "crates/long.rs": lines(5), "crates/short.rs": lines(2) });
  for (const [path, text, expected] of [
    ["crates/short.rs", lines(3), 0],
    ["crates/short.rs", lines(4), 1],
    ["crates/short.rs", `${lines(3)}x`, 1],
    ["crates/long.rs", lines(5).replace("x", "y"), 0],
    ["crates/long.rs", lines(4), 0],
    ["crates/long.rs", lines(6), 1],
    ["crates/a new.rs", lines(4), 1],
    ["crates/short.rs\nname.rs", lines(4), 1],
    ["crates/a_tests.rs", lines(4), 0],
    ["crates/tests/a.rs", lines(4), 0],
    ["crates/latest/a.rs", lines(4), 1],
    ["docs/a.md", lines(9), 0],
  ]) {
    repo.stage(path, text);
    assert.equal(sizeRuns(repo), expected, `${path} with ${text.length} bytes`);
    repo.git("reset", "--quiet", "--hard");
  }
});

test("file-size measures the staged content and keeps the verdict of cargo-fallow", () => {
  const repo = createRepo();
  repo.stage("crates/a.rs", lines(4));
  repo.write("crates/a.rs", lines(1));
  assert.equal(repo.run("hook-file-size.mjs", { CARGO_STATUS: "1" }).status, 1);
  assert.equal(repo.run("hook-file-size.mjs").status, 0);
  repo.stage("crates/a.rs", lines(1));
  repo.write("crates/a.rs", lines(4));
  assert.equal(sizeRuns(repo), 0);
});

test("file-size sends a renamed long file to cargo-fallow, and not a deleted one", () => {
  const repo = createRepo({ "crates/long.rs": lines(5) });
  repo.git("mv", "crates/long.rs", "crates/moved.rs");
  assert.equal(sizeRuns(repo), 1);
  repo.git("rm", "--quiet", "-f", "crates/moved.rs");
  assert.equal(sizeRuns(repo), 0);
});

test("file-size runs cargo-fallow without a known limit, and gives a hint without the tool", () => {
  const repo = createRepo();
  repo.stage("crates/a.rs", lines(4));
  const bin = onlyTools(join(repo.work, "no-tool"), ["git", "head", "mkdir", "sed", "sh"]);
  const missing = repo.run("hook-file-size.mjs", { PATH: bin });
  assert.equal(missing.status, 0);
  assert.ok(missing.notRun);
  assert.match(missing.stderr, /cargo-fallow not found/u);
  repo.stage("crates/a.rs", lines(1));
  repo.stage("Cargo.toml", "[workspace]\n");
  assert.equal(sizeRuns(repo), 1);
});

test("typos checks only the staged content", () => {
  const repo = createRepo({ "docs/old.md": "MISSPELLED\n" });
  repo.stage("docs/a b.md", "fine\n");
  repo.write("docs/a b.md", "MISSPELLED\n");
  assert.equal(repo.run("hook-typos.sh").status, 0);
  repo.stage("docs/a b.md", "MISSPELLED\n");
  repo.write("docs/a b.md", "fine\n");
  const bad = repo.run("hook-typos.sh");
  assert.equal(bad.status, 2);
  assert.match(bad.stdout, /docs\/a b\.md/u);
  assert.deepEqual(readdirSync(repo.temp), [], "the script leaves no temporary folder");
});

test("typos follows a rename and accepts a commit that only deletes files", () => {
  const repo = createRepo({ "docs/old.md": "MISSPELLED\n" });
  repo.git("mv", "docs/old.md", "docs/new.md");
  assert.equal(repo.run("hook-typos.sh").status, 2);
  repo.git("rm", "--quiet", "-f", "docs/new.md");
  const deleted = repo.run("hook-typos.sh");
  assert.equal(deleted.status, 0, deleted.stderr);
});

test("typos checks every file when a file that sets its rules is staged", () => {
  for (const path of ["_typos.toml", ".gitignore", "mise.toml"]) {
    const repo = createRepo({ "docs/old.md": "MISSPELLED\n" });
    repo.stage(path, `${readFileSync(join(repo.root, path), "utf8")}\n`);
    assert.equal(repo.run("hook-typos.sh").status, 2, path);
  }
  const repo = createRepo();
  repo.stage("mise.toml", "[tools]\n");
  repo.stage("docs/a.md", "MISSPELLED\n");
  repo.write("docs/a.md", "fine\n");
  assert.equal(repo.run("hook-typos.sh").status, 2, "the staged content also counts");
});

test("typos leaves no folder with a relative TMPDIR", () => {
  const repo = createRepo({ "tmp/keep": "" });
  const result = repo.run("hook-typos.sh", { TMPDIR: "tmp" });
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readdirSync(join(repo.root, "tmp")), ["keep"]);
});

test("each script fails when git cannot read the index", () => {
  const repo = createRepo();
  repo.write("bad-index", "BAD");
  const GIT_INDEX_FILE = join(repo.root, "bad-index");
  for (const script of [
    "hook-cargo-fmt.mjs",
    "hook-file-size.mjs",
    "hook-js-lint.sh",
    "hook-typos.sh",
  ]) {
    assert.notEqual(repo.run(script, { GIT_INDEX_FILE }).status, 0, script);
  }
});

test("js-lint stops the format check when a signal stops the script", async () => {
  const repo = createRepo();
  mkdirSync(join(repo.root, "node_modules"));
  const bin = join(repo.work, "node-bin");
  const file = (name) => join(repo.work, name);
  mkdirSync(bin);
  executable(
    join(bin, "node"),
    `#!/bin/sh
[ "$2" = lint:js ] && exit 0
echo $$ > "${file("pid")}.tmp"; mv "${file("pid")}.tmp" "${file("pid")}"
exec sleep 60
`,
  );
  const child = spawn("sh", ["scripts/hook-js-lint.sh", "--all"], {
    cwd: repo.root,
    env: { ...process.env, PATH: `${bin}${delimiter}${process.env.PATH}`, TMPDIR: repo.temp },
    stdio: "ignore",
  });
  const until = async (done) => {
    const end = Date.now() + 20_000;
    while (!done()) {
      assert.ok(Date.now() < end, "the wait took too long");
      await new Promise((next) => setTimeout(next, 20));
    }
  };
  await until(() => existsSync(file("pid")));
  const exited = new Promise((next) => child.on("exit", next));
  // The shell can be in the lint check, before it waits for the format check.
  child.kill("SIGTERM");
  assert.equal(await exited, 143);
  const pid = Number(readFileSync(file("pid"), "utf8"));
  await until(() => {
    try {
      process.kill(pid, 0);
      return false;
    } catch {
      return true;
    }
  });
  assert.deepEqual(readdirSync(repo.temp), []);
});

test("typos gives a hint when the tool is missing", () => {
  const repo = createRepo();
  repo.stage("docs/a.md", "MISSPELLED\n");
  const bin = onlyTools(join(repo.work, "no-typos"), ["git", "head", "mkdir", "sed", "sh"]);
  const result = repo.run("hook-typos.sh", { PATH: bin });
  assert.equal(result.status, 0, result.stderr);
  assert.ok(result.notRun);
  assert.match(result.stderr, /typos not found/u);
});

/** The number of audits. The script must give the exit status of the audit. */
const audits = (repo, base = "HEAD") => {
  const options = { args: [base], AUDIT_STATUS: "7" };
  const { calls, status, stderr } = repo.run("hook-file-length.sh", options);
  const count = calls.filter((call) => call.startsWith("fallow audit")).length;
  assert.equal(status, count === 0 ? 0 : 7, stderr);
  return count;
};

test("file-length starts the audit only for a changed long file", () => {
  const repo = createRepo({
    ".fallowrc.json": "{}\n",
    "a/long.mjs": lines(2100),
    "a/short.ts": lines(10),
  });
  for (const [path, text, expected] of [
    ["a/short.ts", lines(1990), 0],
    ["a/short.ts", lines(2001), 1],
    // A shorter file can lose its suppression comment.
    ["a/long.mjs", lines(2099), 1],
    ["a/long.mjs", lines(1990), 0],
    ["a/long.mjs", lines(2105), 1],
    ["a/a new.mjs", lines(2001), 1],
    ["docs/a.md", lines(2001), 0],
    [".fallowrc.json", "{ }\n", 1],
    ["scripts/fallow-file-length.json", "{}\n", 1],
  ]) {
    repo.write(path, text);
    assert.equal(audits(repo), expected, `${path}, not staged`);
    repo.git("add", "--all");
    assert.equal(audits(repo), expected, `${path}, staged`);
    repo.git("reset", "--quiet", "--hard");
  }
  repo.git("rm", "--quiet", "a/long.mjs");
  assert.equal(audits(repo), 0);
});

test("file-length compares a pushed branch with its base", () => {
  const repo = createRepo();
  repo.git("update-ref", "refs/remotes/origin/main", "HEAD");
  repo.stage("a.mjs", lines(2001));
  repo.git("commit", "--quiet", "-m", "long");
  assert.equal(audits(repo), 0, "HEAD has the same content");
  assert.equal(audits(repo, "origin/main"), 1);
});
