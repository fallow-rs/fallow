import { beforeEach, describe, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({
  selected: { command: "/mock/fallow-lsp", args: [] } as {
    command: string;
    args: readonly string[];
  } | null,
  onSelectBinaries: null as (() => Promise<void>) | null,
  deactivated: false,
  localLspBinary: null as { command: string; args: readonly string[] } | null,
  localCliBinary: null as string | null,
  workspaceFolders: [{ uri: { fsPath: "/workspace/repo-a" } }] as Array<{
    readonly uri: { readonly fsPath: string };
  }>,
  trustListeners: [] as Array<() => unknown>,
  folderListeners: [] as Array<() => unknown>,
  callOrder: [] as string[],
}));

const executeCommand = vi.fn(async () => undefined);
const startClientMock = vi.fn(async () => ({ dispose: vi.fn() }));
const stopClientMock = vi.fn(async () => {
  state.callOrder.push("stopClient");
});
const restartClientMock = vi.fn(async () => ({ dispose: vi.fn() }));
const markActivatedMock = vi.fn(() => {
  state.deactivated = false;
  state.callOrder.push("markActivated");
});
const markDeactivatedMock = vi.fn(() => {
  state.deactivated = true;
  state.callOrder.push("markDeactivated");
});
const clearWorkspacesCacheMock = vi.fn();
const refreshWorkspacePickerMock = vi.fn();
const refreshStatusBarMock = vi.fn();

vi.mock("vscode", () => ({
  EventEmitter: class {
    event = () => ({ dispose: () => {} });
    fire = () => {};
    dispose = () => {};
  },
  CodeActionKind: {
    QuickFix: { append: () => ({ value: "quickfix.fallow" }) },
  },
  DiagnosticSeverity: { Error: 0, Warning: 1, Information: 2, Hint: 3 },
  LanguageStatusSeverity: { Information: 0, Warning: 1, Error: 2 },
  OverviewRulerLane: { Right: 4 },
  ThemeIcon: class {},
  ThemeColor: class {},
  TreeItem: class {},
  TreeItemCollapsibleState: { None: 0, Collapsed: 1, Expanded: 2 },
  StatusBarAlignment: { Left: 1, Right: 2 },
  ProgressLocation: { Notification: 15, Window: 10 },
  ConfigurationTarget: { Workspace: 2 },
  Uri: { file: (fsPath: string) => ({ fsPath, scheme: "file" }), parse: (v: string) => ({ v }) },
  Position: class {},
  Range: class {},
  Location: class {},
  window: {
    createOutputChannel: () => ({
      appendLine: vi.fn(),
      show: vi.fn(),
      dispose: vi.fn(),
    }),
    createTreeView: () => ({
      visible: false,
      onDidChangeVisibility: () => ({ dispose: () => {} }),
      onDidChangeSelection: () => ({ dispose: () => {} }),
      dispose: vi.fn(),
    }),
    createTextEditorDecorationType: () => ({ dispose: vi.fn() }),
    onDidChangeActiveTextEditor: () => ({ dispose: () => {} }),
    showInformationMessage: vi.fn(async () => undefined),
    showWarningMessage: vi.fn(async () => undefined),
    showErrorMessage: vi.fn(async () => undefined),
    setStatusBarMessage: vi.fn(),
    withProgress: async (_opts: unknown, task: () => Promise<unknown>) => await task(),
    visibleTextEditors: [],
  },
  workspace: {
    get workspaceFolders() {
      return state.workspaceFolders;
    },
    isTrusted: false,
    textDocuments: [],
    onDidChangeWorkspaceFolders: (listener: () => unknown) => {
      state.folderListeners.push(listener);
      return { dispose: () => {} };
    },
    onDidGrantWorkspaceTrust: (listener: () => unknown) => {
      state.trustListeners.push(listener);
      return { dispose: () => {} };
    },
    onDidChangeConfiguration: () => ({ dispose: () => {} }),
    onDidChangeTextDocument: () => ({ dispose: () => {} }),
    onDidCloseTextDocument: () => ({ dispose: () => {} }),
    onDidSaveTextDocument: () => ({ dispose: () => {} }),
    getConfiguration: () => ({
      get: (_key: string, fallback: unknown) => fallback,
      inspect: () => undefined,
      update: vi.fn(),
    }),
  },
  languages: {
    registerCodeLensProvider: () => ({ dispose: () => {} }),
    registerHoverProvider: () => ({ dispose: () => {} }),
    registerCodeActionsProvider: () => ({ dispose: () => {} }),
    createDiagnosticCollection: () => ({ dispose: () => {} }),
    createLanguageStatusItem: () => ({ dispose: () => {} }),
  },
  commands: {
    registerCommand: () => ({ dispose: () => {} }),
    executeCommand: (...args: unknown[]) => executeCommand(...(args as [])),
  },
}));

