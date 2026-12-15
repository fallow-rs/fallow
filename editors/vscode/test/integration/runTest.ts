import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { runTests } from "@vscode/test-electron";

const extensionDevelopmentPath = path.resolve(__dirname, "../../..");
const extensionTestsPath = path.resolve(__dirname, "suite/index.js");
const activationTestsPath = path.resolve(__dirname, "activation/index.js");
const vscodeTestCachePath = path.resolve(
  process.env["FALLOW_VSCODE_TEST_CACHE_PATH"] ??
    path.join(os.tmpdir(), "fallow-vscode-test-cache"),
);
const fixtureWorkspacePath = path.resolve(
  extensionDevelopmentPath,
  "test/integration/fixtures/workspace/package.json",
);

const writeExecutable = (filePath: string, contents: string): void => {
  fs.writeFileSync(filePath, contents, "utf8");
  fs.chmodSync(filePath, 0o755);
};

const createFakeLsp = (binDir: string): string => {
  const lspPath = path.join(binDir, "fallow-lsp");
  const fixturePath = path.join(
    extensionDevelopmentPath,
    "test/integration/fixtures/fallow-lsp.cjs",
  );
  writeExecutable(lspPath, fs.readFileSync(fixturePath, "utf8"));
  return lspPath;
};

const createFakeCli = (binDir: string): void => {
  const cliPath = path.join(binDir, "fallow");
  const logPath = path.join(path.dirname(binDir), ".fallow-cli-log.jsonl");

  writeExecutable(
    cliPath,
    `#!/usr/bin/env node
const fs = require("node:fs");
const args = process.argv.slice(2);

// Respond to the extension's up-front version probe like a real binary: print
// a version and exit WITHOUT logging, so it does not pollute the analysis-call
// log the assertions read. Reported version is current, so version-gated flags
// are not skipped in these fixtures.
if (args[0] === "--version" || args[0] === "-V") {
  process.stdout.write("fallow 3.15.0\\n");
  process.exit(0);
}

const command = args[0] && !args[0].startsWith("-") ? args[0] : "combined";
const logPath = ${JSON.stringify(logPath)};
const stdin = args.includes("--plan") ? fs.readFileSync(0, "utf8") : undefined;
fs.appendFileSync(logPath, JSON.stringify({ command, args, stdin }) + "\\n");

const hash = (content) => require("node:crypto").createHash("sha256").update(content).digest("hex");
const planFile = (path) => {
  const content = fs.readFileSync(path, "utf8");
  const start = content.indexOf("export ");
  return {
    path,
    content_hash: hash(content),
    result_hash: hash(content.replace("export ", "")),
    edits: [{ start, end: start + 7, text: "" }],
  };
};
const approved = stdin === undefined ? undefined : JSON.parse(stdin);
if (approved?.plan.files.some((file) => file.content_hash !== planFile(file.path).content_hash)) {
  process.stdout.write(JSON.stringify({ error: true, message: "src/first.ts changed. Preview again.", exit_code: 2 }));
  process.exit(2);
}
const outputs = {
  "security": {
    schema_version: "3",
    version: "3.15.0",
    elapsed_ms: 0,
    config: { rules: {} },
    security_findings: [{
      kind: "tainted-sink",
      category: "dangerous-html",
      cwe: 79,
      path: "src/index.ts",
      line: 1,
      col: 0,
      severity: "low",
      finding_id: "security:fixture",
      evidence: "untrusted input reaches innerHTML",
      trace: [],
      actions: [],
    }],
    unresolved_edge_files: 0,
    unresolved_callee_sites: 0,
  },
  "combined": {
    schema_version: 3,
    version: "2.45.0",
    elapsed_ms: 12,
    check: {
      unused_files: [{ path: "src/orphan.ts" }],
      unused_exports: [{ path: "src/index.ts", export_name: "unusedExport", line: 3, col: 1 }],
      unused_types: [],
      unused_dependencies: [],
      unused_dev_dependencies: [],
      unused_optional_dependencies: [{ path: "package.json", package_name: "fsevents" }],
      unused_enum_members: [],
      unused_class_members: [],
      unresolved_imports: [],
      unlisted_dependencies: [],
      duplicate_exports: [],
      type_only_dependencies: [],
      circular_dependencies: [],
    },
    duplication: {
      clone_groups: [{
        instances: [{
          file: "src/index.ts",
          start_line: 1,
          end_line: 3,
          start_col: 1,
          end_col: 1,
          fragment: "const value = 1;",
        }],
        token_count: 8,
        line_count: 3,
      }],
      clone_families: [],
      stats: {
        total_files: 1,
        files_with_clones: 1,
        total_lines: 3,
        duplicated_lines: 3,
        total_tokens: 8,
        duplicated_tokens: 8,
        clone_groups: 1,
        clone_instances: 1,
        duplication_percentage: 100,
      },
    },
  },
  "dead-code": {
    unused_files: [{ path: "src/orphan.ts" }],
    unused_exports: [{ path: "src/index.ts", export_name: "unusedExport", line: 3, col: 1 }],
    unused_types: [],
    unused_dependencies: [],
    unused_dev_dependencies: [],
    unused_optional_dependencies: [{ path: "package.json", package_name: "fsevents" }],
    unused_enum_members: [],
    unused_class_members: [],
    unresolved_imports: [],
    unlisted_dependencies: [],
    duplicate_exports: [],
    type_only_dependencies: [],
    circular_dependencies: [],
  },
  "duplication": {
    clone_groups: [{
      instances: [{
        file: "src/index.ts",
        start_line: 1,
        end_line: 3,
        start_col: 1,
        end_col: 1,
        fragment: "const value = 1;",
      }],
      token_count: 8,
      line_count: 3,
    }],
    clone_families: [],
    stats: {
      total_files: 1,
      files_with_clones: 1,
      total_lines: 3,
      duplicated_lines: 3,
      total_tokens: 8,
      duplicated_tokens: 8,
      clone_groups: 1,
      clone_instances: 1,
      duplication_percentage: 100,
    },
  },
  "fix": command === "fix" && args.includes("--dry-run")
    ? {
        dry_run: true,
        plan: { version: 1, files: ["src/first.ts", "src/second.ts"].map(planFile) },
        fixes: [
          {
            type: "remove_export",
            name: "duplicateName",
            path: "src/first.ts",
            line: 2,
          },
          {
            type: "remove_export",
            name: "duplicateName",
            path: "src/second.ts",
            line: 7,
          },
        ],
        total_fixed: 0,
      }
    : {
        dry_run: false,
        fixes: approved?.fixes,
        total_fixed: approved?.fixes.length,
      },
};

const output = outputs[command];
if (!output) {
  console.error("Unsupported fake fallow command:", command);
  process.exit(2);
}

if (command === "fix" && args.includes("--dry-run")) {
  const preview = JSON.stringify(output, null, 2) + "\\n";
  fs.writeFileSync(".preview.json", preview);
  process.stdout.write(preview);
} else {
  process.stdout.write(JSON.stringify(output));
}
`,
  );
};

