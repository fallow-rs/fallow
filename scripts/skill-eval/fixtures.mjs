import { spawnSync } from "node:child_process";
import {
  appendFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";

const GIT_OVERRIDE_VARS = [
  "GIT_DIR",
  "GIT_WORK_TREE",
  "GIT_INDEX_FILE",
  "GIT_COMMON_DIR",
  "GIT_OBJECT_DIRECTORY",
  "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

const cleanGitEnv = () => {
  const env = { ...process.env };
  for (const key of GIT_OVERRIDE_VARS) {
    delete env[key];
  }
  env.GIT_CONFIG_GLOBAL = "/dev/null";
  env.GIT_CONFIG_NOSYSTEM = "1";
  return env;
};

const writeFiles = (root, files) => {
  for (const [relativePath, content] of Object.entries(files)) {
    const fullPath = join(root, relativePath);
    mkdirSync(dirname(fullPath), { recursive: true });
    writeFileSync(fullPath, content, "utf8");
  }
};

const runGit = (cwd, args) => {
  const result = spawnSync(
    "git",
    [
      "-c",
      "user.name=Fallow Eval",
      "-c",
      "user.email=eval@fallow.test",
      "-c",
      "commit.gpgsign=false",
      ...args,
    ],
    {
      cwd,
      encoding: "utf8",
      env: cleanGitEnv(),
    },
  );
  if (result.status !== 0) {
    throw new Error(`git ${args.join(" ")} failed: ${result.stderr || result.stdout}`);
  }
};

const BASE_TSCONFIG = JSON.stringify(
  {
    compilerOptions: {
      target: "ES2022",
      module: "ESNext",
      moduleResolution: "bundler",
      strict: true,
    },
    include: ["src"],
  },
  null,
  2,
);

/** Create a TypeScript project with one live export and two unused exports. */
const createDeadCodeFixture = (workspaceDir) => {
  writeFiles(workspaceDir, {
    "package.json": JSON.stringify(
      {
        name: "eval-dead-code",
        version: "1.0.0",
        type: "module",
        main: "src/index.ts",
      },
      null,
      2,
    ),
    "tsconfig.json": BASE_TSCONFIG,
    "src/index.ts":
      'import { activeFormat } from "./utils";\n\nconsole.log(activeFormat("hello"));\n',
    "src/utils.ts": [
      "export const activeFormat = (value: string): string => value.trim().toUpperCase();",
      "",
      "export const unusedLegacyFormatter = (value: string): string => value.toLowerCase();",
      "",
      'export const orphanVersionTag = "legacy-v1";',
      "",
    ].join("\n"),
  });
};

/** Create a project with architecture boundary zones and a multi-hop import path. */
const createArchitectureFixture = (workspaceDir) => {
  writeFiles(workspaceDir, {
    "package.json": JSON.stringify(
      {
        name: "eval-architecture",
        version: "1.0.0",
        type: "module",
        main: "src/index.ts",
      },
      null,
      2,
    ),
    "tsconfig.json": BASE_TSCONFIG,
    ".fallowrc.json": JSON.stringify(
      {
        boundaries: {
          zones: [
            { name: "ui", patterns: ["src/ui/**"] },
            { name: "service", patterns: ["src/service/**"] },
            { name: "db", patterns: ["src/db/**"] },
          ],
          rules: [{ from: "ui", allow: ["service"] }],
        },
      },
      null,
      2,
    ),
    "src/index.ts": 'import { renderUsers } from "./ui/page";\n\nconsole.log(renderUsers());\n',
    "src/ui/page.ts":
      'import { listUsers } from "../service/users";\n\nexport const renderUsers = (): string[] => listUsers();\n',
    "src/service/users.ts":
      'import { queryUsers } from "../db/client";\n\nexport const listUsers = (): string[] => queryUsers();\n',
    "src/db/client.ts": 'export const queryUsers = (): string[] => ["alice", "bob"];\n',
  });
};

/** Create a Git repository whose feature branch introduces one unused export. */
const createPrAuditFixture = (workspaceDir) => {
  writeFiles(workspaceDir, {
    ".gitignore": ".fallow/\n",
    "package.json": JSON.stringify(
      {
        name: "eval-pr-audit",
        version: "1.0.0",
        type: "module",
        main: "src/index.ts",
      },
      null,
      2,
    ),
    "tsconfig.json": BASE_TSCONFIG,
    "src/index.ts":
      'import { computeSubtotal } from "./pricing";\n\nconsole.log(computeSubtotal([10, 20]));\n',
    "src/pricing.ts":
      "export const computeSubtotal = (items: number[]): number => items.reduce((sum, n) => sum + n, 0);\n",
  });
  runGit(workspaceDir, ["init", "-b", "main"]);
  runGit(workspaceDir, ["add", "."]);
  runGit(workspaceDir, ["commit", "-m", "chore: initial baseline"]);
  runGit(workspaceDir, ["checkout", "-b", "feat/pricing-update"]);
  writeFiles(workspaceDir, {
    "src/pricing.ts": [
      "export const computeSubtotal = (items: number[]): number => items.reduce((sum, n) => sum + n, 0);",
      "",
      "export const unusedSeasonalDiscount = (total: number): number => total * 0.9;",
      "",
    ].join("\n"),
  });
  runGit(workspaceDir, ["add", "src/pricing.ts"]);
  runGit(workspaceDir, ["commit", "-m", "feat: add seasonal discount helper"]);
};

/** Create a project with existing formatter and linter, before Fallow setup. */
const createSetupFixture = (workspaceDir) => {
  writeFiles(workspaceDir, {
    "package.json": JSON.stringify(
      {
        name: "eval-setup-project",
        version: "1.0.0",
        type: "module",
        scripts: {
          lint: "oxlint",
          format: "oxfmt --check .",
          typecheck: "tsc --noEmit",
        },
        devDependencies: {
          oxfmt: "^0.79.0",
          oxlint: "^1.94.0",
          typescript: "^5.8.0",
        },
      },
      null,
      2,
    ),
    "tsconfig.json": BASE_TSCONFIG,
    "src/index.ts": 'import { greet } from "./greet";\n\nconsole.log(greet("world"));\n',
    "src/greet.ts": "export const greet = (name: string): string => `Hello, ${name}`;\n",
  });
};

/** Create a project with a deliberately complex function for health threshold checks. */
const createHealthFixture = (workspaceDir) => {
  writeFiles(workspaceDir, {
    "package.json": JSON.stringify(
      {
        name: "eval-health",
        version: "1.0.0",
        type: "module",
        main: "src/index.ts",
      },
      null,
      2,
    ),
    "tsconfig.json": BASE_TSCONFIG,
    "src/index.ts":
      'import { evaluatePricingTier } from "./pricing";\n\nconsole.log(evaluatePricingTier("pro", 120, true, false, "EU"));\n',
    "src/pricing.ts": [
      "export function evaluatePricingTier(",
      "  plan: string,",
      "  seats: number,",
      "  annual: boolean,",
      "  nonprofit: boolean,",
      "  region: string,",
      "): number {",
      "  let base = 10;",
      '  if (plan === "enterprise") {',
      "    base = seats > 100 ? 80 : seats > 50 ? 90 : 100;",
      "    if (annual && !nonprofit) {",
      "      base *= 0.85;",
      "    } else if (annual && nonprofit) {",
      "      base *= 0.7;",
      "    } else if (nonprofit) {",
      "      base *= 0.8;",
      "    }",
      '  } else if (plan === "pro") {',
      "    base = seats > 20 ? 35 : 45;",
      "    if (annual) {",
      "      base *= 0.9;",
      "    }",
      "    if (nonprofit) {",
      "      base *= 0.75;",
      "    }",
      "  } else {",
      "    base = seats > 5 ? 15 : 0;",
      "  }",
      '  if (region === "EU" || region === "UK") {',
      "    return Math.round(base * 1.2);",
      '  } else if (region === "APAC") {',
      "    return Math.round(base * 1.1);",
      "  }",
      "  return Math.round(base);",
      "}",
      "",
    ].join("\n"),
  });
};

const copyPublicFixture = (name) => (workspaceDir) =>
  cpSync(new URL(`../../tests/fixtures/${name}/`, import.meta.url), workspaceDir, {
    recursive: true,
  });

const createDiffFixture = (workspaceDir) => {
  copyPublicFixture("basic-project")(workspaceDir);
  runGit(workspaceDir, ["init", "-b", "main"]);
  runGit(workspaceDir, ["add", "."]);
  runGit(workspaceDir, ["commit", "-m", "chore: initial baseline"]);
  appendFileSync(join(workspaceDir, "src/utils.ts"), "\nexport const newUnusedExport = 123;\n");
};

export const FIXTURE_BUILDERS = {
  "basic-project": copyPublicFixture("basic-project"),
  "duplicate-code": copyPublicFixture("duplicate-code"),
  diff: createDiffFixture,
  "dead-code": createDeadCodeFixture,
  "dead-code-output-cap": (workspaceDir) => {
    createDeadCodeFixture(workspaceDir);
    // Unused files push the full report over 8 KiB without adding unused exports.
    for (let i = 0; i < 16; i += 1) {
      writeFileSync(join(workspaceDir, `src/unreferenced-${i}.ts`), "export {};\n");
    }
  },
  architecture: createArchitectureFixture,
  "pr-audit": createPrAuditFixture,
  setup: createSetupFixture,
  health: createHealthFixture,
};

/** Build a named fixture inside `workspaceDir`. */
export const createFixture = (fixtureName, workspaceDir) => {
  const builder = FIXTURE_BUILDERS[fixtureName];
  if (!builder) {
    throw new Error(`unknown eval fixture: ${fixtureName}`);
  }
  mkdirSync(workspaceDir, { recursive: true });
  builder(workspaceDir);
};

/**
 * Copy a released skill tree into an isolated directory inside the eval
 * sandbox (outside both the maintainer checkout and the project workspace).
 */
export const stageSkillCopy = ({ repoRoot, skillRoot, skillName }) => {
  const sourceDir = join(repoRoot, "npm", "fallow", "skills", skillName);
  if (!existsSync(sourceDir)) {
    throw new Error(`released skill not found: ${sourceDir}`);
  }
  const skillDir = join(skillRoot, skillName);
  mkdirSync(dirname(skillDir), { recursive: true });
  cpSync(sourceDir, skillDir, { recursive: true });
  return {
    skillDir,
    skillMdPath: join(skillDir, "SKILL.md"),
  };
};

const SNAPSHOT_IGNORED_DIRS = new Set([".fallow", ".git"]);

/** Snapshot all project files in `workspaceDir` (excluding `.fallow/` and `.git/`). */
export const snapshotWorkspaceFiles = (workspaceDir) => {
  const files = new Map();
  const walk = (dir, prefix) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (entry.isDirectory() && SNAPSHOT_IGNORED_DIRS.has(entry.name)) continue;
      const relativePath = prefix ? `${prefix}/${entry.name}` : entry.name;
      const fullPath = join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(fullPath, relativePath);
      } else if (entry.isFile()) {
        files.set(relativePath, readFileSync(fullPath, "utf8"));
      }
    }
  };
  if (existsSync(workspaceDir)) {
    walk(workspaceDir, "");
  }
  return files;
};
