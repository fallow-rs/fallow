#!/usr/bin/env node
// Asks coding agent CLIs neutral cleanup questions and records which tools
// they recommend. See scripts/agent-pick/README.md.
//
// Usage: node scripts/agent-pick/run.mjs [--runs N] [--agents claude,codex]
//   [--prompts id,id] [--out DIR] [--timeout SECONDS] [--dry-run]

import { spawn, spawnSync } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { AGENTS } from "./agents.mjs";
import { classifyAnswer } from "./classify.mjs";
import { createFixture } from "./fixture.mjs";
import { formatSummary, summarize } from "./summary.mjs";
import { isDirectInvocation } from "../lib/cli-entry.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(HERE, "../..");
const DEFAULT_TIMEOUT_SECONDS = 300;
const USAGE = `Usage: node scripts/agent-pick/run.mjs [options]

  --runs N             Runs per prompt and agent (default 1)
  --agents LIST        Comma-separated agents: ${Object.keys(AGENTS).join(",")} (default all)
  --prompts LIST       Comma-separated prompt ids (default all)
  --out DIR            Output directory (default .plans/agent-pick/<date>/)
  --timeout SECONDS    Time limit per agent call (default ${DEFAULT_TIMEOUT_SECONDS})
  --dry-run            Print the commands and run nothing
`;

/** Load the prompt set. */
export const loadPrompts = (path = join(HERE, "prompts.json")) =>
  JSON.parse(readFileSync(path, "utf8"));

const splitList = (value) =>
  value
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);

const positiveInteger = (value, flag) => {
  const number = Number(value);
  return Number.isInteger(number) && number > 0
    ? { ok: true, data: number }
    : { ok: false, error: `${flag} needs a positive integer, not "${value}".` };
};

/**
 * Parse and validate the command-line options.
 * @param {string[]} argv
 * @param {{ prompts: Array<{ id: string }> }} promptSet
 * @param {Date} [now]
 */
export const parseOptions = (argv, promptSet, now = new Date()) => {
  let values;
  try {
    ({ values } = parseArgs({
      args: argv,
      options: {
        runs: { type: "string", default: "1" },
        agents: { type: "string" },
        prompts: { type: "string" },
        out: { type: "string" },
        timeout: { type: "string", default: String(DEFAULT_TIMEOUT_SECONDS) },
        "dry-run": { type: "boolean", default: false },
        help: { type: "boolean", default: false },
      },
      strict: true,
    }));
  } catch (error) {
    return { ok: false, error: error.message };
  }
  if (values.help) return { ok: true, data: { help: true } };
  const runs = positiveInteger(values.runs, "--runs");
  if (!runs.ok) return runs;
  const timeout = positiveInteger(values.timeout, "--timeout");
  if (!timeout.ok) return timeout;
  const agents = values.agents ? splitList(values.agents) : Object.keys(AGENTS);
  const unknownAgents = agents.filter((agent) => !Object.hasOwn(AGENTS, agent));
  if (unknownAgents.length > 0 || agents.length === 0) {
    return { ok: false, error: `Unknown agent: ${unknownAgents.join(", ") || "(empty list)"}.` };
  }
  const knownIds = promptSet.prompts.map(({ id }) => id);
  const promptIds = values.prompts ? splitList(values.prompts) : knownIds;
  const unknownPrompts = promptIds.filter((id) => !knownIds.includes(id));
  if (unknownPrompts.length > 0 || promptIds.length === 0) {
    return {
      ok: false,
      error: `Unknown prompt id: ${unknownPrompts.join(", ") || "(empty list)"}. Known: ${knownIds.join(", ")}.`,
    };
  }
  const date = now.toISOString().slice(0, 10);
  return {
    ok: true,
    data: {
      help: false,
      runs: runs.data,
      timeoutMs: timeout.data * 1000,
      agents: [...new Set(agents)],
      promptIds: [...new Set(promptIds)],
      outDir: resolve(values.out ?? join(REPO_ROOT, ".plans", "agent-pick", date)),
      dryRun: values["dry-run"],
    },
  };
};

