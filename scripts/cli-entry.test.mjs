import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

import { isDirectInvocation as githubIsDirectInvocation } from "../.github/scripts/cli-entry.mjs";
import { isDirectInvocation as cliMainIsDirectInvocation } from "./cli-main.mjs";
import { isDirectInvocation } from "./lib/cli-entry.mjs";

const runNode = (args) =>
  spawnSync(process.execPath, args, {
    encoding: "utf8",
  });

test("cli-entry helpers stay in parity and re-export through cli-main.mjs", () => {
  assert.equal(cliMainIsDirectInvocation, isDirectInvocation);
  assert.equal(
    readFileSync(".github/scripts/cli-entry.mjs", "utf8"),
    readFileSync("scripts/lib/cli-entry.mjs", "utf8"),
    ".github/scripts/cli-entry.mjs must stay identical to scripts/lib/cli-entry.mjs",
  );
  const importedHelperUrl = new URL("./lib/cli-entry.mjs", import.meta.url).href;
  assert.equal(isDirectInvocation(importedHelperUrl), false);
  assert.equal(githubIsDirectInvocation(importedHelperUrl), false);
});

test("migrated scripts execute main when invoked through a symlink", () => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-cli-entry-symlink-"));
  try {
    const cases = [
      {
        label: "scripts/ helper via cli-main.mjs",
        script: "scripts/check-perf-label.mjs",
        args: ["--invalid-option-for-symlink-test"],
        expectedStderr: /Unknown option '--invalid-option-for-symlink-test'/u,
      },
      {
        label: ".github/scripts/ self-contained helper",
        script: ".github/scripts/verify-pack-contents.mjs",
        args: [],
        expectedStderr: /usage: verify-pack-contents\.mjs/u,
      },
      {
        label: "sparse-checkout inline realpathSync guard",
        script: "scripts/release-channel.mjs",
        args: ["unknown-subcommand"],
        expectedStderr: /usage: release-channel\.mjs/u,
      },
    ];

    for (const entry of cases) {
      const linkPath = join(dir, `${entry.script.replaceAll("/", "-")}`);
      symlinkSync(resolve(entry.script), linkPath);
      const result = runNode([linkPath, ...entry.args]);
      assert.notEqual(
        result.status,
        0,
        `${entry.label} (${entry.script}) exited 0 silently via symlink`,
      );
      assert.match(result.stderr, entry.expectedStderr, entry.label);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("migrated scripts can be imported via node -e without throwing or running main", () => {
  const scripts = [
    "scripts/check-osv-ignores.mjs",
    "scripts/binary-size-ledger.mjs",
    "scripts/release-channel.mjs",
    ".github/scripts/verify-pack-contents.mjs",
    ".github/scripts/update-dockerfile-pins.mjs",
  ];

  for (const script of scripts) {
    const href = pathToFileURL(resolve(script)).href;

    // `node -e` leaves process.argv[1] undefined.
    const noArg = runNode(["-e", `await import(${JSON.stringify(href)});`]);
    assert.equal(noArg.status, 0, `${script} threw on node -e import: ${noArg.stderr}`);
    assert.equal(noArg.stdout, "", `${script} ran stdout side effects on node -e import`);
    assert.equal(noArg.stderr, "", `${script} wrote stderr on node -e import`);

    // `node -e ... -- <arg>` sets process.argv[1] to a non-file string.
    const nonFileArg = runNode([
      "-e",
      `await import(${JSON.stringify(href)});`,
      "--",
      "nonexistent-cli-entry-arg",
    ]);
    assert.equal(
      nonFileArg.status,
      0,
      `${script} threw on node -e import with non-file argv[1]: ${nonFileArg.stderr}`,
    );
    assert.equal(nonFileArg.stdout, "", `${script} ran stdout side effects with non-file argv[1]`);
    assert.equal(nonFileArg.stderr, "", `${script} wrote stderr with non-file argv[1]`);
  }
});
