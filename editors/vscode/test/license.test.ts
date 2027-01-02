import { chmod, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

let mockCliPath = "";

vi.mock("vscode", () => ({
  window: {
    showInformationMessage: vi.fn(),
    showErrorMessage: vi.fn(),
    showWarningMessage: vi.fn(),
    showQuickPick: vi.fn(),
    showInputBox: vi.fn(),
    showOpenDialog: vi.fn(),
    withProgress: vi.fn(async (_opts: unknown, task: () => Promise<unknown>) => task()),
  },
  workspace: {
    isTrusted: true,
    workspaceFolders: [{ uri: { fsPath: "/untrusted/workspace" } }],
  },
  ProgressLocation: { Notification: 15 },
}));

vi.mock("../src/binarySession.js", () => ({
  getActiveCli: () => mockCliPath,
}));

vi.mock("../src/config.js", () => ({
  getLicenseShowStatusBar: () => false,
  getTypeAwareTimeoutSeconds: () => 0,
  getCodeConfigTrust: () => "allow",
}));

vi.mock("../src/statusBar.js", () => ({
  getStatusBarLicense: () => ({ kind: "hidden" }),
  setStatusBarLicense: vi.fn(),
}));

import { licenseStatusCommand } from "../src/license.js";

describe("license subprocess hardening", () => {
  let dir = "";
  const savedEnv: Record<string, string | undefined> = {};

  beforeEach(async () => {
    dir = await mkdtemp(path.join(os.tmpdir(), "fallow-vscode-license-"));
    for (const key of [
      "Fallow_Code_Config",
      "FALLOW_CODE_CONFIG",
      "Fallow_Production",
      "FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE",
    ]) {
      savedEnv[key] = process.env[key];
    }
  });

  afterEach(async () => {
    for (const [key, value] of Object.entries(savedEnv)) {
      if (value === undefined) {
        delete process.env[key];
      } else {
        process.env[key] = value;
      }
    }
    if (dir) {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("runs in os.homedir() with FALLOW_CODE_CONFIG=deny and scrubbed environment", async () => {
    const capturePath = path.join(dir, "capture.json");
    const script = path.join(dir, "fake-fallow.cjs");
    await writeFile(
      script,
      [
        "#!/usr/bin/env node",
        'const fs = require("node:fs");',
        `fs.writeFileSync(${JSON.stringify(capturePath)}, JSON.stringify({`,
        "  cwd: process.cwd(),",
        "  codeConfig: process.env.FALLOW_CODE_CONFIG,",
        '  codeConfigKeys: Object.keys(process.env).filter((k) => k.toUpperCase() === "FALLOW_CODE_CONFIG"),',
        '  productionKeys: Object.keys(process.env).filter((k) => k.toUpperCase() === "FALLOW_PRODUCTION"),',
        '  externalCodeKeys: Object.keys(process.env).filter((k) => k.toUpperCase() === "FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE"),',
        "}));",
        'process.stdout.write(JSON.stringify({ kind: "license-status", state: "missing", message: "No license" }));',
      ].join("\n"),
      "utf8",
    );
    await chmod(script, 0o755);

    mockCliPath = script;
    process.env.Fallow_Code_Config = "allow";
    process.env.Fallow_Production = "1";
    process.env.FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE = "1";

    await licenseStatusCommand();

    const captured = JSON.parse(await readFile(capturePath, "utf8")) as {
      cwd: string;
      codeConfig: string;
      codeConfigKeys: string[];
      productionKeys: string[];
      externalCodeKeys: string[];
    };

    expect(await realpath(captured.cwd)).toBe(await realpath(os.homedir()));
    expect(captured.codeConfig).toBe("deny");
    expect(captured.codeConfigKeys).toEqual(["FALLOW_CODE_CONFIG"]);
    expect(captured.productionKeys).toEqual([]);
    expect(captured.externalCodeKeys).toEqual([]);
  });
});
