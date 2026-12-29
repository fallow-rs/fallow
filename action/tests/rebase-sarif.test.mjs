import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  AMBIENT_GIT_ENV_VARS,
  buildResultsPathIndex,
  rebaseArtifactUri,
  rebaseSarifDocument,
  rebaseSarifFile,
  resolveSarifPrefix,
} from "../scripts/rebase-sarif.mjs";

// Git variables of the caller, for example a Git hook, redirect `git init` away from the fixtures.
for (const name of AMBIENT_GIT_ENV_VARS) delete process.env[name];

const SCRIPTS_DIR = resolve(dirname(fileURLToPath(import.meta.url)), "../scripts");
const CLEAN_RESULT = readFileSync(
  resolve(SCRIPTS_DIR, "../tests/fixtures/dead-code-clean.json"),
  "utf8",
);

function decodeUriPath(uri) {
  return decodeURIComponent(new URL(uri, "https://example.invalid/").pathname.slice(1));
}

function sampleSarif() {
  return {
    $schema: "https://json.schemastore.org/sarif-2.1.0.json",
    version: "2.1.0",
    runs: [
      {
        tool: {
          driver: {
            name: "fallow",
            informationUri: "https://github.com/fallow-rs/fallow",
            rules: [
              {
                id: "fallow/unused-export",
                helpUri: "https://docs.fallow.tools/rules/unused-export",
              },
            ],
          },
        },
        automationDetails: { id: "fallow/dead-code/" },
        artifacts: [{ location: { uri: "src/index.ts" } }],
        results: [
          {
            ruleId: "fallow/unused-export",
            message: { text: "Unused export" },
            partialFingerprints: {
              "tools.fallow.fingerprint/v1": "deadbeef",
            },
            analysisTarget: { uri: "src/my file.ts" },
            locations: [
              {
                physicalLocation: {
                  artifactLocation: { uri: "src/my file.ts" },
                },
              },
            ],
            relatedLocations: [
              {
                id: 1,
                physicalLocation: {
                  artifactLocation: { uri: "src/%5Bid%5D/sibling file.ts" },
                },
              },
            ],
            codeFlows: [
              {
                threadFlows: [
                  {
                    locations: [
                      {
                        location: {
                          physicalLocation: {
                            artifactLocation: { uri: "src/flow step.ts" },
                          },
                        },
                      },
                    ],
                  },
                ],
              },
            ],
          },
        ],
      },
      {
        tool: {
          driver: {
            name: "fallow",
            informationUri: "https://github.com/fallow-rs/fallow",
            rules: [],
          },
        },
        automationDetails: { id: "fallow/duplication/" },
        results: [
          {
            ruleId: "fallow/code-duplication",
            locations: [
              {
                physicalLocation: {
                  artifactLocation: { uri: "src/a.ts" },
                },
              },
            ],
            relatedLocations: [
              {
                id: 1,
                physicalLocation: {
                  artifactLocation: { uri: "src/b.ts" },
                },
              },
            ],
          },
        ],
      },
    ],
  };
}

