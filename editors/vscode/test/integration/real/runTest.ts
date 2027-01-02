import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { runTests } from "@vscode/test-electron";
import { resolveExtensionDevelopmentPath } from "./extensionPath.js";

const repositoryExtensionPath = path.resolve(__dirname, "../../../..");
const configuredExtensionPath = process.env["FALLOW_EXTENSION_PATH"];
const extensionDevelopmentPath = resolveExtensionDevelopmentPath(
  repositoryExtensionPath,
  configuredExtensionPath,
);
const extensionTestsPath = path.resolve(__dirname, "suite/index.js");
const vscodeTestCachePath = path.resolve(
  process.env["FALLOW_VSCODE_TEST_CACHE_PATH"] ??
    path.join(os.tmpdir(), "fallow-vscode-test-cache"),
);
const fixtureWorkspacePath = path.resolve(
  repositoryExtensionPath,
  "test/integration/fixtures/real-workspace",
);

const requiredCurrentBinary = (): string => {
  const configured = process.env["FALLOW_BIN"];
  if (!configured) {
    throw new Error("FALLOW_BIN is required for the real VS Code CLI/LSP contract smoke");
  }

  const binary = path.resolve(configured);
  fs.accessSync(binary, fs.constants.X_OK);
  return binary;
};

const configuredLspBinary = (): string | undefined => {
  const configured = process.env["FALLOW_LSP_BIN"];
  if (!configured) return undefined;

  const binary = path.resolve(configured);
  fs.accessSync(binary, fs.constants.X_OK);
  return binary;
};

const writeExecutable = (filePath: string, contents: string): void => {
  fs.writeFileSync(filePath, contents, "utf8");
  fs.chmodSync(filePath, 0o755);
};

interface RealTestWorkspace {
  readonly workspaceDir: string;
  readonly lspPath: string;
}

const createWorkspace = (binary: string): RealTestWorkspace => {
  const workspaceDir = fs.mkdtempSync(
    path.join(fs.realpathSync(os.tmpdir()), "fallow-vscode-real-"),
  );
  const vscodeDir = path.join(workspaceDir, ".vscode");
  const binDir = path.join(workspaceDir, "bin");
  const executableSuffix = process.platform === "win32" ? ".exe" : "";
  const cliPath = path.join(binDir, `fallow${executableSuffix}`);
  const lspPath = path.join(binDir, `fallow-lsp${executableSuffix}`);

  fs.cpSync(fixtureWorkspacePath, workspaceDir, { recursive: true });
  fs.mkdirSync(vscodeDir, { recursive: true });
  fs.mkdirSync(binDir, { recursive: true });
  const lspBinary = configuredLspBinary();
  if (process.platform === "win32") {
    if (!lspBinary) {
      throw new Error("FALLOW_LSP_BIN is required for the real VS Code Windows contract smoke");
    }
    fs.copyFileSync(binary, cliPath);
    fs.copyFileSync(lspBinary, lspPath);
  } else {
    fs.symlinkSync(binary, cliPath);
    if (lspBinary) {
      fs.symlinkSync(lspBinary, lspPath);
    } else {
      writeExecutable(lspPath, '#!/bin/sh\nexec "$FALLOW_BIN" lsp-server "$@"\n');
    }
  }
  fs.writeFileSync(
    path.join(vscodeDir, "settings.json"),
    `${JSON.stringify(
      {
        "fallow.autoDownload": false,
        "fallow.typeAware.enabled": true,
        "fallow.typeAware.require": "complete",
      },
      null,
      2,
    )}\n`,
    "utf8",
  );

  return { workspaceDir, lspPath };
};

const main = async (): Promise<void> => {
  const binary = requiredCurrentBinary();
  // The v4 branch can still carry the v3 Cargo version until release.
  const schema = JSON.parse(
    execFileSync(binary, ["schema", "--format", "json", "--quiet"], {
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
    }),
  );
  if (!schema.rules?.some((rule: { id: string }) => rule.id === "unused-file")) {
    throw new Error("The contract smoke requires a v4 source build");
  }
  const { workspaceDir, lspPath } = createWorkspace(binary);
  const extensionsDir = path.join(workspaceDir, ".vscode-test", "extensions");
  const userDataDir = path.join(workspaceDir, ".vscode-test", "user-data");
  const userSettingsDir = path.join(userDataDir, "User");
  fs.mkdirSync(userSettingsDir, { recursive: true });
  fs.writeFileSync(
    path.join(userSettingsDir, "settings.json"),
    `${JSON.stringify({ "fallow.lspPath": lspPath }, null, 2)}\n`,
    "utf8",
  );

  try {
    await runTests({
      cachePath: vscodeTestCachePath,
      extensionDevelopmentPath,
      extensionTestsEnv: {
        FALLOW_BIN: binary,
        FALLOW_TEST_SOURCE_VERSION: schema.version,
        ...(configuredExtensionPath ? { FALLOW_EXTENSION_PATH: extensionDevelopmentPath } : {}),
      },
      extensionTestsPath,
      launchArgs: [
        workspaceDir,
        "--disable-extensions",
        `--extensions-dir=${extensionsDir}`,
        `--user-data-dir=${userDataDir}`,
      ],
      version: "1.96.0",
    });
  } finally {
    fs.rmSync(workspaceDir, { recursive: true, force: true });
  }
};

void main();
