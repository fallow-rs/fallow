import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";

import { findCandidates } from "./machine-output.mjs";
import { minimalEnvironment } from "./runner.mjs";

const arrayOrEmpty = (value) => (Array.isArray(value) ? value : []);
const isEmptyArray = (value) => Array.isArray(value) && value.length === 0;

const writeSolutionConfigFixture = (root) => {
  writeFileSync(
    resolve(root, "package.json"),
    `${JSON.stringify({ type: "module", main: "src/index.ts" })}\n`,
  );
  writeFileSync(
    resolve(root, "tsconfig.json"),
    `${JSON.stringify({ files: [], references: [{ path: "packages/lib" }] })}\n`,
  );
  mkdirSync(resolve(root, "packages/lib/src"), { recursive: true });
  mkdirSync(resolve(root, "src"), { recursive: true });
  writeFileSync(
    resolve(root, "packages/lib/tsconfig.json"),
    `${JSON.stringify({ compilerOptions: { composite: true, strict: true }, include: ["src"] })}\n`,
  );
  writeFileSync(
    resolve(root, "packages/lib/src/client.ts"),
    "export class Client {\n  used(): void {}\n  execute(): void {}\n}\nnew Client().used();\n",
  );
  writeFileSync(
    resolve(root, "src/index.ts"),
    'import { Client } from "../packages/lib/src/client.js";\nnew Client().used();\n',
  );
};

const validateExpandedSolutionConfigOutput = (output, fail) => {
  const findings = findCandidates(output).length;
  const metadata = Object(output._meta).type_aware;
  const meta = Object(metadata);
  const projects = arrayOrEmpty(meta.projects);
  const valid = [
    findings === 1,
    JSON.stringify(meta.selected_tsconfigs) === JSON.stringify(["packages/lib/tsconfig.json"]),
    projects.length === 1,
    Object(projects[0]).config === "packages/lib/tsconfig.json",
    Object(projects[0]).source === "explicit",
    Object(projects[0]).status === "complete",
    meta.no_static_references_count === 1,
    meta.unresolved_count === 0,
    meta.abstained_count === 0,
    arrayOrEmpty(meta.candidate_decisions).some(
      ({ decision, owning_projects: owningProjects }) =>
        decision === "confirmed-no-static-references" &&
        JSON.stringify(owningProjects) === JSON.stringify(["packages/lib/tsconfig.json"]),
    ),
  ].every(Boolean);
  if (!valid) {
    fail(
      `solution-tsconfig full CLI smoke did not expand the referenced leaf project: ${JSON.stringify(
        { findings, metadata },
      )}`,
    );
  }
};

const validateEmptySolutionConfigOutput = (output, fail) => {
  const findings = findCandidates(output).length;
  const metadata = Object(output._meta).type_aware;
  const meta = Object(metadata);
  const valid = [
    findings === 1,
    isEmptyArray(meta.selected_tsconfigs),
    isEmptyArray(meta.projects),
    meta.unresolved_count === 1,
    meta.abstained_count === 0,
    Object(meta.abstention_reasons).no_project === 1,
    arrayOrEmpty(meta.warnings).some((warning) => String(warning).includes("tsconfig.json")),
    arrayOrEmpty(meta.candidate_decisions).some(
      ({ decision, reason_code: reasonCode }) =>
        decision === "retained-unresolved" && reasonCode === "no-project",
    ),
  ].every(Boolean);
  if (!valid) {
    fail(
      `empty solution-tsconfig full CLI smoke did not fail closed with an unresolved no-project decision: ${JSON.stringify(
        { findings, metadata },
      )}`,
    );
  }
};

const runSolutionConfigCheck = (options, root, fail) => {
  const result = spawnSync(
    options.fallowBin,
    [
      "dead-code",
      "--root",
      root,
      "--only-rules",
      "unused-class-member",
      "--type-aware",
      "--type-aware-project",
      "tsconfig.json",
      "--format",
      "json",
      "--quiet",
      "--no-cache",
    ],
    {
      cwd: root,
      encoding: "utf8",
      env: minimalEnvironment(options.sidecarBin),
      maxBuffer: 16 * 1024 * 1024,
    },
  );
  if (![0, 1].includes(result.status)) {
    fail(
      `solution-tsconfig full CLI smoke failed with exit ${result.status}: stdout=${result.stdout.trim()} stderr=${result.stderr.trim()}`,
    );
  }
  return JSON.parse(result.stdout);
};

export const runSolutionConfigCliSmoke = (options, { ensureFile, fail }) => {
  ensureFile(options.fallowBin, "fallow binary");
  const root = mkdtempSync(resolve(tmpdir(), "fallow-type-aware-solution-"));
  try {
    writeSolutionConfigFixture(root);
    validateExpandedSolutionConfigOutput(runSolutionConfigCheck(options, root, fail), fail);
    writeFileSync(
      resolve(root, "tsconfig.json"),
      `${JSON.stringify({ files: [], references: [] })}\n`,
    );
    validateEmptySolutionConfigOutput(runSolutionConfigCheck(options, root, fail), fail);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};