test("rebases locations, relatedLocations, codeFlows, artifacts and spaces without touching metadata", () => {
  const doc = sampleSarif();
  const changed = rebaseSarifDocument(doc, "nested/my app");
  assert.equal(changed, true);

  const run0 = doc.runs[0];
  assert.equal(run0.tool.driver.informationUri, "https://github.com/fallow-rs/fallow");
  assert.equal(run0.tool.driver.rules[0].helpUri, "https://docs.fallow.tools/rules/unused-export");
  assert.equal(run0.automationDetails.id, "fallow/dead-code/");
  assert.equal(run0.artifacts[0].location.uri, "nested/my%20app/src/index.ts");

  const result0 = run0.results[0];
  assert.equal(result0.partialFingerprints["tools.fallow.fingerprint/v1"], "deadbeef");
  assert.equal(result0.analysisTarget.uri, "nested/my%20app/src/my%20file.ts");
  assert.equal(
    result0.locations[0].physicalLocation.artifactLocation.uri,
    "nested/my%20app/src/my%20file.ts",
  );
  assert.equal(
    result0.relatedLocations[0].physicalLocation.artifactLocation.uri,
    "nested/my%20app/src/%5Bid%5D/sibling%20file.ts",
  );
  assert.equal(
    result0.codeFlows[0].threadFlows[0].locations[0].location.physicalLocation.artifactLocation.uri,
    "nested/my%20app/src/flow%20step.ts",
  );

  const run1 = doc.runs[1];
  assert.equal(
    run1.results[0].locations[0].physicalLocation.artifactLocation.uri,
    "nested/my%20app/src/a.ts",
  );
  assert.equal(
    run1.results[0].relatedLocations[0].physicalLocation.artifactLocation.uri,
    "nested/my%20app/src/b.ts",
  );

  // Idempotent on second pass: no double prefix and no double encoding.
  const snapshot = JSON.stringify(doc);
  rebaseSarifDocument(doc, "nested/my app");
  assert.equal(JSON.stringify(doc), snapshot);
});

test("avoids double prefix unless the duplicated nested path exists under rootDir", (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-sarif-dup-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const nestedRoot = join(root, "nested", "app");
  mkdirSync(join(nestedRoot, "src"), { recursive: true });
  writeFileSync(join(nestedRoot, "src", "index.ts"), "export const a = 1;\n");

  const prefix = ["nested", "app"];
  // Already-prefixed path does not exist at nested/app/nested/app/src/index.ts -> keep once.
  assert.equal(
    rebaseArtifactUri("nested/app/src/index.ts", prefix, nestedRoot),
    "nested/app/src/index.ts",
  );

  // Genuine inner nested/app/nested/app/src/real.ts -> prepend prefix.
  mkdirSync(join(nestedRoot, "nested", "app", "src"), { recursive: true });
  writeFileSync(join(nestedRoot, "nested", "app", "src", "real.ts"), "export const b = 2;\n");
  assert.equal(
    rebaseArtifactUri("nested/app/src/real.ts", prefix, nestedRoot),
    "nested/app/nested/app/src/real.ts",
  );

  // Both literal and decoded percent-escape filenames exist side by side.
  writeFileSync(join(nestedRoot, "src", "branch-100%.ts"), "export const p1 = 1;\n");
  writeFileSync(join(nestedRoot, "src", "branch-100%25.ts"), "export const p2 = 2;\n");
  const litUri = rebaseArtifactUri("src/branch-100%2525.ts", prefix, nestedRoot);
  const decUri = rebaseArtifactUri("src/branch-100%25.ts", prefix, nestedRoot);
  assert.equal(litUri, "nested/app/src/branch-100%2525.ts");
  assert.equal(decUri, "nested/app/src/branch-100%25.ts");
  assert.equal(decodeUriPath(litUri), "nested/app/src/branch-100%25.ts");
  assert.equal(decodeUriPath(decUri), "nested/app/src/branch-100%.ts");
  // Idempotent even when both literal and decoded files exist.
  assert.equal(rebaseArtifactUri(litUri, prefix, nestedRoot), litUri);
  assert.equal(rebaseArtifactUri(decUri, prefix, nestedRoot), decUri);
});

