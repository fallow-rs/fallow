import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test, { describe } from "node:test";

import { makeTempDir } from "./lib/temp-dir.mjs";
import { ProjectTree, Rng, removeInside } from "./lib/warm-parity-project.mjs";

const SCRIPT = resolve(dirname(fileURLToPath(import.meta.url)), "warm-parity.mjs");

const createScratch = () => realpathSync(makeTempDir("warm-parity-test-"));

const writeTree = (root, files) => {
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), content);
  }
};

/** Prepare the project copies, and run no sequence. No step starts `--bin`. */
const prepare = (work, project, env = {}) =>
  spawnSync(
    process.execPath,
    [
      SCRIPT,
      "--bin",
      process.execPath,
      "--jobs",
      "1",
      "--sequences",
      "0",
      "--work",
      work,
      "--project",
      project,
    ],
    { encoding: "utf8", env: { ...process.env, ...env } },
  );

const PROJECT = {
  ".fallow/canary": "keep\n",
  ".git/canary": "keep\n",
  "package.json": "{}\n",
  "src/index.ts": "export const a = 1;\n",
};

test("a link as --project keeps the folders of the original project", () => {
  const scratch = createScratch();
  writeTree(join(scratch, "original"), PROJECT);
  symlinkSync(join(scratch, "original"), join(scratch, "link"));

  const result = prepare(join(scratch, "work"), join(scratch, "link"));

  assert.equal(result.status, 0, result.stderr);
  assert.ok(existsSync(join(scratch, "original/.git/canary")));
  assert.ok(existsSync(join(scratch, "original/.fallow/canary")));
  assert.deepEqual(readdirSync(join(scratch, "original")).toSorted(), [
    ".fallow",
    ".git",
    "package.json",
    "src",
  ]);
});

test("a link in the work folder keeps the folder that it points at", () => {
  const scratch = createScratch();
  writeTree(scratch, { "outside/0/canary": "keep\n" });
  mkdirSync(join(scratch, "work"));
  symlinkSync(join(scratch, "outside"), join(scratch, "work/monorepo"));

  const result = prepare(join(scratch, "work"), "monorepo");

  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(readdirSync(join(scratch, "outside/0")), ["canary"]);
});

test("a link as --work is refused", () => {
  const scratch = createScratch();
  writeTree(scratch, { "outside/monorepo/0/canary": "keep\n" });
  symlinkSync(join(scratch, "outside"), join(scratch, "work"));

  const result = prepare(join(scratch, "work"), "monorepo");

  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /--work .* is a symbolic link/);
  assert.ok(existsSync(join(scratch, "outside/monorepo/0/canary")));
});

test("a run leaves the other files of the work folder and removes its own", () => {
  const scratch = createScratch();
  writeTree(scratch, { "work/monorepo/0/canary": "keep\n" });

  const result = prepare(join(scratch, "work"), "monorepo");

  assert.equal(result.status, 0, result.stderr);
  assert.ok(existsSync(join(scratch, "work/monorepo/0/canary")));
  assert.deepEqual(readdirSync(join(scratch, "work")), ["monorepo"]);
});

test("a work folder inside the project is refused", () => {
  const scratch = createScratch();
  writeTree(join(scratch, "original"), PROJECT);

  const result = prepare(join(scratch, "original/work"), join(scratch, "original"));

  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /--work is inside the project/);
});

test("the git filters of the user do not run on the project copy", () => {
  const scratch = createScratch();
  writeTree(scratch, {
    "home/.gitconfig": `[filter "canary"]\n\tclean = "tee -a ${join(scratch, "filter-ran")}"\n`,
    "original/.gitattributes": "index.ts filter=canary\n",
    "original/index.ts": "export const a = 1;\n",
  });

  const result = prepare(join(scratch, "work"), join(scratch, "original"), {
    HOME: join(scratch, "home"),
  });

  assert.equal(result.status, 0, result.stderr);
  assert.equal(existsSync(join(scratch, "filter-ran")), false);
});

test("removeInside refuses a target that a link moves out of the folder", () => {
  const scratch = createScratch();
  writeTree(scratch, { "outside/canary": "keep\n", "scope/own": "remove\n" });
  symlinkSync(join(scratch, "outside"), join(scratch, "scope/link"));
  const scope = join(scratch, "scope");

  assert.throws(() => removeInside(scope, join(scope, "link/canary")), /outside/);
  assert.throws(() => removeInside(scope, join(scratch, "outside")), /outside/);
  assert.throws(() => removeInside(scope, scope), /outside/);
  removeInside(scope, join(scope, "own"));
  removeInside(scope, join(scope, "missing/child"));
  removeInside(scope, join(scope, "link"));

  assert.deepEqual(readdirSync(scope), []);
  assert.ok(existsSync(join(scratch, "outside/canary")));
});

