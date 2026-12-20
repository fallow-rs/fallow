import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  CI_ONLY_GATES,
  commandsForMode,
  findInstallProblems,
  helpText,
  installsForMode,
  parseArgs,
  runVerification,
} from "./verify-repo.mjs";

const commandSignatures = (commands) => commands.map(({ command, args }) => [command, args]);

const FAST_COMMANDS = [
  ["npm", ["run", "check:knowledge-architecture"]],
  ["npm", ["run", "check:agent-adapters"]],
  ["cargo", ["fallow", "size", "--base", "origin/main", "--fail-on-growth", "--quiet"]],
  ["cargo", ["fallow", "size", "--staged", "--fail-on-growth", "--quiet"]],
  ["node", ["scripts/changelog-fragments.mjs", "check", "--base", "origin/main"]],
  ["cargo", ["fmt", "--all", "--", "--check"]],
  ["cargo", ["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"]],
  [
    "cargo",
    [
      "clippy",
      "-p",
      "fallow-cli",
      "--features",
      "test-sidecar-key,schema-emit",
      "--all-targets",
      "--",
      "-D",
      "warnings",
    ],
  ],
  ["npm", ["run", "lint:js"]],
  ["npm", ["run", "fmt:js:check"]],
  ["npm", ["run", "generate:contracts:check"]],
  [
    "cargo",
    ["fallow", "check", "--baseline", "cargo-fallow-baseline.json", "--fail-on-issues", "--quiet"],
  ],
  ["npm", ["run", "check:emitted-versions"]],
  ["npm", ["run", "check:conformance-fixtures"]],
  ["sh", ["scripts/hook-file-length.sh", "origin/main"]],
  ["node", ["--test", "scripts/workflow-policy.test.mjs"]],
  ["npm", ["run", "check:miri-fs-tests"]],
  ["npm", ["run", "check:host-reads"]],
  ["npm", ["run", "check:tsconfig-reads"]],
];

const FULL_ONLY_COMMANDS = [
  ["node", ["--test", "scripts/*.test.mjs"]],
  ["node", ["--test", ".github/scripts/*.test.mjs"]],
  ["npm", ["--prefix", "npm/fallow", "test"]],
  ["npm", ["--prefix", "npm/fallow-similar-code", "test"]],
  [
    "cargo",
    ["build", "--locked", "--workspace", "--bin", "fallow-connect", "--bin", "fallow-coverage"],
  ],
  ["cargo", ["test", "--workspace", "--lib", "--bins", "--tests", "--examples"]],
  ["npm", ["run", "check:self-analysis"]],
  ["npm", ["run", "check:coverage-producers"]],
  ["npm", ["run", "check:semantic-clone-conformance"]],
  ["npm", ["run", "check:duplication-accuracy"]],
  ["cargo", ["check", "--workspace", "--benches"]],
  ["cargo", ["doc", "--workspace", "--no-deps", "--document-private-items"]],
  ["npm", ["--prefix", "crates/napi", "run", "build:debug"]],
  ["npm", ["--prefix", "crates/napi", "test"]],
];

test("fast mode runs the canonical checks in order", () => {
  assert.deepEqual(commandSignatures(commandsForMode("fast")), FAST_COMMANDS);
});

test("full mode runs fast checks first, then the full checks", () => {
  assert.deepEqual(commandSignatures(commandsForMode("full")), [
    ...FAST_COMMANDS,
    ...FULL_ONLY_COMMANDS,
  ]);
});

test("default runner preserves literal arguments without a shell", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "fallow runner "));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const fixture = join(directory, "record arguments.mjs");
  const output = join(directory, "arguments.json");
  const args = ["two words", "$(echo expanded)", "literal;value", "*.mjs", ""];
  writeFileSync(
    fixture,
    'import { writeFileSync } from "node:fs";\n' +
      "writeFileSync(process.argv[2], JSON.stringify(process.argv.slice(3)));\n",
  );
  const command = {
    label: "Literal argument probe",
    command: process.execPath,
    args: [fixture, output, ...args],
  };
  const moduleUrl = new URL("./verify-repo.mjs", import.meta.url).href;
  const result = spawnSync(
    process.execPath,
    [
      "--input-type=module",
      "-e",
      `import { commandsForMode, installsForMode, runVerification } from ${JSON.stringify(moduleUrl)};
       installsForMode("fast").splice(0);
       const commands = commandsForMode("fast");
       commands.splice(0, commands.length, ${JSON.stringify(command)});
       process.exitCode = runVerification("fast");`,
    ],
    { encoding: "utf8" },
  );

  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.deepEqual(JSON.parse(readFileSync(output, "utf8")), args);
});

test("verification stops at the first failed command", () => {
  const executed = [];
  const commands = commandsForMode("fast");
  const exitCode = runVerification("fast", {
    assertInstall: () => {},
    runCommand: (command) => {
      executed.push(command.label);
      return executed.length === 2 ? 7 : 0;
    },
    write: () => {},
  });

  assert.equal(exitCode, 7);
  assert.deepEqual(
    executed,
    commands.slice(0, 2).map(({ label }) => label),
  );
});

test("the base ref steps run when the base ref exists", () => {
  const executed = [];
  const checkedRefs = [];
  const exitCode = runVerification("fast", {
    assertInstall: () => {},
    hasRef: (ref) => {
      checkedRefs.push(ref);
      return true;
    },
    runCommand: (command) => {
      executed.push(command.label);
      return 0;
    },
    write: () => {},
  });

  assert.equal(exitCode, 0);
  assert.deepEqual(checkedRefs, ["origin/main", "origin/main", "origin/main"]);
  assert.ok(executed.includes("Large file growth"));
  assert.ok(executed.includes("Changelog fragments"));
  assert.ok(executed.includes("File length"));
});