test("handles parent traversal, absolute URIs, uriBaseId, and special characters", () => {
  const prefix = ["nested", "app"];
  assert.equal(rebaseArtifactUri("../.fallowrc.json", prefix), "nested/.fallowrc.json");
  assert.equal(rebaseArtifactUri("../../.fallowrc.json", prefix), ".fallowrc.json");
  assert.equal(rebaseArtifactUri("../../../outside.ts", prefix), "../outside.ts");
  assert.equal(rebaseArtifactUri(".", prefix), "nested/app");
  assert.equal(rebaseArtifactUri("./src/a.ts", prefix), "nested/app/src/a.ts");
  assert.equal(rebaseArtifactUri("file:///abs/a.ts", prefix), "file:///abs/a.ts");
  assert.equal(rebaseArtifactUri("https://example.test/a.ts", prefix), "https://example.test/a.ts");
  assert.equal(rebaseArtifactUri("/abs/a.ts", prefix), "/abs/a.ts");
  assert.equal(rebaseArtifactUri("C:/src/a.ts", prefix), "C:/src/a.ts");
  assert.equal(rebaseArtifactUri("", prefix), "");
  assert.equal(
    rebaseArtifactUri("src/file #1?.ts", ["nested", "my app"]),
    "nested/my%20app/src/file%20%231%3F.ts",
  );
  assert.equal(rebaseArtifactUri("src/item;1.ts", ["nested", "app"]), "nested/app/src/item%3B1.ts");

  // Literal percent escapes in both root and source filenames must survive URI decoding.
  assert.equal(
    rebaseArtifactUri("src/branch-100%2525.ts", ["nested", "app"]),
    "nested/app/src/branch-100%2525.ts",
  );
  assert.equal(
    decodeUriPath(rebaseArtifactUri("src/branch-100%2525.ts", ["nested", "dir-100%25"])),
    "nested/dir-100%25/src/branch-100%25.ts",
  );
  // Idempotent on second pass for literal percent escapes.
  assert.equal(
    rebaseArtifactUri("nested/app/src/branch-100%2525.ts", ["nested", "app"]),
    "nested/app/src/branch-100%2525.ts",
  );

  const doc = {
    version: "2.1.0",
    runs: [
      {
        results: [
          {
            locations: [
              {
                physicalLocation: {
                  artifactLocation: { uri: "src/a.ts", uriBaseId: "CUSTOM" },
                },
              },
            ],
          },
        ],
      },
    ],
  };
  rebaseSarifDocument(doc, "nested/app");
  assert.equal(
    doc.runs[0].results[0].locations[0].physicalLocation.artifactLocation.uri,
    "src/a.ts",
  );
});

test("resolves nested root prefix and preserves default dot and explicit prefix overrides", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-sarif-prefix-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const nested = join(dir, "nested", "my app");
  mkdirSync(nested, { recursive: true });

  assert.equal(resolveSarifPrefix({ root: ".", workspace: dir, cwd: dir }).prefix, "");
  assert.equal(
    resolveSarifPrefix({ root: "nested/my app", workspace: dir, cwd: dir }).prefix,
    "nested/my app",
  );
  assert.equal(
    resolveSarifPrefix({
      root: "nested/my app",
      explicitPrefixSet: true,
      explicitPrefix: "",
      workspace: dir,
      cwd: dir,
    }).prefix,
    "",
  );
  assert.equal(
    resolveSarifPrefix({
      root: ".",
      explicitPrefixSet: true,
      explicitPrefix: "/custom/sub/",
      workspace: dir,
      cwd: dir,
    }).prefix,
    "custom/sub",
  );
  assert.throws(
    () =>
      resolveSarifPrefix({
        root: ".",
        explicitPrefixSet: true,
        explicitPrefix: "../escape",
        workspace: dir,
        cwd: dir,
      }),
    /parent directory/,
  );
});

test("a checkout below the workspace gives paths from the top of its repository", (t) => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-sarif-checkout-"));
  t.after(() => rmSync(workspace, { recursive: true, force: true }));
  const prefixFor = (root) => resolveSarifPrefix({ root, workspace, cwd: workspace }).prefix;

  execFileSync("git", ["init", "-q", join(workspace, "app")]);
  mkdirSync(join(workspace, "app", "packages", "web"), { recursive: true });
  assert.equal(prefixFor("app"), "");
  assert.equal(prefixFor("app/packages/web"), "packages/web");

  if (process.platform !== "win32") {
    execFileSync("git", ["init", "-q", join(workspace, "api ")]);
    assert.equal(prefixFor("api "), "");
  }
});

