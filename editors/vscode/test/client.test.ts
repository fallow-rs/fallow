import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

let mockRules = {};
let mockTypeAwareTimeoutSeconds = 0;
let mockChangedSince = "";
let mockPackageBaselines = true;
let mockConfigPath = "";
let mockAllowRemoteExtends = false;
let mockCodeConfigTrust: "allow" | "deny" = "deny";
let mockProductionOverride: boolean | undefined;
let mockDuplicationMode = "exact";
let mockDuplicationThreshold = 0;
let mockDuplicationMinTokens = 50;
let mockDuplicationMinLines = 5;
let mockDuplicationMinOccurrences = 2;
let mockDuplicationSkipLocal = false;
let mockDuplicationCrossLanguage = false;
let mockDuplicationIgnoreImports = false;
let mockDuplicationIgnoreSymlinks: boolean | undefined = undefined;
let mockHealthInlineComplexity = false;
let mockTypeAwareSettings: {
  enabled: boolean;
  projects: string[];
  require: "best-effort" | "complete";
} = {
  enabled: false,
  projects: [],
  require: "best-effort",
};
let mockMutedDiagnosticCategories = new Set<string>();
let mockRulesResponse: unknown = [];

const mockBinaryResolution = vi.hoisted(() => ({
  localBinary: "/mock/fallow-lsp" as string | null,
  pathBinary: null as string | null,
  installedBinary: null as string | null,
  configuredBinary: null as string | null,
  onVersionCheck: null as (() => Promise<void>) | null,
}));

const mockWorkspace = vi.hoisted(() => ({
  textDocuments: [] as Array<{ uri: { scheme: string }; languageId: string }>,
}));

const mockLanguageClient = vi.hoisted(() => ({
  // When set, the next LanguageClient.start() rejects with this error, so tests
  // can exercise startClient's catch path.
  startError: null as Error | null,
  // Optional hook invoked inside start() so tests can pause or inject events
  // (such as deactivate() or a concurrent restartClient) mid-startup.
  onStart: null as ((instance: { state: number }) => Promise<void>) | null,
  instances: [] as Array<{
    serverOptions: unknown;
    start: ReturnType<typeof vi.fn>;
    stop: ReturnType<typeof vi.fn>;
    dispose: ReturnType<typeof vi.fn>;
    setTrace: ReturnType<typeof vi.fn>;
    sendRequest: ReturnType<typeof vi.fn>;
    registerFeature: ReturnType<typeof vi.fn>;
    onNotification: ReturnType<typeof vi.fn>;
    state: number;
    onDidChangeState: ReturnType<typeof vi.fn>;
    emitState: (newState: number) => void;
  }>,
}));

vi.mock("vscode", () => ({
  extensions: {
    getExtension: vi.fn(),
  },
  window: {
    showErrorMessage: vi.fn(),
    showWarningMessage: vi.fn(),
  },
  workspace: {
    isTrusted: true,
    get textDocuments() {
      return mockWorkspace.textDocuments;
    },
  },
}));

vi.mock("vscode-languageclient/node", () => ({
  LanguageClient: class {
    state = 2;
    private stateListeners: Array<(event: { newState: number }) => void> = [];
    readonly start = vi.fn(async () => {
      if (mockLanguageClient.onStart) {
        await mockLanguageClient.onStart(this);
      }
      if (mockLanguageClient.startError) {
        throw mockLanguageClient.startError;
      }
      return undefined;
    });
    readonly stop = vi.fn(async () => undefined);
    readonly dispose = vi.fn(async () => undefined);
    readonly setTrace = vi.fn(async () => undefined);
    readonly sendRequest = vi.fn(async () => mockRulesResponse);
    readonly registerFeature = vi.fn();
    readonly onNotification = vi.fn(() => ({ dispose: vi.fn() }));
    readonly onDidChangeState = vi.fn((listener: (event: { newState: number }) => void) => {
      this.stateListeners.push(listener);
      return {
        dispose: () => {
          this.stateListeners = this.stateListeners.filter((item) => item !== listener);
        },
      };
    });

    emitState(newState: number) {
      this.state = newState;
      for (const listener of this.stateListeners) {
        listener({ newState });
      }
    }

    readonly serverOptions: unknown;

    constructor(_id: string, _name: string, serverOptions: unknown) {
      this.serverOptions = serverOptions;
      mockLanguageClient.instances.push(this);
    }
  },
  State: {
    Stopped: 1,
    Running: 2,
    Starting: 3,
  },
  TransportKind: {
    stdio: 0,
  },
}));

