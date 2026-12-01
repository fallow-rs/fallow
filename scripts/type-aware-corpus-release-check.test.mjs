import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";
import {
  candidateCountErrors,
  failDrift,
  fetchFixtures,
  releaseCheck,
} from "./type-aware-corpus/release-check.mjs";

const fail = (message) => {
  throw new Error(message);
};

const git = (cwd, args) => {
  const result = spawnSync("git", args, { cwd, encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
};

const withTempDir = (run) => {
  const root = mkdtempSync(resolve(tmpdir(), "tac-release-check-"));
  try {
    return run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

test("the candidate count may grow but may not drop by more than a fifth", () => {
  assert.deepEqual(candidateCountErrors({ candidateCount: 500, trackedCandidateCount: 441 }), []);
  assert.deepEqual(candidateCountErrors({ candidateCount: 353, trackedCandidateCount: 441 }), []);
  const errors = candidateCountErrors({ candidateCount: 352, trackedCandidateCount: 441 });
  assert.equal(errors.length, 1);
  assert.match(errors[0], /352 candidates.*441.*at least 353/);
});

test("fetch-fixtures fetches the pinned tag once and skips a present ref", () =>
  withTempDir((root) => {
    const origin = resolve(root, "origin");
    git(root, ["init", "-q", "origin"]);
    writeFileSync(resolve(origin, "a.ts"), "export {};\n");
    git(origin, ["add", "a.ts"]);
    git(origin, ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "a"]);
    git(origin, ["tag", "v1.0.0"]);
    const expected = git(origin, ["rev-parse", "HEAD"]);
    const repoRoot = resolve(root, "workspace");
    const project = { id: "demo", repo: "owner/demo", ref: "v1.0.0", fixture: "fixtures/demo" };
    const remoteUrl = () => pathToFileURL(origin).href;

    const fetched = fetchFixtures({ projects: [project], repoRoot, remoteUrl, fail });
    assert.deepEqual(fetched, [{ id: "demo", fetched: true }]);
    const fixture = resolve(repoRoot, "fixtures/demo");
    assert.equal(git(fixture, ["rev-parse", "v1.0.0^{commit}"]), expected);

    const again = fetchFixtures({ projects: [project], repoRoot, remoteUrl, fail });
    assert.deepEqual(again, [{ id: "demo", fetched: false }]);
  }));

test("fetch-fixtures rejects a repository or ref that is not a plain name", () => {
  const base = { id: "demo", repo: "owner/demo", ref: "v1.0.0", fixture: "fixtures/demo" };
  for (const project of [
    { ...base, repo: "owner/demo; rm -rf /" },
    { ...base, repo: "../demo" },
    { ...base, ref: "--upload-pack=x" },
    { ...base, ref: "a..b" },
  ]) {
    assert.throws(
      () => fetchFixtures({ projects: [project], repoRoot: "/unused", fail }),
      /demo has an invalid (repo|ref)/,
    );
  }
});

const phasesFor = (calls, overrides = {}) => ({
  prepare: () => calls.push("prepare"),
  discover: async () => calls.push("discover"),
  evidence: async () => calls.push("evidence"),
  adjudicate: () => {
    calls.push("adjudicate");
    return { candidates: Array.from({ length: 441 }, (_, index) => ({ key: `k${index}` })) };
  },
  ...overrides,
});

test("the release check runs the phases in order and passes on matching evidence", async () => {
  const calls = [];
  const ledger = await releaseCheck({
    phases: phasesFor(calls),
    trackedCandidateCount: 441,
    fail,
  });
  assert.deepEqual(calls, ["prepare", "discover", "evidence", "adjudicate"]);
  assert.equal(ledger.candidates.length, 441);
});

test("the release check names the regeneration when the reviews no longer match", async () => {
  const phases = phasesFor([], {
    adjudicate: () => failDrift("independent review does not match confirmed evidence for vite"),
  });
  await assert.rejects(
    releaseCheck({ phases, trackedCandidateCount: 441, fail }),
    /does not match confirmed evidence for vite[\s\S]*npm run type-aware:corpus/,
  );
});

test("the release check fails a sharp drop of the candidate count", async () => {
  const phases = phasesFor([], { adjudicate: () => ({ candidates: [{ key: "k" }] }) });
  await assert.rejects(
    releaseCheck({ phases, trackedCandidateCount: 441, fail }),
    /1 candidates[\s\S]*npm run type-aware:corpus/,
  );
});

test("the release check names the regeneration when a project loses its candidates", async () => {
  const phases = phasesFor([], {
    discover: async () => failDrift("vite accuracy-core project emitted no candidates"),
  });
  await assert.rejects(
    releaseCheck({ phases, trackedCandidateCount: 441, fail }),
    /vite accuracy-core project emitted no candidates[\s\S]*npm run type-aware:corpus/,
  );
});

test("the release check does not blame the evidence for a setup failure", async () => {
  for (const overrides of [
    { prepare: () => fail("svelte fixture is missing") },
    { discover: async () => fail("release fallow binary not found: target/release/fallow") },
    { evidence: async () => fail("sidecar exited with signal SIGKILL") },
    { adjudicate: () => fail("evidence ledger not found") },
  ]) {
    await assert.rejects(
      releaseCheck({ phases: phasesFor([], overrides), trackedCandidateCount: 441, fail }),
      (error) => {
        assert.doesNotMatch(error.message, /npm run type-aware:corpus/);
        return true;
      },
    );
  }
});