test("a package of a checkout in the workspace keeps its folder in the path", (t) => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-sarif-workspace-"));
  t.after(() => rmSync(workspace, { recursive: true, force: true }));
  execFileSync("git", ["init", "-q", workspace]);
  mkdirSync(join(workspace, "packages", "app"), { recursive: true });

  const root = "packages/app";
  assert.equal(resolveSarifPrefix({ root, workspace, cwd: workspace }).prefix, "packages/app");
});

test("the SARIF upload reads the source from the checkout or submodule", (t) => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-sarif-upload-"));
  t.after(() => rmSync(workspace, { recursive: true, force: true }));
  const app = join(workspace, "app");
  const git = (cwd, ...args) => execFileSync("git", args, { cwd });
  git(workspace, "init", "-q", app);
  mkdirSync(join(app, "pkg", "src"), { recursive: true });
  mkdirSync(join(app, "src"));
  writeFileSync(join(app, "pkg", "src", "index.ts"), "checkout");
  writeFileSync(join(app, "src", "index.ts"), "submodule");
  git(app, "add", "pkg", "src");
  git(
    app,
    "-c",
    "user.name=test",
    "-c",
    "user.email=test@example.com",
    "-c",
    "commit.gpgsign=false",
    "commit",
    "-qm",
    "Add source",
  );

  const sarif = join(workspace, "report.sarif");
  const output = join(workspace, "output");
  const checkUpload = (root, expectedUri, source) => {
    const doc = sampleSarif();
    const location = doc.runs[0].results[0].locations[0].physicalLocation;
    location.artifactLocation.uri = "src/index.ts";
    writeFileSync(sarif, JSON.stringify(doc));
    writeFileSync(output, "");
    execFileSync(process.execPath, [join(SCRIPTS_DIR, "rebase-sarif.mjs"), sarif], {
      cwd: workspace,
      env: {
        ...process.env,
        GITHUB_WORKSPACE: workspace,
        GITHUB_OUTPUT: output,
        FALLOW_SARIF_ROOT: root,
      },
    });
    const result = JSON.parse(readFileSync(sarif, "utf8")).runs[0].results[0];
    const uri = result.locations[0].physicalLocation.artifactLocation.uri;
    assert.equal(uri, expectedUri);
    const checkout = readFileSync(output, "utf8").match(/^sarif_checkout_path=(.+)$/m)?.[1];
    assert.equal(readFileSync(join(checkout?.trim() || workspace, uri), "utf8"), source);
  };
  checkUpload("app/pkg", "pkg/src/index.ts", "checkout");

  git(workspace, "init", "-q");
  git(workspace, "-c", "protocol.file.allow=always", "submodule", "add", "-q", app, "libs/sub");
  mkdirSync(join(workspace, "src"));
  writeFileSync(join(workspace, "src", "index.ts"), "parent");
  checkUpload("libs/sub", "src/index.ts", "submodule");

  if (process.platform !== "win32") {
    git(workspace, "clone", "-q", app, "api ");
    checkUpload("api /pkg", "pkg/src/index.ts", "checkout");
  }
});

