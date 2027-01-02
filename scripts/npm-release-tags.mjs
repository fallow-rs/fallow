// Keeps a release candidate (RC) away from the npm dist-tag `latest`.
//
// `npm install fallow` installs `latest`, so an RC that moves `latest` reaches
// each user. npm refuses to publish a prerelease version without `--tag`, but
// it accepts an explicit `--tag latest`, and a `tag` field in a package.json
// overrides `--tag`. npm fixes the dist-tag of a staged package when the
// workflow stages it: `npm stage approve` has no tag option. So the checks run
// before the first publish and again after it.
//
// Usage: node scripts/npm-release-tags.mjs check --tag <release tag>
//          --npm-tag <dist-tag> --manifest <manifest.tsv>
//   Runs before the first publish. It requires the dist-tag of the release
//   channel, and tarballs that set no dist-tag of their own. For an RC it also
//   requires a stable `latest` on each package, because the first version of a
//   package always becomes `latest`. It writes the current `latest` of each
//   package to the step output `latest_baseline` as JSON.
// Usage: node scripts/npm-release-tags.mjs verify --tag <release tag>
//          [--except <package>] [--wait-minutes 5]
//   Runs after a publish. It reads the baseline from LATEST_BASELINE and
//   requires for each package that `next` is the RC and that `latest` is the
//   baseline version.
//
// The registry reads are public and need no token.

