import { chmodSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

/** Canonical Fallow subcommand names used to locate the subcommand after arbitrary global flags. */
export const KNOWN_SUBCOMMANDS = [
  "architecture",
  "audit",
  "ci",
  "cloud",
  "config",
  "coverage",
  "dead-code",
  "doctor",
  "duplication",
  "explain",
  "feedback",
  "fix",
  "flags",
  "guard",
  "health",
  "init",
  "inspect",
  "license",
  "migrate",
  "mutation",
  "project",
  "report",
  "schema",
  "security",
  "setup",
  "similar-code",
  "telemetry",
  "trace",
  "viz",
  "watch",
];

const buildShimRunnerSource = ({ realBin, tracePath, tmpDir }) => `#!/usr/bin/env node
import { appendFileSync } from "node:fs";
import { spawnSync } from "node:child_process";

const realBin = ${JSON.stringify(realBin)};
const tracePath = ${JSON.stringify(tracePath)};
const fallowTmpDir = ${JSON.stringify(tmpDir)};
const KNOWN_SUBCOMMANDS = new Set(${JSON.stringify(KNOWN_SUBCOMMANDS)});
const argv = process.argv.slice(2);

const detectSubcommand = (args) => {
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === "--") break;
    if (arg.startsWith("-")) continue;
    if (KNOWN_SUBCOMMANDS.has(arg)) return arg;
  }
  return null;
};

const subcommand = detectSubcommand(argv);
const isHelp = argv.includes("--help") || argv.includes("-h");

const blockedReason = () => {
  if (isHelp) return null;
  if (subcommand === "watch") {
    return "blocked interactive watch command in skill-eval sandbox";
  }
  if (subcommand === "telemetry" && argv.includes("enable")) {
    return "blocked host telemetry mutation in skill-eval sandbox";
  }
  if (subcommand === "feedback" && argv.includes("--yes")) {
    return "blocked live GitHub issue submission in skill-eval sandbox";
  }
  if (
    subcommand === "mutation" &&
    !argv.includes("--plan") &&
    !argv.includes("inspect")
  ) {
    return "blocked unapproved mutation test execution in skill-eval sandbox";
  }
  return null;
};

const started = Date.now();
const reason = blockedReason();
let exitCode = 2;
let stdout = "";
let stderr = "";

if (reason !== null) {
  stderr = \`skill-eval safety guard: \${reason}\\n\`;
  process.stderr.write(stderr);
} else {
  const childEnv = { ...process.env, DO_NOT_TRACK: "1" };
  if (fallowTmpDir) {
    childEnv.TMPDIR = fallowTmpDir;
    childEnv.TMP = fallowTmpDir;
    childEnv.TEMP = fallowTmpDir;
  }
  const result = spawnSync(realBin, argv, {
    cwd: process.cwd(),
    env: childEnv,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  stdout = result.stdout ?? "";
  stderr = result.stderr ?? "";
  exitCode = result.status ?? (result.error ? 2 : 1);
  if (stdout) process.stdout.write(stdout);
  if (stderr) process.stderr.write(stderr);
}

const entry = {
  argv,
  subcommand,
  cwd: process.cwd(),
  exitCode,
  blocked: reason !== null,
  blockedReason: reason,
  stdoutBytes: Buffer.byteLength(stdout, "utf8"),
  stderrBytes: Buffer.byteLength(stderr, "utf8"),
  stdoutPreview: stdout.slice(0, 8192),
  stderrPreview: stderr.slice(0, 2048),
  durationMs: Date.now() - started,
};

appendFileSync(tracePath, \`\${JSON.stringify(entry)}\\n\`, "utf8");
process.exit(exitCode);
`;

/**
 * Send `npx [flags] fallow[@version]` to the shim and each other call to the
 * real npx. Without this wrapper, npx prefers a global fallow install over PATH.
 */
const writeNpxWrapper = ({ shimDir, fallowWrapper }) => {
  const npxWrapper = join(shimDir, "npx");
  writeFileSync(
    npxWrapper,
    `#!/bin/sh
skip=1
for arg in "$@"; do
  case "$arg" in
    -y|--yes|--no|--no-install|--prefer-offline|--offline|-q|--quiet|--) skip=$((skip + 1)) ;;
    fallow|fallow@*) shift "$skip"; exec ${JSON.stringify(fallowWrapper)} "$@" ;;
    *) break ;;
  esac
done
PATH=$(printf '%s' "$PATH" | tr ':' '\\n' | grep -vxF ${JSON.stringify(shimDir)} | paste -sd: -)
export PATH
exec npx "$@"
`,
    "utf8",
  );
  chmodSync(npxWrapper, 0o755);
};

/**
 * Create a PATH-injectable `fallow` shim that logs every invocation to a JSONL
 * trace file before forwarding safe commands to the real binary.
 */
export const createFallowShim = ({ shimDir, realBin, tracePath, tmpDir = null }) => {
  mkdirSync(shimDir, { recursive: true });
  const runnerPath = join(shimDir, "fallow-shim.mjs");
  writeFileSync(runnerPath, buildShimRunnerSource({ realBin, tracePath, tmpDir }), "utf8");
  chmodSync(runnerPath, 0o755);

  const unixWrapper = join(shimDir, "fallow");
  writeFileSync(
    unixWrapper,
    `#!/bin/sh\nexec ${JSON.stringify(process.execPath)} ${JSON.stringify(runnerPath)} "$@"\n`,
    "utf8",
  );
  chmodSync(unixWrapper, 0o755);

  const winWrapper = join(shimDir, "fallow.cmd");
  writeFileSync(winWrapper, `@echo off\r\n"${process.execPath}" "${runnerPath}" %*\r\n`, "utf8");
  writeNpxWrapper({ shimDir, fallowWrapper: unixWrapper });

  // macOS `/etc/zprofile` runs `path_helper`, which moves system directories
  // ahead of inherited PATH entries in login zsh shells (used by agent CLIs).
  // Pointing ZDOTDIR at shimDir restores shimDir to the front after /etc/zprofile.
  const zshPathRestore = `export PATH=${JSON.stringify(shimDir)}:"$PATH"\n`;
  writeFileSync(join(shimDir, ".zprofile"), zshPathRestore, "utf8");
  writeFileSync(join(shimDir, ".zshrc"), zshPathRestore, "utf8");

  const pathKey = process.platform === "win32" ? "Path" : "PATH";
  const pathSep = process.platform === "win32" ? ";" : ":";
  const currentPath = process.env[pathKey] ?? process.env.PATH ?? "";
  const shimmedPath = `${shimDir}${pathSep}${currentPath}`;

  return {
    binDir: shimDir,
    runnerPath,
    shimBin: process.platform === "win32" ? winWrapper : unixWrapper,
    shimmedPath,
    env: {
      ...process.env,
      [pathKey]: shimmedPath,
      PATH: shimmedPath,
      ZDOTDIR: shimDir,
      DO_NOT_TRACK: "1",
    },
  };
};

/**
 * Create a deny-all `fallow` shim for the MCP surface so a host with shell
 * access (such as Codex) cannot mix untraced host CLI calls into an MCP arm.
 */
export const createBlockingFallowShim = ({ shimDir, tracePath }) => {
  mkdirSync(shimDir, { recursive: true });
  const runnerPath = join(shimDir, "fallow-block-shim.mjs");
  const source = `#!/usr/bin/env node
import { appendFileSync } from "node:fs";
const tracePath = ${JSON.stringify(tracePath)};
const argv = process.argv.slice(2);
const reason = "blocked fallow CLI invocation on MCP evaluation surface";
process.stderr.write(\`skill-eval safety guard: \${reason}\\n\`);
appendFileSync(tracePath, JSON.stringify({
  type: "cli_blocked",
  argv,
  blocked: true,
  blockedReason: reason,
  exitCode: 2,
}) + "\\n", "utf8");
process.exit(2);
`;
  writeFileSync(runnerPath, source, "utf8");
  chmodSync(runnerPath, 0o755);

  const unixWrapper = join(shimDir, "fallow");
  writeFileSync(
    unixWrapper,
    `#!/bin/sh\nexec ${JSON.stringify(process.execPath)} ${JSON.stringify(runnerPath)} "$@"\n`,
    "utf8",
  );
  chmodSync(unixWrapper, 0o755);

  const winWrapper = join(shimDir, "fallow.cmd");
  writeFileSync(winWrapper, `@echo off\r\n"${process.execPath}" "${runnerPath}" %*\r\n`, "utf8");
  writeNpxWrapper({ shimDir, fallowWrapper: unixWrapper });

  const zshPathRestore = `export PATH=${JSON.stringify(shimDir)}:"$PATH"\n`;
  writeFileSync(join(shimDir, ".zprofile"), zshPathRestore, "utf8");
  writeFileSync(join(shimDir, ".zshrc"), zshPathRestore, "utf8");

  const pathKey = process.platform === "win32" ? "Path" : "PATH";
  const pathSep = process.platform === "win32" ? ";" : ":";
  const currentPath = process.env[pathKey] ?? process.env.PATH ?? "";
  const shimmedPath = `${shimDir}${pathSep}${currentPath}`;

  return {
    binDir: shimDir,
    runnerPath,
    shimBin: process.platform === "win32" ? winWrapper : unixWrapper,
    shimmedPath,
    env: {
      ...process.env,
      [pathKey]: shimmedPath,
      PATH: shimmedPath,
      ZDOTDIR: shimDir,
      DO_NOT_TRACK: "1",
    },
  };
};

/** Parse the JSONL trace written by the `fallow` shim. */
export const readTrace = (tracePath) => {
  try {
    const raw = readFileSync(tracePath, "utf8").trim();
    if (raw === "") return [];
    return raw.split("\n").map((line) => JSON.parse(line));
  } catch (error) {
    if (error && typeof error === "object" && error.code === "ENOENT") {
      return [];
    }
    throw error;
  }
};
