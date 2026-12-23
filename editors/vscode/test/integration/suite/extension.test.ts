import * as assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";
// VS Code injects this module into the extension host at runtime.
// fallow-ignore-next-line unlisted-dependency
import * as vscode from "vscode";
import { openFileCommand } from "../../../src/openFileCommand.js";
import type { FallowCheckResult, FallowDuplicationResult, FallowFixResult } from "../../../src/types.js";

interface ExtensionApi {
  readonly runAnalysis: (context: vscode.ExtensionContext) => Promise<{
    check: FallowCheckResult | null;
    duplication: FallowDuplicationResult | null;
  }>;
  readonly runFix: (
    context: vscode.ExtensionContext,
    dryRun: boolean,
  ) => Promise<FallowFixResult | null>;
}

const defaultRules = {
  "unused-file": true,
  "unused-export": true,
  "unused-type": true,
  "unused-dependency": true,
  "unused-dev-dependency": true,
  "unused-optional-dependency": true,
  "unused-enum-member": true,
  "unused-class-member": true,
  "unresolved-import": true,
  "unlisted-dependency": true,
  "duplicate-export": true,
  "type-only-dependency": true,
  "circular-dependency": true,
};

const workspaceFolder = (): vscode.WorkspaceFolder => {
  const folder = vscode.workspace.workspaceFolders?.[0];
  assert.ok(folder, "workspace folder should exist");
  return folder;
};

/**
 * Minimal in-memory `Memento` so `runAnalysis` can resolve the workspace-scope
 * override (`context.workspaceState`) the way the real extension context does.
 */
const inMemoryMemento = (): vscode.Memento => {
  const store = new Map<string, unknown>();
  return {
    keys: () => [...store.keys()],
    get: <T>(key: string, defaultValue?: T): T | undefined =>
      store.has(key) ? (store.get(key) as T) : defaultValue,
    update: (key: string, value: unknown): Thenable<void> => {
      if (value === undefined) {
        store.delete(key);
      } else {
        store.set(key, value);
      }
      return Promise.resolve();
    },
  };
};

const testContext = (): vscode.ExtensionContext =>
  ({
    globalStorageUri: vscode.Uri.file(path.join(workspaceFolder().uri.fsPath, ".global-storage")),
    workspaceState: inMemoryMemento(),
  }) as vscode.ExtensionContext;

const cliLogPath = (): string => path.join(workspaceFolder().uri.fsPath, ".fallow-cli-log.jsonl");

const readCliLog = (): Array<{ command: string; args: string[] }> => {
  const logPath = cliLogPath();
  if (!fs.existsSync(logPath)) {
    return [];
  }

  return fs
    .readFileSync(logPath, "utf8")
    .trim()
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line) as { command: string; args: string[] });
};

const readFixCommands = (): Array<{ command: string; args: string[] }> =>
  readCliLog().filter((entry) => entry.command === "fix");

/**
 * CLI commands the extension spawns that are NOT the sidebar dead-code +
 * duplication analysis: monorepo discovery for the workspace picker, and the
 * lazily-spawned health / audit / security / coverage / fix surfaces. The
 * combined-mode assertions filter these out so they only inspect the analysis
 * itself.
 */
const NON_ANALYSIS_COMMANDS = new Set([
  "project",
  "health",
  "audit",
  "security",
  "coverage",
  "fix",
]);

const runAnalysisAndReadCliLog = async (
  api: ExtensionApi,
): Promise<Array<{ command: string; args: string[] }>> => {
  const result = await api.runAnalysis(testContext());

  assert.ok(result.check, "check result should be available");
  assert.ok(result.duplication, "duplication result should be available");

  return readCliLog();
};

