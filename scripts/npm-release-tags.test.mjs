import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";

import { NPM_PACKAGES } from "../.github/scripts/publisher-auth-check.mjs";
import {
  checkBeforePublish,
  fetchDistTags,
  packageProblems,
  parseManifest,
  verifyAfterPublish,
} from "./npm-release-tags.mjs";
import { releaseChannel } from "./release-channel.mjs";

const RC = "v4.0.0-rc.1";
const rows = [
  { file: "a.tgz", name: "@fallow-cli/linux-x64-gnu" },
  { file: "b.tgz", name: "fallow" },
];

const check = ({ tag = RC, npmTag = "next", manifest = {}, tags = { latest: "3.59.1" } } = {}) =>
  checkBeforePublish(
    { tag, npmTag, rows },
    {
      readManifest: () => ({ version: tag.slice(1), ...manifest }),
      readTags: async () => tags,
    },
  );

test("the check refuses a release candidate that would move latest", async () => {
  assert.deepEqual(await check(), { "@fallow-cli/linux-x64-gnu": "3.59.1", fallow: "3.59.1" });
  await assert.rejects(check({ npmTag: "latest" }), /dist-tag must be `next`, found 'latest'/u);
  await assert.rejects(check({ npmTag: null }), /dist-tag must be `next`/u);
  await assert.rejects(check({ manifest: { tag: "latest" } }), /sets its own dist-tag/u);
  await assert.rejects(
    check({ manifest: { publishConfig: { tag: "latest" } } }),
    /sets its own dist-tag/u,
  );
  await assert.rejects(check({ tags: {} }), /no `latest` on npm/u);
  await assert.rejects(check({ tags: { latest: "4.0.0-rc.1" } }), /not a stable release/u);
});

test("a stable release keeps latest and reads no registry", async () => {
  const stable = (npmTag) =>
    checkBeforePublish(
      { tag: "v4.0.0", npmTag, rows },
      {
        readManifest: () => ({ version: "4.0.0" }),
        readTags: () => assert.fail("a stable release must not read the dist-tags"),
      },
    );
  assert.deepEqual(await stable("latest"), {});
  await assert.rejects(stable("next"), /dist-tag must be `latest`/u);
});

test("a tarball of another version is refused", () => {
  assert.match(
    packageProblems({ version: "4.0.0" }, releaseChannel(RC))[0],
    /expected 4\.0\.0-rc\.1/u,
  );
  assert.throws(() => parseManifest("\n"), /empty/u);
});

const verify = (reads, options = {}) => {
  let clock = 0;
  const queue = [...reads];
  return verifyAfterPublish(
    { tag: RC, baseline: { fallow: "3.59.1" }, ...options },
    {
      readTags: async () => (queue.length > 1 ? queue.shift() : queue[0]),
      wait: async (ms) => {
        clock += ms;
      },
      now: () => clock,
      log: () => {},
    },
  );
};

test("the verification waits for next and fails when latest moved", async () => {
  const done = { latest: "3.59.1", next: "4.0.0-rc.1" };
  assert.equal(await verify([{ latest: "3.59.1" }, done]), 1);
  await assert.rejects(
    verify([{ latest: "4.0.0-rc.1", next: "4.0.0-rc.1" }]),
    /fallow moved `latest` from 3\.59\.1 to 4\.0\.0-rc\.1/u,
  );
  await assert.rejects(verify([{ latest: "3.59.1" }]), /`next` is not 4\.0\.0-rc\.1 after 5 min/u);
  await assert.rejects(verify([done], { baseline: {} }), /names no package/u);
  await assert.rejects(verify([done], { except: ["fallow"] }), /names no package/u);
  await assert.rejects(verify([done], { tag: "v4.0.0" }), /not a release candidate/u);
});

test("the verification reads a finished package again while another one waits", async () => {
  const done = { latest: "3.59.1", next: "4.0.0-rc.1" };
  const rounds = {
    "fallow-type-aware": [done, { ...done, latest: "4.0.0-rc.1" }],
    fallow: [{ latest: "3.59.1" }, done],
  };
  await assert.rejects(
    verifyAfterPublish(
      { tag: RC, baseline: { "fallow-type-aware": "3.59.1", fallow: "3.59.1" } },
      { readTags: async (name) => rounds[name].shift(), wait: async () => {}, log: () => {} },
    ),
    /fallow-type-aware moved `latest`/u,
  );
});

