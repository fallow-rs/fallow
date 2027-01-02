import { spawn } from "node:child_process";
import { chmod, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// Stub the editor dependencies of commands.ts to exercise the spawn primitive.
vi.mock("vscode", () => ({
  QuickPickItemKind: { Separator: -1 },
  window: {
    showWarningMessage: vi.fn(),
    showInformationMessage: vi.fn(),
    showErrorMessage: vi.fn(async () => undefined),
    showQuickPick: vi.fn(),
    showTextDocument: vi.fn(),
  },
  workspace: { workspaceFolders: undefined },
  commands: { executeCommand: vi.fn() },
  Uri: { file: (fsPath: string) => ({ fsPath }) },
  Range: class {},
}));

vi.mock("node:fs", () => ({ existsSync: () => false }));

vi.mock("../src/config.js", () => ({
  getLspPath: () => "",
  getAutoDownload: () => false,
  getProductionOverride: () => undefined,
  getAuditGate: () => "new-only",
  getAuditWorsened: () => undefined,
  getDuplicationCrossLanguageOverride: () => undefined,
  getDuplicationIgnoreImportsOverride: () => undefined,
  getDuplicationIgnoreSymlinksOverride: () => undefined,
  getDuplicationMinLinesOverride: () => undefined,
  getDuplicationMinOccurrencesOverride: () => undefined,
  getDuplicationMinTokensOverride: () => undefined,
  getDuplicationModeOverride: () => undefined,
  getDuplicationNearOverride: () => undefined,
  getDuplicationSkipLocalOverride: () => undefined,
  getDuplicationThresholdOverride: () => undefined,
  getHealthHotspots: () => true,
  getHealthTopFindings: () => 20,
  getRules: () => ({}),
  getChangedSince: () => "",
  getResolvedConfigPath: () => "",
  getTypeAwareTimeoutSeconds: () => 0,
  getWorkspaceScope: () => "",
  getCodeConfigTrust: () => "deny",
}));

vi.mock("../src/binarySession.js", () => ({ getActiveCli: vi.fn() }));

import { execFallow } from "../src/commands.js";
import { activeChildCount, killActiveChildren, registerChild } from "../src/process-registry.js";

describe("process-registry", () => {
  let dir = "";

  beforeEach(async () => {
    dir = await mkdtemp(join(tmpdir(), "fallow-vscode-registry-"));
  });

  afterEach(async () => {
    killActiveChildren();
    if (dir) {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("tracks an in-flight child and clears it once the process exits", async () => {
    const script = join(dir, "quick.js");
    await writeFile(
      script,
      ["#!/usr/bin/env node", 'process.stdout.write("done");'].join("\n"),
      "utf8",
    );
    await chmod(script, 0o755);

    await expect(execFallow(process.execPath, [script], dir)).resolves.toBe("done");
    // The close handler unregisters the child, so the registry is empty again.
    expect(activeChildCount()).toBe(0);
  });

  it("killActiveChildren terminates an in-flight child mid-run", async () => {
    // A child that would otherwise run far longer than the test: killing it via
    // the registry must make execFallow settle (close fires with a signal),
    // proving deactivate() can reap an orphaned analysis.
    const script = join(dir, "sleep.js");
    await writeFile(
      script,
      [
        "#!/usr/bin/env node",
        "setTimeout(() => process.exit(0), 60000);",
      ].join("\n"),
      "utf8",
    );
    await chmod(script, 0o755);

    const pending = execFallow(process.execPath, [script], dir);

    // Wait until the spawn has registered before reaping.
    await vi.waitFor(() => {
      expect(activeChildCount()).toBe(1);
    });

    killActiveChildren();
    expect(activeChildCount()).toBe(0);

    // The killed child closes via a signal, which execFallow surfaces as a
    // signal-exit rejection rather than hanging the promise.
    await expect(pending).rejects.toThrow(/signal/);
  });

  it("reaps grandchildren spawned by a detached execFallow launcher shim", async () => {
    const pidFile = join(dir, "grandchild.pid");
    const grandchildScript = join(dir, "grandchild.js");
    const shimScript = join(dir, "shim.js");
    await writeFile(
      grandchildScript,
      [
        "#!/usr/bin/env node",
        'const fs = require("node:fs");',
        `fs.writeFileSync(${JSON.stringify(pidFile)}, String(process.pid), "utf8");`,
        "setTimeout(() => process.exit(0), 60000);",
      ].join("\n"),
      "utf8",
    );
    await writeFile(
      shimScript,
      [
        "#!/usr/bin/env node",
        'const { spawn } = require("node:child_process");',
        `spawn(process.execPath, [${JSON.stringify(grandchildScript)}], { stdio: "ignore" });`,
        "setTimeout(() => process.exit(0), 60000);",
      ].join("\n"),
      "utf8",
    );
    await chmod(grandchildScript, 0o755);
    await chmod(shimScript, 0o755);

    const pending = execFallow(process.execPath, [shimScript], dir);

    let grandchildPid = 0;
    try {
      await vi.waitFor(
        async () => {
          const raw = await readFile(pidFile, "utf8");
          grandchildPid = Number(raw.trim());
          expect(grandchildPid).toBeGreaterThan(0);
        },
        { timeout: 10_000 },
      );

      killActiveChildren();
      await expect(pending).rejects.toThrow(/signal/);

      // On POSIX the process-group kill must also terminate the grandchild so a
      // `.bin/fallow` wrapper never orphans the native child.
      await vi.waitFor(
        () => {
          expect(() => process.kill(grandchildPid, 0)).toThrow();
        },
        { timeout: 10_000 },
      );
    } finally {
      if (grandchildPid > 0) {
        try {
          process.kill(grandchildPid, "SIGKILL");
        } catch {
          // Already exited.
        }
      }
    }
  });

  it("kills non-detached children via child.kill without signaling negative PGIDs", async () => {
    const script = join(dir, "non-detached.js");
    await writeFile(script, "setTimeout(() => process.exit(0), 60000);\n", "utf8");
    const child = spawn(process.execPath, [script], { stdio: "ignore" });
    registerChild(child);

    const killSpy = vi.spyOn(process, "kill");
    const childKillSpy = vi.spyOn(child, "kill");
    try {
      killActiveChildren();
      expect(childKillSpy).toHaveBeenCalledWith("SIGTERM");
      expect(killSpy).not.toHaveBeenCalledWith(-child.pid!, expect.anything());
    } finally {
      killSpy.mockRestore();
      childKillSpy.mockRestore();
      try {
        child.kill("SIGKILL");
      } catch {
        // Already exited.
      }
    }
  });
});