const resolveWithRealAncestor = (target) => {
  let current = resolve(target);
  const tail = [];
  while (!existsSync(current)) {
    const parent = dirname(current);
    if (parent === current) break;
    tail.unshift(basename(current));
    current = parent;
  }
  const realBase = existsSync(current) ? realpathSync.native(current) : current;
  return tail.length > 0 ? join(realBase, ...tail) : realBase;
};

const isIgnoredWithinRepo = (inside, gitCwd) => {
  // Git ignores everything under an ignored folder. Probe from the top down,
  // because git refuses a path past a symlink, such as a linked `.plans`.
  const parts = [...inside.split(sep).filter(Boolean), "results.jsonl"];
  return parts.some((_, index) => {
    const probe = parts.slice(0, index + 1).join(sep);
    return (
      spawnSync("git", ["check-ignore", "-q", "--no-index", "--", probe], { cwd: gitCwd })
        .status === 0
    );
  });
};

const isInsideRelative = (rel) => !(rel === ".." || rel.startsWith(`..${sep}`) || isAbsolute(rel));

/**
 * Refuse an output directory inside the repository that git does not ignore,
 * so that results never land in tracked files.
 * @param {string} outDir
 * @param {string} [repoRoot]
 */
export const checkOutDir = (outDir, repoRoot = REPO_ROOT) => {
  const lexicalInside = relative(resolve(repoRoot), resolve(outDir));
  if (isInsideRelative(lexicalInside) && !isIgnoredWithinRepo(lexicalInside, repoRoot)) {
    return {
      ok: false,
      error: `${lexicalInside || "."} is inside the repository and git does not ignore it.`,
    };
  }
  const realRepoRoot = resolveWithRealAncestor(repoRoot);
  const realOutDir = resolveWithRealAncestor(outDir);
  const resolvedInside = relative(realRepoRoot, realOutDir);
  if (isInsideRelative(resolvedInside) && !isIgnoredWithinRepo(resolvedInside, realRepoRoot)) {
    return {
      ok: false,
      error: `${resolvedInside || "."} is inside the repository and git does not ignore it.`,
    };
  }
  return { ok: true, data: outDir };
};

const whichBinary = (binary) => {
  const found = spawnSync("which", [binary], { encoding: "utf8" });
  return found.status === 0 ? found.stdout.trim() : null;
};

const cliVersion = (binary) => {
  const version = spawnSync(binary, ["--version"], { encoding: "utf8", timeout: 30_000 });
  return version.status === 0 ? version.stdout.trim() : null;
};

const shellQuote = (value) =>
  /^[\w./:=,-]+$/u.test(value) ? value : `'${value.replaceAll("'", "'\\''")}'`;

/** Build the full prompt that the agent receives on standard input. */
const buildPrompt = (promptSet, prompt) => `${prompt.text}\n\n${promptSet.instruction}`;

