#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";

import { assertLocalResolution } from "./assert-local-resolution.mjs";
import { MAIN_REFS, runGate } from "./lib/gate-pass.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

// The ref that CI compares a pull request with. A checkout without it, for
// example a fork clone with another remote name, skips the steps that need it.
const BASE_REF = "origin/main";

// A gate with `recordsPass` is the same command as a Rust step of the pre-push
// hook. Its pass on a clean commit lets the next push of that tree skip the step.
const FAST_COMMANDS = [
  {
    label: "Knowledge architecture",
    command: "npm",
    args: ["run", "check:knowledge-architecture"],
  },
  {
    label: "Agent adapter drift",
    command: "npm",
    args: ["run", "check:agent-adapters"],
  },
  {
    // CI runs the same rule for .rs files in the "Rust Structure" job.
    label: "Large file growth",
    command: "cargo",
    args: ["fallow", "size", "--base", BASE_REF, "--fail-on-growth", "--quiet"],
    requiresRef: BASE_REF,
  },
  {
    // `--base` compares only commits. The pre-commit hook runs this rule on
    // the staged files, so this step fails before the commit, not after it.
    label: "Staged file growth",
    command: "cargo",
    args: ["fallow", "size", "--staged", "--fail-on-growth", "--quiet"],
  },
  {
    // CI runs the same rule in the "Changelog fragments" step. Entries go to
    // changelog.d/, never to the [Unreleased] section of CHANGELOG.md.
    label: "Changelog fragments",
    command: "node",
    args: ["scripts/changelog-fragments.mjs", "check", "--base", BASE_REF],
    requiresRef: BASE_REF,
  },
  {
    label: "Rust formatting",
    command: "cargo",
    args: ["fmt", "--all", "--", "--check"],
    recordsPass: true,
  },
  {
    label: "Rust linting",
    command: "cargo",
    args: ["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"],
    recordsPass: true,
  },
  {
    // The workspace run leaves out the feature-gated CLI targets, such as
    // the schema-emit binary and its tests. CI lints them in a separate step.
    label: "Rust linting (feature-gated CLI targets)",
    command: "cargo",
    args: [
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
  },
  {
    label: "JavaScript linting",
    command: "npm",
    args: ["run", "lint:js"],
  },
  {
    label: "JavaScript formatting",
    command: "npm",
    args: ["run", "fmt:js:check"],
  },
  {
    label: "Generated contract drift",
    command: "npm",
    args: ["run", "generate:contracts:check"],
  },
  {
    // The same command as the "Rust Structure" CI job. The script passes
    // without a check when cargo-fallow is missing, and that is a failure here.
    label: "Rust structure",
    command: "sh",
    args: ["scripts/hook-cargo-fallow.sh", ...MAIN_REFS],
    recordsPass: true,
  },
  {
    label: "Emitted version drift",
    command: "npm",
    args: ["run", "check:emitted-versions"],
  },
  {
    label: "Conformance fixtures",
    command: "npm",
    args: ["run", "check:conformance-fixtures"],
  },
  {
    // The step above builds the fallow binary that this step runs. CI runs
    // the same rule for .mjs and .ts files in the "Fallow Self Analysis" job.
    label: "File length",
    command: "sh",
    args: ["scripts/hook-file-length.sh", BASE_REF],
    requiresRef: BASE_REF,
  },
  {
    // Fast, and it catches a Rust file with Windows-only code that no
    // Windows CI job lints.
    label: "Workflow policy",
    command: "node",
    args: ["--test", "scripts/workflow-policy.test.mjs"],
  },
  {
    // The Miri CI job is path-filtered and slow. This step finds a test in
    // a Miri crate that calls the file system and has no Miri ignore mark.
    label: "Miri file system tests",
    command: "npm",
    args: ["run", "check:miri-fs-tests"],
  },
  {
    // A direct read of HOME, PATH or the XDG folders in production code
    // makes a unit test depend on the machine. HostPaths is the one reader.
    label: "Host path reads",
    command: "npm",
    args: ["run", "check:host-reads"],
  },
  {
    // A direct read of the tsconfig `compilerOptions` key sees one file and
    // misses the settings of its `extends` chain. MergedTsconfig is the one
    // reader.
    label: "Tsconfig option reads",
    command: "npm",
    args: ["run", "check:tsconfig-reads"],
  },
];

const FULL_ONLY_COMMANDS = [
  {
    label: "Repository script tests",
    command: "node",
    args: ["--test", "scripts/*.test.mjs"],
  },
  {
    label: "Workflow script tests",
    command: "node",
    args: ["--test", ".github/scripts/*.test.mjs"],
  },
  {
    label: "npm wrapper tests",
    command: "npm",
    args: ["--prefix", "npm/fallow", "test"],
  },
  {
    label: "Similar-code companion npm tests",
    command: "npm",
    args: ["--prefix", "npm/fallow-similar-code", "test"],
  },
  {
    label: "Build extensions for the MCP tests",
    command: "cargo",
    args: [
      "build",
      "--locked",
      "--workspace",
      "--bin",
      "fallow-connect",
      "--bin",
      "fallow-coverage",
    ],
  },
  {
    label: "Workspace tests",
    command: "cargo",
    args: ["test", "--workspace", "--lib", "--bins", "--tests", "--examples"],
  },
  {
    // The CI job "Fallow Self Analysis" runs the branch binary on the VS Code
    // extension and the npm wrapper. A detection change that reports more
    // fails that job and no other gate.
    label: "Self analysis dogfood",
    command: "npm",
    args: ["run", "check:self-analysis"],
  },
  {
    label: "Coverage producer conformance",
    command: "npm",
    args: ["run", "check:coverage-producers"],
  },
  {
    label: "Semantic clone conformance",
    command: "npm",
    args: ["run", "check:semantic-clone-conformance"],
  },
  {
    label: "Duplication accuracy floor",
    command: "npm",
    args: ["run", "check:duplication-accuracy"],
  },
  {
    label: "Benchmark compilation",
    command: "cargo",
    args: ["check", "--workspace", "--benches"],
  },
  {
    label: "Rust documentation",
    command: "cargo",
    args: ["doc", "--workspace", "--no-deps", "--document-private-items"],
    env: { RUSTDOCFLAGS: "-D warnings" },
  },
  {
    label: "Local NAPI build",
    command: "npm",
    args: ["--prefix", "crates/napi", "run", "build:debug"],
  },
  {
    label: "Local NAPI tests",
    command: "npm",
    args: ["--prefix", "crates/napi", "test"],
  },
];

const ROOT_INSTALL = "pnpm install";

// Local installs that the gates need. The preflight checks all of them before
// the first gate, so one run names every missing or stale install.
const FAST_INSTALLS = [
  { dependency: "js-yaml", resolveFrom: "package.json", installCommand: ROOT_INSTALL },
  { dependency: "oxlint", resolveFrom: "package.json", installCommand: ROOT_INSTALL },
  { dependency: "oxfmt", resolveFrom: "package.json", installCommand: ROOT_INSTALL },
  {
    dependency: "json-schema-to-typescript",
    resolveFrom: "editors/vscode/scripts/codegen-contracts.mjs",
    installCommand: "pnpm --dir editors/vscode install",
  },
];

const FULL_ONLY_INSTALLS = [
  {
    dependency: "@napi-rs/cli",
    resolveFrom: "crates/napi/package.json",
    installCommand: "npm ci --prefix crates/napi",
  },
  {
    // The sidecar has its own package.json, so the root `pnpm install` leaves it
    // out. The type-aware workspace tests fail without it. `tsrs` is only in
    // the sidecar manifest, so the probe cannot resolve from the root install.
    dependency: "tsrs",
    resolveFrom: "tools/type-aware-sidecar/package.json",
    installCommand: "npm ci --prefix tools/type-aware-sidecar",
  },
  {
    // The repository script tests render the contributor image. Without this
    // probe, a partial root install fails only after the workspace tests.
    dependency: "@resvg/resvg-js",
    resolveFrom: "package.json",
    installCommand: ROOT_INSTALL,
  },
];

export const CI_ONLY_GATES = [
  {
    label: "Trigger Tree documentation discoverability",
    helpPattern: "documentation discoverability",
  },
  { label: "Miri", helpPattern: "Miri" },
  { label: "MSRV and cross-platform jobs", helpPattern: "cross-platform" },
  {
    label: "feature-specific and editor integration jobs",
    helpPattern: "feature-specific",
  },
  { label: "release and publish jobs", helpPattern: "release and publish" },
  {
    label: "network and real-project smoke tests",
    helpPattern: "real-project",
  },
];

const VALID_ARGS = new Set(["--fast", "--full", "--help", "-h"]);
const HELP_ARGS = ["--help", "-h"];

const ciOnlyGateList = () => CI_ONLY_GATES.map(({ label }) => `  - ${label}`).join("\n");

export const commandsForMode = (mode) => {
  if (mode === "fast") {
    return FAST_COMMANDS;
  }
  if (mode === "full") {
    return [...FAST_COMMANDS, ...FULL_ONLY_COMMANDS];
  }
  throw new Error(`Unknown verification mode: ${mode}`);
};

export const installsForMode = (mode) => {
  if (mode === "fast") {
    return FAST_INSTALLS;
  }
  if (mode === "full") {
    return [...FAST_INSTALLS, ...FULL_ONLY_INSTALLS];
  }
  throw new Error(`Unknown verification mode: ${mode}`);
};

/**
 * Check every local install that `mode` needs and collect all failures.
 *
 * @returns {string[]} One message per missing or stale install.
 */
export const findInstallProblems = (mode, assertInstall = assertLocalResolution) =>
  installsForMode(mode).flatMap(({ dependency, resolveFrom, installCommand }) => {
    try {
      assertInstall({ dependency, resolveFrom: path.join(ROOT, resolveFrom), installCommand });
      return [];
    } catch (error) {
      return [error instanceof Error ? error.message : String(error)];
    }
  });

export const parseArgs = (args) => {
  const requested = new Set(args);
  const unknown = args.find((arg) => !VALID_ARGS.has(arg));
  if (unknown !== undefined) {
    throw new Error(`Unknown argument: ${unknown}`);
  }
  const modeCount = Number(requested.has("--fast")) + Number(requested.has("--full"));
  if (modeCount > 1) {
    throw new Error("--fast and --full cannot be combined");
  }

  return {
    mode: requested.has("--full") ? "full" : "fast",
    help: HELP_ARGS.some((arg) => requested.has(arg)),
  };
};

export const helpText = () => `Usage: node scripts/verify-repo.mjs [--fast | --full]

Canonical local repository verification:
  --fast  Knowledge routing, adapter drift, large file growth against
          origin/main, formatting, linting, generated
          contracts, Rust structure (cargo-fallow), and the conformance
          fixtures (default)
  --full  Fast checks plus repository script tests, npm wrapper tests, workspace
          tests, the duplication accuracy floor, benchmark compilation, rustdoc,
          and the local NAPI build and tests

Prerequisites:
  - Node.js 22.12.0 or newer and root dependencies installed with pnpm install
  - A stable Rust toolchain with rustfmt and clippy
  - cargo-fallow, at the version in mise.toml
  - editors/vscode dependencies installed with pnpm install
  - Full mode also needs crates/napi and tools/type-aware-sidecar
    dependencies installed with npm ci, and a platform compiler

CI-only gates not simulated by this local command:
${ciOnlyGateList()}
`;

const defaultRunCommand = ({ command, args, env = {}, recordsPass = false }) => {
  if (recordsPass) {
    const context = { root: ROOT, env: process.env };
    const { status, checked } = runGate([command, ...args], context, { reuse: false });
    if (status === 0 && !checked) console.error("The command did not run its check.");
    return checked ? status : status || 1;
  }
  const result = spawnSync(command, args, {
    cwd: ROOT,
    env: { ...process.env, ...env },
    shell: false,
    stdio: "inherit",
  });

  if (result.error !== undefined) {
    process.stderr.write(`${result.error.message}\n`);
    return 1;
  }
  return result.status ?? 1;
};

const defaultHasRef = (ref) =>
  spawnSync("git", ["rev-parse", "--verify", "--quiet", `${ref}^{commit}`], {
    cwd: ROOT,
    shell: false,
    stdio: "ignore",
  }).status === 0;

const formatCommand = ({ command, args }) =>
  [command, ...args].map((part) => JSON.stringify(part)).join(" ");

export const runVerification = (
  mode,
  {
    runCommand = defaultRunCommand,
    write = (message) => process.stdout.write(message),
    assertInstall = assertLocalResolution,
    hasRef = defaultHasRef,
  } = {},
) => {
  const commands = commandsForMode(mode);
  write(`Running ${mode} repository verification.\n`);

  const problems = findInstallProblems(mode, assertInstall);
  if (problems.length > 0) {
    write(`\n[verify] Local installs are missing or stale:\n`);
    for (const problem of problems) {
      write(`  - ${problem}\n`);
    }
    return 1;
  }

  for (const command of commands) {
    if (command.requiresRef !== undefined && !hasRef(command.requiresRef)) {
      write(
        `\n[verify] ${command.label}: skipped, because ${command.requiresRef} does not exist. ` +
          "Run `git fetch origin main` to run this step.\n",
      );
      continue;
    }
    write(`\n[verify] ${command.label}: ${formatCommand(command)}\n`);
    const exitCode = runCommand(command);
    if (exitCode !== 0) {
      write(`[verify] ${command.label} failed with exit code ${exitCode}.\n`);
      return exitCode;
    }
  }

  write(`\nRepository verification passed (${mode}).\n`);
  write(`\nCI-only gates not run by this local command:\n${ciOnlyGateList()}\n`);
  return 0;
};

export const main = (args) => {
  try {
    const options = parseArgs(args);
    if (options.help) {
      process.stdout.write(helpText());
      return 0;
    }
    return runVerification(options.mode);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    process.stderr.write(`${message}\n\n${helpText()}`);
    return 2;
  }
};

const isDirectInvocation =
  process.argv[1] !== undefined &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;

if (isDirectInvocation) {
  process.exitCode = main(process.argv.slice(2));
}