test("a dist-tag read retries an error and then fails", async () => {
  let calls = 0;
  const read = (statuses) =>
    fetchDistTags("@fallow-cli/fallow-node", {
      registry: "https://registry.test",
      wait: async () => {},
      fetcher: async (url) => {
        assert.equal(url, "https://registry.test/-/package/@fallow-cli%2ffallow-node/dist-tags");
        const status = statuses[Math.min(calls, statuses.length - 1)];
        calls += 1;
        return { ok: status === 200, status, json: async () => ({ latest: "3.59.1" }) };
      },
    });
  assert.deepEqual(await read([503, 200]), { latest: "3.59.1" });
  calls = 0;
  await assert.rejects(read([503]), /cannot read the dist-tags .* HTTP 503/u);
  assert.deepEqual(await read([404]), {});
});

// The tests below run the shell of the release workflow with a fake npm.

/** Returns the `run: |` script of a named step in release.yml. */
const stepScript = (name) => {
  const lines = readFileSync(".github/workflows/release.yml", "utf8").split("\n");
  const step = lines.indexOf(`      - name: ${name}`);
  assert.notEqual(step, -1, `release.yml has no step '${name}'`);
  const start = lines.indexOf("        run: |", step) + 1;
  const length = lines
    .slice(start)
    .findIndex((line) => line !== "" && !line.startsWith("          "));
  return lines
    .slice(start, start + length)
    .map((line) => line.slice(10))
    .join("\n");
};

/**
 * A fake npm. `view` finds nothing, and a publish changes the dist-tags in the
 * state file as the registry does. FAKE_NPM_LEAK names a package that also
 * moves `latest`, and FAKE_NPM_FAIL names a package that npm refuses.
 */
const FAKE_NPM = `#!/usr/bin/env node
const { appendFileSync, readFileSync, writeFileSync } = require("node:fs");
const { spawnSync } = require("node:child_process");
const args = process.argv.slice(2);
appendFileSync(process.env.FAKE_NPM_LOG, "npm " + args.join(" ") + "\\n");
if (args[0] === "view") process.exit(1);
if (args[0] === "stage") {
  console.log("staged with id 0b6f1c2e-1111-4222-8333-944455556666");
  process.exit(0);
}
const packed = spawnSync("tar", ["-xzOf", args[1], "package/package.json"], { encoding: "utf8" });
const { name, version } = JSON.parse(packed.stdout);
if (name === process.env.FAKE_NPM_FAIL) process.exit(1);
const state = JSON.parse(readFileSync(process.env.FAKE_NPM_STATE, "utf8"));
const flag = args.indexOf("--tag");
state[name][flag === -1 ? "latest" : args[flag + 1]] = version;
if (name === process.env.FAKE_NPM_LEAK) state[name].latest = version;
writeFileSync(process.env.FAKE_NPM_STATE, JSON.stringify(state));
`;

/** The publish order of npm-prep, which npm-publish checks row by row. */
const publishOrder = () => {
  const workflow = readFileSync(".github/workflows/release.yml", "utf8");
  const names = workflow.match(/expected_names=\(([\s\S]*?)\)/u)[1];
  return [...names.matchAll(/"([^"]+)"/gu)].map((match) => match[1]);
};

/** Runs the `Publish all tarballs` step for a version. */
const runPublishStep = async (t, { version, channel, npmTag, leak = "", fail = "" }) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-npm-publish-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const names = publishOrder();
  assert.deepEqual([...names].toSorted(), [...NPM_PACKAGES].toSorted());

  mkdirSync(join(dir, "scripts"));
  mkdirSync(join(dir, "tarballs"));
  mkdirSync(join(dir, "bin"));
  for (const script of ["npm-release-tags.mjs", "release-channel.mjs"]) {
    cpSync(join("scripts", script), join(dir, "scripts", script));
  }
  const manifest = names.map((name, index) => {
    const file = `tarballs/${index}.tgz`;
    mkdirSync(join(dir, "package"), { recursive: true });
    writeFileSync(join(dir, "package", "package.json"), JSON.stringify({ name, version }));
    const packed = spawnSync("tar", ["-czf", file, "package/package.json"], { cwd: dir });
    assert.equal(packed.status, 0, String(packed.stderr));
    return `${file}\t${name}\t${version}\n`;
  });
  writeFileSync(join(dir, "tarballs", "manifest.tsv"), manifest.join(""));

  const state = join(dir, "state.json");
  writeFileSync(
    state,
    JSON.stringify(Object.fromEntries(names.map((n) => [n, { latest: "3.59.1" }]))),
  );
  writeFileSync(join(dir, "bin", "npm"), FAKE_NPM);
  chmodSync(join(dir, "bin", "npm"), 0o755);

  const server = createServer((request, response) => {
    const name = request.url.match(/^\/-\/package\/(.+)\/dist-tags$/u)?.[1] ?? "";
    const tags = JSON.parse(readFileSync(state, "utf8"))[decodeURIComponent(name)];
    response.writeHead(tags ? 200 : 404, { "content-type": "application/json" });
    response.end(JSON.stringify(tags ?? {}));
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());

  const baseline = Object.fromEntries(names.map((name) => [name, "3.59.1"]));
  const env = {
    ...process.env,
    PATH: `${join(dir, "bin")}${delimiter}${process.env.PATH}`,
    FAKE_NPM_LOG: join(dir, "npm.log"),
    FAKE_NPM_STATE: state,
    FAKE_NPM_LEAK: leak,
    FAKE_NPM_FAIL: fail,
    NPM_REGISTRY_URL: `http://127.0.0.1:${server.address().port}`,
    RELEASE_TAG: `v${version}`,
    RELEASE_CHANNEL: channel,
    NPM_TAG: npmTag,
    LATEST_BASELINE: JSON.stringify(baseline),
    GITHUB_OUTPUT: join(dir, "output"),
    GITHUB_STEP_SUMMARY: join(dir, "summary"),
  };
  const child = spawn(
    "bash",
    ["--noprofile", "--norc", "-eo", "pipefail", "-c", stepScript("Publish all tarballs")],
    { cwd: dir, env },
  );
  let output = "";
  child.stdout.on("data", (chunk) => (output += chunk));
  child.stderr.on("data", (chunk) => (output += chunk));
  const status = await new Promise((done) => child.on("close", done));
  const calls = existsSync(env.FAKE_NPM_LOG)
    ? readFileSync(env.FAKE_NPM_LOG, "utf8")
        .split("\n")
        .filter((line) => /^npm (?:stage )?publish /u.test(line))
    : [];
  return { status, output, calls, names };
};