test("Git variables of an enclosing repository do not change the checkout root", (t) => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-sarif-git-env-"));
  t.after(() => rmSync(workspace, { recursive: true, force: true }));
  for (const repo of [".", "app", "mono"]) {
    execFileSync("git", ["init", "-q", join(workspace, repo)]);
  }

  const sarif = join(workspace, "report.sarif");
  const uriFor = (root) => {
    mkdirSync(join(workspace, root, "src"), { recursive: true });
    writeFileSync(join(workspace, root, "src", "orphan.ts"), "export const orphan = 1;\n");
    const doc = sampleSarif();
    doc.runs[0].results[0].locations[0].physicalLocation.artifactLocation.uri = "src/orphan.ts";
    writeFileSync(sarif, JSON.stringify(doc));
    execFileSync(process.execPath, [join(SCRIPTS_DIR, "rebase-sarif.mjs"), sarif], {
      cwd: workspace,
      env: {
        ...process.env,
        GIT_DIR: join(workspace, ".git"),
        GIT_WORK_TREE: workspace,
        GITHUB_WORKSPACE: workspace,
        GITHUB_OUTPUT: join(workspace, "output"),
        FALLOW_SARIF_ROOT: root,
      },
    });
    const result = JSON.parse(readFileSync(sarif, "utf8")).runs[0].results[0];
    return result.locations[0].physicalLocation.artifactLocation.uri;
  };

  assert.deepEqual(["app", "mono/packages/app", "packages/app"].map(uriFor), [
    "src/orphan.ts",
    "packages/app/src/orphan.ts",
    "packages/app/src/orphan.ts",
  ]);
});

test("refuses symlink SARIF file and leaves default root file byte-identical", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-sarif-file-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const sarifPath = join(dir, "fallow-results.sarif");
  const raw = '{"version":"2.1.0","runs":[{"results":[]}]}\n';
  writeFileSync(sarifPath, raw);

  assert.equal(rebaseSarifFile(sarifPath, { root: ".", workspace: dir, cwd: dir }), false);
  assert.equal(readFileSync(sarifPath, "utf8"), raw);

  const linkPath = join(dir, "link.sarif");
  symlinkSync(sarifPath, linkPath);
  assert.throws(
    () => rebaseSarifFile(linkPath, { root: ".", workspace: dir, cwd: dir }),
    /regular file/,
  );
});