describe("Fallow VS Code extension", () => {
  let api: ExtensionApi;
  const windowApi = vscode.window as any;
  const originalShowQuickPick = vscode.window.showQuickPick;
  const originalShowTextDocument = vscode.window.showTextDocument;
  const originalShowErrorMessage = vscode.window.showErrorMessage;
  const originalShowWarningMessage = vscode.window.showWarningMessage;
  const originalShowInformationMessage = vscode.window.showInformationMessage;

  before(async () => {
    const extension = vscode.extensions.getExtension("fallow-rs.fallow-vscode");
    assert.ok(extension, "extension should be discoverable");
    api = (await extension.activate()) as ExtensionApi;
  });

  beforeEach(() => {
    windowApi.showInformationMessage = async () => undefined;
  });

  afterEach(async () => {
    if (fs.existsSync(cliLogPath())) {
      fs.rmSync(cliLogPath(), { force: true });
    }

    await vscode.workspace
      .getConfiguration("fallow")
      .update("rules", defaultRules, vscode.ConfigurationTarget.Workspace);
    await vscode.workspace
      .getConfiguration("fallow")
      .update("changedSince", "", vscode.ConfigurationTarget.Workspace);
    const config = vscode.workspace.getConfiguration("fallow");
    for (const key of [
      "security.enabled",
      "duplication.mode",
      "duplication.near",
      "duplication.threshold",
      "duplication.minTokens",
      "duplication.minLines",
      "duplication.minOccurrences",
      "duplication.skipLocal",
      "duplication.crossLanguage",
      "duplication.ignoreImports",
      "duplication.ignoreSymlinks",
    ]) {
      await config.update(key, undefined, vscode.ConfigurationTarget.Workspace);
    }

    windowApi.showQuickPick = originalShowQuickPick;
    windowApi.showTextDocument = originalShowTextDocument;
    windowApi.showErrorMessage = originalShowErrorMessage;
    windowApi.showWarningMessage = originalShowWarningMessage;
    windowApi.showInformationMessage = originalShowInformationMessage;
  });

  it("registers the expected commands", async () => {
    const commands = await vscode.commands.getCommands(true);

    assert.ok(commands.includes("fallow.analyze"));
    assert.ok(commands.includes("fallow.reloadAnalysis"));
    assert.ok(commands.includes("fallow.health.reload"));
    assert.ok(commands.includes("fallow.audit"));
    assert.ok(commands.includes("fallow.analyzeSecurity"));
    for (const command of [
      "fallow.license.activate",
      "fallow.license.status",
      "fallow.license.refresh",
      "fallow.license.deactivate",
    ]) {
      assert.ok(commands.includes(command), `${command} should be registered`);
    }
    assert.ok(commands.includes("fallow.setBaselineAtHead"));
    assert.ok(commands.includes("fallow.fix"));
    assert.ok(commands.includes("fallow.fixDryRun"));
    assert.ok(commands.includes("fallow.restart"));
    // Escape hatch for a stuck-hidden workspace (discussion #287); if it is
    // unregistered the startup nudge's "Show all findings" action throws.
    assert.ok(commands.includes("fallow.resetDiagnosticFilters"));
    // The "imported by N files" Code Lens routes here; if it is unregistered, clicking a
    // lens throws "command 'fallow.showReferences' not found".
    assert.ok(commands.includes("fallow.showReferences"));
  });

  it("opens a Unicode finding path within the Unicode workspace", async () => {
    const uri = vscode.Uri.joinPath(workspaceFolder().uri, "src", "漢 字.ts");
    fs.writeFileSync(uri.fsPath, "// first line\nexport const value = true;\n", "utf8");
    const command = openFileCommand(uri.fsPath, 2);

    await vscode.commands.executeCommand(command.command, ...(command.arguments ?? []));

    const editor = vscode.window.activeTextEditor;
    assert.equal(editor?.document.uri.fsPath, uri.fsPath);
    assert.equal(editor?.selection.active.line, 1);
  });

  for (const { command, key } of [
    { command: "fallow.enableSecurity", key: "security.enabled" },
    { command: "fallow.enableHealth", key: "health.enabled" },
  ]) {
    it(`sets ${key} in workspace settings from ${command}`, async () => {
      const workspaceValue = (): boolean | undefined =>
        vscode.workspace.getConfiguration("fallow").inspect<boolean>(key)?.workspaceValue;
      assert.equal(workspaceValue(), undefined);

      try {
        await vscode.commands.executeCommand(command);
        assert.equal(workspaceValue(), true);
      } finally {
        await vscode.workspace
          .getConfiguration("fallow")
          .update(key, undefined, vscode.ConfigurationTarget.Workspace);
      }
    });
  }

  // `fallow.openSettings` goes through `runCommands` so that Grok Build (formerly Cursor) does not
  // send the Settings editor pane to the extension host (#4595). The Settings
  // editor must still open in VS Code.
  it("opens the Settings editor from fallow.openSettings", async () => {
    try {
      await vscode.commands.executeCommand("fallow.openSettings");
      assert.equal(vscode.window.tabGroups.activeTabGroup.activeTab?.label, "Settings");
    } finally {
      await vscode.commands.executeCommand("workbench.action.closeAllEditors");
    }
  });

  it("frames completed security scans as unverified candidates in the actual toast", async () => {
    const messages: string[] = [];
    windowApi.showInformationMessage = async (message: string) => {
      messages.push(message);
      return undefined;
    };
    await vscode.workspace
      .getConfiguration("fallow")
      .update("security.enabled", true, vscode.ConfigurationTarget.Workspace);
    await vscode.commands.executeCommand("fallow.analyzeSecurity");

    assert.ok(readCliLog().some((entry) => entry.command === "security"));
    const toast = messages.find((message) => message.includes("security candidate"));
    assert.ok(toast, "a completed scan with findings should show a toast");
    assert.match(toast, /security candidate/i);
    assert.match(toast, /NOT verified vulnerabilities; verify each before acting/);
  });

  it("starts the health run again when fallow.production changes", async () => {
    const productionHealthRuns = (): number =>
      readCliLog().filter(
        (entry) => entry.command === "health" && entry.args.includes("--production"),
      ).length;
    const config = vscode.workspace.getConfiguration("fallow");
    try {
      await vscode.commands.executeCommand("fallow.health.reload");
      assert.ok(
        readCliLog().some((entry) => entry.command === "health"),
        "the reload command should start a health run",
      );
      assert.equal(productionHealthRuns(), 0);

      await config.update("production", "on", vscode.ConfigurationTarget.Workspace);
      const deadline = Date.now() + 5000;
      while (productionHealthRuns() === 0 && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
      assert.ok(
        productionHealthRuns() > 0,
        "a production change should start a health run with --production",
      );
    } finally {
      await config.update("production", undefined, vscode.ConfigurationTarget.Workspace);
    }
  });

  it("runs analysis against the configured CLI and filters disabled rules", async () => {
    await vscode.workspace.getConfiguration("fallow").update(
      "rules",
      {
        ...defaultRules,
        "unused-export": false,
      },
      vscode.ConfigurationTarget.Workspace,
    );

    const result = await api.runAnalysis(testContext());

    assert.ok(result.check, "check result should be available");
    assert.ok(result.duplication, "duplication result should be available");
    assert.equal(result.check.unused_files.length, 1);
    assert.equal(result.check.unused_exports.length, 0);
    assert.equal(result.check.unused_optional_dependencies?.length, 1);
    assert.equal(result.check.unused_files[0].finding_id, "unused-file:orphan");
    assert.deepEqual(result.check.summary.by_rule, {
      "unused-file": 1,
      "unused-optional-dependency": 1,
    });
    assert.equal(result.duplication.clone_groups.length, 1);
    assert.equal(result.duplication.clone_groups[0].fingerprint, "duplicateName");

    // The sidebar's dead-code + duplication analysis must be ONE combined call,
    // never split into per-rule calls. Calls that are not the sidebar
    // analysis are excluded: `fallow project workspaces` (monorepo discovery for the
    // workspace picker, #906) and the lazily-spawned health / audit / security /
    // coverage surfaces are orthogonal commands, not the dead-code analysis.
    const sidebarAnalysisCalls = readCliLog().filter(
      (entry) => !NON_ANALYSIS_COMMANDS.has(entry.command),
    );
    assert.ok(sidebarAnalysisCalls.length >= 1, "expected at least one CLI analysis call");
    assert.ok(
      sidebarAnalysisCalls.every((entry) => entry.command === "combined"),
      "sidebar analysis should use combined mode only (not split per rule)",
    );
    // `.some`, not `.every`: a config change in a prior test's afterEach fires a
    // background `triggerCliAnalysis()` whose log entry can race into this test's
    // log. The awaited direct call is what we assert produced the expected argv.
    assert.ok(
      sidebarAnalysisCalls.some(
        (entry) => entry.args.join(" ") === "--format json --quiet --skip-analyses health",
      ),
      "combined analysis should not pass package default duplication settings as overrides",
    );
  });

  it("leaves duplication settings in the project config for v4", async () => {
    const config = vscode.workspace.getConfiguration("fallow");
    await config.update("duplication.mode", "exact", vscode.ConfigurationTarget.Workspace);
    await config.update("duplication.near", true, vscode.ConfigurationTarget.Workspace);
    await config.update("duplication.threshold", 0, vscode.ConfigurationTarget.Workspace);
    await config.update("duplication.minTokens", 80, vscode.ConfigurationTarget.Workspace);
    await config.update("duplication.minLines", 8, vscode.ConfigurationTarget.Workspace);
    await config.update("duplication.minOccurrences", 3, vscode.ConfigurationTarget.Workspace);
    await config.update("duplication.skipLocal", true, vscode.ConfigurationTarget.Workspace);
    await config.update("duplication.crossLanguage", true, vscode.ConfigurationTarget.Workspace);
    await config.update("duplication.ignoreImports", true, vscode.ConfigurationTarget.Workspace);

    const analysisCalls = await runAnalysisAndReadCliLog(api);
    assert.ok(analysisCalls.some((entry) => entry.command === "combined"));
    assert.ok(
      analysisCalls.every((entry) => !entry.args.some((arg) => arg.startsWith("--dupes-"))),
      "v4 combined analysis should omit legacy duplication flags",
    );
  });

  it("forwards changedSince to the CLI analysis path", async () => {
    await vscode.workspace
      .getConfiguration("fallow")
      .update("changedSince", "origin/main", vscode.ConfigurationTarget.Workspace);

    const analysisCalls = await runAnalysisAndReadCliLog(api);
    assert.ok(analysisCalls.length >= 1, "expected at least one CLI analysis call");
    // `.some` for the same reason as above: assert the awaited direct call's
    // argv is present, tolerating a stray background analysis from a prior
    // afterEach config reset.
    assert.ok(
      analysisCalls.some(
        (entry) =>
          entry.args.join(" ") ===
          "--format json --quiet --skip-analyses health --changed-since origin/main",
      ),
      "combined analysis should include --changed-since without package default duplication overrides",
    );
  });

  it("forwards --workspace to the CLI analysis path when a workspace is selected", async () => {
    // The picker persists its choice under this workspaceState key; the analysis
    // path reads it via resolveActiveWorkspaceScope and appends --workspace.
    const context = testContext();
    await context.workspaceState.update("fallow.workspaceScope", "pkg-a");

    const result = await api.runAnalysis(context);
    assert.ok(result.check, "check result should be available");

    const analysisCalls = readCliLog();
    // `.some` (not `.every`): a stray background analysis from a prior test's
    // afterEach config reset can race into this log. Assert the awaited direct
    // call's argv includes the scoped --workspace flag.
    assert.ok(
      analysisCalls.some(
        (entry) =>
          entry.command === "combined" &&
          entry.args.join(" ") === "--format json --quiet --skip-analyses health --workspace pkg-a",
      ),
      "combined analysis should forward --workspace <name> for the selected workspace",
    );
  });

  it("navigates to the selected dry-run fix even when labels collide", async () => {
    let openedPath = "";
    let openedLine = -1;

    windowApi.showQuickPick = async (items: readonly vscode.QuickPickItem[]) => items[1];
    windowApi.showTextDocument = async (
      uri: vscode.Uri,
      options?: vscode.TextDocumentShowOptions,
    ) => {
      openedPath = uri.fsPath;
      openedLine = options?.selection?.start.line ?? -1;
      return {} as vscode.TextEditor;
    };

    const result = await api.runFix(testContext(), true);

    assert.ok(result, "dry-run result should be returned");
    assert.equal(result.fixes.length, 2);
    assert.equal(openedPath, path.join(workspaceFolder().uri.fsPath, "src/second.ts"));
    assert.equal(openedLine, 6);
    assert.deepEqual(readFixCommands(), [
      {
        command: "fix",
        args: ["fix", "--dry-run", "--format", "json", "--quiet"],
      },
    ]);
  });

  const selectApply = (items: readonly { action: string }[]) =>
    items.find((item) => item.action === "apply-all");

  it("cancels a preview without running apply", async () => {
    windowApi.showQuickPick = async () => undefined;
    windowApi.showWarningMessage = async () => "Yes";
    assert.equal(await api.runFix(testContext(), false), null);
    assert.deepEqual(readFixCommands().map(({ args }) => args), [
      ["fix", "--dry-run", "--format", "json", "--quiet"],
    ]);
  });

  it("opens the original JSON for review and cancels without writing", async () => {
    windowApi.showQuickPick = async (items: { action: string }[]) => selectApply(items);
    windowApi.showWarningMessage = async () => "No";
    assert.equal(await api.runFix(testContext(), false), null);
    const document = vscode.window.activeTextEditor?.document;
    assert.ok(document && document.uri.scheme.startsWith("fallow-fix-"));
    const preview = fs.readFileSync(path.join(workspaceFolder().uri.fsPath, ".preview.json"), "utf8");
    assert.equal(document.getText(), preview);
    assert.equal(readFixCommands().length, 1);
    await vscode.commands.executeCommand("workbench.action.closeActiveEditor");
  });

  it("reports a stale file without replacing the approved preview", async () => {
    const file = path.join(workspaceFolder().uri.fsPath, "src/first.ts");
    const original = fs.readFileSync(file, "utf8");
    let error = "";
    windowApi.showQuickPick = async (items: { action: string }[]) => {
      fs.appendFileSync(file, "// user edit");
      return selectApply(items);
    };
    windowApi.showWarningMessage = async () => "Yes";
    windowApi.showErrorMessage = async (message: string) => {
      error = message;
    };
    try {
      assert.equal(await api.runFix(testContext(), true), null);
      assert.match(error, /src\/first.ts changed. Preview again/);
      assert.equal(fs.readFileSync(file, "utf8"), original + "// user edit");
      assert.deepEqual(readFixCommands().map(({ args }) => args[1]), ["--dry-run", "--plan"]);
    } finally {
      fs.writeFileSync(file, original);
    }
  });

  it("pipes the exact preview to apply with the reviewed scope", async () => {
    const context = testContext();
    await context.workspaceState.update("fallow.workspaceScope", "pkg-a");
    windowApi.showQuickPick = async (items: { action: string }[]) => {
      await context.workspaceState.update("fallow.workspaceScope", "pkg-b");
      return selectApply(items);
    };
    let reviewed = "";
    windowApi.showWarningMessage = async () => {
      reviewed = vscode.window.activeTextEditor?.document.getText() ?? "";
      return "Yes";
    };
    let infoMessage = "";
    windowApi.showInformationMessage = async (message: string) => {
      infoMessage = message;
    };
    const result = await api.runFix(context, false);
    assert.equal(result?.total_fixed, 2);
    assert.equal(infoMessage, "Fallow: applied 2 fixes.");
    const policy = ["--format", "json", "--quiet", "--workspace", "pkg-a"];
    const preview = fs.readFileSync(path.join(workspaceFolder().uri.fsPath, ".preview.json"), "utf8");
    assert.equal(reviewed, preview);
    assert.deepEqual(readFixCommands(), [
      { command: "fix", args: ["fix", "--dry-run", ...policy] },
      { command: "fix", args: ["fix", "--plan", "-", ...policy], stdin: preview },
    ]);
  });
});