vi.mock("../src/client.js", () => ({
  startClient: (...args: unknown[]) => startClientMock(...(args as [])),
  stopClient: (...args: unknown[]) => stopClientMock(...(args as [])),
  restartClient: (...args: unknown[]) => restartClientMock(...(args as [])),
  markActivated: () => markActivatedMock(),
  markDeactivated: () => markDeactivatedMock(),
  isDeactivated: () => state.deactivated,
}));

vi.mock("../src/binarySession.js", () => ({
  selectBinaries: vi.fn(async () => {
    if (state.onSelectBinaries) {
      await state.onSelectBinaries();
    }
    return state.selected;
  }),
}));

vi.mock("../src/binary-utils.js", () => ({
  findLocalBinary: () => state.localCliBinary,
  findLocalLspBinary: () => state.localLspBinary,
}));

vi.mock("../src/download.js", () => ({
  cancelReleaseRetry: vi.fn(),
}));

vi.mock("../src/statusBar.js", () => ({
  createStatusBar: () => ({ dispose: vi.fn() }),
  updateStatusBar: vi.fn(),
  updateStatusBarFromLsp: vi.fn(),
  updateStatusBarHealth: vi.fn(),
  setStatusBarAnalyzing: vi.fn(),
  setStatusBarError: vi.fn(),
  setStatusBarAudit: vi.fn(),
  setStatusBarFindings: vi.fn(),
  refreshStatusBar: () => refreshStatusBarMock(),
  showStatusBarMenu: vi.fn(),
  disposeStatusBar: vi.fn(),
}));

vi.mock("../src/license.js", () => ({
  activateLicenseCommand: vi.fn(),
  deactivateLicenseCommand: vi.fn(),
  initLicenseIndicator: () => false,
  licenseStatusCommand: vi.fn(),
  refreshLicenseCommand: vi.fn(),
  refreshLicenseStatus: vi.fn(),
}));

vi.mock("../src/workspacePicker.js", () => ({
  applyWorkspaceVisibility: vi.fn(),
  clearWorkspaceScope: vi.fn(async () => false),
  clearWorkspacesCache: () => clearWorkspacesCacheMock(),
  refreshWorkspacePicker: (...args: unknown[]) => refreshWorkspacePickerMock(...(args as [])),
  resolveActiveWorkspaceScope: () => "",
  showWorkspacePicker: vi.fn(),
}));

vi.mock("../src/commands.js", () => ({
  applyFixes: vi.fn(),
  runAnalysis: vi.fn(async () => ({ check: null, duplication: null, scope: null })),
  runAudit: vi.fn(async () => null),
  runFix: vi.fn(async () => null),
  healthInputKey: () => "health-key",
  runHealthAnalysis: vi.fn(async () => null),
  runInspectActiveFile: vi.fn(async () => null),
  runInspectActiveSymbol: vi.fn(async () => null),
  runSecurityAnalysis: vi.fn(async () => ({ ok: true, data: null })),
  runWorkspaces: vi.fn(async () => null),
  securityInputKey: () => "security-key",
}));

vi.mock("../src/typeAwareCompanion.js", () => ({
  configureBundledTypeAwareCompanion: vi.fn(),
  hasRunExternalCodeEnv: () => false,
}));

vi.mock("../src/process-registry.js", () => ({
  killActiveChildren: vi.fn(),
}));

import { activate, deactivate } from "../src/extension.js";

const createContext = () =>
  ({
    extensionPath: "/ext",
    subscriptions: [] as Array<{ dispose: () => void }>,
    extension: {
      packageJSON: {
        contributes: { commands: [{ command: "fallow.analyze" }] },
      },
    },
    globalState: {
      get: () => true,
      update: vi.fn(async () => undefined),
    },
    workspaceState: {
      get: () => undefined,
      update: vi.fn(async () => undefined),
    },
  }) as never;