test("analyze.sh rebases SARIF for nested root with spaces and leaves root dot untouched", (t) => {
  const work = mkdtempSync(join(tmpdir(), "fallow-analyze-sarif-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const bin = join(work, "bin");
  const nested = join(work, "nested", "my app");
  mkdirSync(bin, { recursive: true });
  mkdirSync(join(nested, "src", "[id]"), { recursive: true });
  writeFileSync(join(nested, "src", "my file.ts"), "export const unused = 1;\n");
  writeFileSync(join(nested, "src", "[id]", "sibling file.ts"), "export const s = 2;\n");
  writeFileSync(join(nested, "src", "flow step.ts"), "export const f = 3;\n");
  writeFileSync(join(nested, "src", "index.ts"), "export const i = 0;\n");
  writeFileSync(join(nested, "src", "a.ts"), "export const a = 1;\n");
  writeFileSync(join(nested, "src", "b.ts"), "export const b = 2;\n");

  const mockJson = join(work, "mock-result.json");
  const mockSarif = join(work, "mock-sarif.json");
  writeFileSync(mockJson, CLEAN_RESULT);
  writeFileSync(mockSarif, `${JSON.stringify(sampleSarif())}\n`);

  writeFileSync(
    join(bin, "fallow"),
    `#!/usr/bin/env bash
if [ "$1" = "report" ]; then
  cat "$MOCK_SARIF"
else
  cat "$MOCK_JSON"
fi
`,
    { mode: 0o755 },
  );

  const runAnalyze = (inputRoot, artifactsDir, extraEnv = {}) =>
    spawnSync("bash", [join(SCRIPTS_DIR, "analyze.sh")], {
      cwd: work,
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: `${bin}:${process.env.PATH}`,
        MOCK_JSON: mockJson,
        MOCK_SARIF: mockSarif,
        GITHUB_WORKSPACE: work,
        GITHUB_OUTPUT: join(work, "output"),
        GITHUB_ENV: join(work, "env"),
        INPUT_ROOT: inputRoot,
        INPUT_COMMAND: "dead-code",
        INPUT_FORMAT: "sarif",
        INPUT_AUTO_CHANGED_SINCE: "false",
        INPUT_REPORT_ONLY: "true",
        INPUT_ARTIFACTS_DIR: artifactsDir,
        FALLOW_ARTIFACTS_DIR: artifactsDir,
        ...extraEnv,
      },
    });

  // Nested root with spaces -> every location and relatedLocation resolves to a workspace file.
  const nestedRes = runAnalyze("nested/my app", ".fallow-nested");
  assert.equal(nestedRes.status, 0, nestedRes.stdout + nestedRes.stderr);
  const rebased = JSON.parse(
    readFileSync(join(work, ".fallow-nested", "fallow-results.sarif"), "utf8"),
  );
  const uris = [
    rebased.runs[0].artifacts[0].location.uri,
    rebased.runs[0].results[0].locations[0].physicalLocation.artifactLocation.uri,
    rebased.runs[0].results[0].relatedLocations[0].physicalLocation.artifactLocation.uri,
    rebased.runs[0].results[0].codeFlows[0].threadFlows[0].locations[0].location.physicalLocation
      .artifactLocation.uri,
    rebased.runs[1].results[0].locations[0].physicalLocation.artifactLocation.uri,
    rebased.runs[1].results[0].relatedLocations[0].physicalLocation.artifactLocation.uri,
  ];
  for (const uri of uris) {
    assert.ok(uri.startsWith("nested/my%20app/"), `expected encoded nested prefix: ${uri}`);
    assert.ok(
      lstatSync(join(work, decodeUriPath(uri))).isFile(),
      `expected workspace file to exist for ${uri}`,
    );
  }

  // Default root "." -> SARIF bytes stay identical to mock output.
  const dotRes = runAnalyze(".", ".fallow-dot");
  assert.equal(dotRes.status, 0, dotRes.stdout + dotRes.stderr);
  assert.equal(
    readFileSync(join(work, ".fallow-dot", "fallow-results.sarif"), "utf8"),
    readFileSync(mockSarif, "utf8"),
  );
});

test("preserves pre-existing file on EEXIST temp collision, disambiguates brackets, colons and symlinks", (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-sarif-edge-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));

  // 1. EEXIST temp file collision must not delete the pre-existing file.
  const nested = join(root, "nested", "app");
  mkdirSync(join(nested, "src"), { recursive: true });
  const sarifPath = join(root, "out.sarif");
  const sentinelPath = join(root, "existing.tmp");
  writeFileSync(sarifPath, '{"version":"2.1.0","runs":[{"results":[]}]}\n');
  writeFileSync(sentinelPath, "keep-me\n");
  assert.throws(
    () =>
      rebaseSarifFile(sarifPath, {
        root: "nested/app",
        workspace: root,
        cwd: root,
        tmpPath: sentinelPath,
      }),
    /EEXIST/,
  );
  assert.equal(readFileSync(sentinelPath, "utf8"), "keep-me\n");

  // 2. Mixed literal %5B and real brackets resolve via directory entries.
  writeFileSync(join(nested, "src", "[foo]-%5B.ts"), "export const m = 1;\n");
  const mixedUri = rebaseArtifactUri("src/%5Bfoo%5D-%5B.ts", ["nested", "app"], nested);
  assert.equal(mixedUri, "nested/app/src/%5Bfoo%5D-%255B.ts");
  assert.equal(decodeUriPath(mixedUri), "nested/app/src/[foo]-%5B.ts");

  // 3. Coexisting [tag].ts and %5Btag%5D.ts disambiguate via results JSON finding_id.
  writeFileSync(join(nested, "src", "[tag].ts"), "export const a = 1;\n");
  writeFileSync(join(nested, "src", "%5Btag%5D.ts"), "export const b = 2;\n");
  const resultsIndex = buildResultsPathIndex({
    findings: [
      { finding_id: "dc1:unused-file:1111", path: "src/[tag].ts" },
      { finding_id: "dc1:unused-file:2222", path: "src/%5Btag%5D.ts" },
    ],
  });
  const bracketDoc = {
    version: "2.1.0",
    runs: [
      {
        results: [
          {
            ruleId: "fallow/unused-file",
            partialFingerprints: { "fallowFinding/v1": "dc1:unused-file:1111" },
            locations: [{ physicalLocation: { artifactLocation: { uri: "src/%5Btag%5D.ts" } } }],
          },
          {
            ruleId: "fallow/unused-file",
            partialFingerprints: { "fallowFinding/v1": "dc1:unused-file:2222" },
            locations: [{ physicalLocation: { artifactLocation: { uri: "src/%5Btag%5D.ts" } } }],
          },
        ],
      },
    ],
  };
  rebaseSarifDocument(bracketDoc, "nested/app", nested, resultsIndex);
  const u1 = bracketDoc.runs[0].results[0].locations[0].physicalLocation.artifactLocation.uri;
  const u2 = bracketDoc.runs[0].results[1].locations[0].physicalLocation.artifactLocation.uri;
  assert.equal(u1, "nested/app/src/%5Btag%5D.ts");
  assert.equal(decodeUriPath(u1), "nested/app/src/[tag].ts");
  assert.equal(u2, "nested/app/src/%255Btag%255D.ts");
  assert.equal(decodeUriPath(u2), "nested/app/src/%5Btag%5D.ts");

  // 4. Existing relative file with a colon is rebased, while non-existent URI scheme stays untouched.
  writeFileSync(join(nested, "module:one.ts"), "export const c = 1;\n");
  const colonUri = rebaseArtifactUri("module:one.ts", ["nested", "app"], nested);
  assert.equal(colonUri, "nested/app/module%3Aone.ts");
  assert.equal(decodeUriPath(colonUri), "nested/app/module:one.ts");
  assert.equal(rebaseArtifactUri("urn:example:1", ["nested", "app"], nested), "urn:example:1");

  // 5. Symlinked root with `..` resolves symlink before parent traversal.
  mkdirSync(join(root, "real", "child"), { recursive: true });
  symlinkSync(join(root, "real", "child"), join(root, "alias"));
  assert.equal(resolveSarifPrefix({ root: "alias/..", workspace: root, cwd: root }).prefix, "real");

  // 6. External Git checkout outside GITHUB_WORKSPACE does not steal a prefix when cwd is inside workspace.
  const externalRepo = mkdtempSync(join(tmpdir(), "fallow-external-git-"));
  t.after(() => rmSync(externalRepo, { recursive: true, force: true }));
  mkdirSync(join(externalRepo, "sub"), { recursive: true });
  spawnSync("git", ["-C", externalRepo, "init", "-q"], { encoding: "utf8" });
  assert.equal(
    resolveSarifPrefix({
      root: join(externalRepo, "sub"),
      workspace: root,
      cwd: root,
    }).prefix,
    "",
  );
});

