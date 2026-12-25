/**
 * Contract surfaces generated from Rust and manifest sources of truth.
 *
 * Keep this manifest narrow: it lists committed generated artifacts and the
 * check command that proves they are in sync. Human-authored docs should link
 * to the manifest instead of duplicating this list.
 */

import { existsSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");

const SKILL_CLI_REFERENCE_DIR = "npm/fallow/skills/fallow/references/cli";

/**
 * The per-command CLI reference files of the released `fallow` skill. The
 * agent docs generator regenerates the marked sections of each file, and the
 * split keeps each file small enough for one MCP response. A partial checkout
 * without the skill tree has none.
 */
const SKILL_CLI_REFERENCE_FILES = Object.freeze(
  existsSync(join(REPO_ROOT, SKILL_CLI_REFERENCE_DIR))
    ? readdirSync(join(REPO_ROOT, SKILL_CLI_REFERENCE_DIR))
        .filter((name) => name.endsWith(".md"))
        .toSorted()
        .map((name) => `${SKILL_CLI_REFERENCE_DIR}/${name}`)
    : [],
);

/**
 * The mutation runner companion files that `fallow-mutation-runner` embeds, as paths
 * relative to `tools/mutation-runner/src`. The generator copies each file to
 * `crates/mutation-runner/src/mutation/companion/`, because a published crate cannot read
 * a file outside its own directory.
 */
export const MUTATION_COMPANION_SOURCE_ROOT = "tools/mutation-runner/src";
export const MUTATION_COMPANION_TARGET_ROOT = "crates/mutation-runner/src/mutation/companion";
export const MUTATION_COMPANION_FILES = Object.freeze([
  "adapters/bun-test.mjs",
  "adapters/child-process.mjs",
  "adapters/common.mjs",
  "adapters/node-test-pool.mjs",
  "adapters/node-test-unit.mjs",
  "adapters/node-test.mjs",
  "adapters/vitest-reuse.mjs",
  "adapters/vitest.mjs",
  "companion.mjs",
  "generated-protocol.mjs",
  "protocol.mjs",
  "runtime/bun-config.mjs",
  "runtime/bun-overlay.mjs",
  "runtime/bun-subprocess-preload.mjs",
  "runtime/bun-test-preload.mjs",
  "runtime/child-coverage.mjs",
  "runtime/child-hooks.mjs",
  "runtime/child.mjs",
  "runtime/global.mjs",
  "runtime/node-replay.mjs",
  "runtime/node-subprocess-preload.mjs",
  "runtime/node-test-preload.mjs",
  "runtime/overlay-hook.mjs",
  "runtime/overlay-payload.mjs",
  "runtime/records.mjs",
  "runtime/replay-value.mjs",
  "runtime/replay.mjs",
  "runtime/subprocess-options.mjs",
  "runtime/vitest-replay.mjs",
  "runtime/vitest-setup.mjs",
  "runtime/worker-state.mjs",
  "test-run/vitest.mjs",
]);

/**
 * The code-config worker files that `fallow-code-mode` embeds, as paths
 * relative to `tools/code-worker/src`. The generator copies each file to
 * `crates/code-mode/src/worker/`, because a published crate cannot read a file
 * outside its own directory.
 */
export const CODE_WORKER_SOURCE_ROOT = "tools/code-worker/src";
export const CODE_WORKER_TARGET_ROOT = "crates/code-mode/src/worker";
export const CODE_WORKER_FILES = Object.freeze(["fallow-code-worker.mjs"]);

export const contractSurfaces = Object.freeze([
  {
    id: "config-schema",
    owner: "fallow schema config",
    generatedPaths: ["schema.json", "crates/config/schemas/schema.json"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/analyzer-authoring.md"],
    publicStability: "stable",
    newFindingKind: false,
  },
  {
    id: "config-types",
    owner: "scripts/generate-config-types.mjs",
    generatedPaths: ["npm/fallow/types/config.d.ts"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/analyzer-authoring.md"],
    publicStability: "stable",
    newFindingKind: false,
  },
  {
    id: "plugin-schema",
    owner: "fallow schema plugin",
    generatedPaths: ["plugin-schema.json", "crates/config/schemas/plugin-schema.json"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/plugin-authoring.md"],
    publicStability: "stable",
    newFindingKind: false,
  },
  {
    id: "rule-pack-schema",
    owner: "fallow schema rule-pack",
    generatedPaths: ["rule-pack-schema.json", "crates/config/schemas/rule-pack-schema.json"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/fallow-compliance.md"],
    publicStability: "stable",
    newFindingKind: false,
  },
  {
    id: "capability-schema",
    owner: "fallow schema",
    generatedPaths: ["npm/fallow/capabilities.json"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/analyzer-authoring.md"],
    publicStability: "stable",
    newFindingKind: true,
  },
  {
    id: "rule-registry",
    owner: "fallow schema rules",
    generatedPaths: ["npm/fallow/rule-registry.json"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/analyzer-authoring.md"],
    publicStability: "stable",
    newFindingKind: true,
  },
  {
    id: "cli-reference",
    owner: "fallow schema --cli-reference",
    generatedPaths: ["docs/cli-reference.json"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/reference/cli-internals.md"],
    publicStability: "stable",
    newFindingKind: true,
  },
  {
    id: "output-schema",
    owner: "fallow-schema-emit",
    generatedPaths: ["docs/output-schema.json"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/backwards-compatibility.md", "docs/analyzer-authoring.md"],
    publicStability: "stable",
    newFindingKind: true,
  },
  {
    id: "similar-code-snapshot-schema",
    owner: "fallow-schema-emit --similar-code-snapshot",
    generatedPaths: ["crates/mcp/similar-code-snapshot-schema.json"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/similar-code-analysis.md"],
    publicStability: "stable",
    newFindingKind: false,
  },
  {
    id: "typescript-output-contract",
    owner: "editors/vscode/scripts/codegen-contracts.mjs",
    generatedPaths: [
      "editors/vscode/src/generated/output-contract.d.ts",
      "editors/vscode/src/generated/lsp-initialization-options.d.ts",
      "editors/vscode/src/generated/rules.ts",
      "editors/vscode/package.json",
      "npm/fallow/types/output-contract.d.ts",
    ],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/analyzer-authoring.md"],
    publicStability: "stable",
    newFindingKind: true,
  },
  {
    id: "agent-docs",
    owner: "scripts/generate-agent-docs.mjs",
    generatedPaths: [
      "npm/fallow/skills/fallow/SKILL.md",
      "npm/fallow/skills/fallow/references/cli-reference.md",
      ...SKILL_CLI_REFERENCE_FILES,
      "npm/fallow/skills/fallow/references/rules.md",
      "npm/fallow/skills/fallow/references/mcp.md",
      "scripts/agent-doc-curated-seeds.json",
    ],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/analyzer-authoring.md"],
    publicStability: "stable",
    newFindingKind: true,
  },
  {
    id: "napi-types",
    owner: "crates/napi/scripts/write-dts-entry.mjs",
    generatedPaths: ["crates/napi/index.d.ts"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["crates/napi/README.md"],
    publicStability: "stable",
    newFindingKind: false,
  },
  {
    id: "type-aware-protocol",
    owner: "crates/engine/type-aware-protocol.json",
    generatedPaths: ["tools/type-aware-sidecar/src/generated-protocol.mjs"],
    checkCommand: "npm run generate:contracts:check",
    docs: ["docs/type-aware-analysis.md", "docs/backwards-compatibility.md"],
    publicStability: "stable",
    newFindingKind: false,
  },
  {
    id: "mutation-runner-protocol",
    owner: "crates/mutation-runner/mutation-runner-protocol.json",
    generatedPaths: [`${MUTATION_COMPANION_SOURCE_ROOT}/generated-protocol.mjs`],
    checkCommand: "npm run generate:contracts:check",
    docs: [],
    publicStability: "internal",
    newFindingKind: false,
  },
  {
    id: "mutation-runner-companion",
    owner: MUTATION_COMPANION_SOURCE_ROOT,
    generatedPaths: MUTATION_COMPANION_FILES.map(
      (file) => `${MUTATION_COMPANION_TARGET_ROOT}/${file}`,
    ),
    checkCommand: "npm run generate:contracts:check",
    docs: [],
    publicStability: "internal",
    newFindingKind: false,
  },
  {
    id: "code-worker-companion",
    owner: CODE_WORKER_SOURCE_ROOT,
    generatedPaths: CODE_WORKER_FILES.map((file) => `${CODE_WORKER_TARGET_ROOT}/${file}`),
    checkCommand: "npm run generate:contracts:check",
    docs: [],
    publicStability: "internal",
    newFindingKind: false,
  },
]);

export const contractSurfacePaths = () =>
  [...new Set(contractSurfaces.flatMap((surface) => surface.generatedPaths))].toSorted();
