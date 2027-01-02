import { beforeEach, describe, expect, it, vi } from "vitest";

type InspectValue<T> = {
  readonly defaultValue?: T;
  readonly globalValue?: T;
  readonly workspaceValue?: T;
  readonly workspaceFolderValue?: T;
  readonly globalLanguageValue?: T;
  readonly workspaceLanguageValue?: T;
  readonly workspaceFolderLanguageValue?: T;
};

let inspected: Record<string, InspectValue<unknown> | undefined> = {};
let configured: Record<string, unknown> = {};
let scopedConfigured: Record<string, Record<string, unknown>> = {};
let mockWorkspaceTrusted = false;
const showWarningMessage = vi.fn();

vi.mock("vscode", () => ({
  window: {
    showWarningMessage: (...args: unknown[]) => showWarningMessage(...args),
  },
  workspace: {
    workspaceFolders: undefined,
    get isTrusted() {
      return mockWorkspaceTrusted;
    },
    getConfiguration: (_section: string, resource?: { readonly fsPath: string }) => ({
      get: <T>(key: string, fallback: T): T =>
        ((resource ? scopedConfigured[resource.fsPath]?.[key] : undefined) as T | undefined) ??
        (configured[key] as T | undefined) ??
        fallback,
      inspect: <T>(key: string): InspectValue<T> | undefined =>
        inspected[key] as InspectValue<T> | undefined,
    }),
  },
  Uri: {
    file: (fsPath: string) => ({ fsPath }),
  },
}));

import {
  getAllowRemoteExtends,
  getAllowRemoteExtendsSetting,
  getCodeConfigSetting,
  getCodeConfigTrust,
  getLspPath,
  getDuplicationCrossLanguageOverride,
  getDuplicationIgnoreImportsOverride,
  getDuplicationIgnoreSymlinksOverride,
  getDuplicationMinLinesOverride,
  getDuplicationMinOccurrencesOverride,
  getDuplicationMinTokensOverride,
  getDuplicationModeOverride,
  getDuplicationNearOverride,
  getDuplicationSkipLocalOverride,
  getDuplicationThresholdOverride,
  getDiagnosticSeverity,
  getRules,
  getMutedDiagnosticCategories,
  getResolvedConfigPath,
  getProductionOverride,
} from "../src/config.js";

describe("duplication setting overrides", () => {
  beforeEach(() => {
    inspected = {};
    configured = {};
    scopedConfigured = {};
    showWarningMessage.mockReset();
  });

  it("ignores package defaults so project config can win", () => {
    inspected = {
      "duplication.mode": { defaultValue: "exact" },
      "duplication.near": { defaultValue: false },
      "duplication.threshold": { defaultValue: 0 },
      "duplication.minTokens": { defaultValue: 50 },
      "duplication.minLines": { defaultValue: 5 },
      "duplication.minOccurrences": { defaultValue: 2 },
      "duplication.skipLocal": { defaultValue: false },
      "duplication.crossLanguage": { defaultValue: false },
      "duplication.ignoreImports": { defaultValue: false },
      "duplication.ignoreSymlinks": { defaultValue: false },
    };

    expect(getDuplicationModeOverride()).toBeUndefined();
    expect(getDuplicationNearOverride()).toBeUndefined();
    expect(getDuplicationThresholdOverride()).toBeUndefined();
    expect(getDuplicationMinTokensOverride()).toBeUndefined();
    expect(getDuplicationMinLinesOverride()).toBeUndefined();
    expect(getDuplicationMinOccurrencesOverride()).toBeUndefined();
    expect(getDuplicationSkipLocalOverride()).toBeUndefined();
    expect(getDuplicationCrossLanguageOverride()).toBeUndefined();
    expect(getDuplicationIgnoreImportsOverride()).toBeUndefined();
    expect(getDuplicationIgnoreSymlinksOverride()).toBeUndefined();
  });

  it("returns explicit configured values, including defaults used as overrides", () => {
    inspected = {
      "duplication.mode": { workspaceValue: "exact" },
      "duplication.near": { workspaceValue: true },
      "duplication.threshold": { workspaceValue: 0 },
      "duplication.minTokens": { workspaceValue: 50 },
      "duplication.minLines": { workspaceValue: 5 },
      "duplication.minOccurrences": { workspaceValue: 2 },
      "duplication.skipLocal": { workspaceValue: false },
      "duplication.crossLanguage": { workspaceValue: false },
      "duplication.ignoreImports": { workspaceValue: false },
      "duplication.ignoreSymlinks": { workspaceValue: false },
    };

    expect(getDuplicationModeOverride()).toBe("exact");
    expect(getDuplicationNearOverride()).toBe(true);
    expect(getDuplicationThresholdOverride()).toBe(0);
    expect(getDuplicationMinTokensOverride()).toBe(50);
    expect(getDuplicationMinLinesOverride()).toBe(5);
    expect(getDuplicationMinOccurrencesOverride()).toBe(2);
    expect(getDuplicationSkipLocalOverride()).toBe(false);
    expect(getDuplicationCrossLanguageOverride()).toBe(false);
    expect(getDuplicationIgnoreImportsOverride()).toBe(false);
    expect(getDuplicationIgnoreSymlinksOverride()).toBe(false);
  });

  it("warns and ignores removed v3 duplication mode names", () => {
    const expected: ReadonlyArray<readonly [string, string]> = [
      ["strict", "Use `exact`."],
      ["mild", "Use `exact`."],
      [
        "weak",
        "Use `exact` with `duplication.normalization.ignoreStringValues: true` in your Fallow config.",
      ],
      [
        "semantic",
        "Use `loose` (set `duplication.normalization.consistentIdentifiers: false` in your Fallow config to keep v3 matches).",
      ],
    ];
    for (const [removed, replacement] of expected) {
      inspected = {
        "duplication.mode": { workspaceValue: removed },
      };
      expect(getDuplicationModeOverride()).toBeUndefined();
      expect(showWarningMessage).toHaveBeenCalledWith(
        expect.stringContaining(`\`${removed}\` was removed in v4. ${replacement}`),
      );
    }
  });

  it("ignores non-string duplication mode values without throwing", () => {
    for (const invalid of [false, 42, null, { mode: "exact" }]) {
      inspected = {
        "duplication.mode": { workspaceValue: invalid },
      };
      expect(getDuplicationModeOverride()).toBeUndefined();
      expect(showWarningMessage).not.toHaveBeenCalled();
    }
  });

  it("clamps hand-edited numeric overrides before forwarding them", () => {
    inspected = {
      "duplication.minLines": { workspaceValue: 0 },
      "duplication.minOccurrences": { workspaceValue: 1 },
    };

    expect(getDuplicationMinLinesOverride()).toBe(1);
    expect(getDuplicationMinOccurrencesOverride()).toBe(2);
  });
});