test("rebases RFC 3986 CLI SARIF URIs without double-encoding in empty and non-empty prefix modes", (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-sarif-rfc3986-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const nested = join(root, "packages", "a");
  mkdirSync(join(nested, "src"), { recursive: true });

  // Coexisting literal percent-escape and raw percent filenames plus brackets and special characters.
  const files = [
    ["src/percent%25.ts", "src/percent%2525.ts"],
    ["src/percent%.ts", "src/percent%25.ts"],
    ["src/[brackets].ts", "src/%5Bbrackets%5D.ts"],
    ["src/#hash?query&equals=.ts", "src/%23hash%3Fquery&equals=.ts"],
    ["src/what?query.ts", "src/what%3Fquery.ts"],
    ["src/100% done.ts", "src/100%25%20done.ts"],
    ["src/space name.ts", "src/space%20name.ts"],
    ["src/日本語-é.ts", "src/%E6%97%A5%E6%9C%AC%E8%AA%9E-%C3%A9.ts"],
  ];

  for (const [relPath] of files) {
    writeFileSync(join(nested, relPath), "export const orphan = 1;\n");
  }

  const prefix = ["packages", "a"];

  // Non-empty prefix with rootDir: no double-encoding, exact disambiguation of coexisting percent files.
  for (const [relPath, cliUri] of files) {
    const rebased = rebaseArtifactUri(cliUri, prefix, nested);
    assert.equal(rebased, `packages/a/${cliUri}`, `with rootDir for ${relPath}`);
    assert.equal(decodeUriPath(rebased), `packages/a/${relPath}`, `decoded for ${relPath}`);
    // Idempotent on second pass.
    assert.equal(rebaseArtifactUri(rebased, prefix, nested), rebased, `idempotent for ${relPath}`);
  }

  // Non-empty prefix without rootDir: still no double-encoding.
  for (const [relPath, cliUri] of files) {
    const rebased = rebaseArtifactUri(cliUri, prefix);
    assert.equal(rebased, `packages/a/${cliUri}`, `without rootDir for ${relPath}`);
    assert.equal(
      decodeUriPath(rebased),
      `packages/a/${relPath}`,
      `decoded without rootDir for ${relPath}`,
    );
  }

  // Empty prefix: leaves already-encoded CLI SARIF URIs intact and decodable.
  const emptyDoc = {
    version: "2.1.0",
    runs: [
      {
        results: files.map(([, cliUri]) => ({
          ruleId: "fallow/unused-file",
          locations: [{ physicalLocation: { artifactLocation: { uri: cliUri } } }],
        })),
      },
    ],
  };
  assert.equal(rebaseSarifDocument(emptyDoc, "", nested), false);
  for (const [index, [relPath, cliUri]] of files.entries()) {
    const uri = emptyDoc.runs[0].results[index].locations[0].physicalLocation.artifactLocation.uri;
    assert.equal(uri, cliUri);
    assert.equal(decodeUriPath(uri), relPath);
  }
});

