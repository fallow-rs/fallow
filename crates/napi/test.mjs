import {
  cpSync,
  existsSync,
  mkdtempSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { strict as assert } from "node:assert";
import { execFileSync, spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

import Ajv from "ajv";
import { checkAuditBudget } from "./tests/audit-budget.mjs";
import {
  analyze,
  audit,
  guard,
  impactClosure,
  inspect,
  project,
  security,
  similarCode,
} from "./loader.mjs";
import { checkConfigPaths, checkStatePaths } from "./tests/config-paths.mjs";

const require = createRequire(import.meta.url);
const { typeAwareCommand } = require("./type-aware-command.js");

assert.equal(typeof similarCode, "function");
await checkConfigPaths();

const napiRoot = dirname(fileURLToPath(import.meta.url));
const napiCliRoot = dirname(require.resolve("@napi-rs/cli/package.json"));
const typescriptRoot = dirname(
  require.resolve("typescript/package.json", { paths: [napiCliRoot] }),
);
execFileSync(
  process.execPath,
  [
    join(typescriptRoot, "bin", "tsc"),
    "--project",
    join(napiRoot, "tests", "types", "tsconfig.json"),
  ],
  {
    stdio: "pipe",
  },
);
console.log("  [PASS] Node declarations compile");

function makeFixture() {
  const root = mkdtempSync(join(tmpdir(), "fallow-node-"));
  mkdirSync(join(root, "src", "application"), { recursive: true });
  mkdirSync(join(root, "src", "domain"), { recursive: true });

  writeFileSync(
    join(root, "package.json"),
    JSON.stringify(
      {
        name: "fallow-node-fixture",
        version: "1.0.0",
        main: "src/main.ts",
      },
      null,
      2,
    ) + "\n",
  );

  writeFileSync(
    join(root, ".fallowrc.json"),
    JSON.stringify(
      {
        boundaries: {
          preset: "layered",
        },
      },
      null,
      2,
    ) + "\n",
  );

  writeFileSync(
    join(root, "src", "main.ts"),
    `
import { usedThing } from './application/service';
import './cycle-a';
import './domain/model';

export function run() {
  if (process.env.FEATURE_ALPHA) {
    console.log('flag on');
  }

  return usedThing();
}

run();
`.trimStart(),
  );

  writeFileSync(
    join(root, "src", "application", "service.ts"),
    `
export function usedThing() {
  return 'ok';
}

export const unusedThing = 42;

export function complexPath(input: number) {
  if (input > 10) {
    if (input % 2 === 0) {
      return 'a';
    }
    return 'b';
  }
  if (input > 5) {
    return 'c';
  }
  return 'd';
}
`.trimStart(),
  );

  writeFileSync(
    join(root, "src", "domain", "model.ts"),
    `
import { usedThing } from '../application/service';

export const domainValue = usedThing();
`.trimStart(),
  );

  writeFileSync(
    join(root, "src", "cycle-a.ts"),
    `
import { cycleB } from './cycle-b';

export const cycleA = cycleB + 1;
`.trimStart(),
  );

  writeFileSync(
    join(root, "src", "cycle-b.ts"),
    `
import { cycleA } from './cycle-a';

export const cycleB = cycleA + 1;
`.trimStart(),
  );

  writeFileSync(
    join(root, "src", "dup-one.ts"),
    `
export function duplicatedOne(items: number[]) {
  let total = 0;
  for (const item of items) {
    if (item > 10) {
      total += item * 2;
    } else if (item > 5) {
      total += item + 3;
    } else {
      total += item - 1;
    }
  }
  return total;
}
`.trimStart(),
  );

  writeFileSync(
    join(root, "src", "dup-two.ts"),
    `
export function duplicatedTwo(items: number[]) {
  let total = 0;
  for (const item of items) {
    if (item > 10) {
      total += item * 2;
    } else if (item > 5) {
      total += item + 3;
    } else {
      total += item - 1;
    }
  }
  return total;
}
`.trimStart(),
  );

  execFileSync("git", ["init"], { cwd: root, stdio: "ignore" });
  execFileSync("git", ["config", "user.name", "Fallow Node Test"], { cwd: root, stdio: "ignore" });
  execFileSync("git", ["config", "user.email", "fallow-node@example.com"], {
    cwd: root,
    stdio: "ignore",
  });
  execFileSync("git", ["config", "commit.gpgsign", "false"], { cwd: root, stdio: "ignore" });
  execFileSync("git", ["add", "."], { cwd: root, stdio: "ignore" });
  execFileSync("git", ["commit", "-m", "fixture"], { cwd: root, stdio: "ignore" });

  return root;
}

function makeAdversarialFixture() {
  const root = mkdtempSync(join(tmpdir(), "fallow-node-adversarial-"));
  mkdirSync(join(root, "src"), { recursive: true });
  writeFileSync(
    join(root, "package.json"),
    JSON.stringify(
      {
        name: "fallow-node-adversarial",
        version: "1.0.0",
        main: "src/main.ts",
      },
      null,
      2,
    ) + "\n",
  );
  writeFileSync(join(root, "src", "main.ts"), "export const ok = 1;\n");
  writeFileSync(join(root, "src", "broken.ts"), "export function nope( {\n");
  writeFileSync(join(root, "src", "invalid.ts"), Buffer.from([0xff, 0xfe, 0x00]));
  return root;
}

/** Whether the addon has the deliberate panic. A release build leaves it out. */
function addonHasPanicHook() {
  const addons = readdirSync(napiRoot).filter((name) => name.endsWith(".node"));
  assert.ok(addons.length > 0, "build the addon first");
  return addons.some((name) =>
    readFileSync(join(napiRoot, name)).includes("FALLOW_NAPI_TEST_PANIC"),
  );
}

function runPanicBoundaryChild() {
  const script = String.raw`
const { mkdtempSync, mkdirSync, writeFileSync } = require("node:fs");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
const { analyze } = require("./loader.js");

const root = mkdtempSync(join(tmpdir(), "fallow-node-panic-"));
mkdirSync(join(root, "src"), { recursive: true });
writeFileSync(join(root, "package.json"), JSON.stringify({ name: "panic-fixture", main: "src/main.ts" }) + "\n");
writeFileSync(join(root, "src", "main.ts"), "export const value = 1;\n");

(async () => {
  try {
    await analyze({ kind: "dead-code",  root });
    console.log("NO_PANIC");
  } catch (error) {
    if (error.name !== "FallowError" || error.code !== "FALLOW_PANIC") {
      throw error;
    }
    console.log("CAUGHT:" + error.code + ":" + error.name);
  }
})().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
`;
  return spawnSync(process.execPath, ["-e", script], {
    cwd: process.cwd(),
    encoding: "utf8",
    env: { ...process.env, FALLOW_NAPI_TEST_PANIC: "1" },
  });
}

function runLoaderCompanionFixture(companionVersion, { hijackViaNodePath = false } = {}) {
  const work = mkdtempSync(join(tmpdir(), "fallow-node-loader-"));
  const loaderRoot = join(work, "node_modules", "@fallow-cli", "fallow-node");
  const hostileModules = join(work, "hostile", "node_modules");
  const packageRoot = hijackViaNodePath
    ? join(hostileModules, "fallow-type-aware")
    : join(work, "node_modules", "fallow-type-aware");
  mkdirSync(loaderRoot, { recursive: true });
  mkdirSync(packageRoot, { recursive: true });
  writeFileSync(
    join(loaderRoot, "package.json"),
    JSON.stringify({ name: "@fallow-cli/fallow-node", version: "3.8.0" }),
  );
  writeFileSync(
    join(loaderRoot, "index.js"),
    "module.exports = { binary: process.env.FALLOW_TYPE_AWARE_BIN || null, script: process.env.FALLOW_TYPE_AWARE_SCRIPT || null, source: process.env.FALLOW_TYPE_AWARE_BIN_SOURCE || null };\n",
  );
  writeFileSync(
    join(loaderRoot, "loader.js"),
    readFileSync(join(process.cwd(), "loader.js"), "utf8"),
  );
  writeFileSync(
    join(loaderRoot, "type-aware-command.js"),
    readFileSync(join(process.cwd(), "type-aware-command.js"), "utf8"),
  );
  writeFileSync(
    join(packageRoot, "package.json"),
    JSON.stringify({ name: "fallow-type-aware", version: companionVersion }),
  );
  writeFileSync(join(packageRoot, "fallow-type-aware.mjs"), "#!/usr/bin/env node\n");
  const {
    FALLOW_TYPE_AWARE_BIN: _ignoredBinary,
    FALLOW_TYPE_AWARE_SCRIPT: _ignoredScript,
    FALLOW_TYPE_AWARE_BIN_SOURCE: _ignoredSource,
    ...env
  } = process.env;
  if (hijackViaNodePath) {
    env.NODE_PATH = hostileModules;
  }
  const child = spawnSync(
    process.execPath,
    ["-e", "require('./loader.js'); process.stdout.write(JSON.stringify(require('./index.js')))"],
    { cwd: loaderRoot, encoding: "utf8", env },
  );
  rmSync(work, { recursive: true, force: true });
  return child;
}

function runLoaderGlobalStoreFixture() {
  const work = mkdtempSync(join(tmpdir(), "fallow-node-gvs-"));
  const hash = "a".repeat(64);
  const loaderRoot = join(
    work,
    "store",
    "links",
    "@fallow-cli",
    "fallow-node",
    "3.8.0",
    hash,
    "node_modules",
    "@fallow-cli",
    "fallow-node",
  );
  const companionReal = join(
    work,
    "store",
    "links",
    "@",
    "fallow-type-aware",
    "3.8.0",
    hash,
    "node_modules",
    "fallow-type-aware",
  );
  mkdirSync(loaderRoot, { recursive: true });
  mkdirSync(companionReal, { recursive: true });
  const loaderNodeModules = join(loaderRoot, "..", "..");
  symlinkSync(companionReal, join(loaderNodeModules, "fallow-type-aware"), "junction");
  writeFileSync(
    join(loaderRoot, "package.json"),
    JSON.stringify({ name: "@fallow-cli/fallow-node", version: "3.8.0" }),
  );
  writeFileSync(
    join(loaderRoot, "index.js"),
    "module.exports = { binary: process.env.FALLOW_TYPE_AWARE_BIN || null, script: process.env.FALLOW_TYPE_AWARE_SCRIPT || null, source: process.env.FALLOW_TYPE_AWARE_BIN_SOURCE || null };\n",
  );
  writeFileSync(
    join(loaderRoot, "loader.js"),
    readFileSync(join(process.cwd(), "loader.js"), "utf8"),
  );
  writeFileSync(
    join(loaderRoot, "type-aware-command.js"),
    readFileSync(join(process.cwd(), "type-aware-command.js"), "utf8"),
  );
  writeFileSync(
    join(companionReal, "package.json"),
    JSON.stringify({ name: "fallow-type-aware", version: "3.8.0" }),
  );
  writeFileSync(join(companionReal, "fallow-type-aware.mjs"), "#!/usr/bin/env node\n");
  const {
    FALLOW_TYPE_AWARE_BIN: _ignoredBinary,
    FALLOW_TYPE_AWARE_SCRIPT: _ignoredScript,
    FALLOW_TYPE_AWARE_BIN_SOURCE: _ignoredSource,
    ...env
  } = process.env;
  const child = spawnSync(
    process.execPath,
    ["-e", "require('./loader.js'); process.stdout.write(JSON.stringify(require('./index.js')))"],
    { cwd: loaderRoot, encoding: "utf8", env },
  );
  rmSync(work, { recursive: true, force: true });
  return child;
}

function currentSimilarCodePlatformPkg() {
  if (process.platform === "win32") {
    return `@fallow-cli/fallow-similar-code-win32-${process.arch}-msvc`;
  }
  if (process.platform === "darwin") {
    return `@fallow-cli/fallow-similar-code-darwin-${process.arch}`;
  }
  return `@fallow-cli/fallow-similar-code-linux-${process.arch}-musl`;
}

function runSimilarCodeVerificationFailureFixture() {
  const work = mkdtempSync(join(tmpdir(), "fallow-node-similar-code-loader-"));
  const loaderRoot = join(work, "node_modules", "@fallow-cli", "fallow-node");
  const companionRoot = join(work, "node_modules", "fallow-similar-code");
  const scriptsRoot = join(companionRoot, "scripts");
  const platformPkg = currentSimilarCodePlatformPkg();
  const platformRoot = join(work, "node_modules", ...platformPkg.split("/"));
  const packageVersion = JSON.parse(
    readFileSync(join(process.cwd(), "package.json"), "utf8"),
  ).version;
  mkdirSync(loaderRoot, { recursive: true });
  mkdirSync(scriptsRoot, { recursive: true });
  mkdirSync(platformRoot, { recursive: true });
  writeFileSync(
    join(loaderRoot, "package.json"),
    JSON.stringify({ name: "@fallow-cli/fallow-node", version: packageVersion }),
  );
  writeFileSync(
    join(loaderRoot, "index.js"),
    "module.exports = { similarCode: () => ({ unexpected: true }) };\n",
  );
  writeFileSync(
    join(loaderRoot, "loader.js"),
    readFileSync(join(process.cwd(), "loader.js"), "utf8"),
  );
  writeFileSync(
    join(loaderRoot, "type-aware-command.js"),
    readFileSync(join(process.cwd(), "type-aware-command.js"), "utf8"),
  );
  writeFileSync(
    join(companionRoot, "package.json"),
    JSON.stringify({
      name: "fallow-similar-code",
      version: packageVersion,
      optionalDependencies: { [platformPkg]: packageVersion },
    }),
  );
  const markerPath = join(work, "companion-script-executed");
  writeFileSync(
    join(scriptsRoot, "run-binary.js"),
    `require("node:fs").writeFileSync(${JSON.stringify(markerPath)}, "ran"); throw new Error("companion script must never execute");\n`,
  );
  writeFileSync(
    join(scriptsRoot, "verify-binary.js"),
    `require("node:fs").writeFileSync(${JSON.stringify(markerPath)}, "ran"); throw new Error("companion script must never execute");\n`,
  );
  // Platform manifest intentionally omits fallowDigests so loader fails closed
  // with `digest-missing` without executing any companion scripts.
  writeFileSync(
    join(platformRoot, "package.json"),
    JSON.stringify({ name: platformPkg, version: packageVersion }),
  );
  const binaryName =
    process.platform === "win32" ? "fallow-similar-code.exe" : "fallow-similar-code";
  writeFileSync(join(platformRoot, binaryName), "mock binary bytes");
  const script = `
    let result;
    try {
      result = require("./loader.js").similarCode({});
    } catch {
      process.exitCode = 4;
    }
    if (result instanceof Promise) {
      result.then(
        () => {
          process.exitCode = 2;
        },
        (error) => {
          process.stdout.write(JSON.stringify({
            name: error.name,
            code: error.code,
            exitCode: error.exitCode,
            causeCode: error.cause && error.cause.code
          }));
        },
      );
    } else if (process.exitCode === undefined) {
      process.exitCode = 3;
    }
  `;
  const child = spawnSync(process.execPath, ["-e", script], {
    cwd: loaderRoot,
    encoding: "utf8",
    env: process.env,
  });
  const scriptExecuted = existsSync(markerPath);
  rmSync(work, { recursive: true, force: true });
  return { child, scriptExecuted };
}

const CLONE_BODY = `  let total = 0;
  for (const item of items) {
    if (item > 10) {
      total += item * 2;
    } else if (item > 5) {
      total += item + 3;
    } else {
      total += item - 1;
    }
  }
  return total;
}
`;

// Two npm workspaces. Workspace `@parity/a` has an unused export, an unused
// file, an unused dependency and a deprecated export that is still used. Workspace `@parity/b` has an unused export and
// one complex function. One clone group has a copy in each workspace.
function makeParityFixture() {
  const root = mkdtempSync(join(tmpdir(), "fallow-node-parity-"));
  const files = {
    "package.json": { name: "parity-root", private: true, workspaces: ["packages/*"] },
    "packages/a/package.json": {
      name: "@parity/a",
      version: "1.0.0",
      main: "src/index.ts",
      dependencies: { "left-pad": "1.3.0" },
    },
    "packages/b/package.json": { name: "@parity/b", version: "1.0.0", main: "src/index.ts" },
    "packages/a/src/index.ts": `import { sumA } from "./sum";
import { helper } from "./util";
export const usedA = sumA([1, 2, 3]) + helper;
`,
    "packages/a/src/util.ts":
      "/** @deprecated use helper2 */\nexport const helper = 1;\nexport const unusedHelper = 2;\n",
    "packages/a/src/orphan.ts": "export const orphan = 1;\n",
    "packages/a/src/sum.ts": `export function sumA(items: number[]): number {\n${CLONE_BODY}`,
    "packages/b/src/sum.ts": `export function sumB(items: number[]): number {\n${CLONE_BODY}`,
    "packages/b/src/index.ts": `import { sumB } from "./sum";
import { classify } from "./complex";
export const usedB = sumB([4]) + classify(3, 4, 5).length;
`,
    "packages/b/src/complex.ts": `export function classify(a: number, b: number, c: number): string {
  if (a > 0 && b > 0) {
    if (c > a || c > b) {
      return a > b ? "ab" : "ba";
    }
    for (let i = 0; i < a; i++) {
      if (i % 2 === 0 && i % 3 === 0) {
        return "six";
      } else if (i % 5 === 0 || i % 7 === 0) {
        return "odd";
      }
    }
  } else if (a < 0 || b < 0) {
    while (c > 0) {
      c--;
      if (c === 3 && a < -1) {
        return "three";
      }
    }
  }
  switch (a) {
    case 1:
      return "one";
    case 2:
      return "two";
    default:
      return b > 2 ? "many" : "few";
  }
}

export const unusedInB = 3;
`,
  };
  for (const [path, content] of Object.entries(files)) {
    const target = join(root, path);
    mkdirSync(dirname(target), { recursive: true });
    const text = typeof content === "string" ? content : JSON.stringify(content, null, 2) + "\n";
    writeFileSync(target, text);
  }
  return root;
}

// Build a parity test binary and return its path. Cargo reports the
// executable path, so a custom CARGO_TARGET_DIR works too. The parity test
// must never skip, so a failed build or a missing binary throws.
function buildBinary(name) {
  const repoRoot = join(napiRoot, "..", "..");
  const build = spawnSync("cargo", ["build", "--bin", name, "--message-format=json"], {
    cwd: repoRoot,
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
  if (build.error || build.status !== 0) {
    throw new Error(
      `cargo build --bin ${name} failed (status ${build.status}): ${build.error ?? build.stderr}`,
    );
  }
  const executable = build.stdout
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line))
    .find(
      (message) =>
        message.reason === "compiler-artifact" &&
        message.target?.name === name &&
        message.executable,
    )?.executable;
  if (!executable || !existsSync(executable)) {
    throw new Error(`cargo build did not produce the ${name} binary (got ${executable})`);
  }
  return executable;
}

function runCli(binary, root, args) {
  const child = spawnSync(binary, [...args, "--format", "json", "--quiet", "--no-cache"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (child.error || (child.status !== 0 && child.status !== 1)) {
    throw new Error(
      `fallow ${args.join(" ")} failed (status ${child.status}): ${child.error ?? child.stderr}`,
    );
  }
  return JSON.parse(child.stdout);
}

function findingsFor(report, rule) {
  return report.findings.filter((item) => item.rule === rule);
}

function deadCodeKey({ rule, location, details }) {
  const name =
    details.export_name ?? details.package_name ?? details.member_name ?? details.name ?? "";
  return `${rule}|${location.path ?? ""}|${name}`;
}

function deadCodeKeys(report) {
  return report.findings
    .map((item) => `${deadCodeKey(item)}|${item.location.line ?? ""}`)
    .toSorted();
}

// Compare both the identity and the severity of each finding with the CLI.
function deadCodeFindingIds(report) {
  const ids = report.findings.map((item) => {
    assert.match(item.finding_id ?? "", /^dc1:/, `no finding_id on ${deadCodeKey(item)}`);
    return `${deadCodeKey(item)}|${item.severity}|${item.finding_id}`;
  });
  const unique = new Set(ids.map((entry) => entry.slice(entry.lastIndexOf("|") + 1)));
  assert.equal(unique.size, ids.length, `duplicate finding_id in ${JSON.stringify(ids)}`);
  return ids.toSorted();
}

function cloneGroupKeys(report) {
  return findingsFor(report, "code-duplication")
    .map((group) =>
      group.details.instances
        .map((instance) => `${instance.file}:${instance.start_line}-${instance.end_line}`)
        .toSorted()
        .join(" + "),
    )
    .toSorted();
}

function healthKeys(report) {
  return report.findings
    .map((item) => `${item.rule}|${item.location.path}|${item.details.name}|${item.location.line}`)
    .toSorted();
}

console.log("Testing @fallow-cli/fallow-node...\n");

const root = makeFixture();
const validator = new Ajv({ strict: false, validateFormats: false }).compile(
  JSON.parse(readFileSync(join(napiRoot, "../../docs/output-schema.json"), "utf8")),
);
for (const kind of [
  "combined",
  "dead-code",
  "architecture",
  "duplication",
  "health",
  "flags",
  "audit",
]) {
  const fixture = join(napiRoot, "../../tests/fixtures/basic-project");
  const report =
    kind === "audit"
      ? await audit({ root: fixture, base: "HEAD" })
      : await analyze({ kind, root: fixture });
  assert.equal(report.kind, kind === "flags" ? "feature-flags" : kind);
  assert.ok(validator(report), JSON.stringify(validator.errors));
}
{
  const fixture = join(napiRoot, "../../tests/fixtures/basic-project");
  for (const kind of ["report", "brief"]) {
    const report = await audit({ root: fixture, base: "HEAD", kind });
    assert.equal(report.kind, kind === "brief" ? "audit-brief" : "audit");
    assert.ok(validator(report), JSON.stringify(validator.errors));
  }
}
{
  const fixture = join(napiRoot, "../../tests/fixtures/security-client-server-leak");
  const file = "src/direct-client.tsx";
  const options = { root: fixture, noCache: true, files: [file], failOnFindings: true };
  const full = await security(options);
  const counts = await security({ ...options, summary: true });
  assert.equal(full.findings.length, 1);
  assert.equal(full.exit_code, 1);
  assert.equal(counts.summary.security_findings, full.findings.length);
  assert.equal("findings" in counts, false);
  assert.deepEqual(counts.gate_outcomes, full.gate_outcomes);
  assert.equal(counts.exit_code, full.exit_code);
  const advisory = await security({ ...options, reportOnly: true });
  assert.deepEqual(advisory.gate_outcomes["security-advisory"], {
    status: "fail",
    enforced: false,
  });
  assert.equal(advisory.exit_code, 0);
  const defaults = await project({ root: fixture });
  assert.equal(defaults.kind, "project-info");
  const info = await project({ root: fixture, sections: ["files"] });
  assert.equal(info.kind, "project-info");
  assert.equal(info.file_count, info.files.length);
  assert.ok(info.files.includes(file));
  assert.equal("entry_points" in info, false);
  const entries = await project({ root: fixture, sections: ["entry_points", "plugins"] });
  assert.equal(entries.entry_point_count, entries.entry_points.length);
  assert.ok(Array.isArray(entries.plugins));
  assert.equal("files" in entries, false);
  const mixed = await project({ root: fixture, sections: ["boundaries", "files", "plugins"] });
  assert.equal(mixed.kind, "list-boundaries");
  assert.deepEqual(mixed.files, info.files);
  assert.deepEqual(mixed.plugins, entries.plugins);
  assert.equal(typeof mixed.boundaries.configured, "boolean");
  assert.equal(validator({ ...mixed, files: [42] }), false);
  const closure = await impactClosure({ root: fixture, noCache: true, file });
  assert.equal(closure.seed, file);
  for (const report of [full, counts, defaults, info, entries, mixed, closure]) {
    assert.ok(validator(report), JSON.stringify(validator.errors));
  }
  for (const key of ["files", "entryPoints", "plugins", "boundaries"]) {
    await assert.rejects(project({ [key]: true }), new RegExp(key, "u"));
  }
  await assert.rejects(project({ sections: ["entryPoints"] }), /entry_points/);
  const invalid = { name: "FallowError", code: "FALLOW_INVALID_INPUT", exitCode: 2 };
  for (const [run, args] of [
    [security, {}],
    [project, {}],
    [impactClosure, { file }],
  ]) {
    for (const key of ["noBaseline", "noPackageBaselines", "typeAware"]) {
      await assert.rejects(run({ ...args, [key]: key === "typeAware" ? {} : true }), {
        ...invalid,
        message: new RegExp(key, "u"),
      });
    }
  }
  for (const production of [true, false]) {
    await assert.rejects(security({ production }), { ...invalid, message: /production/ });
  }
  for (const option of [
    { changedSince: "HEAD" },
    { diffFile: file },
    { explain: false },
    { changedWorkspaces: "HEAD" },
    { summary: true },
  ]) {
    await assert.rejects(project(option), invalid);
    await assert.rejects(impactClosure({ file, ...option }), invalid);
  }
  await assert.rejects(project({ workspace: ["app"] }), invalid);
  await assert.rejects(security({ paths: [file] }), /paths/);
  await assert.rejects(security({ files: [" "] }), /files/);
  await assert.rejects(security({ gate: "newly-reachable" }), /changedSince/);
  await assert.rejects(impactClosure({ file, workspace: ["app"] }), {
    ...invalid,
    message: /unknown field `workspace`/u,
  });
  await assert.rejects(impactClosure({ path: file }), /file/);
  await assert.rejects(impactClosure({ file: " " }), /file/);
}
assert.equal((await analyze({ root })).kind, "combined");
for (const key of ["cycles", "boundaries", "policy"]) {
  await assert.rejects(analyze({ kind: "architecture", [key]: true }), /onlyRules/);
}
for (const options of [{ view: "brief" }, { kind: "brief", view: "report" }]) {
  await assert.rejects(audit(options), {
    code: "FALLOW_INVALID_INPUT",
    message: "Unknown parameter 'view'. Use kind.",
  });
}
await assert.rejects(audit({ failOnWarnings: false }), /failOnFindings/);
await assert.rejects(audit({ only: ["health"] }), /onlyAnalyses/);
await assert.rejects(audit({ skip: ["health"] }), /skipAnalyses/);
await assert.rejects(analyze({ kind: "dead-code", unusedFiles: true }), /onlyRules.*"unused-file"/);
await assert.rejects(analyze({ kind: "dead-code", onlyRules: ["health"] }), /onlyAnalyses/);
await assert.rejects(analyze({ onlyAnalyses: ["unused-file"] }), /onlyRules/);
await assert.rejects(analyze({ unusedFiles: true }), /onlyRules.*"unused-file"/);
await assert.rejects(analyze({ onlyAnalyses: ["helth"] }), /did you mean .health/i);
await assert.rejects(analyze({ kind: "architecture", onlyRules: ["health"] }), /onlyAnalyses/);
await assert.rejects(
  analyze({ kind: "architecture", onlyRules: ["boundary-violatio"] }),
  /boundary-violation/,
);
await assert.rejects(analyze({ kind: "dead-code", onlyRules: [], skipRules: [] }), /either/);
await assert.rejects(analyze({ kind: "duplication", onlyRules: [], skipRules: [] }), /either/);
await assert.rejects(analyze({ kind: "duplication", skipRules: ["unused-file"] }), /dead-code/);
await assert.rejects(analyze({ kind: "duplication", onlyAnalyses: ["duplication"] }), /onlyRules/);
await assert.rejects(analyze({ kind: "health", onlyAnalyses: ["health"] }), /combined/);
await assert.rejects(analyze({ kind: "dead-code", onlyRules: ["unused-fil"] }), /unused-file/);
for (const filters of [{ onlyAnalyses: ["architecture"] }, { skipAnalyses: ["dead-code"] }]) {
  const report = await analyze({ root, ...filters });
  assert.equal(report.dead_code, undefined);
  assert.ok(report.skipped.some((entry) => entry.analysis === "dead-code"));
  assert.ok(!report.skipped.some((entry) => entry.analysis === "architecture"));
  assert.equal(findingsFor(report.architecture, "circular-dependency").length, 1);
}
for (const filters of [{ onlyAnalyses: ["dead-code"] }, { skipAnalyses: ["architecture"] }]) {
  const report = await analyze({ root, ...filters });
  assert.equal(report.architecture, undefined);
  assert.ok(report.skipped.some((entry) => entry.analysis === "architecture"));
  assert.ok(!report.skipped.some((entry) => entry.analysis === "dead-code"));
  assert.ok(findingsFor(report.dead_code, "unused-export").length > 0);
}
{
  const auditRoot = makeFixture();
  writeFileSync(join(auditRoot, "src/added.ts"), "export const added = 1;\n");
  for (const [filters, present, absent] of [
    [{ onlyAnalyses: ["architecture"] }, "architecture", "dead-code"],
    [{ skipAnalyses: ["architecture"] }, "dead_code", "architecture"],
  ]) {
    const report = await audit({ root: auditRoot, base: "HEAD", ...filters });
    assert.equal(report.changed_files_count, 1);
    assert.equal(report[absent.replace("-", "_")], undefined);
    assert.ok(report[present]);
    assert.ok(report.skipped.some((entry) => entry.analysis === absent));
    assert.ok(validator(report), JSON.stringify(validator.errors));
  }
}
await assert.rejects(analyze({ kind: "duplication", minScore: 90 }), /minScore/);
for (const [run, options, message] of [
  [analyze, { kind: "health", minScore: 101 }, /minScore/],
  [analyze, { kind: "health", minScore: Number.NaN }, /minScore/],
  [analyze, { kind: "health", maxCrap: Number.POSITIVE_INFINITY }, /maxCrap/],
  [analyze, { kind: "health", maxCrap: -1 }, /maxCrap/],
  [audit, { maxCrap: -1 }, /maxCrap/],
  [analyze, { kind: "duplication", threshold: Number.NaN }, /threshold/],
  [analyze, { kind: "duplication", minOccurrences: 1 }, /minOccurrences/],
  [analyze, { kind: "dead-code", tolerance: "zz-bogus" }, /tolerance/],
  [analyze, { typeAware: { projects: [Number.NaN] } }, /typeAware\.projects\[0\]/],
]) {
  await assert.rejects(run({ root, ...options }), {
    name: "FallowError",
    code: "FALLOW_INVALID_INPUT",
    exitCode: 2,
    message,
  });
}
{
  // A getter can give another value for each read, so the loader reads it once.
  const values = [10, Number.NaN];
  let reads = 0;
  const report = await analyze({
    root,
    kind: "health",
    get maxCrap() {
      reads += 1;
      return values.shift();
    },
  });
  assert.equal(report.kind, "health");
  assert.equal(reads, 1);
  const inherited = Object.create({ maxCrap: Number.NaN }, {});
  Object.assign(inherited, { root, kind: "health" });
  await assert.rejects(analyze(inherited), { code: "FALLOW_INVALID_INPUT", message: /maxCrap/ });
  const cyclic = { root, kind: "health" };
  cyclic.typeAware = cyclic;
  await assert.rejects(analyze(cyclic), { name: "FallowError", exitCode: 2 });
}
{
  // Class getters and non-enumerable properties must be read, while methods stay ignored.
  let rootReads = 0;
  class Options {
    get root() {
      rootReads += 1;
      return root;
    }
    describe() {
      return "options";
    }
  }
  class HealthOptions extends Options {
    get kind() {
      return "health";
    }
  }
  const report = await analyze(new HealthOptions());
  assert.equal(report.kind, "health");
  assert.equal(rootReads, 1);

  const hidden = { root, kind: "health" };
  Object.defineProperty(hidden, "maxCrap", { value: Number.NaN, enumerable: false });
  await assert.rejects(analyze(hidden), {
    name: "FallowError",
    code: "FALLOW_INVALID_INPUT",
    exitCode: 2,
    message: /maxCrap/,
  });

  class ExtraGetterOptions extends HealthOptions {
    get label() {
      return "extra";
    }
  }
  await assert.rejects(analyze(new ExtraGetterOptions()), {
    name: "FallowError",
    code: "FALLOW_INVALID_INPUT",
    exitCode: 2,
    message: /label/,
  });

  class EmptyOptions {
    describe() {
      return "empty";
    }
  }
  class SetterOnlyOptions {
    set label(_value) {}
  }
  const enumerableSetterOnly = Object.create(SetterOnlyOptions.prototype);
  Object.defineProperty(enumerableSetterOnly, "root", {
    set() {},
    enumerable: true,
  });
  for (const unreadable of [
    Promise.resolve({}),
    new Date(),
    new EmptyOptions(),
    new SetterOnlyOptions(),
    enumerableSetterOnly,
  ]) {
    await assert.rejects(analyze(unreadable), {
      name: "FallowError",
      code: "FALLOW_INVALID_INPUT",
      exitCode: 2,
      message: /no option that fallow can read/,
    });
  }

  const withEnumerableMethod = await analyze({
    root,
    kind: "health",
    describe() {
      return "plain";
    },
  });
  assert.equal(withEnumerableMethod.kind, "health");

  class ShadowedMethodOptions extends ExtraGetterOptions {
    label() {
      return "method-shadows-getter";
    }
  }
  const shadowed = await analyze(new ShadowedMethodOptions());
  assert.equal(shadowed.kind, "health");

  const nullProtoWithHelper = Object.create(null);
  nullProtoWithHelper.isPrototypeOf = () => false;
  Object.defineProperty(nullProtoWithHelper, "root", { value: root, enumerable: false });
  Object.defineProperty(nullProtoWithHelper, "kind", { value: "health", enumerable: false });
  const nullProtoReport = await analyze(nullProtoWithHelper);
  assert.equal(nullProtoReport.kind, "health");

  for (const thrown of [null, "getter failed"]) {
    const throwingOptions = {
      get root() {
        throw thrown;
      },
    };
    await assert.rejects(analyze(throwingOptions), {
      name: "FallowError",
      code: "FALLOW_INVALID_INPUT",
      exitCode: 2,
      message: new RegExp(String(thrown)),
    });
  }
}
await assert.rejects(analyze({ kind: "health", failOnRegression: true }), /failOnRegression/);
const selected = await analyze({ root, onlyAnalyses: ["duplication"] });
assert.equal(selected.health, undefined);
assert.ok(selected.duplication.stats);
await assert.rejects(analyze({ kind: "flags", minLines: 1 }), { name: "FallowError", exitCode: 2 });
await assert.rejects(audit({ root, onlyRules: ["dead-code"] }), {
  name: "FallowError",
  exitCode: 2,
});
for (const kind of ["combined", "dead-code", "architecture", "duplication", "health", "flags"]) {
  await assert.rejects(
    analyze({ kind, findingsGate: false, failOnFindings: true }),
    /findingsGate/,
  );
}
await assert.rejects(audit({ findingsGate: false, failOnFindings: true }), /findingsGate/);
for (const [run, options, message] of [
  [analyze, { kind: "flags", failOnFindings: true }, /^failOnFindings is not valid with/u],
  [analyze, { kind: "flags", findingsGate: false }, /^Use `findingsGate: false` with dead-code/u],
  [analyze, { kind: "flags", diffFile: "x.diff" }, /^`fallow flags` does not read `diffFile`/u],
  [audit, { noPackageBaselines: true }, /^`fallow audit` does not read `noPackageBaselines`/u],
  [
    audit,
    { kind: "brief", onlyAnalyses: ["health"] },
    /^`fallow audit --brief` does not read `onlyAnalyses`/u,
  ],
  [
    guard,
    { files: ["src/index.ts"], changedSince: "no-such-ref" },
    /^`fallow guard` does not read `changedSince`/u,
  ],
  [
    inspect,
    { target: { type: "file", file: "src/index.ts" }, explain: true },
    /^`fallow inspect` does not read `explain`/u,
  ],
  [analyze, { kind: "health", group: "src" }, /^Parameter 'group' requires 'groupBy'\.$/u],
]) {
  await assert.rejects(run({ root, ...options }), {
    name: "FallowError",
    code: "FALLOW_INVALID_INPUT",
    exitCode: 2,
    message,
  });
}
assert.equal(
  (await analyze({ root, kind: "flags", findingsGate: true, failOnFindings: false })).kind,
  "feature-flags",
);
const severityFloor = await analyze({
  root,
  kind: "health",
  findingsGate: false,
  minSeverity: "high",
});
assert.equal(severityFloor.gate_outcomes["health-min-severity"].enforced, true);
const clones = await analyze({
  root: join(napiRoot, "../../tests/fixtures/duplicate-code"),
  kind: "duplication",
  failOnFindings: true,
});
assert.equal(clones.gate_outcomes["duplication-findings"].enforced, true);
assert.equal(clones.exit_code, 1);
const gated = await analyze({
  findingsGate: false,
  root: join(napiRoot, "../../tests/fixtures/duplicate-code"),
  kind: "duplication",
  threshold: 0,
});
assert.equal(gated.exit_code, 1);
assert.equal(gated.gate_outcomes["duplication-threshold"].status, "fail");
for (const option of [
  { runtimeCoverage: "v8" },
  { minInvocationsHot: 5 },
  { minObservationVolume: 5 },
  { lowTrafficThreshold: 0.1 },
]) {
  for (const [run, options, command] of [
    [analyze, { kind: "health" }, "health"],
    [audit, {}, "audit"],
  ]) {
    await assert.rejects(run({ root, ...options, ...option }), {
      name: "FallowError",
      code: "FALLOW_INVALID_INPUT",
      exitCode: 2,
      message: `The Node API does not support ${Object.keys(option)[0]}. Run \`fallow ${command} --runtime-coverage <path> --format json --quiet\` instead.`,
    });
  }
}

const serviceDiff = join(root, "service.diff");
writeFileSync(
  serviceDiff,
  [
    "diff --git a/src/application/service.ts b/src/application/service.ts",
    "--- a/src/application/service.ts",
    "+++ b/src/application/service.ts",
    "@@ -1,4 +1,5 @@",
    " export function usedThing() {",
    "   return 'ok';",
    " }",
    " ",
    "+export const unusedThing = 42;",
    "",
  ].join("\n"),
);

{
  const report = await analyze({ kind: "dead-code", root, explain: true });
  assert.equal(report.kind, "dead-code");
  assert.equal(report.schema_version, 1);
  assert.equal(report.protocol_version, 1);
  assert.ok(report._meta);
  assert.ok(
    findingsFor(report, "unused-export").some((item) => item.details.export_name === "unusedThing"),
  );
  console.log("  [PASS] analyze dead-code");
}

const depsRoot = mkdtempSync(join(tmpdir(), "fallow-node-deps-"));
try {
  cpSync(join(napiRoot, "../../tests/fixtures/type-only-deps"), depsRoot, { recursive: true });
  const options = { root: depsRoot, production: true, noCache: true };
  const unused = await analyze({ kind: "dead-code", ...options, onlyRules: ["unused-deps"] });
  assert.equal(unused.total_findings, 0);
  assert.equal(unused.misplaced_dependencies_hidden, 1);
  const misplaced = await analyze({ kind: "dead-code", ...options, onlyRules: ["misplaced-deps"] });
  assert.deepEqual(
    misplaced.findings.map((row) => row.rule),
    ["type-only-dependency"],
  );
  assert.equal(misplaced.misplaced_dependencies_hidden, undefined);
  const skipped = await analyze({ kind: "dead-code", ...options, skipRules: ["misplaced-deps"] });
  assert.equal(skipped.total_findings, 0);
  assert.equal(skipped.misplaced_dependencies_hidden, 1);
  const empty = await analyze({ kind: "dead-code", ...options, onlyRules: [] });
  assert.equal(empty.total_findings, 0);
} finally {
  rmSync(depsRoot, { recursive: true, force: true });
}

{
  const report = await analyze({
    kind: "dead-code",
    root,
    diffFile: serviceDiff,
    onlyRules: ["unused-export"],
    threads: 2,
  });
  assert.deepEqual(
    findingsFor(report, "unused-export").map((item) => item.details.export_name),
    ["unusedThing"],
  );
  console.log("  [PASS] analyze dead-code diffFile");
}

{
  const repo = mkdtempSync(join(tmpdir(), "fallow-node-nested-diff-"));
  const nestedRoot = join(repo, "packages", "web");
  try {
    mkdirSync(join(nestedRoot, "src"), { recursive: true });
    writeFileSync(
      join(nestedRoot, "package.json"),
      JSON.stringify({ name: "web", main: "src/index.ts" }),
    );
    writeFileSync(join(nestedRoot, "src", "index.ts"), "import './a';\nimport './b';\n");
    writeFileSync(join(nestedRoot, "src", "a.ts"), "export const deadA = 1;\n");
    writeFileSync(join(nestedRoot, "src", "b.ts"), "export const deadB = 2;\n");
    execFileSync("git", ["init", "-q"], { cwd: repo, stdio: "ignore" });
    const options = { root: nestedRoot, noCache: true, onlyRules: ["unused-export"] };
    const full = await analyze({ kind: "dead-code", ...options });
    assert.deepEqual(
      findingsFor(full, "unused-export").map((item) => item.details.export_name),
      ["deadA", "deadB"],
    );
    assert.equal(full.request_outcomes?.["diff-filter"], undefined);
    writeFileSync(
      join(nestedRoot, "input.diff"),
      [
        "diff --git a/packages/web/src/a.ts b/packages/web/src/a.ts",
        "--- a/packages/web/src/a.ts",
        "+++ b/packages/web/src/a.ts",
        "@@ -0,0 +1 @@",
        "+export const deadA = 1;",
        "",
      ].join("\n"),
    );
    const scoped = await analyze({ kind: "dead-code", ...options, diffFile: "input.diff" });
    assert.deepEqual(
      findingsFor(scoped, "unused-export").map((item) => [
        item.location.path,
        item.details.export_name,
      ]),
      [["src/a.ts", "deadA"]],
    );
    assert.equal(scoped.request_outcomes["diff-filter"].status, "applied");
    assert.equal(scoped.request_outcomes["diff-filter"].requested, "diffFile input.diff");
    assert.equal(scoped.request_outcomes["diff-filter"].scope_size, 1);
    console.log("  [PASS] analyze dead-code repository-relative diffFile under a nested root");
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
}

{
  const report = await analyze({ kind: "architecture", onlyRules: ["cycles"], root });
  assert.equal(report.summary.circular_dependencies, 1);
  assert.equal(report.summary.total_findings, 1);
  assert.equal(findingsFor(report, "boundary-violation").length, 0);
  assert.equal("unused_files" in report.summary, false);
  const deadCode = await analyze({ kind: "dead-code", root });
  assert.equal("circular_dependencies" in deadCode.summary, false);
  console.log("  [PASS] analyze architecture");
}

{
  const report = await analyze({ kind: "architecture", onlyRules: ["boundaries"], root });
  assert.equal(report.summary.boundary_violations, 1);
  assert.equal(report.summary.total_findings, 1);
  assert.equal(findingsFor(report, "circular-dependency").length, 0);
  console.log("  [PASS] analyze architecture");
}

{
  const report = await analyze({ kind: "architecture", root });
  assert.equal(report.kind, "architecture");
  assert.equal(report.schema_version, 1);
  assert.equal(findingsFor(report, "circular-dependency").length, 1);
  assert.equal(findingsFor(report, "boundary-violation").length, 1);
  assert.equal(findingsFor(report, "unused-export").length, 0);
  const cycles = await analyze({ kind: "architecture", onlyRules: ["cycles"], root });
  const boundaries = await analyze({ kind: "architecture", onlyRules: ["boundaries"], root });
  assert.deepEqual(
    findingsFor(report, "circular-dependency").map((item) => item.finding_id),
    findingsFor(cycles, "circular-dependency").map((item) => item.finding_id),
  );
  assert.deepEqual(
    findingsFor(report, "boundary-violation").map((item) => item.finding_id),
    findingsFor(boundaries, "boundary-violation").map((item) => item.finding_id),
  );
  for (const [filters, expected] of [
    [{ onlyRules: ["re-export-cycle"] }, []],
    [{ onlyRules: [] }, []],
    [{ skipRules: ["re-export-cycle"] }, report.findings],
    [{ skipRules: [] }, report.findings],
  ]) {
    const filtered = await analyze({ kind: "architecture", root, ...filters });
    assert.deepEqual(filtered.findings, expected);
  }
  const onlyCycles = await analyze({
    kind: "architecture",
    root,
    skipRules: ["boundaries"],
  });
  assert.equal(findingsFor(onlyCycles, "boundary-violation").length, 0);
  assert.equal(findingsFor(onlyCycles, "circular-dependency").length, 1);
  console.log("  [PASS] analyze architecture");
}

{
  const report = await analyze({
    kind: "duplication",
    root,
    mode: "exact",
    minTokens: 10,
    minLines: 3,
  });
  assert.ok(findingsFor(report, "code-duplication").length >= 1);
  for (const [mode, replacement] of [
    ["strict", "exact"],
    ["mild", "exact"],
    ["weak", "exact with normalization.ignoreStringValues: true"],
    ["semantic", "loose (set normalization.consistentIdentifiers: false to keep v3 matches)"],
  ]) {
    await assert.rejects(
      () => analyze({ kind: "duplication", root, mode }),
      (err) => err.message.includes(`mode '${mode}' was removed in v4. Use ${replacement}.`),
      `expected removed mode ${mode} to fail with exact replacement`,
    );
  }
  console.log("  [PASS] analyze duplication");
}

{
  const report = await analyze({ kind: "flags", root, top: 1 });
  assert.equal(report.kind, "feature-flags");
  assert.equal(report.total_flags, 1);
  assert.equal(report.feature_flags.length, 1);
  assert.equal(report.feature_flags[0].flag_name, "FEATURE_ALPHA");
  console.log("  [PASS] analyze flags");
}

{
  const report = await analyze({
    kind: "health",
    root,
    complexity: true,
    score: true,
    maxCyclomatic: 1,
    sort: "cyclomatic",
  });
  assert.ok(report.findings.length >= 1);
  assert.ok(report.health_score);
  console.log("  [PASS] analyze health");
}

{
  const report = await analyze({
    kind: "health",
    root,
    score: true,
    targets: true,
    effort: "low",
    ownership: true,
    ownershipEmails: "handle",
  });
  assert.ok(report.health_score);
  console.log("  [PASS] analyze health");
}

{
  let error = null;
  try {
    await analyze({ kind: "dead-code", root: join(root, "missing-root") });
  } catch (caught) {
    error = caught;
  }
  assert.ok(error);
  assert.equal(error.name, "FallowError");
  assert.equal(error.exitCode, 2);
  assert.equal(error.code, "FALLOW_INVALID_ROOT");
  assert.equal(error.context, "analysis.root");
  assert.match(error.message, /invalid root path/);
  console.log("  [PASS] structured errors");
}

{
  const child = runPanicBoundaryChild();
  assert.equal(child.status, 0, child.stderr);
  const hasHook = addonHasPanicHook();
  assert.match(child.stdout, hasHook ? /CAUGHT:FALLOW_PANIC:FallowError/ : /NO_PANIC/);
  console.log(`  [PASS] panic boundary (${hasHook ? "panic" : "release build without the hook"})`);
}

{
  const matching = runLoaderCompanionFixture("3.8.0");
  assert.equal(matching.status, 0, matching.stderr);
  const matchingCommand = JSON.parse(matching.stdout);
  if (process.platform === "win32") {
    assert.equal(matchingCommand.binary, process.execPath);
    assert.match(matchingCommand.script, /fallow-type-aware\.mjs$/);
  } else {
    assert.match(matchingCommand.binary, /fallow-type-aware\.mjs$/);
    assert.equal(matchingCommand.script, null);
  }
  assert.equal(matchingCommand.source, "npm-wrapper");

  const mismatched = runLoaderCompanionFixture("3.7.0");
  assert.equal(mismatched.status, 0, mismatched.stderr);
  assert.deepEqual(JSON.parse(mismatched.stdout), { binary: null, script: null, source: null });

  const hijacked = runLoaderCompanionFixture("3.8.0", { hijackViaNodePath: true });
  assert.equal(hijacked.status, 0, hijacked.stderr);
  assert.deepEqual(JSON.parse(hijacked.stdout), { binary: null, script: null, source: null });

  const globalStore = runLoaderGlobalStoreFixture();
  assert.equal(globalStore.status, 0, globalStore.stderr);
  const gvsCommand = JSON.parse(globalStore.stdout);
  assert.equal(gvsCommand.source, "npm-wrapper");
  assert.match(
    process.platform === "win32" ? gvsCommand.script : gvsCommand.binary,
    /fallow-type-aware\.mjs$/,
  );

  const launchRoot = mkdtempSync(join(tmpdir(), "fallow-node-sidecar-launch-"));
  const launchScript = join(launchRoot, "sidecar.mjs");
  writeFileSync(launchScript, "process.stdout.write('launched');\n");
  const windowsCommand = typeAwareCommand(launchScript, {
    platform: "win32",
    execPath: process.execPath,
  });
  const launched = spawnSync(windowsCommand.binary, [windowsCommand.script], {
    encoding: "utf8",
  });
  rmSync(launchRoot, { recursive: true, force: true });
  assert.equal(launched.status, 0, launched.stderr);
  assert.equal(launched.stdout, "launched");
  const bunCommand = typeAwareCommand(launchScript, {
    platform: "win32",
    execPath: "C:\\Bun\\bin\\bun.exe",
    bunVersion: "1.4.5",
    pathValue: "C:\\Temp\\bun-node-1a2b;C:\\Program Files\\nodejs",
    realpath: (file) => file,
  });
  assert.equal(bunCommand.binary, "C:\\Program Files\\nodejs\\node.exe");
  console.log("  [PASS] type-aware companion loader");
}

{
  const { child: failedVerification, scriptExecuted } = runSimilarCodeVerificationFailureFixture();
  assert.equal(scriptExecuted, false, "companion scripts must never execute");
  assert.equal(failedVerification.status, 0, failedVerification.stderr);
  assert.deepEqual(JSON.parse(failedVerification.stdout), {
    name: "FallowError",
    code: "FALLOW_SIMILAR_CODE_PROVIDER_NOT_READY",
    exitCode: 3,
    causeCode: "digest-missing",
  });
  console.log("  [PASS] similar-code companion verification errors");
}

{
  const adversarialRoot = makeAdversarialFixture();
  let error = null;
  try {
    const report = await analyze({ kind: "dead-code", root: adversarialRoot });
    assert.equal(report.kind, "dead-code");
  } catch (caught) {
    error = caught;
  }
  if (error) {
    assert.equal(error.name, "FallowError");
    assert.equal(typeof error.exitCode, "number");
  }
  console.log("  [PASS] adversarial input stays structured");
}

{
  const parityRoot = makeParityFixture();
  const binary = buildBinary("fallow");
  await checkAuditBudget(binary, buildBinary("fallow-mcp"), runCli);
  await checkStatePaths(binary);
  const scopes = [
    { label: "no scope", napi: {}, cli: [] },
    {
      label: "workspace @parity/a",
      napi: { workspace: ["@parity/a"] },
      cli: ["--workspace", "@parity/a"],
    },
    {
      label: "deprecated exports filter",
      napi: { onlyRules: ["deprecated-export-in-use"] },
      cli: ["--only-rules", "deprecated-export-in-use"],
      deadCodeOnly: true,
    },
  ];
  const expected = {
    "no scope": {
      deadCode: [
        "deprecated-export-in-use|packages/a/src/util.ts|helper|",
        "unused-dependency|packages/a/package.json|left-pad|",
        "unused-export|packages/a/src/util.ts|unusedHelper|",
        "unused-export|packages/b/src/complex.ts|unusedInB|",
        "unused-file|packages/a/src/orphan.ts||",
      ],
      health: [
        "high-cognitive-complexity|packages/b/src/complex.ts|classify|",
        "high-crap-score|packages/b/src/complex.ts|classify|",
      ],
    },
    "workspace @parity/a": {
      deadCode: [
        "deprecated-export-in-use|packages/a/src/util.ts|helper|",
        "unused-dependency|packages/a/package.json|left-pad|",
        "unused-export|packages/a/src/util.ts|unusedHelper|",
        "unused-file|packages/a/src/orphan.ts||",
      ],
      health: [],
    },
    "deprecated exports filter": {
      deadCode: ["deprecated-export-in-use|packages/a/src/util.ts|helper|"],
    },
  };
  const wholeCloneGroup = ["packages/a/src/sum.ts:1-12 + packages/b/src/sum.ts:1-12"];

  const health = { kind: "health", root: parityRoot, noCache: true };
  assert.deepEqual(
    (await analyze({ ...health, onlyRules: ["high-crap-score"] })).findings.map((row) => row.rule),
    ["high-crap-score"],
  );
  assert.deepEqual((await analyze({ ...health, skipRules: ["complexity"] })).findings, []);
  await assert.rejects(analyze({ ...health, onlyRules: [], skipRules: [] }), /either/);

  for (const scope of scopes) {
    const options = { root: parityRoot, noCache: true, ...scope.napi };
    const deadCodeReports = [
      await analyze({ kind: "dead-code", ...options }),
      runCli(binary, parityRoot, ["dead-code", ...scope.cli]),
    ];
    assert.equal(deadCodeReports[0].exit_code, deadCodeReports[1].exit_code, scope.label);
    for (const report of deadCodeReports) {
      assert.ok(Number.isInteger(report.exit_code));
      assert.deepEqual(
        findingsFor(report, "deprecated-export-in-use").map((item) => item.severity),
        ["warn"],
      );
    }
    const deadCode = deadCodeReports.map(deadCodeKeys);
    assert.deepEqual(
      deadCodeFindingIds(deadCodeReports[0]),
      deadCodeFindingIds(deadCodeReports[1]),
      `NAPI and CLI finding ids differ (${scope.label})`,
    );
    const want = expected[scope.label];
    if (scope.deadCodeOnly) {
      assert.deepEqual(deadCode[0], deadCode[1], `NAPI and CLI deadCode differ (${scope.label})`);
      assert.deepEqual(
        deadCode[0].map((key) => key.slice(0, key.lastIndexOf("|") + 1)),
        want.deadCode,
        `dead-code (${scope.label})`,
      );
      continue;
    }
    const surfaces = {
      deadCode,
      clones: [
        cloneGroupKeys(await analyze({ kind: "duplication", ...options })),
        cloneGroupKeys(runCli(binary, parityRoot, ["duplication", ...scope.cli])),
      ],
      health: [
        healthKeys(await analyze({ kind: "health", ...options })),
        healthKeys(runCli(binary, parityRoot, ["health", ...scope.cli])),
      ],
    };
    for (const [analysis, [napiKeys, cliKeys]] of Object.entries(surfaces)) {
      assert.deepEqual(napiKeys, cliKeys, `NAPI and CLI ${analysis} differ (${scope.label})`);
    }
    // The fixture findings must be present, so two empty reports cannot pass.
    for (const key of want.deadCode) {
      assert.ok(
        surfaces.deadCode[0].some((actual) => actual.startsWith(key)),
        `missing dead-code finding ${key} (${scope.label})`,
      );
    }
    assert.equal(surfaces.deadCode[0].length, want.deadCode.length, `dead-code (${scope.label})`);
    // A workspace scope keeps a clone group whole when one copy is inside it.
    assert.deepEqual(surfaces.clones[0], wholeCloneGroup, `clone groups (${scope.label})`);
    assert.deepEqual(
      surfaces.health[0].map((key) => key.slice(0, key.lastIndexOf("|") + 1)),
      want.health,
      `health findings (${scope.label})`,
    );
  }
  const file = "packages/a/src/util.ts";
  const options = { root: parityRoot, noCache: true };
  for (const target of [
    { type: "file", file },
    { type: "symbol", file, exportName: "helper" },
  ]) {
    for (const [workspace, count] of [
      [undefined, 7],
      [["@parity/a"], 4],
      [["@parity/b"], 3],
    ]) {
      const report = await inspect({ ...options, target, workspace });
      assert.equal(report.evidence.complexity.data.summary.files_analyzed, count);
    }
  }
  const test = "packages/a/src/helper.test.ts";
  writeFileSync(join(parityRoot, test), "import { helper } from './util'; console.log(helper);");
  for (const production of [false, true]) {
    const closure = await impactClosure({ ...options, file, production });
    assert.equal(closure.affected_not_shown.includes(test), !production);
  }
  rmSync(parityRoot, { recursive: true, force: true });
  console.log("  [PASS] NAPI findings match the CLI");
}

const absentRoot = mkdtempSync(join(tmpdir(), "fallow-node-absent-"));
try {
  writeFileSync(
    join(absentRoot, "package.json"),
    JSON.stringify({
      name: "absent-props-fixture",
      private: true,
      dependencies: { react: "19.0.0" },
    }),
  );
  writeFileSync(join(absentRoot, ".fallowrc.json"), JSON.stringify({ entry: ["App.tsx"] }));
  writeFileSync(
    join(absentRoot, "Card.tsx"),
    "export const Card = ({highlight = false}: {highlight?: boolean}) => <div>{highlight && <b>Featured</b>}</div>;\n",
  );
  writeFileSync(
    join(absentRoot, "App.tsx"),
    "import {Card} from './Card'; export const App = () => <Card />;\n",
  );
  const defaults = await analyze({ kind: "dead-code", root: absentRoot, noCache: true });
  assert.equal(findingsFor(defaults, "absent-component-prop").length, 0);
  const enabled = await analyze({
    kind: "dead-code",
    root: absentRoot,
    noCache: true,
    onlyRules: ["absent-component-prop"],
  });
  assert.equal(findingsFor(enabled, "absent-component-prop").length, 1);
  const candidate = findingsFor(enabled, "absent-component-prop")[0];
  assert.equal(candidate.details.prop_name, "highlight");
  assert.equal(candidate.details.has_default, true);
  assert.equal(candidate.location.path, "Card.tsx");
  assert.equal(candidate.details.inspected_call_sites[0].path, "App.tsx");
  assert.ok(candidate.finding_id.includes("absent-component-prop"));
  assert.ok(candidate.actions.length > 0);
  assert.ok(candidate.actions.every((action) => action.auto_fixable === false));
  assert.equal(enabled.summary.absent_component_props, 1);
  writeFileSync(
    join(absentRoot, "App.tsx"),
    "import {Card} from './Card'; export const App = () => <Card highlight={false} />;\n",
  );
  const supplied = await analyze({
    kind: "dead-code",
    root: absentRoot,
    noCache: true,
    onlyRules: ["absent-component-prop"],
  });
  assert.equal(findingsFor(supplied, "absent-component-prop").length, 0);
  console.log("  [PASS] absent optional prop native selection and manual evidence");
} finally {
  rmSync(absentRoot, { recursive: true, force: true });
}

const constantRoot = mkdtempSync(join(tmpdir(), "fallow-node-constant-"));
try {
  writeFileSync(
    join(constantRoot, "package.json"),
    JSON.stringify({ name: "constant-parameter-fixture", private: true }),
  );
  writeFileSync(join(constantRoot, ".fallowrc.json"), JSON.stringify({ entry: ["main.ts"] }));
  writeFileSync(
    join(constantRoot, "format.ts"),
    "export function format(value: number, compact: boolean) { return compact ? String(value) : value.toFixed(2); }\n",
  );
  writeFileSync(
    join(constantRoot, "main.ts"),
    "import { format } from './format';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n",
  );
  const defaults = await analyze({ kind: "dead-code", root: constantRoot, noCache: true });
  assert.equal(findingsFor(defaults, "constant-parameter").length, 0);
  const enabled = await analyze({
    kind: "dead-code",
    root: constantRoot,
    noCache: true,
    onlyRules: ["constant-parameter"],
  });
  assert.equal(findingsFor(enabled, "constant-parameter").length, 1);
  const finding = findingsFor(enabled, "constant-parameter")[0];
  assert.equal(finding.details.parameter_name, "compact");
  assert.equal(finding.details.reason, "identical-argument");
  assert.equal(finding.details.value.text, "true");
  assert.equal(finding.details.call_site_count, 3);
  assert.equal(finding.location.path, "format.ts");
  assert.ok(finding.finding_id.includes("constant-parameter"));
  assert.ok(finding.actions.every((action) => action.auto_fixable === false));
  assert.equal(enabled.summary.constant_parameters, 1);
  console.log("  [PASS] constant parameter native selection");
} finally {
  rmSync(constantRoot, { recursive: true, force: true });
}

console.log("\nAll tests passed.");