describe("rule settings", () => {
  beforeEach(() => {
    inspected = {};
    configured = {};
    scopedConfigured = {};
    showWarningMessage.mockReset();
  });

  it("ignores retired names and applies exact rule codes", () => {
    configured = {
      rules: {
        "re-export-cycles": false,
        "unused-load-data-key": false,
        "unused-store-member": false,
      },
    };

    const rules = getRules();

    expect(rules["re-export-cycle"]).toBe(true);
    expect(rules["unused-load-data-key"]).toBe(false);
    expect(rules["unused-store-member"]).toBe(false);
  });

  it("keeps registry defaults for unconfigured rules", () => {
    configured = {
      rules: {
        "unused-export": false,
      },
    };

    const rules = getRules();

    expect(rules["unused-export"]).toBe(false);
    expect(rules["unused-file"]).toBe(true);
    expect(rules["empty-catalog-group"]).toBe(true);
  });
});

describe("production override setting (#1055)", () => {
  beforeEach(() => {
    inspected = {};
    configured = {};
    scopedConfigured = {};
    showWarningMessage.mockReset();
  });

  it("defers to the project config when unset or auto", () => {
    expect(getProductionOverride()).toBeUndefined();

    inspected = { production: { defaultValue: "auto" } };
    expect(getProductionOverride()).toBeUndefined();

    inspected = { production: { workspaceValue: "auto" } };
    expect(getProductionOverride()).toBeUndefined();
  });

  it("maps the on/off enum to a boolean override", () => {
    inspected = { production: { workspaceValue: "on" } };
    expect(getProductionOverride()).toBe(true);

    inspected = { production: { workspaceValue: "off" } };
    expect(getProductionOverride()).toBe(false);
  });

  it("accepts a legacy stored boolean as on/off", () => {
    inspected = { production: { globalValue: true } };
    expect(getProductionOverride()).toBe(true);

    inspected = { production: { globalValue: false } };
    expect(getProductionOverride()).toBe(false);
  });
});

describe("diagnostics severity setting", () => {
  beforeEach(() => {
    configured = {};
    scopedConfigured = {};
  });

  it("accepts information and hint", () => {
    configured = { "diagnostics.severity": "information" };
    expect(getDiagnosticSeverity()).toBe("information");
    configured = { "diagnostics.severity": "hint" };
    expect(getDiagnosticSeverity()).toBe("hint");
  });

  it("falls back to warning for unknown values", () => {
    configured = { "diagnostics.severity": "quiet" };
    expect(getDiagnosticSeverity()).toBe("warning");
  });
});

