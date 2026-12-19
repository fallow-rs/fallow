import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const SCRIPT = resolve(dirname(fileURLToPath(import.meta.url)), "hook-unless-tag-push.sh");
const ZERO = "0".repeat(40);

// origin/main points at the first commit. HEAD is one commit ahead of it.
const createRepo = (t) => {
  const work = realpathSync(mkdtempSync(join(tmpdir(), "hook-unless-tag-push-")));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const globalConfig = join(work, "gitconfig");
  writeFileSync(
    globalConfig,
    "[user]\n\tname = Test\n\temail = test@example.invalid\n[commit]\n\tgpgsign = false\n[tag]\n\tgpgsign = false\n",
  );
  const env = { ...process.env, GIT_CONFIG_GLOBAL: globalConfig, GIT_CONFIG_NOSYSTEM: "1" };
  for (const name of ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"]) {
    delete env[name];
  }
  const git = (...args) =>
    execFileSync("git", args, { cwd: work, env, encoding: "utf8", stdio: "pipe" }).trim();
  git("init", "--quiet");
  git("commit", "--quiet", "--allow-empty", "-m", "main");
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  git("tag", "-a", "v1.0.0", "-m", "release");
  git("commit", "--quiet", "--allow-empty", "-m", "ahead");
  git("tag", "-a", "v2.0.0", "-m", "not on main");
  const line = (ref, remoteRef = ref) => `${ref} ${git("rev-parse", ref)} ${remoteRef} ${ZERO}\n`;
  const run = (input, command = ["echo", "ran"]) =>
    spawnSync("sh", [SCRIPT, "origin/main", "upstream/main", "--", ...command], {
      cwd: work,
      env,
      input,
      encoding: "utf8",
    });
  return { git, line, run };
};

test("a push of an annotated tag on a main commit skips the command", (t) => {
  const { line, run } = createRepo(t);
  const result = run(line("refs/tags/v1.0.0"));
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, "");
  assert.match(result.stderr, /skipping: echo ran/u);
});

test("every other push runs the command", (t) => {
  const { git, line, run } = createRepo(t);
  const branch = git("symbolic-ref", "HEAD");
  const tag = line("refs/tags/v1.0.0");
  const inputs = {
    "no pushed ref": "",
    branch: line(branch),
    "tag on a commit that main does not have": line("refs/tags/v2.0.0"),
    "tag, then branch": tag + line(branch),
    "branch, then tag": line(branch) + tag,
    "two tags, one not on main": tag + line("refs/tags/v2.0.0"),
    "tag pushed to a branch": line("refs/tags/v1.0.0", "refs/heads/release"),
  };
  for (const [name, input] of Object.entries(inputs)) {
    assert.equal(run(input).stdout, "ran\n", name);
  }
});

test("a tag push runs the command when no main ref exists", (t) => {
  const { git, line, run } = createRepo(t);
  git("update-ref", "-d", "refs/remotes/origin/main");
  assert.equal(run(line("refs/tags/v1.0.0")).stdout, "ran\n");
});

test("the script returns the exit status of the command", (t) => {
  const { run } = createRepo(t);
  assert.equal(run("", ["sh", "-c", "exit 3"]).status, 3);
});
