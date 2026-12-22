import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  settings: {} as Record<string, unknown>,
  executeCommand: vi.fn<(command: string, ...args: unknown[]) => Promise<unknown>>(),
  showWarningMessage:
    vi.fn<(message: string, ...actions: string[]) => Promise<string | undefined>>(),
  initializationOptions: [] as Array<{ readonly rules: Record<string, boolean> }>,
}));

vi.mock("vscode", () => ({
  commands: { executeCommand: mocks.executeCommand },
  window: { showErrorMessage: vi.fn(), showWarningMessage: mocks.showWarningMessage },
  workspace: {
    workspaceFolders: undefined,
    getConfiguration: () => ({
      get: (key: string, fallback?: unknown): unknown =>
        key in mocks.settings ? mocks.settings[key] : fallback,
      inspect: (key: string): unknown => ({ workspaceValue: mocks.settings[key] }),
    }),
  },
}));

vi.mock("vscode-languageclient/node", () => ({
  LanguageClient: class {
    readonly state = 2;
    readonly start = vi.fn(async () => undefined);
    readonly stop = vi.fn(async () => undefined);
    readonly sendRequest = vi.fn(async () => []);
    readonly registerFeature = vi.fn();

    constructor(
      _id: string,
      _name: string,
      _serverOptions: unknown,
      options: { readonly initializationOptions: { readonly rules: Record<string, boolean> } },
    ) {
      mocks.initializationOptions.push(options.initializationOptions);
    }
  },
  State: { Stopped: 1, Running: 2, Starting: 3 },
  TransportKind: { stdio: 0 },
}));

vi.mock("../src/binarySession.js", () => ({
  selectBinaries: async () => ({ command: "/mock/fallow-lsp", args: [] }),
}));

const loadConfig = async (): Promise<typeof import("../src/config.js")> =>
  import("../src/config.js");

const disabledRules = (rules: Readonly<Record<string, boolean>>): string[] =>
  Object.entries(rules)
    .filter(([, enabled]) => !enabled)
    .map(([rule]) => rule)
    .toSorted();

beforeEach(() => {
  // The warning state lives as long as the module, as it does in one session.
  vi.resetModules();
  mocks.settings = {};
  mocks.initializationOptions = [];
  mocks.executeCommand.mockReset().mockResolvedValue(undefined);
  mocks.showWarningMessage.mockReset().mockResolvedValue(undefined);
});

describe("a v3 fallow.issueTypes setting", () => {
  it.each([
    ["unused-exports", ["unused-export"]],
    ["unused-dependencies", ["unused-dependency"]],
    ["dev-dependencies-in-production", ["dev-dependency-in-production"]],
    ["duplicate-export-aliases", ["duplicate-export-alias"]],
    ["unused-catalog-entries", ["unused-catalog-entry"]],
    ["unused-dev-deps", ["unused-dev-dependency"]],
    ["misconfigured-overrides", ["misconfigured-dependency-override"]],
    ["reexport-cycles", ["re-export-cycle"]],
    ["unused-file", ["unused-file"]],
    ["boundary-violation", ["boundary-call-violation", "boundary-coverage", "boundary-violation"]],
  ])("turns off the v4 rules of %s", async (legacyKey, rules) => {
    mocks.settings = { issueTypes: { [legacyKey]: false } };
    const { getRules } = await loadConfig();

    expect(disabledRules(getRules())).toEqual(rules);
  });

  it.each<{ readonly issueTypes: unknown }>([
    { issueTypes: { "no-such-rule": false } },
    { issueTypes: { "boundary-coverages": false } },
    { issueTypes: { "hardcoded-secrets": false } },
    { issueTypes: { "unused-exports": "off" } },
    { issueTypes: { constructor: false } },
    { issueTypes: null },
    { issueTypes: "unused-exports" },
    { issueTypes: ["unused-exports"] },
  ])("ignores the unusable value in %j", async (settings) => {
    mocks.settings = settings;
    const { getRules } = await loadConfig();

    expect(disabledRules(getRules())).toEqual([]);
  });

  it("gives way to an explicit fallow.rules setting", async () => {
    mocks.settings = {
      issueTypes: { "unused-exports": false, "unused-files": false },
      rules: { "unused-type": false },
    };
    const { getRules } = await loadConfig();

    expect(disabledRules(getRules())).toEqual(["unused-type"]);
  });

  it("shows one warning for repeated reads", async () => {
    mocks.settings = { issueTypes: { "unused-exports": false } };
    const { getRules } = await loadConfig();

    getRules();
    getRules();
    getRules();

    expect(mocks.showWarningMessage).toHaveBeenCalledTimes(1);
    expect(mocks.showWarningMessage).toHaveBeenCalledWith(
      expect.stringContaining("fallow.rules"),
      "Open Settings",
    );
    expect(mocks.executeCommand).not.toHaveBeenCalled();
  });

  it("opens the fallow.rules setting from the warning", async () => {
    mocks.settings = { issueTypes: {} };
    mocks.showWarningMessage.mockResolvedValue("Open Settings");
    const { getRules } = await loadConfig();

    getRules();

    await vi.waitFor(() =>
      expect(mocks.executeCommand).toHaveBeenCalledWith("runCommands", {
        commands: [{ command: "workbench.action.openSettings", args: "fallow.rules" }],
      }),
    );
  });

  it("shows no warning when the setting is absent", async () => {
    mocks.settings = { rules: { "unused-export": false } };
    const { getRules } = await loadConfig();

    getRules();

    expect(mocks.showWarningMessage).not.toHaveBeenCalled();
  });

  it("does not stop the language client", async () => {
    mocks.settings = { issueTypes: { "unused-exports": false } };
    const { startClient, stopClient } = await import("../src/client.js");

    const client = await startClient({} as never, { appendLine: vi.fn() } as never);

    expect(client).not.toBeNull();
    expect(mocks.initializationOptions).toHaveLength(1);
    expect(disabledRules(mocks.initializationOptions[0]?.rules ?? {})).toEqual(["unused-export"]);
    await stopClient();
  });
});