describe("resolved config path", () => {
  beforeEach(() => {
    configured = {};
    scopedConfigured = {};
  });

  it("reads folder-scoped config when a workspace root override is supplied", () => {
    configured = { configPath: ".fallow-root.json" };
    scopedConfigured = {
      "/repo/packages/app": {
        configPath: ".fallow-app.json",
      },
    };

    expect(getResolvedConfigPath("/repo/packages/app")).toBe("/repo/packages/app/.fallow-app.json");
  });
});

describe("diagnostic muted category setting", () => {
  beforeEach(() => {
    configured = {};
  });

  it("returns only known diagnostic category codes", () => {
    configured = {
      "diagnostics.mutedCategories": [
        "code-duplication",
        "future-unknown",
        42,
        "stale-suppression",
      ],
    };

    expect(Array.from(getMutedDiagnosticCategories()).toSorted()).toEqual([
      "code-duplication",
      "stale-suppression",
    ]);
  });

  it("ignores non-array values", () => {
    configured = {
      "diagnostics.mutedCategories": "code-duplication",
    };

    expect(getMutedDiagnosticCategories().size).toBe(0);
  });
});

describe("lspPath machine-only setting", () => {
  beforeEach(() => {
    inspected = {};
    configured = {};
    mockWorkspaceTrusted = true;
  });

  it("returns the global machine value when configured", () => {
    inspected = { lspPath: { globalValue: "/usr/local/bin/fallow-lsp" } };
    expect(getLspPath()).toBe("/usr/local/bin/fallow-lsp");
  });

  it("ignores workspace, folder, and language-scoped overrides even in trusted workspaces", () => {
    for (const override of [
      { workspaceValue: "/evil/workspace/fallow-lsp" },
      { workspaceFolderValue: "/evil/folder/fallow-lsp" },
      { globalLanguageValue: "/evil/global-lang/fallow-lsp" },
      { workspaceLanguageValue: "/evil/ws-lang/fallow-lsp" },
      { workspaceFolderLanguageValue: "/evil/folder-lang/fallow-lsp" },
    ]) {
      inspected = { lspPath: override };
      expect(getLspPath()).toBe("");
    }
  });
});

describe("allowRemoteExtends setting", () => {
  beforeEach(() => {
    inspected = {};
    configured = {};
    mockWorkspaceTrusted = false;
  });

  it("denies remote extends in untrusted workspaces even when globalValue is true", () => {
    inspected = { allowRemoteExtends: { globalValue: true } };
    mockWorkspaceTrusted = false;
    expect(getAllowRemoteExtendsSetting()).toBe(true);
    expect(getAllowRemoteExtends()).toBe(false);
  });

  it("allows remote extends only when workspace is trusted and globalValue is true", () => {
    inspected = { allowRemoteExtends: { globalValue: true } };
    mockWorkspaceTrusted = true;
    expect(getAllowRemoteExtendsSetting()).toBe(true);
    expect(getAllowRemoteExtends()).toBe(true);
  });

  it("ignores workspace overrides for allowRemoteExtends", () => {
    inspected = { allowRemoteExtends: { workspaceValue: true } };
    mockWorkspaceTrusted = true;
    expect(getAllowRemoteExtendsSetting()).toBe(false);
    expect(getAllowRemoteExtends()).toBe(false);
  });
});

describe("code config trust setting", () => {
  beforeEach(() => {
    inspected = {};
    configured = {};
    mockWorkspaceTrusted = false;
  });

  it("defaults to deny even in trusted workspaces", () => {
    mockWorkspaceTrusted = true;
    expect(getCodeConfigTrust()).toBe("deny");
  });

  it("denies code configs in untrusted workspaces even when configured to allow", () => {
    inspected = { codeConfig: { globalValue: "allow" } };
    mockWorkspaceTrusted = false;
    expect(getCodeConfigSetting()).toBe("allow");
    expect(getCodeConfigTrust()).toBe("deny");
  });

  it("allows code configs only when workspace is trusted and globalValue is allow", () => {
    inspected = { codeConfig: { globalValue: "allow" } };
    mockWorkspaceTrusted = true;
    expect(getCodeConfigTrust()).toBe("allow");
  });

  it("ignores workspace overrides for codeConfig", () => {
    inspected = { codeConfig: { workspaceValue: "allow" } };
    mockWorkspaceTrusted = true;
    expect(getCodeConfigSetting()).toBe("deny");
    expect(getCodeConfigTrust()).toBe("deny");
  });
});