const createWorkspace = (): string => {
  const workspaceDir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow vscode 漢字-"));
  const vscodeDir = path.join(workspaceDir, ".vscode");
  const binDir = path.join(workspaceDir, "bin");
  const srcDir = path.join(workspaceDir, "src");

  fs.mkdirSync(vscodeDir, { recursive: true });
  fs.mkdirSync(binDir, { recursive: true });
  fs.mkdirSync(srcDir, { recursive: true });
  fs.copyFileSync(fixtureWorkspacePath, path.join(workspaceDir, "package.json"));
  fs.writeFileSync(path.join(srcDir, "index.ts"), "export const unusedExport = 1;\n");
  fs.writeFileSync(path.join(srcDir, "first.ts"), "export const duplicateName = 1;\n");
  fs.writeFileSync(path.join(srcDir, "second.ts"), "\n\n\n\n\n\nexport const duplicateName = 2;\n");
  fs.writeFileSync(path.join(srcDir, "orphan.ts"), "export const orphan = true;\n");

  const lspPath = createFakeLsp(binDir);
  createFakeCli(binDir);

  fs.writeFileSync(
    path.join(vscodeDir, "settings.json"),
    JSON.stringify(
      {
        "fallow.autoDownload": false,
        "fallow.lspPath": lspPath,
      },
      null,
      2,
    ),
    "utf8",
  );

  return workspaceDir;
};

/**
 * A monorepo folder with no root `package.json`. Only a nested package has a
 * manifest, so a root-only activation event does not match it, and the
 * extension must wait until a source file opens.
 */
const createActivationWorkspace = (): string => {
  const workspaceDir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-act-"));
  const vscodeDir = path.join(workspaceDir, ".vscode");
  const binDir = path.join(workspaceDir, "bin");
  const packageSrcDir = path.join(workspaceDir, "packages", "app", "src");

  fs.mkdirSync(vscodeDir, { recursive: true });
  fs.mkdirSync(binDir, { recursive: true });
  fs.mkdirSync(packageSrcDir, { recursive: true });
  fs.copyFileSync(
    fixtureWorkspacePath,
    path.join(workspaceDir, "packages", "app", "package.json"),
  );
  fs.writeFileSync(path.join(packageSrcDir, "index.ts"), "export const value = 1;\n");
  fs.writeFileSync(path.join(workspaceDir, "notes.md"), "# Notes\n");

  const lspPath = createFakeLsp(binDir);
  createFakeCli(binDir);
  fs.writeFileSync(
    path.join(vscodeDir, "settings.json"),
    JSON.stringify({ "fallow.autoDownload": false, "fallow.lspPath": lspPath }, null, 2),
    "utf8",
  );

  return workspaceDir;
};

const runSuite = async (
  workspaceDir: string,
  testsPath: string,
): Promise<void> => {
  const extensionsDir = path.join(workspaceDir, ".vscode-test", "extensions");
  const userDataDir = path.join(workspaceDir, ".vscode-test", "user-data");

  try {
    await runTests({
      cachePath: vscodeTestCachePath,
      extensionDevelopmentPath,
      extensionTestsPath: testsPath,
      launchArgs: [
        workspaceDir,
        "--disable-extensions",
        `--extensions-dir=${extensionsDir}`,
        `--user-data-dir=${userDataDir}`,
      ],
      version: "1.96.0",
    });
  } catch (error) {
    console.error("Failed to run extension tests");
    throw error;
  } finally {
    fs.rmSync(workspaceDir, { recursive: true, force: true });
  }
};

const main = async (): Promise<void> => {
  await runSuite(createWorkspace(), extensionTestsPath);
  await runSuite(createActivationWorkspace(), activationTestsPath);
};

void main();