vi.mock("../src/binary-utils.js", () => ({
  findLocalBinary: () => "/mock/fallow",
  findLocalLspBinary: () =>
    mockBinaryResolution.localBinary
      ? { command: mockBinaryResolution.localBinary, args: [] }
      : null,
  findBinaryInPath: () => mockBinaryResolution.pathBinary,
  resolveConfiguredBinaryPath: (configured: string) =>
    mockBinaryResolution.configuredBinary ?? configured,
}));

vi.mock("../src/download.js", () => ({
  announceReleaseGap: vi.fn(),
  downloadBinary: vi.fn(async () => null),
  getBinaryVersion: vi.fn(async () => {
    if (mockBinaryResolution.onVersionCheck) {
      await mockBinaryResolution.onVersionCheck();
    }
    return "4.0.0";
  }),
  getInstalledBinaryPath: vi.fn(() => mockBinaryResolution.installedBinary),
}));

vi.mock("../src/config.js", () => ({
  getLspPath: () => "",
  getTraceLevel: () => "off",
  getAutoDownload: () => false,
  getRules: () => mockRules,
  getChangedSince: () => mockChangedSince,
  getPackageBaselines: () => mockPackageBaselines,
  getResolvedConfigPath: () => mockConfigPath,
  getAllowRemoteExtends: () => mockAllowRemoteExtends,
  getCodeConfigTrust: () => mockCodeConfigTrust,
  getProductionOverride: () => mockProductionOverride,
  getTypeAwareSettings: () => mockTypeAwareSettings,
  getTypeAwareTimeoutSeconds: () => mockTypeAwareTimeoutSeconds,
  getDuplicationModeOverride: () => mockDuplicationMode,
  getDuplicationNearOverride: () => undefined,
  getDuplicationThresholdOverride: () => mockDuplicationThreshold,
  getDuplicationMinTokensOverride: () => mockDuplicationMinTokens,
  getDuplicationMinLinesOverride: () => mockDuplicationMinLines,
  getDuplicationMinOccurrencesOverride: () => mockDuplicationMinOccurrences,
  getDuplicationSkipLocalOverride: () => mockDuplicationSkipLocal,
  getDuplicationCrossLanguageOverride: () => mockDuplicationCrossLanguage,
  getDuplicationIgnoreImportsOverride: () => mockDuplicationIgnoreImports,
  getDuplicationIgnoreSymlinksOverride: () => mockDuplicationIgnoreSymlinks,
  getHealthInlineComplexity: () => mockHealthInlineComplexity,
  getMutedDiagnosticCategories: () => mockMutedDiagnosticCategories,
}));

// VS Code injects this module at runtime; here it resolves to the vi.mock above.
// fallow-ignore-next-line unlisted-dependency
import * as vscode from "vscode";
import {
  createInitializationOptions,
  loadDiagnosticCategories,
  markActivated,
  markDeactivated,
  requestServerDiagnosticRefresh,
  restartClient,
  startClient,
  stopClient,
  triggerPullDiagnosticRefresh,
} from "../src/client.js";
import {
  DIAGNOSTIC_CATEGORIES,
  getDiagnosticCategories,
  resetDiagnosticCategories,
  setDiagnosticCategories,
} from "../src/diagnosticFilter.js";

afterEach(async () => {
  markActivated();
  resetDiagnosticCategories();
  await stopClient();
  vi.useRealTimers();
});

beforeEach(() => {
  markActivated();
  mockRules = { "code-duplication": true };
  mockChangedSince = "origin/main";
  mockPackageBaselines = true;
  mockConfigPath = "/workspace/.fallowrc.jsonc";
  mockAllowRemoteExtends = false;
  mockCodeConfigTrust = "deny";
  mockProductionOverride = undefined;
  mockDuplicationMode = "loose";
  mockDuplicationThreshold = 8;
  mockDuplicationMinTokens = 80;
  mockDuplicationMinLines = 9;
  mockDuplicationMinOccurrences = 3;
  mockDuplicationSkipLocal = true;
  mockDuplicationCrossLanguage = true;
  mockDuplicationIgnoreImports = true;
  mockDuplicationIgnoreSymlinks = true;
  mockHealthInlineComplexity = false;
  mockTypeAwareSettings = { enabled: false, projects: [], require: "best-effort" };
  mockTypeAwareTimeoutSeconds = 0;
  mockMutedDiagnosticCategories = new Set();
  mockRulesResponse = [];
  mockBinaryResolution.localBinary = "/mock/fallow-lsp";
  mockBinaryResolution.pathBinary = null;
  mockBinaryResolution.installedBinary = null;
  mockBinaryResolution.configuredBinary = null;
  mockBinaryResolution.onVersionCheck = null;
  mockLanguageClient.instances = [];
  mockLanguageClient.startError = null;
  mockLanguageClient.onStart = null;
  mockWorkspace.textDocuments = [];
});