test("undo does not follow a link out of the project copy", () => {
  const scratch = createScratch();
  writeTree(scratch, { "outside/new.ts": "keep\n", "scope/project/package.json": "{}\n" });
  const tree = new ProjectTree(join(scratch, "scope"));
  assert.ok(tree.write("src/new.ts", "export {};\n"));
  rmSync(tree.path("src"), { recursive: true });
  symlinkSync(join(scratch, "outside"), tree.path("src"));

  assert.throws(() => tree.undo(), /outside/);
  assert.ok(existsSync(join(scratch, "outside/new.ts")));
});

test("a same-size edit keeps the nanoseconds of the modification time", () => {
  const scratch = createScratch();
  writeTree(scratch, { "project/a.ts": "export const a = 1;\n" });
  const tree = new ProjectTree(scratch);
  const modified = () => statSync(tree.path("a.ts"), { bigint: true }).mtimeNs;
  // A whole millisecond would pass without the nanoseconds.
  while (modified() % 1_000_000n === 0n) writeFileSync(tree.path("a.ts"), "export const a = 1;\n");
  const before = modified();

  assert.ok(tree.write("a.ts", "export const b = 1;\n", { keepTimes: true }));

  assert.equal(modified(), before);
  assert.equal(tree.read("a.ts"), "export const b = 1;\n");
});

/**
 * A stand-in for fallow, so a test can choose what a warm and a cold run give.
 * `body` sets `report`, `code`, `performance` and `stderr`. It reads `args`, `warm`,
 * `root`, and `cached`, the cache file of the last warm run.
 */
const fakeFallow = (scratch, body) => {
  const path = join(scratch, "fallow");
  writeFileSync(
    path,
    `#!/usr/bin/env node
const { existsSync, mkdirSync, readFileSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");
const args = process.argv.slice(2);
const warm = !args.includes("--no-cache");
const root = args.includes("--root") ? args[args.indexOf("--root") + 1] : process.cwd();
const file = join(process.env.FALLOW_CACHE_DIR, "parse-cache.bin");
const cached = warm && existsSync(file) ? readFileSync(file, "utf8") : null;
const content = root + "#".repeat(5000);
let report = { issues: ["a", "b"], kind: "dead-code" };
let code = 0;
let stderr = "";
let performance = { discover_files_ms: 1, cache_hits: cached === null ? 0 : 1 };
${body}
if (warm) {
  mkdirSync(process.env.FALLOW_CACHE_DIR, { recursive: true });
  writeFileSync(file, content);
}
if (args.includes("--performance"))
  stderr += JSON.stringify(performance) + "\\n";
process.stderr.write(stderr);
process.stdout.write(JSON.stringify(report));
process.exitCode = code;
`,
    { mode: 0o755 },
  );
  return path;
};

const NO_STEP = { args: ["dead-code"], steps: [{ name: "touch-source", seed: 1 }] };

/** Run one sequence with a stand-in binary. */
const replay = (scratch, body, { extra = [], sequence = NO_STEP, work = "work" } = {}) =>
  new Promise((done) => {
    writeTree(join(scratch, "original"), PROJECT);
    const child = spawn(process.execPath, [
      SCRIPT,
      "--bin",
      fakeFallow(scratch, body),
      "--jobs",
      "1",
      "--work",
      join(scratch, work),
      "--project",
      join(scratch, "original"),
      "--replay",
      JSON.stringify(sequence),
      ...extra,
    ]);
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("close", (status) => done({ status, stderr, stdout }));
  });

const ERROR_REPORT = `report = { error: true, message: "no such option" }; code = 2;`;