test("rebaseSarifDocument preserves distinct primary and relatedLocations URIs for coexisting a%20b and a b", (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-sarif-related-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const pkg = join(root, "pkg");
  mkdirSync(join(pkg, "src"), { recursive: true });
  writeFileSync(join(pkg, "src", "a%20b.tsx"), "export function Card(props: { x?: string }) {}\n");
  writeFileSync(join(pkg, "src", "a b.tsx"), "import { Card } from './a%20b'; Card({});\n");

  const resultsIndex = buildResultsPathIndex({
    findings: [{ finding_id: "dc1:absent-component-prop:1111", path: "src/a%20b.tsx", line: 1 }],
  });
  const doc = {
    version: "2.1.0",
    runs: [
      {
        results: [
          {
            ruleId: "fallow/absent-component-prop",
            partialFingerprints: { "fallowFinding/v1": "dc1:absent-component-prop:1111" },
            locations: [
              {
                physicalLocation: {
                  artifactLocation: { uri: "src/a%2520b.tsx" },
                  region: { startLine: 1 },
                },
              },
            ],
            relatedLocations: [
              {
                id: 1,
                physicalLocation: {
                  artifactLocation: { uri: "src/a%20b.tsx" },
                  region: { startLine: 1 },
                },
              },
            ],
          },
        ],
      },
    ],
  };

  assert.equal(rebaseSarifDocument(doc, "pkg", pkg, resultsIndex), true);
  const primary = doc.runs[0].results[0].locations[0].physicalLocation.artifactLocation.uri;
  const related = doc.runs[0].results[0].relatedLocations[0].physicalLocation.artifactLocation.uri;
  assert.equal(primary, "pkg/src/a%2520b.tsx");
  assert.equal(decodeUriPath(primary), "pkg/src/a%20b.tsx");
  assert.equal(related, "pkg/src/a%20b.tsx");
  assert.equal(decodeUriPath(related), "pkg/src/a b.tsx");
});
