import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { test } from "node:test";

import { makeTempDir } from "./lib/temp-dir.mjs";

const guard = resolve(import.meta.dirname, "../.claude/hooks/pre-bash-guard.py");

// The guard reads one tracked file to recognize a checkout of this repository.
const home = realpathSync(makeTempDir("fallow-bash-guard-"));
const checkout = join(home, "fallow");
mkdirSync(join(checkout, "crates/cli"), { recursive: true });
mkdirSync(join(checkout, ".plans/probe"), { recursive: true });
mkdirSync(join(home, "other"));
writeFileSync(join(checkout, "crates/cli/AGENTS.md"), "");
assert.equal(spawnSync("git", ["init", "-q", checkout]).status, 0);

const denies = (command) => {
  const run = spawnSync("python3", [guard], {
    encoding: "utf8",
    env: { ...process.env, HOME: home, PATH: `${process.env.PATH}:${join(home, "tools")}` },
    input: JSON.stringify({ tool_name: "Bash", tool_input: { command }, cwd: checkout }),
  });
  assert.equal(run.status, 0, run.stderr);
  return run.stdout.includes('"permissionDecision": "deny"');
};

test("the Bash guard refuses an installed fallow on this checkout", () => {
  for (const command of [
    "fallow audit --format json",
    "npx fallow dead-code",
    "cargo fmt && RUST_LOG=debug fallow",
    "/opt/homebrew/bin/fallow audit --base origin/main",
    "./node_modules/.bin/fallow dead-code",
    "cd crates/cli && fallow dead-code",
    "fallow --version; fallow dead-code",
    "fallow --version\nfallow dead-code",
    ".plans/probe/fallow dead-code; fallow dead-code",
    "cd ~/other && ls && cd ~/fallow && fallow dead-code",
    "(cd ~/other && ls) && fallow dead-code",
    "x=1; (mkdir -p y; cd ~/other) && fallow dead-code",
    "cd $UNKNOWN && fallow dead-code",
    "pushd ~/other && fallow dead-code",
    "cd .plans && cd -- .. && fallow dead-code",
    "cd ~/other && fallow dead-code --root ~/fallow",
    'cd ~/other && fallow dead-code --root "$OLDPWD"',
    "cd ~/other && fallow dead-code -r ~/fallow",
    "fallow dead-code\nrm -r ~/other/old",
    "$HOME/.local/share/mise/shims/fallow dead-code",
    "~/tools/fallow dead-code",
  ]) {
    assert.ok(denies(command), `must refuse: ${command}`);
  }
});

test("the Bash guard permits a saved build, a version query and a run on another project", () => {
  for (const command of [
    "cargo run --bin fallow -- audit",
    "./target/debug/fallow audit",
    'echo "a && fallow b"',
    "fallow --version",
    "npx fallow -v",
    "fallow dead-code --root ~/other",
    "/opt/homebrew/bin/fallow --version; git log -1",
    ".plans/probe/fallow-4.1.0/fallow dead-code",
    "$OLD/node_modules/.bin/fallow dead-code",
    "cd ~/other && fallow dead-code",
    "cd .plans/probe && fallow dead-code",
    'P=$HOME/other; cd "$P/new" && fallow dead-code',
    "d=$(mktemp -d) && cd $d && fallow dead-code",
    "d=$(mktemp -d /tmp/probe.XXXX); cd $d && fallow dead-code",
    "(cd ~/other && fallow dead-code)",
  ]) {
    assert.ok(!denies(command), `must permit: ${command}`);
  }
});
