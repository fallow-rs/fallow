import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

import {
  CODE_WORKER_FILES,
  CODE_WORKER_SOURCE_ROOT,
  MUTATION_COMPANION_FILES,
  MUTATION_COMPANION_SOURCE_ROOT,
  contractSurfaces,
} from "./contract-surfaces.mjs";
import { checkGithubActionsPathFilter } from "./check-contract-surfaces.mjs";

test("contract surface ids and generated paths are unique relative literals", () => {
  const ids = contractSurfaces.map((surface) => surface.id);
  assert.deepEqual(ids, [...new Set(ids)]);

  for (const surface of contractSurfaces) {
    assert.match(surface.id, /^[a-z0-9-]+$/);
    assert.ok(surface.generatedPaths.length > 0, `${surface.id} has generated paths`);
    assert.ok(surface.checkCommand.length > 0, `${surface.id} has a check command`);
    assert.ok(surface.owner.length > 0, `${surface.id} has an owner`);

    for (const generatedPath of surface.generatedPaths) {
      assert.equal(generatedPath.startsWith("/"), false, generatedPath);
      assert.equal(generatedPath.includes("\\"), false, generatedPath);
      assert.doesNotMatch(generatedPath, /[*?]/, generatedPath);
    }
  }

  const paths = contractSurfaces.flatMap((surface) => surface.generatedPaths);
  assert.deepEqual(paths, [...new Set(paths)]);
});

test("current CI rust path filter covers generated contract surfaces", () => {
  const workflow = readFileSync(".github/workflows/ci.yml", "utf8");
  const result = checkGithubActionsPathFilter(workflow, contractSurfaces, {
    filterName: "rust",
  });

  assert.deepEqual(result.missing, []);
});

test("CI path filter check reports uncovered generated contract paths", () => {
  const workflow = `
jobs:
  changes:
    steps:
      - uses: dorny/paths-filter@v4
        with:
          filters: |
            rust:
              - 'schema.json'
`;

  const result = checkGithubActionsPathFilter(
    workflow,
    [
      {
        id: "fixture",
        owner: "fixture",
        generatedPaths: ["schema.json", "docs/output-schema.json"],
        checkCommand: "fixture",
        docs: [],
        publicStability: "stable",
        newFindingKind: true,
      },
    ],
    { filterName: "rust" },
  );

  assert.deepEqual(result.missing, [
    {
      path: "docs/output-schema.json",
      surfaceId: "fixture",
    },
  ]);
});

test("every mutation companion runtime source has an embedded copy", () => {
  const sources = readdirSync(MUTATION_COMPANION_SOURCE_ROOT, {
    recursive: true,
    withFileTypes: true,
  })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".mjs"))
    .map((entry) =>
      `${entry.parentPath}/${entry.name}`
        .replaceAll("\\", "/")
        .slice(MUTATION_COMPANION_SOURCE_ROOT.length + 1),
    )
    .toSorted();

  assert.deepEqual([...MUTATION_COMPANION_FILES].toSorted(), sources);
  const companion = contractSurfaces.find((surface) => surface.id === "mutation-runner-companion");
  assert.deepEqual(
    companion.generatedPaths,
    MUTATION_COMPANION_FILES.map((file) => `crates/mutation-runner/src/mutation/companion/${file}`),
  );
});

test("every code worker runtime source has an embedded copy", () => {
  const sources = readdirSync(CODE_WORKER_SOURCE_ROOT, {
    recursive: true,
    withFileTypes: true,
  })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".mjs"))
    .map((entry) =>
      `${entry.parentPath}/${entry.name}`
        .replaceAll("\\", "/")
        .slice(CODE_WORKER_SOURCE_ROOT.length + 1),
    )
    .toSorted();

  assert.deepEqual([...CODE_WORKER_FILES].toSorted(), sources);
  const companion = contractSurfaces.find((surface) => surface.id === "code-worker-companion");
  assert.deepEqual(
    companion.generatedPaths,
    CODE_WORKER_FILES.map((file) => `crates/code-mode/src/worker/${file}`),
  );
});