const outputChannel = () => ({
  lines: [] as string[],
  appendLine(line: string) {
    this.lines.push(line);
  },
});

describe("createInitializationOptions", () => {
  it("forwards duplication settings to fallow-lsp", () => {
    expect(createInitializationOptions()).toEqual({
      rules: { "code-duplication": true },
      changedSince: "origin/main",
      packageBaselines: true,
      configPath: "/workspace/.fallowrc.jsonc",
      allowRemoteExtends: false,
      codeConfig: "deny",
      production: undefined,
      typeAware: { enabled: false, projects: [], require: "best-effort" },
      duplication: {
        mode: "loose",
        threshold: 8,
        minTokens: 80,
        minLines: 9,
        minOccurrences: 3,
        skipLocal: true,
        crossLanguage: true,
        ignoreImports: true,
        ignoreSymlinks: true,
      },
    });
  });

  it("forwards type-aware LSP settings", () => {
    mockTypeAwareSettings = {
      enabled: true,
      projects: ["tsconfig.app.json"],
      require: "complete",
    };

    expect(createInitializationOptions().typeAware).toEqual(mockTypeAwareSettings);
  });

  it("forwards the remote config trust opt-in to fallow-lsp", () => {
    mockAllowRemoteExtends = true;
    expect(createInitializationOptions().allowRemoteExtends).toBe(true);
  });

  it("forwards the code config trust policy to fallow-lsp", () => {
    mockCodeConfigTrust = "allow";
    expect(createInitializationOptions().codeConfig).toBe("allow");
  });

  it("forwards the production override so the LSP matches the sidebar (#1055)", () => {
    mockProductionOverride = true;
    expect(createInitializationOptions().production).toBe(true);

    mockProductionOverride = false;
    expect(createInitializationOptions().production).toBe(false);
  });

  it("does not forward inline complexity to fallow-lsp (extension owns the lens)", () => {
    // The extension renders its own complexity lens (ComplexityLensProvider) so
    // it can toggle the per-line breakdown; forwarding the LSP option too would
    // double-render. The LSP lens stays opt-in for other editors.
    mockHealthInlineComplexity = true;

    expect("health" in createInitializationOptions()).toBe(false);
  });
});

describe("loadDiagnosticCategories", () => {
  it("loads categories from fallow/rules", async () => {
    const out = outputChannel();
    const client = {
      sendRequest: vi.fn(async () => [{ code: "future-rule", label: "Future Rule" }]),
    };

    await loadDiagnosticCategories(client as never, out as never);

    expect(client.sendRequest).toHaveBeenCalledWith("fallow/rules");
    expect(getDiagnosticCategories()).toEqual([{ code: "future-rule", label: "Future Rule" }]);
    expect(out.lines.at(-1)).toBe("Loaded 1 diagnostic categories from fallow-lsp.");
  });

  it("refreshes diagnostic mute baseline after loading live categories", async () => {
    mockRulesResponse = [{ code: "future-rule", label: "Future Rule" }];
    mockMutedDiagnosticCategories = new Set(["future-rule"]);
    const filter = {
      attachClient: vi.fn(),
      updateBaselineMutedCategories: vi.fn(),
    };

    const client = await startClient({} as never, outputChannel() as never, filter as never);

    expect(client).not.toBeNull();
    expect(filter.updateBaselineMutedCategories).toHaveBeenCalledWith(new Set(["future-rule"]));
    // attachClient receives an adapter (not the raw client): a lazy
    // `diagnostics` getter delegating to the push collection plus a
    // `refreshPullDiagnostics` hook that re-pulls open documents on a mute
    // toggle (the pull-mode fix).
    const attachArg = filter.attachClient.mock.calls[0]?.[0] as {
      diagnostics: unknown;
      refreshPullDiagnostics: () => void;
    };
    expect(attachArg.diagnostics).toBe(client!.diagnostics);
    expect(typeof attachArg.refreshPullDiagnostics).toBe("function");
  });

  it("falls back to bundled categories when the request fails", async () => {
    setDiagnosticCategories([{ code: "stale-rule", label: "Stale Rule" }]);
    const out = outputChannel();
    const client = {
      sendRequest: vi.fn(async () => {
        throw new Error("method not found");
      }),
    };

    await loadDiagnosticCategories(client as never, out as never);

    expect(getDiagnosticCategories()).toBe(DIAGNOSTIC_CATEGORIES);
    expect(out.lines.at(-1)).toContain("using bundled diagnostic categories");
  });
});

