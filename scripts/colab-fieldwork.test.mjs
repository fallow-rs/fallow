import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { generateKeyPairSync, sign } from "node:crypto";
import { chmodSync, existsSync, linkSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { makeTempDir } from "./lib/temp-dir.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SCRIPT = join(REPO_ROOT, "scripts", "colab-fieldwork.py");
const RUNBOOK = join(REPO_ROOT, "docs", "public-config-corpus.md");

const runFieldwork = (args, extraEnv = {}) =>
  spawnSync("python3", [SCRIPT, ...args], {
    cwd: REPO_ROOT,
    encoding: "utf8",
    timeout: 60_000,
    env: { ...process.env, ...extraEnv },
  });

const writeMockFallow = (dir, name, version, behaviorScript) => {
  const binPath = join(dir, name);
  writeFileSync(
    binPath,
    `#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
if "--version" in args:
    print("fallow ${version}")
    raise SystemExit(0)
cmd = args[0]
root = args[args.index("--root") + 1] if "--root" in args else "."
cfg = args[args.index("--config") + 1] if "--config" in args else None
${behaviorScript}
`,
    "utf8",
  );
  chmodSync(binPath, 0o755);
  return binPath;
};

const writeFakeColab = (binDir, logPath, { failOnExec = false } = {}) => {
  const colabPath = join(binDir, "colab");
  writeFileSync(
    colabPath,
    `#!/usr/bin/env python3
import json, pathlib, sys
args = sys.argv[1:]
log = pathlib.Path(${JSON.stringify(logPath)})
cfg_path = None
if "--config" in args:
    idx = args.index("--config")
    cfg_path = pathlib.Path(args[idx + 1])
    sub = args[idx + 2:]
else:
    sub = args
stdin_data = sys.stdin.read() if sub and sub[0] == "exec" else ""
with log.open("a", encoding="utf-8") as f:
    f.write(json.dumps({"sub": sub, "stdin_len": len(stdin_data), "has_popen": "Popen" in stdin_data, "has_heartbeat": "heartbeat" in stdin_data}) + "\\n")
if sub and sub[0] == "new" and cfg_path:
    cfg_path.write_text('{"session": "token"}\\n', encoding="utf-8")
if sub and sub[0] == "download":
    dest = pathlib.Path(sub[-1])
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text("downloaded\\n", encoding="utf-8")
if sub and sub[0] == "exec" and ${failOnExec ? "True" : "False"}:
    sys.stderr.write("simulated exec failure\\n")
    raise SystemExit(1)
raise SystemExit(0)
`,
    "utf8",
  );
  chmodSync(colabPath, 0o755);
  return colabPath;
};

test("discover mode enforces public visibility, root configs, and owner exclusions", () => {
  const dir = makeTempDir("fallow-colab-fieldwork-discover-");
  const fixturePath = join(dir, "search.json");
  const outDir = join(dir, "out");
  writeFileSync(
    fixturePath,
    JSON.stringify({
      "filename:.fallowrc.json": [
        {
          repository: { nameWithOwner: "acme/private-app", isPrivate: true },
          path: ".fallowrc.json",
        },
        { repository: { nameWithOwner: "acme/unknown-vis" }, path: ".fallowrc.json" },
        {
          repository: { nameWithOwner: "fallow-rs/fallow", isPrivate: false },
          path: ".fallowrc.json",
        },
        {
          repository: { nameWithOwner: "acme/nested", isPrivate: false },
          path: "apps/web/.fallowrc.json",
        },
        {
          repository: { nameWithOwner: "acme/license-noise", isPrivate: false },
          path: ".fallowrc.json.license",
        },
        {
          repository: { nameWithOwner: "acme/public-fallow", isPrivate: false },
          path: ".fallowrc.json",
        },
        {
          repository: { nameWithOwner: "acme/dual-user", isPrivate: false },
          path: ".fallowrc.json",
        },
      ],
      "filename:knip.json": [
        { repository: { nameWithOwner: "acme/public-knip", isPrivate: false }, path: "knip.json" },
        { repository: { nameWithOwner: "acme/dual-user", isPrivate: false }, path: "knip.json" },
      ],
    }),
    "utf8",
  );

  const res = runFieldwork([
    "--discover-only",
    "--from-search-fixture",
    fixturePath,
    "--out-dir",
    outDir,
    "--discovered-at",
    "2026-12-08T00:00:00Z",
  ]);

  assert.equal(res.status, 0, res.stderr);
  const manifest = JSON.parse(readFileSync(join(outDir, "manifest.json"), "utf8"));
  assert.equal(manifest.skipped_non_public, 2);
  assert.deepEqual(
    manifest.repos.map((r) => [r.repo, r.cohort]),
    [
      ["acme/public-fallow", "fallow"],
      ["acme/dual-user", "both"],
      ["acme/public-knip", "knip"],
    ],
  );
  assert.doesNotMatch(
    readFileSync(join(outDir, "manifest.json"), "utf8"),
    /private-app|unknown-vis/,
  );
});

test("controller validates numeric flags, local-binary manifests, same-file reuse, and runbook guards", (context) => {
  const runbookBefore = readFileSync(RUNBOOK, "utf8");
  const dir = makeTempDir("fallow-colab-fieldwork-guard-");
  const fixturePath = join(dir, "search.json");
  writeFileSync(fixturePath, "[]", "utf8");

  assert.equal(runFieldwork(["--workers", "0"]).status, 2);
  assert.equal(runFieldwork(["--exec-timeout", "5"]).status, 2);

  // Manifest with local-binary target must fail fast locally when --candidate is omitted.
  const localBinManifest = join(dir, "local-manifest.json");
  writeFileSync(
    localBinManifest,
    JSON.stringify({ schema_version: 1, fallow_target: "local-binary", repos: [] }),
    "utf8",
  );
  const resLocalBin = runFieldwork([
    "--discover-only",
    "--from-manifest",
    localBinManifest,
    "--out-dir",
    join(dir, "out-local-bin"),
  ]);
  assert.equal(resLocalBin.status, 2);
  assert.match(resLocalBin.stderr, /--candidate/);

  // Reusing the same manifest path as --manifest must not raise SameFileError.
  const sameDir = join(dir, "same-out");
  mkdirSync(sameDir, { recursive: true });
  const sameManifest = join(sameDir, "manifest.json");
  writeFileSync(
    sameManifest,
    JSON.stringify({ schema_version: 1, fallow_target: "v3.55.0", repos: [] }),
    "utf8",
  );
  const resSame = runFieldwork([
    "--discover-only",
    "--from-manifest",
    sameManifest,
    "--out-dir",
    sameDir,
  ]);
  assert.equal(resSame.status, 0, resSame.stderr);

  const resOut = runFieldwork([
    "--discover-only",
    "--from-search-fixture",
    fixturePath,
    "--out-dir",
    join(dir, "out1"),
    "--output",
    "docs/public-config-corpus.md",
  ]);
  assert.equal(resOut.status, 2);
  assert.match(resOut.stderr, /maintained runbook/);
  assert.equal(existsSync(join(dir, "out1", "manifest.json")), false);

  const resManifest = runFieldwork([
    "--discover-only",
    "--from-search-fixture",
    fixturePath,
    "--out-dir",
    join(dir, "out2"),
    "--manifest",
    "docs/public-config-corpus.md",
  ]);
  assert.equal(resManifest.status, 2);
  assert.match(resManifest.stderr, /maintained runbook/);

  const hardLink = join(dir, "runbook-link.md");
  try {
    linkSync(RUNBOOK, hardLink);
  } catch (error) {
    if (error.code === "EXDEV") return context.skip("temp folder is on another file system");
    throw error;
  }
  const resLink = runFieldwork([
    "--discover-only",
    "--from-search-fixture",
    fixturePath,
    "--out-dir",
    join(dir, "out3"),
    "--output",
    hardLink,
  ]);
  assert.equal(resLink.status, 2);
  assert.match(resLink.stderr, /maintained runbook/);
  assert.equal(readFileSync(RUNBOOK, "utf8"), runbookBefore);
});

test("worker handles dynamic categories, per-repo deduplication, JSONC strings, degraded diagnostics, and A/B diffs", () => {
  const dir = makeTempDir("fallow-colab-fieldwork-worker-");
  const repoFallow = join(dir, "repo-fallow");
  const repoObsolete = join(dir, "repo-obsolete");
  const repoKnip = join(dir, "repo-knip");
  mkdirSync(repoFallow, { recursive: true });
  mkdirSync(repoObsolete, { recursive: true });
  mkdirSync(repoKnip, { recursive: true });

  // Include a trailing comma inside a JSONC string literal ("a,]") plus a real trailing comma.
  writeFileSync(
    join(repoFallow, ".fallowrc.jsonc"),
    `{
      // keep string literal intact
      "ignorePatterns": ["app/router.tsx", "a,]"],
      "ignoreDependencies": ["publint",],
    }`,
    "utf8",
  );
  writeFileSync(
    join(repoObsolete, ".fallowrc.json"),
    JSON.stringify({ ignorePatterns: ["old-workaround.ts"] }),
    "utf8",
  );
  writeFileSync(join(repoKnip, "knip.json"), JSON.stringify({ ignore: ["examples/**"] }), "utf8");

  const baselineBin = writeMockFallow(
    dir,
    "fallow-base",
    "3.54.0",
    `
if cmd == "dead-code":
    if root.endswith("repo-knip"):
        out = {
            "total_issues": 4,
            "unused_files": [{"path": "examples/demo.ts"}],
            "unused_dev_dependencies": [
                {"package": "packages/a/package.json", "package_name": "publint"},
                {"package": "packages/b/package.json", "package_name": "publint"},
            ],
            "unused_catalog_entries": [{"package": "pnpm-workspace.yaml", "name": "old-dep"}],
        }
    else:
        out = {"total_issues": 1, "unused_files": [{"path": "legacy.ts"}]}
    print(json.dumps(out))
    raise SystemExit(1)
`,
  );

  const candidateBin = writeMockFallow(
    dir,
    "fallow-cand",
    "4.0.0",
    `
degraded = [{"code": "node-modules-missing", "degrades_analysis": True}]
def report(rows, diagnostics=(), kind="dead-code"):
    by_rule = {}
    for rule, _ in rows:
        by_rule[rule] = by_rule.get(rule, 0) + 1
    print(json.dumps({
        "kind": kind,
        "protocol_version": 1,
        "summary": {"total_findings": len(rows), "by_rule": by_rule},
        "workspace_diagnostics": list(diagnostics),
        "findings": [{"rule": rule, "details": details} for rule, details in rows],
    }))
    raise SystemExit(1 if rows else 0)
if args[:2] == ["project", "info"]:
    print(json.dumps({"kind": "project-info", "file_count": 42, "entry_point_count": 3, "workspace_count": 1, "plugins": [{"name": "vitest"}, {"name": "vite"}]}))
    raise SystemExit(0)
if args[:2] == ["project", "suppressions"]:
    print(json.dumps({"kind": "suppression-inventory", "summary": {"total": 2}}))
    raise SystemExit(0)
if cmd == "dead-code":
    if root.endswith("repo-fallow"):
        if cfg:
            report([
                ("unused-file", {"path": "app/router.tsx"}),
                ("unused-dev-dependency", {"package": "package.json", "package_name": "publint"}),
            ], degraded)
        report([], degraded)
    if root.endswith("repo-obsolete"):
        report([])
    if root.endswith("repo-knip"):
        report([
            ("unused-file", {"path": "examples/demo.ts"}),
            ("unused-dev-dependency", {"package": "packages/a/package.json", "package_name": "publint"}),
            ("unused-dev-dependency", {"package": "packages/b/package.json", "package_name": "publint"}),
        ], degraded)
if cmd == "architecture":
    cycles = [("re-export-cycle", {"files": ["a.ts", "b.ts"]})] if root.endswith("repo-knip") else []
    report(cycles, kind="architecture")
print(json.dumps({"error": True, "message": "unknown command"}))
raise SystemExit(2)
`,
  );

  const manifestPath = join(dir, "manifest.json");
  writeFileSync(
    manifestPath,
    JSON.stringify({
      schema_version: 1,
      skipped_non_public: 1,
      repos: [
        { repo: "acme/fallow-user", cohort: "fallow", local_path: repoFallow },
        { repo: "acme/obsolete-user", cohort: "fallow", local_path: repoObsolete },
        { repo: "acme/knip-user", cohort: "knip", local_path: repoKnip },
      ],
    }),
    "utf8",
  );

  const outDir = join(dir, "worker-out");
  const res = runFieldwork([
    "--worker",
    "--manifest",
    manifestPath,
    "--out-dir",
    outDir,
    "--work-root",
    join(dir, "work"),
    "--bin-dir",
    join(dir, "bin"),
    "--candidate",
    candidateBin,
    "--baseline",
    baselineBin,
    "--workers",
    "2",
    "--threads",
    "1",
  ]);
  assert.equal(res.status, 0, res.stderr);

  const rows = readFileSync(join(outDir, "results.jsonl"), "utf8")
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  const fallowRow = rows.find((r) => r.repo === "acme/fallow-user");
  assert.equal(fallowRow.fallow_config.parse_error, undefined);
  assert.equal(fallowRow.as_is.degraded, true);
  assert.equal(fallowRow.project.files, 42);
  assert.equal(fallowRow.suppressions.total, 2);
  // Both report shapes name a rule the same, so an unchanged finding is not in the diff.
  const knipRow = rows.find((r) => r.repo === "acme/knip-user");
  assert.deepEqual(knipRow.ab_diff.removed_counts, { "unused-catalog-entry": 1 });
  assert.deepEqual(knipRow.ab_diff.added_counts, { "re-export-cycle": 1 });

  const report = readFileSync(join(outDir, "report.md"), "utf8");
  assert.match(report, /Baseline vs Candidate Diff \(`fallow 3\.54\.0` -> `fallow 4\.0\.0`\)/);
  // Dynamic categories (unused-catalog-entry removed, re-export-cycle added) must appear in A/B diff.
  assert.match(report, /-unused-catalog-entry:1/);
  assert.match(report, /\+re-export-cycle:1/);
  assert.match(report, /Active Workarounds Still Triggered on Candidate/);
  assert.match(report, /app\/router\.tsx/);
  assert.match(
    report,
    /Repos Whose Config Workarounds Suppressed 0 Findings[\s\S]*acme\/obsolete-user/,
  );
  // publint appeared in 2 workspaces of repo-knip + 1 workspace of repo-fallow -> must count as 2 repos, NOT 3.
  assert.match(report, /Recurring `unused-\*dependency`[\s\S]*`publint` \(2\)/);
  assert.match(report, /Degraded analysis.*: 2 \/ 3/);
  assert.match(report, /Skipped results without public visibility: 1/);

  const rerendered = join(dir, "rerendered.md");
  const resRender = runFieldwork([
    "--from-results",
    join(outDir, "results.jsonl"),
    "--out-dir",
    join(dir, "render-out"),
    "--output",
    rerendered,
  ]);
  assert.equal(resRender.status, 0, resRender.stderr);
  assert.match(
    readFileSync(rerendered, "utf8"),
    /Fallow Colab Fieldwork Report \(fallow 4\.0\.0\)/,
  );
});

test("colab controller streams output, downloads partial results on exec failure, stops VM, and deletes session config", () => {
  const dir = makeTempDir("fallow-colab-fieldwork-ctl-");
  const fakeBinDir = join(dir, "bin");
  mkdirSync(fakeBinDir, { recursive: true });
  const manifestPath = join(dir, "manifest.json");
  writeFileSync(
    manifestPath,
    JSON.stringify({ schema_version: 1, fallow_target: "v3.55.0", repos: [] }),
    "utf8",
  );

  // 1. Happy path
  const okLog = join(dir, "ok.jsonl");
  const okOut = join(dir, "ok-out");
  writeFakeColab(fakeBinDir, okLog, { failOnExec: false });
  const okRes = runFieldwork(
    ["--from-manifest", manifestPath, "--out-dir", okOut, "--session", "test-ok"],
    { PATH: `${fakeBinDir}:${process.env.PATH}` },
  );
  assert.equal(okRes.status, 0, okRes.stderr);
  const okCalls = readFileSync(okLog, "utf8")
    .trim()
    .split("\n")
    .map((l) => JSON.parse(l));
  const okCmds = okCalls.map((c) => c.sub[0]);
  assert.deepEqual(okCmds, [
    "new",
    "upload",
    "upload",
    "exec",
    "download",
    "download",
    "download",
    "stop",
  ]);
  const execCall = okCalls.find((c) => c.sub[0] === "exec");
  assert.equal(execCall.has_popen, true);
  assert.equal(execCall.has_heartbeat, true);
  assert.equal(existsSync(join(okOut, "colab-sessions.json")), false);
  assert.equal(existsSync(join(okOut, "results.jsonl")), true);

  // 2. Failure path: exec fails, yet downloads and stop still run and session config is removed.
  const failLog = join(dir, "fail.jsonl");
  const failOut = join(dir, "fail-out");
  writeFakeColab(fakeBinDir, failLog, { failOnExec: true });
  const failRes = runFieldwork(
    ["--from-manifest", manifestPath, "--out-dir", failOut, "--session", "test-fail"],
    { PATH: `${fakeBinDir}:${process.env.PATH}` },
  );
  assert.notEqual(failRes.status, 0);
  const failCmds = readFileSync(failLog, "utf8")
    .trim()
    .split("\n")
    .map((l) => JSON.parse(l).sub[0]);
  assert.deepEqual(failCmds, [
    "new",
    "upload",
    "upload",
    "exec",
    "download",
    "download",
    "download",
    "stop",
  ]);
  assert.equal(existsSync(join(failOut, "colab-sessions.json")), false);
  assert.equal(existsSync(join(failOut, "results.jsonl")), true);
});

test("colab-fieldwork verifies Ed25519 signatures, embeds the release key, and confines clones", () => {
  const npmVerifier = readFileSync(join(REPO_ROOT, "npm/fallow/scripts/verify-binary.js"), "utf8");
  const npmKeyMatch = npmVerifier.match(
    /const EMBEDDED_PUBLIC_KEY = Buffer\.from\(\[([\s\S]*?)\]\);/u,
  );
  assert.ok(npmKeyMatch, "missing EMBEDDED_PUBLIC_KEY in npm verifier");
  const npmKeyBytes = npmKeyMatch[1]
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean)
    .map(Number);

  const dir = makeTempDir("fallow-colab-fieldwork-sec-");
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const rawPub = publicKey.export({ format: "der", type: "spki" }).subarray(-32);
  const payloadPath = join(dir, "fallow-linux-x64-gnu");
  const sigPath = join(dir, "fallow-linux-x64-gnu.sig");
  const payloadBytes = Buffer.from("binary-content");
  writeFileSync(payloadPath, payloadBytes);
  writeFileSync(sigPath, sign(null, payloadBytes, privateKey));

  const probe = spawnSync(
    "python3",
    [
      "-c",
      `import importlib.util, json, pathlib, sys
spec = importlib.util.spec_from_file_location("colab_fieldwork", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
work = pathlib.Path(sys.argv[2])
expected_key = bytes(json.loads(sys.argv[3]))
raw_pub = bytes(json.loads(sys.argv[4]))
assert mod.FALLOW_ED25519_PUBLIC_KEY == expected_key, "embedded key mismatch"

payload = work / "fallow-linux-x64-gnu"
sig = work / "fallow-linux-x64-gnu.sig"
mod.verify_ed25519_signature(payload, sig, raw_pub)

# Tampered binary must fail closed.
payload.write_bytes(b"tampered-content")
try:
    mod.verify_ed25519_signature(payload, sig, raw_pub)
    raise AssertionError("expected tampered binary to fail verification")
except RuntimeError:
    pass

# Wrong signature length must fail closed.
sig.write_bytes(b"short")
try:
    mod.verify_ed25519_signature(payload, sig, raw_pub)
    raise AssertionError("expected short signature to fail verification")
except RuntimeError:
    pass

# clone_repo must reject invalid repo names, non-GitHub URLs, and work_root escapes.
work_root = work / "work"
work_root.mkdir()
ok, _, err = mod.clone_repo({"repo": "../evil/repo", "url": "https://github.com/../evil/repo.git"}, work_root / "x", work_root=work_root)
assert not ok and "invalid repo name" in err
ok, _, err = mod.clone_repo({"repo": "acme/app", "url": "file:///etc/passwd"}, work_root / "acme__app", work_root=work_root)
assert not ok and "unexpected clone URL" in err
ok, _, err = mod.clone_repo({"repo": "acme/app", "url": "https://github.com/acme/app.git"}, work / "outside", work_root=work_root)
assert not ok and "escapes work root" in err
`,
      SCRIPT,
      dir,
      JSON.stringify(npmKeyBytes),
      JSON.stringify([...rawPub]),
    ],
    { cwd: REPO_ROOT, encoding: "utf8", timeout: 30_000 },
  );
  assert.equal(probe.status, 0, probe.stderr);
});
