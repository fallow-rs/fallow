import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { cliReferenceFiles } from "./generate-agent-docs.mjs";
import {
  KNOWN_STALE_SCHEMA_VERSIONS,
  auditEmittedVersions,
  auditSchemaVersions,
  expectedSchemaVersion,
  findEmittedVersions,
  findSchemaVersions,
  loadOutputSchema,
  rewriteEmittedVersions,
  rewriteSchemaVersions,
  rewriteServerCard,
  serverCardVersions,
  workspaceVersion,
} from "./sync-emitted-versions.mjs";

const fallowOutputExample = `# Reference

\`\`\`json
{
  "kind": "agent-install",
  "schema_version": 1,
  "fallow_version": "3.16.0",
  "root": "/abs/path"
}
\`\`\`

\`\`\`json
{
  "kind": "health",
  "schema_version": 7,
  "version": "3.16.0",
  "elapsed_ms": 32
}
\`\`\`
`;

test("both emitted version keys are found in fallow output examples", () => {
  const found = findEmittedVersions(fallowOutputExample);

  assert.deepEqual(
    found.map((entry) => ({ key: entry.key, line: entry.line, version: entry.version })),
    [
      { key: "fallow_version", line: 7, version: "3.16.0" },
      { key: "version", line: 16, version: "3.16.0" },
    ],
  );
});

test("third-party versions never count as fallow output", () => {
  const source = `# Reference

A dependency example, not fallow output:

\`\`\`json
{
  "name": "demo-app",
  "version": "1.4.2",
  "dependencies": {
    "react": "19.0.0"
  }
}
\`\`\`

Dependency findings nested inside a fallow payload keep their own versions:

\`\`\`json
{
  "kind": "dead-code",
  "schema_version": 7,
  "version": "3.21.0",
  "unused_dependencies": [{ "name": "lodash", "version": "4.17.21" }],
  "tooling": { "name": "typescript", "version": "5.9.2" }
}
\`\`\`

Prose mentioning "version": "2.0.0" outside a code fence is not output either.

\`\`\`bash
fallow --version   # prints "version": "3.21.0"
\`\`\`
`;

  const found = findEmittedVersions(source);

  assert.deepEqual(
    found.map((entry) => ({ key: entry.key, version: entry.version })),
    [{ key: "version", version: "3.21.0" }],
  );
  assert.equal(rewriteEmittedVersions(source, "3.22.0"), source.replace('"3.21.0",', '"3.22.0",'));
});