describe("stopClient", () => {
  it("waits for a starting client before stopping it", async () => {
    const out = outputChannel();
    const client = await startClient({} as never, out as never);

    expect(client).not.toBeNull();
    expect(mockLanguageClient.instances).toHaveLength(1);
    const instance = mockLanguageClient.instances[0];
    expect(instance).toBeDefined();

    instance!.state = 3;
    const stopped = stopClient();

    expect(instance!.stop).not.toHaveBeenCalled();
    instance!.emitState(2);

    await expect(stopped).resolves.toBeUndefined();
    expect(instance!.onDidChangeState).toHaveBeenCalledOnce();
    expect(instance!.stop).toHaveBeenCalledOnce();
  });

  it("disposes a client stuck in State.Starting after the 10s timeout", async () => {
    vi.useFakeTimers();
    const out = outputChannel();
    const client = await startClient({} as never, out as never);
    expect(client).not.toBeNull();
    const instance = mockLanguageClient.instances[0]!;
    instance.state = 3; // State.Starting

    const stopped = stopClient(out as never);
    await vi.advanceTimersByTimeAsync(10_000);
    await expect(stopped).resolves.toBeUndefined();

    expect(instance.stop).not.toHaveBeenCalled();
    expect(instance.dispose).toHaveBeenCalledOnce();
  });
});

describe("startClient - server environment", () => {
  it("gives the server the type-aware timeout that the CLI run gets", async () => {
    // Without it the server stopped a long semantic pass at the default while
    // the sidebar run finished, so the two counts differed.
    mockTypeAwareTimeoutSeconds = 600;
    await startClient({} as never, outputChannel() as never);
    const options = mockLanguageClient.instances[0]?.serverOptions as {
      options: { env: Record<string, string | undefined> };
    };
    expect(options.options.env.FALLOW_TYPE_AWARE_TIMEOUT_SECS).toBe("600");
    await stopClient();
  });
});

describe("startClient - lens commands", () => {
  it("lists the commands that the extension registers for a code lens", async () => {
    await startClient({} as never, outputChannel() as never);
    const instance = mockLanguageClient.instances[0];
    const capabilities = { experimental: { other: true } };
    for (const [feature] of instance?.registerFeature.mock.calls ?? []) {
      feature.fillClientCapabilities(capabilities);
    }
    expect(capabilities).toEqual({
      experimental: {
        other: true,
        commands: { commands: ["fallow.noop", "fallow.showReferences"] },
      },
    });
    expect(instance?.registerFeature.mock.invocationCallOrder[0]).toBeLessThan(
      instance?.start.mock.invocationCallOrder[0] ?? 0,
    );
  });
});

describe("startClient - start() throws", () => {
  it("returns null, surfaces the error, and clears the client so a retry succeeds", async () => {
    const showError = vi.mocked(vscode.window.showErrorMessage);
    showError.mockClear();
    const out = outputChannel();

    mockLanguageClient.startError = new Error("spawn ENOENT");
    const failed = await startClient({} as never, out as never);

    expect(failed).toBeNull();
    expect(mockLanguageClient.instances[0]!.dispose).toHaveBeenCalledOnce();
    expect(showError).toHaveBeenCalledTimes(1);
    expect(String(showError.mock.calls[0]?.[0])).toContain("failed to start");

    // The catch must have nulled the module-level client; a subsequent start
    // with a healthy server returns a fresh, non-null client.
    mockLanguageClient.startError = null;
    const recovered = await startClient({} as never, out as never);

    expect(recovered).not.toBeNull();
    expect(mockLanguageClient.instances).toHaveLength(2);
    expect(recovered).toBe(mockLanguageClient.instances[1]);
  });
});