describe("runs with a stand-in binary", { concurrency: true }, () => {
  test("equal reports from a used cache pass", async () => {
    const result = await replay(createScratch(), "");

    assert.equal(result.status, 0, result.stdout + result.stderr);
  });

  test("an equal error in each run is a failure", async () => {
    const result = await replay(createScratch(), ERROR_REPORT);

    assert.equal(result.status, 1, result.stdout + result.stderr);
    assert.match(result.stdout, /INVALID RUN[\s\S]*no such option/);
  });

  test("an equal crash after a step is a failure", async () => {
    const body = `
      if (!existsSync(join(root, "src/index.ts"))) {
        process.stderr.write("panicked");
        process.exit(101);
      }`;
    const sequence = { args: ["dead-code"], steps: [{ name: "delete-source", seed: 1 }] };

    const result = await replay(createScratch(), body, { sequence });

    assert.equal(result.status, 1, result.stdout + result.stderr);
    assert.match(result.stdout, /INVALID RUN[\s\S]*exit 101: panicked/);
  });

  test("a warm run that does not use the cache is a failure", async () => {
    const result = await replay(createScratch(), "performance.cache_hits = 0;");

    assert.equal(result.status, 1, result.stdout + result.stderr);
    assert.match(result.stdout, /INVALID RUN[\s\S]*the warm run is not warm/);
  });

  test("a rejected graph cache is a failure, and a known mismatch is named", async () => {
    const reject = (reason) =>
      `if (cached) performance.graph_cache_rejection = { reason: "${reason}" };`;

    const invalid = await replay(createScratch(), reject("decode-failed"));
    const mismatch = await replay(createScratch(), reject("mode-mismatch"));

    assert.equal(invalid.status, 1, invalid.stdout + invalid.stderr);
    assert.match(invalid.stdout, /INVALID RUN[\s\S]*graph cache rejection: decode-failed/);
    assert.equal(mismatch.status, 0, mismatch.stdout + mismatch.stderr);
    assert.match(mismatch.stdout, /does not reuse the graph cache for "dead-code"/);
  });

  test("a flag step does not repeat a flag of the command", async () => {
    let seed = 0;
    // The first of the five flags of the step is `--production`.
    while (new Rng(seed).below(5) !== 0) seed += 1;
    const body = `if (args.filter((arg) => arg === "--production").length > 1) { ${ERROR_REPORT} }`;
    const sequence = { args: ["dead-code", "--production"], steps: [{ name: "flags", seed }] };

    const result = await replay(createScratch(), body, { sequence });

    assert.equal(result.status, 0, result.stdout + result.stderr);
  });

  test("--warnings reports a lost warning that names a cache folder", async () => {
    const body = `if (cached === null) stderr = "   0.03s  WARN Cannot read src/cache/config.ts\\n";`;

    const result = await replay(createScratch(), body, { extra: ["--warnings"] });

    assert.equal(result.status, 1, result.stdout + result.stderr);
    assert.match(result.stdout, /STALE in/);
  });

  test("--warnings ignores a message about the cache itself", async () => {
    const body = `if (warm) stderr = "   0.03s  WARN Graph cache is damaged\\n";`;

    const result = await replay(createScratch(), body, { extra: ["--warnings"] });

    assert.equal(result.status, 0, result.stdout + result.stderr);
  });

  test("the order of object keys is no difference, and the order of a list is", async () => {
    const keys = await replay(
      createScratch(),
      `if (cached) report = { kind: "dead-code", issues: ["a", "b"] };`,
    );
    const list = await replay(createScratch(), `if (cached) report.issues.reverse();`);

    assert.equal(keys.status, 0, keys.stdout + keys.stderr);
    assert.equal(list.status, 1, list.stdout + list.stderr);
  });

  test("--report keeps the warm and the cold report of a failure", async () => {
    const scratch = createScratch();
    const path = join(scratch, "report.json");

    await replay(scratch, `if (cached) report.issues = ["old"];`, { extra: ["--report", path] });

    const [{ failure }] = JSON.parse(readFileSync(path, "utf8")).results[0].failures;
    assert.deepEqual(failure.pair.warm.report.issues, ["old"]);
    assert.deepEqual(failure.pair.cold.report.issues, ["a", "b"]);
  });

  test("a damage step changes the same bytes for each work folder", async () => {
    const body = `if (cached !== null && cached !== content) report.issues = [];`;
    const sequence = { args: ["dead-code"], steps: [{ name: "damage-cache", seed: 7 }] };
    const damage = ({ stdout }) => stdout.match(/step damage-cache: .*/)?.[0];
    const scratch = createScratch();

    const short = await replay(scratch, body, { sequence, work: "w" });
    const long = await replay(scratch, body, { sequence, work: "a-longer-work-folder" });
    const printed = JSON.parse(short.stdout.match(/--replay '(.*)'/)[1]);
    const again = await replay(scratch, body, { sequence: printed, work: "third" });

    assert.ok(damage(short), short.stdout + short.stderr);
    assert.equal(damage(long), damage(short));
    assert.ok(printed.steps[0].damage);
    assert.equal(damage(again), damage(short));
  });
});