describe("extension lifecycle, trust grant, and multi-root recovery", () => {
  beforeEach(() => {
    state.selected = { command: "/mock/fallow-lsp", args: [] };
    state.onSelectBinaries = null;
    state.deactivated = false;
    state.localLspBinary = null;
    state.localCliBinary = null;
    state.workspaceFolders = [{ uri: { fsPath: "/workspace/repo-a" } }];
    state.trustListeners = [];
    state.folderListeners = [];
    state.callOrder = [];
    executeCommand.mockClear();
    startClientMock.mockClear();
    stopClientMock.mockClear();
    restartClientMock.mockClear();
    markActivatedMock.mockClear();
    markDeactivatedMock.mockClear();
    clearWorkspacesCacheMock.mockClear();
    refreshWorkspacePickerMock.mockClear();
    refreshStatusBarMock.mockClear();
  });

  it("reloads the window when trust is granted after restricted activation found no binary", async () => {
    state.selected = null;
    const api = await activate(createContext());
    expect(api).toBeUndefined();
    expect(state.trustListeners).toHaveLength(1);

    await state.trustListeners[0]!();
    expect(executeCommand).toHaveBeenCalledWith("workbench.action.reloadWindow");
  });

  it("restarts the LSP on trust grant when a local workspace binary exists even with codeConfig deny", async () => {
    await activate(createContext());
    expect(state.trustListeners).toHaveLength(1);

    // Negative control: no local binaries and no trusted-only settings -> no restart.
    await state.trustListeners[0]!();
    expect(restartClientMock).not.toHaveBeenCalled();

    // Positive case: workspace-pinned local LSP binary exists -> restart immediately.
    state.localLspBinary = { command: "/workspace/repo-a/node_modules/.bin/fallow-lsp", args: [] };
    await state.trustListeners[0]!();
    expect(restartClientMock).toHaveBeenCalledTimes(1);
  });

  it("clears workspace cache on any folder change and restarts LSP only when folder 0 changes", async () => {
    await activate(createContext());
    expect(state.folderListeners).toHaveLength(1);

    // Secondary folder added: folder 0 unchanged -> cache cleared, no LSP restart.
    state.workspaceFolders = [
      { uri: { fsPath: "/workspace/repo-a" } },
      { uri: { fsPath: "/workspace/repo-b" } },
    ];
    state.folderListeners[0]!();
    await Promise.resolve();
    expect(clearWorkspacesCacheMock).toHaveBeenCalledTimes(1);
    expect(refreshStatusBarMock).toHaveBeenCalledTimes(1);
    expect(restartClientMock).not.toHaveBeenCalled();

    // Primary folder changed to repo-b -> cache cleared and LSP restarted.
    state.workspaceFolders = [{ uri: { fsPath: "/workspace/repo-b" } }];
    state.folderListeners[0]!();
    await vi.waitFor(() => {
      expect(restartClientMock).toHaveBeenCalledTimes(1);
    });
    expect(clearWorkspacesCacheMock).toHaveBeenCalledTimes(2);
    expect(refreshWorkspacePickerMock).toHaveBeenCalled();
  });

  it("marks activation and marks deactivation before stopping the client", async () => {
    await activate(createContext());
    expect(markActivatedMock).toHaveBeenCalledOnce();

    await deactivate();
    expect(markDeactivatedMock).toHaveBeenCalledOnce();
    expect(state.callOrder).toEqual(["markActivated", "markDeactivated", "stopClient"]);
  });

  it("aborts activation without starting the client when deactivated during selectBinaries", async () => {
    state.onSelectBinaries = async () => {
      await deactivate();
    };

    const api = await activate(createContext());
    expect(api).toBeUndefined();
    expect(startClientMock).not.toHaveBeenCalled();
  });

  it("reloads the window if workspace trust is granted during selectBinaries", async () => {
    let releaseSelect = (): void => {};
    const selectGate = new Promise<void>((resolve) => {
      releaseSelect = resolve;
    });
    state.onSelectBinaries = async () => {
      await selectGate;
    };

    const pending = activate(createContext());
    await vi.waitFor(() => {
      expect(state.trustListeners).toHaveLength(1);
    });

    await state.trustListeners[0]!();
    expect(executeCommand).toHaveBeenCalledWith("workbench.action.reloadWindow");

    releaseSelect();
    await pending;
  });
});