describe("restartClient lifecycle", () => {
  it("re-registers the analysisComplete handler on the new client", async () => {
    const out = outputChannel();
    await startClient({} as never, out as never);
    const onAnalysisComplete = vi.fn();

    await restartClient({} as never, out as never, undefined, onAnalysisComplete);

    // A restart builds a fresh client; the handler must be registered on it,
    // not left on the old (now-stopped) client, or the status bar freezes.
    const fresh = mockLanguageClient.instances[mockLanguageClient.instances.length - 1];
    expect(fresh!.onNotification).toHaveBeenCalledWith(
      "fallow/analysisComplete",
      onAnalysisComplete,
    );
  });

  it("recovers when the old client's stop() rejects (no permanently-dead LSP)", async () => {
    const out = outputChannel();
    await startClient({} as never, out as never);
    const first = mockLanguageClient.instances[0];
    // Simulate the library's shutdown timeout rejecting.
    first!.stop.mockRejectedValueOnce(new Error("Stopping the server timed out"));

    const restarted = await restartClient({} as never, out as never);

    // The rejection is swallowed, the stale client is cleared in `finally`, and
    // startClient still runs, so we end with a fresh live client (not a dead one).
    expect(restarted).not.toBeNull();
    expect(mockLanguageClient.instances).toHaveLength(2);
    expect(restarted).toBe(mockLanguageClient.instances[1]);
  });

  it("serializes concurrent restarts so the prior client is stopped exactly once", async () => {
    const out = outputChannel();
    await startClient({} as never, out as never);

    // Two restarts fired without awaiting the first. Without serialization both
    // would observe the same live client and each call stop() on it.
    const [a, b] = await Promise.all([
      restartClient({} as never, out as never),
      restartClient({} as never, out as never),
    ]);

    expect(a).not.toBeNull();
    expect(b).not.toBeNull();
    // 1 initial + 2 restarts, each stopping only the immediately-prior client once.
    expect(mockLanguageClient.instances).toHaveLength(3);
    expect(mockLanguageClient.instances[0]!.stop).toHaveBeenCalledOnce();
    expect(mockLanguageClient.instances[1]!.stop).toHaveBeenCalledOnce();
    expect(mockLanguageClient.instances[2]!.stop).not.toHaveBeenCalled();
  });

  it("serializes an initial startClient with a concurrent restartClient", async () => {
    const out = outputChannel();
    let releaseFirstStart = (): void => {};
    const firstStartGate = new Promise<void>((resolve) => {
      releaseFirstStart = resolve;
    });
    let startCalls = 0;
    mockLanguageClient.onStart = async () => {
      startCalls += 1;
      if (startCalls === 1) {
        await firstStartGate;
      }
    };

    const initial = startClient({} as never, out as never, undefined, undefined, {
      command: "/mock/fallow-lsp",
      args: [],
    });
    // Wait until the first LanguageClient is mid-start before firing a restart.
    await vi.waitFor(() => {
      expect(mockLanguageClient.instances).toHaveLength(1);
    });
    const restarted = restartClient({} as never, out as never);
    await Promise.resolve();
    // Restart must wait on the queue instead of spawning a second client concurrently.
    expect(mockLanguageClient.instances).toHaveLength(1);

    releaseFirstStart();
    await Promise.all([initial, restarted]);
    expect(mockLanguageClient.instances).toHaveLength(2);
    expect(mockLanguageClient.instances[0]!.stop).toHaveBeenCalledOnce();
    expect(mockLanguageClient.instances[1]!.stop).not.toHaveBeenCalled();
  });

  it("stops and disposes the client when deactivate runs mid-start", async () => {
    const out = outputChannel();
    mockLanguageClient.onStart = async () => {
      markDeactivated();
    };

    const started = await startClient({} as never, out as never, undefined, undefined, {
      command: "/mock/fallow-lsp",
      args: [],
    });

    expect(started).toBeNull();
    expect(mockLanguageClient.instances).toHaveLength(1);
    expect(mockLanguageClient.instances[0]!.stop).toHaveBeenCalledOnce();
    expect(mockLanguageClient.instances[0]!.dispose).toHaveBeenCalledOnce();

    // A later start while still deactivated must not instantiate a client.
    expect(await startClient({} as never, out as never)).toBeNull();
    expect(mockLanguageClient.instances).toHaveLength(1);
  });

  it("stops and disposes the client when deactivate runs during loadDiagnosticCategories", async () => {
    const out = outputChannel();
    mockLanguageClient.onStart = async (instance) => {
      const inst = instance as unknown as { sendRequest: ReturnType<typeof vi.fn> };
      inst.sendRequest.mockImplementationOnce(async () => {
        markDeactivated();
        return [];
      });
    };

    const started = await startClient({} as never, out as never, undefined, undefined, {
      command: "/mock/fallow-lsp",
      args: [],
    });

    expect(started).toBeNull();
    expect(mockLanguageClient.instances).toHaveLength(1);
    expect(mockLanguageClient.instances[0]!.stop).toHaveBeenCalledOnce();
    expect(mockLanguageClient.instances[0]!.dispose).toHaveBeenCalledOnce();
  });

  it("aborts startup without creating a client when deactivate runs during selectBinaries", async () => {
    const out = outputChannel();
    mockBinaryResolution.onVersionCheck = async () => {
      markDeactivated();
    };

    const started = await startClient({} as never, out as never);

    expect(started).toBeNull();
    expect(mockLanguageClient.instances).toHaveLength(0);
  });

  it("releases a hung first start after the timeout so restartClient spawns a fresh client", async () => {
    vi.useFakeTimers();
    const out = outputChannel();
    let startCalls = 0;
    mockLanguageClient.onStart = async (instance) => {
      startCalls += 1;
      if (startCalls === 1) {
        instance.state = 3; // State.Starting, hung initialize
        await new Promise<void>(() => {});
      }
    };

    const hungInitial = startClient({} as never, out as never, undefined, undefined, {
      command: "/mock/fallow-lsp",
      args: [],
    });
    await vi.waitFor(() => {
      expect(mockLanguageClient.instances).toHaveLength(1);
    });

    const restarted = restartClient({} as never, out as never);
    await vi.advanceTimersByTimeAsync(10_000);

    await expect(hungInitial).resolves.toBeNull();
    const next = await restarted;
    expect(next).not.toBeNull();
    expect(mockLanguageClient.instances).toHaveLength(2);
    expect(mockLanguageClient.instances[0]!.dispose).toHaveBeenCalledOnce();
    expect(next).toBe(mockLanguageClient.instances[1]);
  });
});