import { spawnSync } from "node:child_process";
import { appendFileSync, readFileSync, realpathSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { parseReleaseVersion, releaseChannel } from "./release-channel.mjs";

const REGISTRY = "https://registry.npmjs.org";
const READ_ATTEMPTS = 4;
const READ_RETRY_MS = 5_000;
const FETCH_TIMEOUT_MS = 30_000;
const POLL_MS = 10_000;

/** Reads the package rows `<tarball>\t<name>\t<version>` that npm-prep wrote. */
export const parseManifest = (text) => {
  const rows = text
    .split("\n")
    .filter((line) => line !== "")
    .map((line) => {
      const [file, name, version] = line.split("\t");
      return { file, name, version };
    });
  if (rows.length === 0) throw new Error("the tarball manifest is empty");
  return rows;
};

/** The reasons why a packed package.json must not go to npm in this release. */
export const packageProblems = (manifest, release) => {
  const problems = [];
  if (manifest.version !== release.version) {
    problems.push(`has version ${manifest.version}, expected ${release.version}`);
  }
  if (manifest.tag !== undefined || manifest.publishConfig?.tag !== undefined) {
    problems.push("sets its own dist-tag in package.json, which overrides the publish command");
  }
  return problems;
};

/** Returns why `latest` cannot stay safe during an RC, or null. */
export const latestProblem = (latest) => {
  if (latest === undefined) {
    return "has no `latest` on npm, so npm would make this release candidate `latest`";
  }
  if (parseReleaseVersion(latest)?.channel !== "stable") {
    return `has \`latest\` at ${latest}, which is not a stable release`;
  }
  return null;
};

/** Decides on the dist-tags of one package after an RC publish. */
export const publishedState = (distTags, baseline, version) => {
  if (distTags.latest !== baseline) return "moved";
  return distTags.next === version ? "done" : "wait";
};

const readPackedManifest = (file) => {
  const result = spawnSync("tar", ["-xzOf", file, "package/package.json"], { encoding: "utf8" });
  if (result.status !== 0) throw new Error(`cannot read package.json from ${file}`);
  return JSON.parse(result.stdout);
};

/** Reads the dist-tags of a package. This registry endpoint has no CDN cache. */
export const fetchDistTags = async (
  name,
  { fetcher = fetch, wait = sleep, registry = process.env.NPM_REGISTRY_URL ?? REGISTRY } = {},
) => {
  const url = `${registry}/-/package/${name.replaceAll("/", "%2f")}/dist-tags`;
  for (let attempt = 1; ; attempt += 1) {
    let problem;
    try {
      const response = await fetcher(url, {
        cache: "no-store",
        signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
      });
      if (response.ok) return await response.json();
      if (response.status === 404) return {};
      problem = `HTTP ${response.status}`;
    } catch (error) {
      problem = error.message;
    }
    if (attempt === READ_ATTEMPTS) {
      throw new Error(`cannot read the dist-tags of ${name}: ${problem}`);
    }
    await wait(READ_RETRY_MS);
  }
};

/** Runs the check before the first publish. Returns the `latest` baseline. */
export const checkBeforePublish = async (
  { tag, npmTag, rows },
  { readManifest = readPackedManifest, readTags = fetchDistTags } = {},
) => {
  const release = releaseChannel(tag);
  if (npmTag !== release.npmTag) {
    throw new Error(
      `${tag} is a ${release.channel} release, so its npm dist-tag must be \`${release.npmTag}\`, found '${npmTag ?? ""}'`,
    );
  }
  const problems = rows.flatMap(({ file, name }) =>
    packageProblems(readManifest(file), release).map((problem) => `${name} ${problem}`),
  );
  const baseline = {};
  if (release.prerelease) {
    const tags = await Promise.all(rows.map(({ name }) => readTags(name)));
    rows.forEach(({ name }, index) => {
      const { latest } = tags[index];
      const problem = latestProblem(latest);
      if (problem) problems.push(`${name} ${problem}`);
      baseline[name] = latest;
    });
  }
  if (problems.length > 0) throw new Error(problems.join("\n"));
  return baseline;
};

/** Runs the check after an RC publish. Throws when `latest` moved. */
export const verifyAfterPublish = async (
  { tag, baseline, except = [], waitMinutes = 5 },
  { readTags = fetchDistTags, wait = sleep, now = Date.now, log = console.log } = {},
) => {
  const release = releaseChannel(tag);
  if (!release.prerelease) throw new Error(`${tag} is not a release candidate`);
  const names = Object.keys(baseline).filter((name) => !except.includes(name));
  if (names.length === 0) throw new Error("the `latest` baseline names no package");
  const deadline = now() + waitMinutes * 60_000;
  // Each round reads every package again: `latest` can move on one package
  // while another one still waits for `next`.
  for (;;) {
    const tags = await Promise.all(names.map((name) => readTags(name)));
    const states = tags.map((distTags, index) =>
      publishedState(distTags, baseline[names[index]], release.version),
    );
    const moved = names.flatMap((name, index) =>
      states[index] === "moved"
        ? [`${name} moved \`latest\` from ${baseline[name]} to ${tags[index].latest ?? "nothing"}`]
        : [],
    );
    if (moved.length > 0) {
      throw new Error(
        `${moved.join("\n")}\nRestore each one with \`npm dist-tag add <package>@<old version> latest\`.`,
      );
    }
    const pending = names.filter((_, index) => states[index] !== "done");
    if (pending.length === 0) return names.length;
    if (now() >= deadline) {
      throw new Error(
        `\`next\` is not ${release.version} after ${waitMinutes} min on ${pending.join(", ")}`,
      );
    }
    log(`Waiting for \`next\` on ${pending.join(", ")}`);
    await wait(POLL_MS);
  }
};

const main = async () => {
  const { positionals, values } = parseArgs({
    allowPositionals: true,
    options: {
      tag: { type: "string" },
      "npm-tag": { type: "string" },
      manifest: { type: "string" },
      except: { type: "string", multiple: true, default: [] },
      "wait-minutes": { type: "string", default: "5" },
    },
    strict: true,
  });
  if (positionals.length === 1 && positionals[0] === "check" && values.manifest) {
    const rows = parseManifest(readFileSync(values.manifest, "utf8"));
    const baseline = await checkBeforePublish({ tag: values.tag, npmTag: values["npm-tag"], rows });
    if (process.env.GITHUB_OUTPUT) {
      appendFileSync(process.env.GITHUB_OUTPUT, `latest_baseline=${JSON.stringify(baseline)}\n`);
    }
    console.log(`${rows.length} packages can publish with the dist-tag ${values["npm-tag"]}.`);
    for (const [name, latest] of Object.entries(baseline))
      console.log(`  ${name} latest ${latest}`);
    return;
  }
  if (positionals.length === 1 && positionals[0] === "verify") {
    const checked = await verifyAfterPublish({
      tag: values.tag,
      baseline: JSON.parse(process.env.LATEST_BASELINE || "{}"),
      except: values.except,
      waitMinutes: Number(values["wait-minutes"]),
    });
    console.log(`\`latest\` did not move on ${checked} packages, and \`next\` is ${values.tag}.`);
    return;
  }
  throw new Error("usage: npm-release-tags.mjs check|verify --tag <tag>, see the file header");
};

const isDirectRun = () => {
  try {
    return (
      process.argv[1] !== undefined &&
      realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
    );
  } catch {
    return false;
  }
};

if (isDirectRun()) {
  try {
    await main();
  } catch (error) {
    for (const line of error.message.split("\n")) console.log(`::error::${line}`);
    process.exitCode = 1;
  }
}