test("a real dependency lockfile embedded as an example stays untouched", () => {
  const lockfile = readFileSync("tools/type-aware-sidecar/package-lock.json", "utf8");
  const source = ["```json", lockfile, "```"].join("\n");
  const thirdPartyVersions = lockfile.match(/"version": "[0-9]/gu) ?? [];

  assert.ok(thirdPartyVersions.length > 0, "the fixture must carry dependency versions");
  assert.deepEqual(findEmittedVersions(source), []);
});

test("an anchor that follows the version key still marks the object", () => {
  const source = [
    "```json",
    "{",
    '  "version": "3.20.0",',
    '  "schema_version": 7',
    "}",
    "```",
  ].join("\n");

  assert.equal(findEmittedVersions(source).length, 1);
});

test("a truncated example still reports its emitted version", () => {
  const source = [
    "```json",
    "{",
    '  "schema_version": 7,',
    '  "version": "3.20.0",',
    "  ...",
    "```",
  ].join("\n");

  assert.deepEqual(
    findEmittedVersions(source).map((entry) => entry.version),
    ["3.20.0"],
  );
});

test("rewriting updates every emitted key and leaves the document otherwise intact", () => {
  const updated = rewriteEmittedVersions(fallowOutputExample, "3.21.0");

  assert.equal(updated, fallowOutputExample.replaceAll("3.16.0", "3.21.0"));
  assert.deepEqual(
    findEmittedVersions(updated).map((entry) => entry.version),
    ["3.21.0", "3.21.0"],
  );
});

test("the server card carries the version in every package entry as well as the root", () => {
  const card = {
    name: "io.github.fallow-rs/fallow",
    version: "3.16.0",
    packages: [{ identifier: "fallow", version: "3.16.0" }],
  };

  assert.deepEqual(serverCardVersions(card), [
    { label: "version", version: "3.16.0" },
    { label: "packages[0].version", version: "3.16.0" },
  ]);
  assert.deepEqual(rewriteServerCard(card, "3.21.0"), {
    name: "io.github.fallow-rs/fallow",
    version: "3.21.0",
    packages: [{ identifier: "fallow", version: "3.21.0" }],
  });
  assert.deepEqual(Object.keys(rewriteServerCard(card, "3.21.0")), Object.keys(card));
});

test("the repository's emitted version strings match the workspace version", () => {
  const result = auditEmittedVersions({});

  assert.equal(result.version, workspaceVersion());
  assert.deepEqual(result.drift, []);
  assert.ok(
    result.sites.some((site) => site.path.startsWith("npm/fallow/skills/")),
    "the gate must cover the published skill contract",
  );
  assert.ok(
    result.sites.filter((site) => site.path === "server.json").length >= 2,
    "the gate must cover both server.json version fields",
  );
});

test("the gate catches a skill example that rotted several releases ago", () => {
  const skillDir = "npm/fallow/skills/fallow";
  const reference = cliReferenceFiles(skillDir)
    .map((file) => readFileSync(join(skillDir, file), "utf8"))
    .join("\n");
  const current = workspaceVersion();
  const rotted = reference.replaceAll(`"${current}"`, '"3.16.0"');
  const found = findEmittedVersions(rotted);

  assert.ok(found.length > 0, "the reference must carry fallow output examples");
  assert.ok(
    found.every((entry) => entry.version === "3.16.0"),
    "every emitted string in the reference must be detected, not just the first key",
  );
  assert.deepEqual([...new Set(found.map((entry) => entry.key))].toSorted(), [
    "fallow_version",
    "version",
  ]);
});

test("server.json rewrites round-trip byte-identically", () => {
  const source = readFileSync("server.json", "utf8");
  const rewritten = `${JSON.stringify(rewriteServerCard(JSON.parse(source), workspaceVersion()), null, 2)}\n`;

  assert.equal(rewritten, source);
});

test("a comment quoting the anchor key does not anchor its object", () => {
  // JSON_LANGUAGES admits jsonc/json5, so prose inside a comment reaches the
  // scanner as ordinary text. Without comment skipping, this reads as a fallow
  // envelope and rewrites lodash's version.
  for (const comment of [
    '// "schema_version": 7 is what a fallow envelope looks like',
    '/* "schema_version": 7 */',
  ]) {
    const source = [
      "```jsonc",
      "{",
      `  ${comment}`,
      '  "name": "lodash",',
      '  "version": "4.17.21"',
      "}",
      "```",
    ].join("\n");

    assert.deepEqual(findEmittedVersions(source), [], `anchor inside ${comment} must not count`);
  }
});

test("a commented-out version inside a real envelope is left alone", () => {
  const source = [
    "```jsonc",
    "{",
    '  "schema_version": 7,',
    '  // "version": "4.17.21", <- the old pinned value, kept for reference',
    '  "version": "3.21.0"',
    "}",
    "```",
  ].join("\n");

  const found = findEmittedVersions(source);
  assert.equal(found.length, 1, "only the live value is a candidate");
  assert.equal(found[0].version, "3.21.0");

  const rewritten = rewriteEmittedVersions(source, "3.22.0");
  assert.ok(rewritten.includes('// "version": "4.17.21"'), "the commented pin survives verbatim");
  assert.ok(rewritten.includes('"version": "3.22.0"'), "the live value is rewritten");
});

test("the package script rejects a bad version before it reads a surface", () => {
  // A bad value stops the run in argument parsing, so the test writes no file.
  const result = spawnSync(
    process.execPath,
    ["scripts/sync-emitted-versions.mjs", "--check", "--version", "not-a-version"],
    { cwd: fileURLToPath(new URL("..", import.meta.url)), encoding: "utf8" },
  );
  assert.equal(result.status, 1);
  assert.equal(result.stdout, "");
  assert.equal(result.stderr, "--version expects a semantic version, got: not-a-version\n");
});

const schema = loadOutputSchema();
const resolve = (site) => expectedSchemaVersion(site, { schema });

test("the skill examples carry the schema_version the output schema gives", () => {
  const result = auditSchemaVersions({});

  assert.deepEqual(
    result.drift.map((site) => `${site.file}:${site.line} ${site.raw} -> ${site.expected.raw}`),
    [],
  );
  assert.deepEqual(
    result.unidentified.map((site) => `${site.file}:${site.line} ${site.expected.reason}`),
    [],
  );
  for (const kind of ["dead-code", "duplication", "combined", "audit", "health", "security"]) {
    assert.ok(
      result.sites.some((site) => site.kind === kind && site.path.length === 0),
      `the gate must cover the ${kind} example`,
    );
  }
});

test("a stale nested section is checked against the definition of its parent property", () => {
  const source = [
    "```json",
    "{",
    '  "kind": "audit",',
    '  "schema_version": 1,',
    '  "dead_code": {',
    '    "schema_version": 3,',
    '    "findings": []',
    "  },",
    "  ...",
    "```",
  ].join("\n");

  const sites = findSchemaVersions(source);
  assert.deepEqual(
    sites.map((site) => ({ kind: site.kind, path: site.path, raw: site.raw })),
    [
      { kind: "audit", path: [], raw: "1" },
      { kind: "audit", path: ["dead_code"], raw: "3" },
    ],
  );
  const check = resolve(sites[1]);
  assert.ok(check.ok);
  assert.notEqual(check.raw, "3");
  assert.equal(
    rewriteSchemaVersions(source, resolve),
    source.replace('"schema_version": 3', `"schema_version": ${check.raw}`),
  );
});

test("the security report replaces a string schema version with an integer", () => {
  const source = '```json\n{ "kind": "security", "schema_version": "4" }\n```\n';
  const rewritten = rewriteSchemaVersions(source, resolve);

  assert.equal(rewritten, source.replace('"4"', "1"));
});

test("an envelope the gate cannot identify fails instead of passing unchecked", () => {
  const source = '```json\n{ "schema_version": 7, "version": "3.53.0", "total_flags": 0 }\n```\n';
  const [site] = findSchemaVersions(source);

  assert.equal(resolve(site).ok, false);
  assert.equal(rewriteSchemaVersions(source, resolve), source);
});

test("a document without kind needs a schema pin on its fence", () => {
  const unpinned = '```json\n{ "schema_version": "1", "verdicts": [] }\n```\n';
  const pinned =
    '```json schema=SimilarCodeVerdictInput\n{ "schema_version": "0", "verdicts": [] }\n```\n';
  const unknown = '```json schema=NoSuchDefinition\n{ "schema_version": "1" }\n```\n';

  assert.equal(resolve(findSchemaVersions(unpinned)[0]).ok, false);
  assert.deepEqual(resolve(findSchemaVersions(pinned)[0]), { ok: true, raw: '"1"' });
  assert.equal(resolve(findSchemaVersions(unknown)[0]).ok, false);
});

test("an envelope inside an array names the array in its failure", () => {
  const source = '```json\n{ "kind": "audit", "items": [{ "schema_version": 3 }] }\n```\n';
  const result = resolve(findSchemaVersions(source)[0]);

  assert.equal(result.ok, false);
  assert.match(result.reason, /at `\[\]`/u);
});

test("a decimal schema_version is never rewritten into a different number", () => {
  const source = '```json\n{ "kind": "health", "schema_version": 2.5 }\n```\n';

  assert.deepEqual(findSchemaVersions(source), []);
  assert.equal(rewriteSchemaVersions(source, resolve), source);
});

test("a named format version and third-party objects are outside the schema gate", () => {
  const source = [
    "```json",
    '[{ "schema_version": "fallow-security-verdict/v1", "finding_id": "sec-a" }]',
    "```",
    "```json",
    '{ "name": "demo", "version": "1.0.0" }',
    "```",
  ].join("\n");

  assert.deepEqual(findSchemaVersions(source), []);
});

test("each root kind gets its version from its root branch", () => {
  const kinds = schema.definitions.FallowOutput.oneOf.map(
    (branch) => branch.allOf.find((part) => part.properties?.kind).properties.kind.const,
  );
  for (const kind of kinds) {
    const [site] = findSchemaVersions(
      `\`\`\`json\n{ "kind": "${kind}", "schema_version": 9 }\n\`\`\`\n`,
    );
    const result = resolve(site);
    if (kind === "hooks-status") {
      // This report has no `schema_version`, so an example must not show one.
      assert.equal(result.ok, false, kind);
    } else {
      assert.deepEqual(result, { ok: true, raw: "1" }, kind);
    }
  }
  for (const shared of ["hooks-uninstall", "license-deactivate", "telemetry-disable"]) {
    assert.ok(kinds.includes(shared), shared);
  }
});

test("the check accepts a known stale version only in its file", () => {
  const root = mkdtempSync(join(tmpdir(), "fallow-known-stale-"));
  try {
    const [known] = KNOWN_STALE_SCHEMA_VERSIONS;
    const example = (raw) =>
      `\`\`\`json\n{ "kind": "${known.kind}", "schema_version": ${raw} }\n\`\`\`\n`;
    mkdirSync(join(root, "docs"), { recursive: true });
    mkdirSync(dirname(join(root, known.file)), { recursive: true });
    writeFileSync(join(root, "docs/output-schema.json"), JSON.stringify(schema));
    writeFileSync(join(root, known.file), example(known.raw));
    assert.deepEqual(auditSchemaVersions({ root }).drift, []);

    const other = join(dirname(known.file), "other.md");
    writeFileSync(join(root, other), example(known.raw));
    writeFileSync(join(root, known.file), example("2"));
    assert.deepEqual(
      auditSchemaVersions({ root })
        .drift.map((site) => site.file)
        .toSorted(),
      [known.file, other],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