describe("triggerPullDiagnosticRefresh", () => {
  const fileDoc = (languageId: string) => ({
    uri: { scheme: "file" },
    languageId,
  });

  it("fires each unique provider once to re-pull open documents", () => {
    const provider = { onDidChangeDiagnosticsEmitter: { fire: vi.fn() } };
    const getProvider = vi.fn(() => provider);
    const getFeature = vi.fn(() => ({ getProvider }));
    mockWorkspace.textDocuments = [fileDoc("typescript"), fileDoc("javascript")];

    triggerPullDiagnosticRefresh({ getFeature } as never);

    expect(getFeature).toHaveBeenCalledWith("textDocument/diagnostic");
    // Both open docs share one provider instance, so it fires exactly once.
    expect(provider.onDidChangeDiagnosticsEmitter.fire).toHaveBeenCalledTimes(1);
  });

  it("is a no-op when the pull feature is not registered", () => {
    const getFeature = vi.fn(() => undefined);
    mockWorkspace.textDocuments = [fileDoc("typescript")];
    expect(() => triggerPullDiagnosticRefresh({ getFeature } as never)).not.toThrow();
    expect(getFeature).toHaveBeenCalledWith("textDocument/diagnostic");
  });

  it("skips non-file documents (output channels, git, etc.)", () => {
    const provider = { onDidChangeDiagnosticsEmitter: { fire: vi.fn() } };
    const getProvider = vi.fn(() => provider);
    const getFeature = vi.fn(() => ({ getProvider }));
    mockWorkspace.textDocuments = [{ uri: { scheme: "output" }, languageId: "log" }];

    triggerPullDiagnosticRefresh({ getFeature } as never);

    expect(getProvider).not.toHaveBeenCalled();
    expect(provider.onDidChangeDiagnosticsEmitter.fire).not.toHaveBeenCalled();
  });

});

describe("requestServerDiagnosticRefresh", () => {
  it("sends the fallow/refreshDiagnostics request", async () => {
    const sendRequest = vi.fn(async () => undefined);
    await requestServerDiagnosticRefresh({ sendRequest } as never);
    expect(sendRequest).toHaveBeenCalledWith("fallow/refreshDiagnostics");
  });

  it("swallows MethodNotFound from older servers without the handler", async () => {
    const sendRequest = vi.fn(async () => {
      throw new Error("Unhandled method fallow/refreshDiagnostics");
    });
    await expect(requestServerDiagnosticRefresh({ sendRequest } as never)).resolves.toBeUndefined();
    expect(sendRequest).toHaveBeenCalledWith("fallow/refreshDiagnostics");
  });
});