test("the staged growth step runs without the base ref", () => {
  const executed = [];
  const exitCode = runVerification("fast", {
    assertInstall: () => {},
    hasRef: () => false,
    runCommand: (command) => {
      executed.push(command);
      return 0;
    },
    write: () => {},
  });

  assert.equal(exitCode, 0);
  // `--base` compares only commits, so staged growth needs its own step.
  const staged = executed.find(({ label }) => label === "Staged file growth");
  assert.ok(staged, "verify:fast has no staged file growth step");
  assert.deepEqual(staged.args, ["fallow", "size", "--staged", "--fail-on-growth", "--quiet"]);
});

test("the base ref steps are skipped when the base ref is missing", () => {
  const executed = [];
  let output = "";
  const exitCode = runVerification("fast", {
    assertInstall: () => {},
    hasRef: () => false,
    runCommand: (command) => {
      executed.push(command.label);
      return 0;
    },
    write: (message) => {
      output += message;
    },
  });

  assert.equal(exitCode, 0);
  assert.ok(!executed.includes("Large file growth"));
  assert.ok(!executed.includes("Changelog fragments"));
  assert.ok(!executed.includes("File length"));
  assert.equal(executed.length, commandsForMode("fast").length - 3);
  assert.match(output, /Large file growth: skipped, because origin\/main does not exist/u);
  assert.match(output, /Changelog fragments: skipped, because origin\/main does not exist/u);
  assert.match(output, /File length: skipped, because origin\/main does not exist/u);
  assert.match(output, /git fetch origin main/u);
});

test("successful verification discloses gates that remain CI-only", () => {
  let output = "";
  const exitCode = runVerification("fast", {
    assertInstall: () => {},
    runCommand: () => 0,
    write: (message) => {
      output += message;
    },
  });

  assert.equal(exitCode, 0);
  assert.match(output, /CI-only gates/i);
  for (const gate of CI_ONLY_GATES) {
    assert.match(output, new RegExp(gate.helpPattern, "i"));
  }
});

test("preflight names every missing install and runs no gate", () => {
  const executed = [];
  let output = "";
  const exitCode = runVerification("fast", {
    assertInstall: ({ dependency, installCommand }) => {
      if (dependency !== "oxfmt") {
        throw new Error(`${dependency} missing; run \`${installCommand}\``);
      }
    },
    runCommand: (command) => {
      executed.push(command.label);
      return 0;
    },
    write: (message) => {
      output += message;
    },
  });

  assert.equal(exitCode, 1);
  assert.deepEqual(executed, []);
  assert.match(output, /oxlint missing; run `pnpm install`/u);
  assert.match(
    output,
    /json-schema-to-typescript missing; run `pnpm --dir editors\/vscode install`/u,
  );
  assert.doesNotMatch(output, /oxfmt/u);
});

test("full mode also checks the NAPI, sidecar and contributor-render installs", () => {
  const fast = installsForMode("fast").map(({ dependency }) => dependency);
  const full = installsForMode("full").map(({ dependency }) => dependency);
  assert.deepEqual(full, [...fast, "@napi-rs/cli", "tsrs", "@resvg/resvg-js"]);
  assert.deepEqual(
    findInstallProblems("full", () => {}),
    [],
  );
});

test("full mode stops before the first gate when the sidecar install is missing", () => {
  const executed = [];
  let output = "";
  const exitCode = runVerification("full", {
    runCommand: (command) => {
      executed.push(command);
      return 0;
    },
    write: (message) => {
      output += message;
    },
    assertInstall: ({ dependency, resolveFrom, installCommand }) => {
      if (resolveFrom.endsWith(join("tools", "type-aware-sidecar", "package.json"))) {
        throw new Error(`${dependency} missing; run \`${installCommand}\``);
      }
    },
    hasRef: () => true,
  });

  assert.equal(exitCode, 1);
  assert.deepEqual(executed, []);
  assert.match(output, /tsrs missing; run `npm ci --prefix tools\/type-aware-sidecar`/u);
});

test("fast mode does not check the sidecar install", () => {
  assert.ok(
    installsForMode("fast").every(
      ({ resolveFrom }) => !resolveFrom.startsWith("tools/type-aware-sidecar/"),
    ),
  );
});

test("argument parsing supports the aliases and rejects ambiguity", () => {
  assert.deepEqual(parseArgs([]), { mode: "fast", help: false });
  assert.deepEqual(parseArgs(["--fast"]), { mode: "fast", help: false });
  assert.deepEqual(parseArgs(["--full"]), { mode: "full", help: false });
  assert.deepEqual(parseArgs(["--help"]), { mode: "fast", help: true });
  assert.deepEqual(parseArgs(["-h"]), { mode: "fast", help: true });
  assert.throws(() => parseArgs(["--fast", "--full"]), /cannot be combined/i);
  assert.throws(() => parseArgs(["--unknown"]), /unknown argument/i);
});

test("help documents prerequisites and gates intentionally left to CI", () => {
  const help = helpText();

  assert.match(help, /Node\.js 22/i);
  assert.match(help, /Rust toolchain/i);
  assert.match(help, /editors\/vscode.*pnpm install/is);
  assert.match(help, /crates\/napi.*npm ci/is);
  assert.match(help, /npm wrapper tests/i);
  assert.match(help, /CI-only gates/i);
  for (const gate of CI_ONLY_GATES) {
    assert.match(help, new RegExp(gate.helpPattern, "i"));
  }
});