const expectedCalls = (names, suffix) => {
  const flags = `--access public --provenance --ignore-scripts${suffix}`;
  const root = names.indexOf("fallow");
  return [
    ...names.flatMap((_, index) =>
      index === root ? [] : [`npm publish tarballs/${index}.tgz ${flags}`],
    ),
    `npm stage publish tarballs/${root}.tgz ${flags}`,
  ];
};

for (const { version, channel, npmTag, suffix } of [
  { version: "4.0.0", channel: "stable", npmTag: "latest", suffix: "" },
  { version: "4.0.0-rc.1", channel: "rc", npmTag: "next", suffix: " --tag next" },
]) {
  test(`the ${channel} publish step runs the exact npm commands for ${version}`, async (t) => {
    const { status, output, calls, names } = await runPublishStep(t, { version, channel, npmTag });
    assert.equal(status, 0, output);
    assert.deepEqual(calls, expectedCalls(names, suffix));
  });
}

test("the publish step never stages the root after a package moved latest", async (t) => {
  const { status, output, calls } = await runPublishStep(t, {
    version: "4.0.0-rc.1",
    channel: "rc",
    npmTag: "next",
    leak: "fallow-type-aware",
  });
  assert.equal(status, 1, output);
  assert.match(output, /fallow-type-aware moved `latest` from 3\.59\.1 to 4\.0\.0-rc\.1/u);
  assert.ok(calls.every((call) => !call.startsWith("npm stage")));
});

test("a failed publish still reports a package that moved latest", async (t) => {
  const { status, output, calls } = await runPublishStep(t, {
    version: "4.0.0-rc.1",
    channel: "rc",
    npmTag: "next",
    leak: "fallow-type-aware",
    fail: "@fallow-cli/fallow-node",
  });
  assert.equal(status, 1, output);
  assert.match(output, /Failed to publish @fallow-cli\/fallow-node/u);
  assert.match(output, /fallow-type-aware moved `latest`/u);
  assert.ok(calls.every((call) => !call.startsWith("npm stage")));
});

test("the publish step publishes nothing for an unknown channel and dist-tag pair", async (t) => {
  for (const [channel, npmTag] of [
    ["rc", "latest"],
    ["", ""],
  ]) {
    const run = await runPublishStep(t, { version: "4.0.0-rc.1", channel, npmTag });
    assert.equal(run.status, 1);
    assert.match(run.output, /Unknown release channel/u);
    assert.deepEqual(run.calls, []);
  }
});

test("node scripts/npm-release-tags.mjs starts and refuses latest for a candidate", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-npm-tags-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const manifest = join(dir, "manifest.tsv");
  writeFileSync(manifest, "missing.tgz\tfallow\t4.0.0-rc.1\n");
  const started = spawnSync(
    process.execPath,
    [
      "scripts/npm-release-tags.mjs",
      "check",
      "--tag",
      RC,
      "--npm-tag",
      "latest",
      "--manifest",
      manifest,
    ],
    { encoding: "utf8" },
  );
  assert.equal(started.status, 1);
  assert.match(started.stdout, /::error::v4\.0\.0-rc\.1 is a rc release/u);
});