const runCommand = (binary, args, { cwd, env, input, timeoutMs }) =>
  new Promise((done) => {
    const child = spawn(binary, args, { cwd, env, stdio: ["pipe", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill("SIGTERM");
    }, timeoutMs);
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("error", (error) => {
      clearTimeout(timer);
      done({ status: null, stdout, stderr: error.message, timedOut });
    });
    child.on("close", (status) => {
      clearTimeout(timer);
      done({ status, stdout, stderr, timedOut });
    });
    child.stdin.end(input);
  });

const callAgent = async ({ agentId, prompt, promptSet, run, timeoutMs, version }) => {
  const agent = AGENTS[agentId];
  const fixture = createFixture();
  const started = Date.now();
  try {
    const env = agent.prepare ? agent.prepare(fixture.runDir, process.env) : undefined;
    const result = await runCommand(agent.binary, agent.args(fixture.runDir), {
      cwd: fixture.fixtureDir,
      env,
      input: buildPrompt(promptSet, prompt),
      timeoutMs,
    });
    const base = {
      timestamp: new Date(started).toISOString(),
      agent: agentId,
      cliVersion: version,
      promptId: prompt.id,
      category: prompt.category,
      run,
      durationMs: Date.now() - started,
    };
    // Reject timeouts and non-zero exits before parsing so partial output
    // cannot be recorded as a successful recommendation.
    if (result.timedOut) {
      return {
        ...base,
        status: "error",
        error: `timed out after ${timeoutMs / 1000}s`,
        model: null,
        firstPick: null,
        picks: [],
      };
    }
    if (result.status !== 0) {
      const detail = result.stderr.trim().split("\n").at(-1);
      const error = [`${agentId} exited with status ${result.status ?? "null"}`, detail]
        .filter(Boolean)
        .join("; ");
      return { ...base, status: "error", error, model: null, firstPick: null, picks: [] };
    }
    const parsed = agent.parse(result, fixture.runDir);
    if (!parsed.ok) {
      const reason = [parsed.error, result.stderr.trim().split("\n").at(-1)]
        .filter(Boolean)
        .join("; ");
      return { ...base, status: "error", error: reason, model: null, firstPick: null, picks: [] };
    }
    return {
      ...base,
      status: "ok",
      model: parsed.data.model,
      costUsd: parsed.data.costUsd,
      ...classifyAnswer(parsed.data.text),
      answer: parsed.data.text,
    };
  } finally {
    fixture.remove();
  }
};

const printDryRun = (options, promptSet, available) => {
  for (const agentId of options.agents) {
    const agent = AGENTS[agentId];
    const status = available[agentId] ? `found at ${available[agentId]}` : "not found, would skip";
    console.log(`# ${agentId}: ${status}`);
    for (const id of options.promptIds) {
      const prompt = promptSet.prompts.find((entry) => entry.id === id);
      const args = agent.args("<run-dir>").map(shellQuote).join(" ");
      const input = shellQuote(buildPrompt(promptSet, prompt));
      console.log(`(cd <run-dir>/fixture && printf %s ${input} | ${agent.binary} ${args})`);
    }
  }
  console.log(
    `# ${options.runs} run(s) each, results to ${options.outDir}. Dry run: nothing was run.`,
  );
};

const execute = async (options, promptSet) => {
  const available = Object.fromEntries(
    options.agents.map((agentId) => [agentId, whichBinary(AGENTS[agentId].binary)]),
  );
  if (options.dryRun) {
    printDryRun(options, promptSet, available);
    return 0;
  }
  const outDir = checkOutDir(options.outDir);
  if (!outDir.ok) {
    console.error(outDir.error);
    return 2;
  }
  mkdirSync(outDir.data, { recursive: true });
  const resultsPath = join(outDir.data, "results.jsonl");
  const skipped = options.agents
    .filter((agentId) => !available[agentId])
    .map((agentId) => ({ agent: agentId, reason: `${AGENTS[agentId].binary} is not on PATH` }));
  const records = [];
  for (const agentId of options.agents.filter((id) => available[id])) {
    const version = cliVersion(AGENTS[agentId].binary);
    for (const id of options.promptIds) {
      const prompt = promptSet.prompts.find((entry) => entry.id === id);
      for (let run = 1; run <= options.runs; run += 1) {
        process.stderr.write(`${agentId} ${id} run ${run}/${options.runs}\n`);
        const record = await callAgent({
          agentId,
          prompt,
          promptSet,
          run,
          timeoutMs: options.timeoutMs,
          version,
        });
        records.push(record);
        appendFileSync(resultsPath, `${JSON.stringify(record)}\n`);
        const outcome = record.status === "ok" ? `first pick ${record.firstPick}` : record.error;
        process.stderr.write(`  ${outcome}\n`);
      }
    }
  }
  const summary = summarize(records, skipped);
  writeFileSync(join(outDir.data, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`);
  const table = formatSummary(summary);
  writeFileSync(join(outDir.data, "summary.md"), table);
  console.log(table);
  console.log(`Results: ${resultsPath}`);
  return records.some((record) => record.status !== "ok") ? 1 : 0;
};

if (isDirectInvocation(import.meta.url)) {
  const promptSet = loadPrompts();
  const options = parseOptions(process.argv.slice(2), promptSet);
  if (!options.ok) {
    console.error(`${options.error}\n\n${USAGE}`);
    process.exitCode = 2;
  } else if (options.data.help) {
    console.log(USAGE);
  } else {
    process.exitCode = await execute(options.data, promptSet);
  }
}
