import { chmod, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type * as vscode from "vscode";
import { beforeEach, describe, expect, it, vi } from "vitest";

let mockFiles: ReadonlySet<string> = new Set();
let mockLspPath = "";
let mockAutoDownload = true;
let mockLocalBinary: string | null = null;
let mockPathBinary: string | null = null;
let mockInstalledCli: string | null = null;
let mockDownloadedCli: string | null = null;
let mockExtensionVersion: string | null = null;
let mockBinaryVersions: Readonly<Record<string, string | null>> = {};
let mockConfigPathSetting = "";
let mockResolvedConfigRoots: string[] = [];
let mockComplexityBreakdownEnabled = false;
let mockIssueTypes: Readonly<Record<string, boolean>> = {};
let mockTypeAwareSettings: {
  enabled: boolean;
  projects: readonly string[];
  require: "best-effort" | "complete";
} = {
  enabled: false,
  projects: [],
  require: "best-effort",
};
let mockTypeAwareTimeoutSeconds = 0;
let mockProductionOverride: boolean | undefined;
let mockChangedSince = "";
let mockActiveTextEditor:
  | {
      readonly document: {
        readonly uri: {
          readonly scheme: string;
          readonly fsPath: string;
        };
        readonly isDirty: boolean;
        readonly save: () => Promise<boolean>;
        readonly getWordRangeAtPosition: () => object | undefined;
        readonly getText: () => string;
      };
      readonly selection: { readonly active: object };
    }
  | undefined;

vi.mock("node:fs", () => ({
  existsSync: (p: string) => mockFiles.has(p),
  statSync: () => {
    throw new Error("ENOENT");
  },
}));

vi.mock("vscode", () => ({
  QuickPickItemKind: {
    Separator: -1,
  },
  ProgressLocation: {
    Notification: 15,
  },
  window: {
    get activeTextEditor() {
      return mockActiveTextEditor;
    },
    showWarningMessage: vi.fn(),
    showInformationMessage: vi.fn(),
    showErrorMessage: vi.fn(async () => undefined),
    showQuickPick: vi.fn(),
    showTextDocument: vi.fn(),
    withProgress: vi.fn(async (_options: unknown, task: () => Promise<unknown>) => await task()),
  },
  workspace: {
    workspaceFolders: undefined,
    saveAll: vi.fn(async () => true),
    getWorkspaceFolder: vi.fn((uri: { readonly fsPath: string }) => {
      const workspace = mockWorkspace as {
        readonly workspaceFolders:
          | ReadonlyArray<{ readonly uri: { readonly fsPath: string } }>
          | undefined;
      };
      return (
        workspace.workspaceFolders?.find((folder) => uri.fsPath.startsWith(folder.uri.fsPath)) ??
        undefined
      );
    }),
  },
  commands: {
    executeCommand: vi.fn(),
  },
  Uri: {
    file: (fsPath: string) => ({ fsPath }),
  },
  Range: class {
    constructor(
      readonly startLine: number,
      readonly startCharacter: number,
      readonly endLine: number,
      readonly endCharacter: number,
    ) {}
  },
}));

vi.mock("../src/config.js", () => ({
  getLspPath: () => mockLspPath,
  getAutoDownload: () => mockAutoDownload,
  getProductionOverride: () => mockProductionOverride,
  getTypeAwareSettings: () => mockTypeAwareSettings,
  getTypeAwareTimeoutSeconds: () => mockTypeAwareTimeoutSeconds,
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
  getComplexityBreakdownEnabled: () => mockComplexityBreakdownEnabled,
  getComplexityDecorationCap: () => 200,
  getIssueTypes: () => mockIssueTypes,
  getChangedSince: () => mockChangedSince,
  getPackageBaselines: () => true,
  getAllowRemoteExtends: () => false,
  getResolvedConfigPath: (workspaceRoot?: string) => {
    mockResolvedConfigRoots.push(workspaceRoot ?? "");
    return mockConfigPathSetting && workspaceRoot
      ? join(workspaceRoot, mockConfigPathSetting)
      : mockConfigPathSetting;
  },
  getWorkspaceScope: () => "",
}));

// The real `resolveConfiguredBinaryPath` runs against the mocked node:fs.
vi.mock("../src/binary-utils.js", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/binary-utils.js")>()),
  getExecutableExtension: () => "",
  findLocalBinary: (name: string) => (name === "fallow" ? mockLocalBinary : null),
  findBinaryInPath: (name: string) => (name === "fallow" ? mockPathBinary : null),
}));

vi.mock("../src/download.js", () => ({
  getInstalledCliPath: vi.fn(() => mockInstalledCli),
  downloadCliBinary: vi.fn(async () => mockDownloadedCli),
  getBinaryVersion: vi.fn(async (binaryPath: string) => mockBinaryVersions[binaryPath] ?? null),
  getExtensionVersion: () => mockExtensionVersion,
}));

import { window as mockWindow, workspace as mockWorkspace } from "vscode";
import { downloadCliBinary, getBinaryVersion, getInstalledCliPath } from "../src/download.js";
import {
  execFallow,
  FallowExecError,
  findCliBinary,
  buildInspectArgs,
  runInspectActiveFile,
  runInspectActiveSymbol,
  resolveCliBinary,
  resolveCliForRun,
  runAnalysis,
  runAudit,
  runFix,
  applyFixes,
  runHealthAnalysis,
  resetHealthNoWorkspaceWarning,
  healthInputKey,
  securityInputKey,
} from "../src/commands.js";
import { AnalysisFailureBackoff } from "../src/analysisBackoff.js";
import { resetBinarySkewToast } from "../src/binary-skew.js";
import { resetTypeAwareDegradationNotice } from "../src/typeAwareDegradation.js";
import type { FallowCheckResult } from "../src/types.js";

const context = {} as unknown as vscode.ExtensionContext;
const workspaceContext = {
  workspaceState: {
    get: () => "",
  },
} as unknown as vscode.ExtensionContext;

beforeEach(() => {
  mockAutoDownload = true;
  mockConfigPathSetting = "";
  mockResolvedConfigRoots = [];
  mockIssueTypes = {};
  mockTypeAwareSettings = { enabled: false, projects: [], require: "best-effort" };
  mockTypeAwareTimeoutSeconds = 0;
  mockProductionOverride = undefined;
  mockChangedSince = "";
});

const emptyCheck = {
  schema_version: 11,
  version: "0.0.0-test",
  elapsed_ms: 0,
  total_issues: 0,
  unused_files: [],
  unused_exports: [],
  unused_types: [],
  private_type_leaks: [],
  unused_dependencies: [],
  unused_dev_dependencies: [],
  unused_optional_dependencies: [],
  unused_enum_members: [],
  unused_class_members: [],
  unresolved_imports: [],
  unlisted_dependencies: [],
  duplicate_exports: [],
  type_only_dependencies: [],
  test_only_dependencies: [],
  circular_dependencies: [],
  re_export_cycles: [],
  package_cycles: [],
  boundary_violations: [],
  stale_suppressions: [],
  unused_catalog_entries: [],
  empty_catalog_groups: [],
  unresolved_catalog_references: [],
  unused_dependency_overrides: [],
  misconfigured_dependency_overrides: [],
  summary: {
    total_issues: 0,
    unused_files: 0,
    unused_exports: 0,
    unused_types: 0,
    private_type_leaks: 0,
    unused_dependencies: 0,
    unused_enum_members: 0,
    unused_class_members: 0,
    unresolved_imports: 0,
    unlisted_dependencies: 0,
    duplicate_exports: 0,
    type_only_dependencies: 0,
    test_only_dependencies: 0,
    circular_dependencies: 0,
    re_export_cycles: 0,
    package_cycles: 0,
    boundary_violations: 0,
    stale_suppressions: 0,
    unused_catalog_entries: 0,
    empty_catalog_groups: 0,
    unresolved_catalog_references: 0,
    unused_dependency_overrides: 0,
    misconfigured_dependency_overrides: 0,
  },
};

const emptyDupes = {
  clone_groups: [],
  clone_families: [],
  stats: {
    total_files: 1,
    files_with_clones: 0,
    total_lines: 1,
    duplicated_lines: 0,
    total_tokens: 1,
    duplicated_tokens: 0,
    clone_groups: 0,
    clone_instances: 0,
    duplication_percentage: 0,
    clone_groups_below_min_occurrences: 0,
  },
};

const setWorkspaceRoot = (root: string | null): void => {
  const workspace = mockWorkspace as {
    workspaceFolders: ReadonlyArray<{ readonly uri: { readonly fsPath: string } }> | undefined;
  };
  workspace.workspaceFolders = root === null ? undefined : [{ uri: { fsPath: root } }];
};

interface ActiveEditorOptions {
  readonly isDirty?: boolean;
  readonly save?: () => Promise<boolean>;
  readonly symbol?: string;
}

const setActiveEditor = (fsPath: string | null, options: ActiveEditorOptions = {}): void => {
  mockActiveTextEditor =
    fsPath === null
      ? undefined
      : {
          document: {
            uri: { scheme: "file", fsPath },
            isDirty: options.isDirty ?? false,
            save: options.save ?? (() => Promise.resolve(true)),
            getWordRangeAtPosition: () => (options.symbol ? {} : undefined),
            getText: () => options.symbol ?? "",
          },
          selection: { active: {} },
        };
};

const restoreMaxFileSizeEnv = (value: string | undefined): void => {
  if (value === undefined) {
    delete process.env.FALLOW_MAX_FILE_SIZE;
    return;
  }
  process.env.FALLOW_MAX_FILE_SIZE = value;
};

const readSpawnLog = async (
  logPath: string,
): Promise<Array<{ readonly env: string | undefined; readonly args: readonly string[] }>> => {
  const raw = await readFile(logPath, "utf8");
  return raw
    .trim()
    .split("\n")
    .filter((line) => line.length > 0)
    .map(
      (line) =>
        JSON.parse(line) as {
          readonly env: string | undefined;
          readonly args: readonly string[];
        },
    );
};

describe("execFallow", () => {
  it("preserves structured stdout on nonzero coverage gate exits", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-exec-"));
    const structuredError = {
      error: true,
      message: "license missing",
      exit_code: 3,
    };

    try {
      const script = join(dir, "gate-error.mjs");
      await writeFile(
        script,
        [
          `process.stdout.write(${JSON.stringify(JSON.stringify(structuredError))});`,
          'process.stderr.write("license gate failed\\n");',
          "process.exit(3);",
        ].join("\n"),
        "utf8",
      );

      let caught: unknown = null;
      try {
        await execFallow(process.execPath, [script], dir);
      } catch (err) {
        caught = err;
      }

      expect(caught).toBeInstanceOf(FallowExecError);
      const error = caught as FallowExecError;
      expect(error.exitCode).toBe(3);
      expect(error.stdout).toBe(JSON.stringify(structuredError));
      expect(error.message).toBe("license gate failed");
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("rejects once with an actionable message when stdout exceeds the cap", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-exec-overflow-"));

    try {
      // Stream well past the 50MB cap in chunks so the overflow trips inside a
      // `data` handler before the child finishes; the kill+guard must yield a
      // single rejection, not a follow-up "exited via signal" reject on close.
      const script = join(dir, "flood.mjs");
      await writeFile(
        script,
        [
          'const chunk = "x".repeat(4 * 1024 * 1024);',
          "for (let i = 0; i < 16; i += 1) {",
          "  process.stdout.write(chunk);",
          "}",
        ].join("\n"),
        "utf8",
      );

      let caught: unknown = null;
      try {
        await execFallow(process.execPath, [script], dir);
      } catch (err) {
        caught = err;
      }

      expect(caught).toBeInstanceOf(Error);
      expect((caught as Error).message).toContain("output exceeded 50 MB");
      expect((caught as Error).message).toContain("ignorePatterns");
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});

describe("findCliBinary", () => {
  beforeEach(() => {
    mockFiles = new Set();
    mockLspPath = "";
    mockAutoDownload = true;
    mockLocalBinary = null;
    mockPathBinary = null;
    mockInstalledCli = null;
    mockDownloadedCli = null;
    vi.clearAllMocks();
  });

  it("uses the CLI sibling of a configured LSP path first", async () => {
    mockLspPath = "/tools/fallow-lsp";
    mockFiles = new Set(["/tools/fallow"]);
    mockLocalBinary = "/workspace/node_modules/.bin/fallow";
    mockPathBinary = "/usr/local/bin/fallow";
    mockInstalledCli = "/storage/bin/fallow";

    expect(await findCliBinary(context)).toBe("/tools/fallow");
  });

  it("prefers the workspace CLI before PATH and managed storage", async () => {
    mockLocalBinary = "/workspace/node_modules/.bin/fallow";
    mockPathBinary = "/usr/local/bin/fallow";
    mockInstalledCli = "/storage/bin/fallow";

    expect(await findCliBinary(context)).toBe("/workspace/node_modules/.bin/fallow");
  });

  it("uses the managed CLI after configured, workspace, and PATH lookups miss", async () => {
    mockInstalledCli = "/storage/bin/fallow";

    expect(await findCliBinary(context)).toBe("/storage/bin/fallow");
  });
});

describe("resolveCliBinary", () => {
  beforeEach(() => {
    mockFiles = new Set();
    mockLspPath = "";
    mockAutoDownload = true;
    mockLocalBinary = null;
    mockPathBinary = null;
    mockInstalledCli = null;
    mockDownloadedCli = null;
    vi.clearAllMocks();
  });

  it("downloads the managed CLI when every higher-priority location misses", async () => {
    mockDownloadedCli = "/storage/bin/fallow";

    await expect(resolveCliBinary(context)).resolves.toBe("/storage/bin/fallow");
    expect(downloadCliBinary).toHaveBeenCalledWith(context, undefined);
  });

  it("does not download the CLI when auto-download is disabled", async () => {
    mockAutoDownload = false;
    mockDownloadedCli = "/storage/bin/fallow";

    await expect(resolveCliBinary(context)).resolves.toBeNull();
    expect(downloadCliBinary).not.toHaveBeenCalled();
  });
});

describe("resolveCliForRun", () => {
  beforeEach(() => {
    mockFiles = new Set();
    mockLspPath = "";
    mockAutoDownload = true;
    mockLocalBinary = null;
    mockPathBinary = null;
    mockInstalledCli = null;
    mockDownloadedCli = null;
    mockExtensionVersion = "2.88.1";
    mockBinaryVersions = {};
    mockComplexityBreakdownEnabled = false;
    vi.clearAllMocks();
  });

  it("uses new CLI capabilities after a release retry replaces the same path", async () => {
    const path = "/storage/bin/release-retry/fallow";
    mockInstalledCli = path;
    mockBinaryVersions = { [path]: "2.86.0" };
    expect(await resolveCliForRun(context)).toEqual({ binary: path, version: "2.86.0" });

    mockBinaryVersions = { [path]: "2.88.1" };
    expect(await resolveCliForRun(context)).toEqual({ binary: path, version: "2.88.1" });
  });

  it("returns the version installed by the current download at the original path", async () => {
    const path = "/storage/bin/upgraded/fallow";
    mockPathBinary = path;
    mockBinaryVersions = { [path]: "2.86.0" };
    vi.mocked(downloadCliBinary).mockImplementationOnce(async () => {
      mockBinaryVersions = { [path]: "2.88.1" };
      return path;
    });
    expect(await resolveCliForRun(context)).toEqual({ binary: path, version: "2.88.1" });
  });

  it("reads the downloaded CLI version while a probe of the old executable is pending", async () => {
    const managed = "/storage/bin/fallow";
    const local = "/workspace/node_modules/.bin/fallow";
    mockPathBinary = managed;
    let finishOldProbe!: (version: string) => void;
    vi.mocked(getBinaryVersion).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishOldProbe = resolve;
        }),
    );
    const sidebar = resolveCliForRun(context);
    await vi.waitFor(() => expect(getBinaryVersion).toHaveBeenCalledWith(managed));

    mockPathBinary = local;
    mockBinaryVersions = { [local]: "2.86.0" };
    vi.mocked(downloadCliBinary).mockImplementationOnce(async () => {
      mockBinaryVersions = { [managed]: "2.88.1" };
      setImmediate(() => finishOldProbe("2.86.0"));
      return managed;
    });
    const result = await resolveCliForRun(context);
    await sidebar;
    expect(result).toEqual({ binary: managed, version: "2.88.1" });
  });

  it("uses a resolved CLI at the extension version as-is, without downloading", async () => {
    mockPathBinary = "/usr/local/bin/ok-fallow";
    mockBinaryVersions = { "/usr/local/bin/ok-fallow": "2.88.1" };

    await expect(resolveCliForRun(context)).resolves.toEqual({
      binary: "/usr/local/bin/ok-fallow",
      version: "2.88.1",
    });
    expect(getInstalledCliPath).not.toHaveBeenCalled();
    expect(downloadCliBinary).not.toHaveBeenCalled();
  });

  it("uses a newer resolved CLI as-is (never downgrades)", async () => {
    mockPathBinary = "/usr/local/bin/newer-fallow";
    mockBinaryVersions = { "/usr/local/bin/newer-fallow": "2.99.0" };

    await expect(resolveCliForRun(context)).resolves.toEqual({
      binary: "/usr/local/bin/newer-fallow",
      version: "2.99.0",
    });
    expect(downloadCliBinary).not.toHaveBeenCalled();
  });

  it("switches a stale PATH CLI to the already-installed managed binary (no network)", async () => {
    mockPathBinary = "/usr/local/bin/old-fallow";
    mockInstalledCli = "/storage/bin/fallow";
    mockBinaryVersions = {
      "/usr/local/bin/old-fallow": "2.86.0",
      "/storage/bin/fallow": "2.88.1",
    };

    await expect(resolveCliForRun(context)).resolves.toEqual({
      binary: "/storage/bin/fallow",
      version: "2.88.1",
    });
    expect(downloadCliBinary).not.toHaveBeenCalled();
  });

  it("downloads the managed binary once when a stale PATH CLI has no managed copy yet", async () => {
    mockPathBinary = "/usr/local/bin/stale-fallow";
    mockInstalledCli = null;
    mockDownloadedCli = "/storage/bin/fallow";
    mockBinaryVersions = {
      "/usr/local/bin/stale-fallow": "2.86.0",
      "/storage/bin/fallow": "2.88.1",
    };

    await expect(resolveCliForRun(context)).resolves.toEqual({
      binary: "/storage/bin/fallow",
      version: "2.88.1",
    });
    expect(downloadCliBinary).toHaveBeenCalledWith(context, undefined);
  });

  it("keeps a stale CLI (degraded) when auto-download is disabled", async () => {
    mockAutoDownload = false;
    mockPathBinary = "/usr/local/bin/pinned-fallow";
    mockBinaryVersions = { "/usr/local/bin/pinned-fallow": "2.86.0" };

    await expect(resolveCliForRun(context)).resolves.toEqual({
      binary: "/usr/local/bin/pinned-fallow",
      version: "2.86.0",
    });
    expect(downloadCliBinary).not.toHaveBeenCalled();
  });

  it("does not force an upgrade when the resolved CLI version is unknown", async () => {
    mockPathBinary = "/usr/local/bin/unknown-fallow";
    mockBinaryVersions = { "/usr/local/bin/unknown-fallow": null };

    await expect(resolveCliForRun(context)).resolves.toEqual({
      binary: "/usr/local/bin/unknown-fallow",
      version: null,
    });
    expect(downloadCliBinary).not.toHaveBeenCalled();
  });
});

describe("runAnalysis retry backoff", () => {
  beforeEach(() => {
    mockFiles = new Set();
    mockLspPath = "";
    mockAutoDownload = true;
    mockLocalBinary = null;
    mockPathBinary = null;
    mockInstalledCli = null;
    mockDownloadedCli = null;
    mockExtensionVersion = null;
    mockBinaryVersions = {};
    setWorkspaceRoot(null);
    vi.clearAllMocks();
  });

  it("filters absent optional prop candidates without changing their review evidence", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-absent-prop-"));
    const script = join(dir, "fallow-cli.js");
    const candidate = {
      path: "src/Button.vue",
      line: 7,
      col: 2,
      component_name: "Button",
      prop_name: "highlight",
      framework: "vue",
      has_default: true,
      inspected_call_sites: [{ path: "src/App.vue", line: 12, col: 4 }],
      explanation:
        "Known reachable callers omit this consumed optional prop. Review the default before changing it.",
      finding_id: "dc1:absent-component-prop:0123456789abcdef",
      effective_severity: "warn",
      actions: [
        {
          type: "review-component-prop",
          auto_fixable: false,
          description: "Review the component contract",
        },
      ],
    } satisfies NonNullable<FallowCheckResult["absent_component_props"]>[number];
    const output = JSON.stringify({
      check: { ...emptyCheck, absent_component_props: [candidate] },
    });

    try {
      await writeFile(
        script,
        `#!/usr/bin/env node\nprocess.stdout.write(${JSON.stringify(output)});\n`,
        "utf8",
      );
      await chmod(script, 0o755);
      mockPathBinary = script;
      setWorkspaceRoot(dir);
      mockIssueTypes = { "absent-component-props": true };

      const enabled = await runAnalysis(workspaceContext, undefined, {
        backoff: new AnalysisFailureBackoff(),
      });
      expect(enabled.check?.absent_component_props).toEqual([candidate]);
      expect(enabled.check?.total_issues).toBe(1);
      expect(enabled.check?.summary.absent_component_props).toBe(1);

      mockIssueTypes = { "absent-component-props": false };
      const disabled = await runAnalysis(workspaceContext, undefined, {
        backoff: new AnalysisFailureBackoff(),
      });
      expect(disabled.check?.absent_component_props).toEqual([]);
      expect(disabled.check?.total_issues).toBe(0);
      expect(disabled.check?.summary.absent_component_props).toBe(0);

      const oldOutput = JSON.stringify({ check: emptyCheck });
      await writeFile(
        script,
        `#!/usr/bin/env node\nprocess.stdout.write(${JSON.stringify(oldOutput)});\n`,
        "utf8",
      );
      mockIssueTypes = { "absent-component-props": true };
      const older = await runAnalysis(workspaceContext, undefined, {
        backoff: new AnalysisFailureBackoff(),
      });
      expect(older.check?.total_issues).toBe(0);
      expect(older.check?.summary.absent_component_props).toBe(0);
    } finally {
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  describe("issue-type filtering", () => {
    // Each issue-type toggle and the check result arrays that it controls.
    const TOGGLED_ARRAYS: ReadonlyArray<readonly [string, ReadonlyArray<string>]> = [
      ["unused-files", ["unused_files"]],
      ["unused-exports", ["unused_exports"]],
      ["unused-types", ["unused_types"]],
      ["private-type-leaks", ["private_type_leaks"]],
      ["unused-dependencies", ["unused_dependencies"]],
      ["unused-dev-dependencies", ["unused_dev_dependencies"]],
      ["unused-optional-dependencies", ["unused_optional_dependencies"]],
      ["unused-enum-members", ["unused_enum_members"]],
      ["unused-class-members", ["unused_class_members"]],
      ["unused-namespace-members", ["unused_namespace_members"]],
      ["unused-protected-class-members", ["unused_protected_class_members"]],
      ["namespace-escapes", ["namespace_escapes"]],
      ["test-only-exports", ["test_only_exports"]],
      ["unused-store-members", ["unused_store_members"]],
      ["unused-server-actions", ["unused_server_actions"]],
      ["unused-load-data-keys", ["unused_load_data_keys"]],
      ["unused-component-props", ["unused_component_props"]],
      ["absent-component-props", ["absent_component_props"]],
      ["constant-parameters", ["constant_parameters"]],
      ["unused-component-emits", ["unused_component_emits"]],
      ["unused-component-inputs", ["unused_component_inputs"]],
      ["unused-component-outputs", ["unused_component_outputs"]],
      ["unused-svelte-events", ["unused_svelte_events"]],
      ["unused-effect-layers", ["unused_effect_layers"]],
      ["unused-tagged-errors", ["unused_tagged_errors"]],
      ["unproduced-catch-tags", ["unproduced_catch_tags"]],
      ["unrendered-components", ["unrendered_components"]],
      ["unprovided-injects", ["unprovided_injects"]],
      ["invalid-client-export", ["invalid_client_exports"]],
      ["mixed-client-server-barrel", ["mixed_client_server_barrels"]],
      ["misplaced-directive", ["misplaced_directives"]],
      ["route-collision", ["route_collisions"]],
      ["dynamic-segment-name-conflict", ["dynamic_segment_name_conflicts"]],
      ["unresolved-imports", ["unresolved_imports"]],
      ["unlisted-dependencies", ["unlisted_dependencies"]],
      ["unlisted-binaries", ["unlisted_binaries"]],
      ["duplicate-exports", ["duplicate_exports"]],
      ["duplicate-export-aliases", ["duplicate_export_aliases"]],
      ["type-only-dependencies", ["type_only_dependencies"]],
      ["test-only-dependencies", ["test_only_dependencies"]],
      ["dev-dependencies-in-production", ["dev_dependencies_in_production"]],
      ["circular-dependencies", ["circular_dependencies"]],
      ["re-export-cycle", ["re_export_cycles"]],
      ["package-cycle", ["package_cycles"]],
      [
        "boundary-violation",
        ["boundary_violations", "boundary_coverage_violations", "boundary_call_violations"],
      ],
      ["policy-violation", ["policy_violations"]],
      ["stale-suppressions", ["stale_suppressions"]],
      ["unused-catalog-entries", ["unused_catalog_entries"]],
      ["empty-catalog-groups", ["empty_catalog_groups"]],
      ["unresolved-catalog-references", ["unresolved_catalog_references"]],
      ["unused-dependency-overrides", ["unused_dependency_overrides"]],
      ["misconfigured-dependency-overrides", ["misconfigured_dependency_overrides"]],
      ["prop-drilling", ["prop_drilling_chains"]],
      ["thin-wrapper", ["thin_wrappers"]],
      ["duplicate-prop-shape", ["duplicate_prop_shapes"]],
    ];
    // Advisory arrays stay in the result but do not add to total_issues.
    const UNCOUNTED_ARRAYS = new Set([
      "prop_drilling_chains",
      "thin_wrappers",
      "duplicate_prop_shapes",
    ]);
    const ARRAY_KEYS = TOGGLED_ARRAYS.flatMap(([, keys]) => keys);
    // A different length for each array shows which array a count comes from.
    const sizeOf = (key: string): number => ARRAY_KEYS.indexOf(key) + 1;
    const countedSize = (keys: ReadonlyArray<string>): number =>
      keys.filter((key) => !UNCOUNTED_ARRAYS.has(key)).reduce((sum, key) => sum + sizeOf(key), 0);
    const fullCheck = {
      ...emptyCheck,
      deprecated_exports_in_use: [{ untouched: true }],
      ...Object.fromEntries(
        ARRAY_KEYS.map((key) => [
          key,
          Array.from({ length: sizeOf(key) }, (_, index) => ({ key, index })),
        ]),
      ),
    };

    const withAnalysisOutput = async (check: object, run: () => Promise<void>): Promise<void> => {
      const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-issue-types-"));
      const script = join(dir, "fallow-cli.js");
      const output = JSON.stringify({ check });
      try {
        await writeFile(
          script,
          `#!/usr/bin/env node\nprocess.stdout.write(${JSON.stringify(output)});\n`,
          "utf8",
        );
        await chmod(script, 0o755);
        mockPathBinary = script;
        setWorkspaceRoot(dir);
        await run();
      } finally {
        setWorkspaceRoot(null);
        await rm(dir, { recursive: true, force: true });
      }
    };

    const analyze = async (): Promise<FallowCheckResult | null> =>
      (await runAnalysis(workspaceContext, undefined, { backoff: new AnalysisFailureBackoff() }))
        .check;

    it("keeps every array and recounts the summary when all toggles are on", async () => {
      await withAnalysisOutput(fullCheck, async () => {
        mockIssueTypes = Object.fromEntries(TOGGLED_ARRAYS.map(([type]) => [type, true]));
        const check = await analyze();
        const total = countedSize(ARRAY_KEYS);

        expect(check).toEqual({
          ...fullCheck,
          total_issues: total,
          summary: {
            total_issues: total,
            unused_files: sizeOf("unused_files"),
            unused_exports: sizeOf("unused_exports"),
            unused_types: sizeOf("unused_types"),
            private_type_leaks: sizeOf("private_type_leaks"),
            deprecated_exports_in_use: 0,
            unused_dependencies:
              sizeOf("unused_dependencies") +
              sizeOf("unused_dev_dependencies") +
              sizeOf("unused_optional_dependencies"),
            unused_enum_members: sizeOf("unused_enum_members"),
            unused_class_members: sizeOf("unused_class_members"),
            absent_component_props: sizeOf("absent_component_props"),
            constant_parameters: sizeOf("constant_parameters"),
            unresolved_imports: sizeOf("unresolved_imports"),
            unlisted_dependencies: sizeOf("unlisted_dependencies"),
            unlisted_binaries: sizeOf("unlisted_binaries"),
            duplicate_exports: sizeOf("duplicate_exports"),
            type_only_dependencies: sizeOf("type_only_dependencies"),
            test_only_dependencies: sizeOf("test_only_dependencies"),
            dev_dependencies_in_production: sizeOf("dev_dependencies_in_production"),
            circular_dependencies: sizeOf("circular_dependencies"),
            re_export_cycles: sizeOf("re_export_cycles"),
            package_cycles: sizeOf("package_cycles"),
            boundary_violations: sizeOf("boundary_violations"),
            boundary_coverage_violations: sizeOf("boundary_coverage_violations"),
            boundary_call_violations: sizeOf("boundary_call_violations"),
            policy_violations: sizeOf("policy_violations"),
            stale_suppressions: sizeOf("stale_suppressions"),
            unused_catalog_entries: sizeOf("unused_catalog_entries"),
            empty_catalog_groups: sizeOf("empty_catalog_groups"),
            unresolved_catalog_references: sizeOf("unresolved_catalog_references"),
            unused_dependency_overrides: sizeOf("unused_dependency_overrides"),
            misconfigured_dependency_overrides: sizeOf("misconfigured_dependency_overrides"),
          },
        });
        expect(Object.keys(check?.summary ?? {})).toEqual([
          "total_issues",
          "unused_files",
          "unused_exports",
          "unused_types",
          "private_type_leaks",
          "deprecated_exports_in_use",
          "unused_dependencies",
          "unused_enum_members",
          "unused_class_members",
          "absent_component_props",
          "constant_parameters",
          "unresolved_imports",
          "unlisted_dependencies",
          "unlisted_binaries",
          "duplicate_exports",
          "type_only_dependencies",
          "test_only_dependencies",
          "dev_dependencies_in_production",
          "circular_dependencies",
          "re_export_cycles",
          "package_cycles",
          "boundary_violations",
          "boundary_coverage_violations",
          "boundary_call_violations",
          "policy_violations",
          "stale_suppressions",
          "unused_catalog_entries",
          "empty_catalog_groups",
          "unresolved_catalog_references",
          "unused_dependency_overrides",
          "misconfigured_dependency_overrides",
        ]);
      });
    });

    it("keeps only the arrays of the one enabled toggle", { timeout: 60_000 }, async () => {
      await withAnalysisOutput(fullCheck, async () => {
        for (const [type, keys] of TOGGLED_ARRAYS) {
          mockIssueTypes = { [type]: true };
          const check = (await analyze()) as unknown as Record<string, unknown> | null;
          const kept = ARRAY_KEYS.filter(
            (key) => (check?.[key] as ReadonlyArray<unknown> | undefined)?.length,
          );

          expect({ type, kept, total: check?.total_issues }).toEqual({
            type,
            kept: keys,
            total: countedSize(keys),
          });
          expect(check?.deprecated_exports_in_use).toEqual([{ untouched: true }]);
        }
      });
    });

    it("adds filtered arrays that an older CLI omits after the arrays it emits", async () => {
      await withAnalysisOutput(emptyCheck, async () => {
        mockIssueTypes = { "unused-store-members": true };
        const check = await analyze();
        const omitted = ARRAY_KEYS.filter((key) => !(key in emptyCheck));

        expect(Object.keys(check ?? {})).toEqual([...Object.keys(emptyCheck), ...omitted]);
        expect(check?.unused_store_members).toBeUndefined();
        expect("unused_store_members" in (check ?? {})).toBe(true);
        expect(check?.unused_server_actions).toEqual([]);
        expect(check?.total_issues).toBe(0);
      });
    });
  });

  it("runs analysis with the default max-file-size ceiling", async () => {
    const originalLimit = process.env.FALLOW_MAX_FILE_SIZE;
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-analysis-env-"));
    const script = join(dir, "fallow-cli.js");
    const logPath = join(dir, "spawn.log");
    const output = JSON.stringify({
      check: emptyCheck,
      dupes: emptyDupes,
      package_baselines: [{ workspace_root: "packages/web", reference: "main" }],
    });

    try {
      delete process.env.FALLOW_MAX_FILE_SIZE;
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          'const fs = require("node:fs");',
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ env: process.env.FALLOW_MAX_FILE_SIZE, args: process.argv.slice(2) }) + "\\n");`,
          `process.stdout.write(${JSON.stringify(output)});`,
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      setWorkspaceRoot(dir);

      const result = await runAnalysis(workspaceContext, undefined, {
        backoff: new AnalysisFailureBackoff(),
      });
      const calls = await readSpawnLog(logPath);

      expect(result.check).not.toBeNull();
      expect(result.scope?.package_baselines).toEqual([
        { workspace_root: "packages/web", reference: "main" },
      ]);
      expect(calls).toHaveLength(1);
      expect(calls[0]?.env).toBe("5");
      expect(calls[0]?.args).toEqual(["--format", "json", "--quiet", "--skip", "health"]);
    } finally {
      restoreMaxFileSizeEnv(originalLimit);
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("forwards the configured semantic timeout to the analysis process", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-analysis-timeout-"));
    const script = join(dir, "fallow-cli.js");
    const logPath = join(dir, "spawn.log");
    const output = JSON.stringify({ check: emptyCheck, dupes: emptyDupes });

    try {
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          'const fs = require("node:fs");',
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ env: process.env.FALLOW_TYPE_AWARE_TIMEOUT_SECS, args: process.argv.slice(2) }) + "\\n");`,
          `process.stdout.write(${JSON.stringify(output)});`,
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      mockTypeAwareTimeoutSeconds = 600;
      setWorkspaceRoot(dir);

      await runAnalysis(workspaceContext, undefined, { backoff: new AnalysisFailureBackoff() });
      const calls = await readSpawnLog(logPath);

      expect(calls[0]?.env).toBe("600");
    } finally {
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("warns once when the analysis kept the syntactic findings of a failed semantic pass", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-analysis-degraded-"));
    const script = join(dir, "fallow-cli.js");
    const warning = "type-aware refinement unavailable for /repo: sidecar timed out";
    const output = JSON.stringify({
      _meta: { check: { type_aware: { executed: false, warnings: [warning, warning] } } },
      check: emptyCheck,
      dupes: emptyDupes,
    });

    try {
      resetTypeAwareDegradationNotice();
      await writeFile(
        script,
        ["#!/usr/bin/env node", `process.stdout.write(${JSON.stringify(output)});`].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      setWorkspaceRoot(dir);

      const backoff = new AnalysisFailureBackoff();
      await runAnalysis(workspaceContext, undefined, { backoff });
      await runAnalysis(workspaceContext, undefined, { backoff });

      const shown = vi.mocked(mockWindow.showWarningMessage).mock.calls;
      expect(shown).toHaveLength(1);
      expect(String(shown[0]?.[0])).toContain(warning);
    } finally {
      resetTypeAwareDegradationNotice();
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("shows no message for a failed silent run", async () => {
    // A sidebar refresh after each save runs silent. A toast for each failed
    // refresh, or a paused message, would interrupt the user on every save.
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-analysis-silent-"));
    const script = join(dir, "fallow-cli.js");
    const backoff = new AnalysisFailureBackoff();
    try {
      await writeFile(
        script,
        ["#!/usr/bin/env node", 'process.stderr.write("boom\\n");', "process.exit(2);"].join(
          "\n",
        ),
        "utf8",
      );
      await chmod(script, 0o755);
      mockPathBinary = script;
      setWorkspaceRoot(dir);

      for (let attempt = 0; attempt < 5; attempt += 1) {
        await expect(
          runAnalysis(workspaceContext, undefined, { backoff, silent: true }),
        ).rejects.toThrow();
      }
      expect(mockWindow.showErrorMessage).not.toHaveBeenCalled();
    } finally {
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("stops automatic reruns after repeated analysis failures", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-analysis-backoff-"));
    const script = join(dir, "fallow-cli.js");
    const logPath = join(dir, "spawn.log");
    const backoff = new AnalysisFailureBackoff();

    try {
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          'const fs = require("node:fs");',
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ env: process.env.FALLOW_MAX_FILE_SIZE, args: process.argv.slice(2) }) + "\\n");`,
          'process.stderr.write("boom\\n");',
          "process.exit(2);",
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      setWorkspaceRoot(dir);

      await expect(runAnalysis(workspaceContext, undefined, { backoff })).rejects.toThrow("boom");
      await expect(runAnalysis(workspaceContext, undefined, { backoff })).rejects.toThrow("boom");
      await expect(runAnalysis(workspaceContext, undefined, { backoff })).rejects.toThrow("boom");
      await expect(runAnalysis(workspaceContext, undefined, { backoff })).rejects.toThrow(
        "automatic analysis is paused",
      );

      let calls = await readSpawnLog(logPath);
      expect(calls).toHaveLength(3);
      expect(mockWindow.showErrorMessage).toHaveBeenCalledWith(
        expect.stringContaining("Fallow analysis paused after 3 failed attempts"),
        "Retry now",
      );

      await expect(
        runAnalysis(workspaceContext, undefined, { backoff, force: true }),
      ).rejects.toThrow("boom");
      calls = await readSpawnLog(logPath);
      expect(calls).toHaveLength(4);
    } finally {
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("clears previous failures after a successful empty analysis run", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-analysis-reset-"));
    const script = join(dir, "fallow-cli.js");
    const logPath = join(dir, "spawn.log");
    const modePath = join(dir, "mode.txt");
    const backoff = new AnalysisFailureBackoff();

    try {
      await writeFile(modePath, "fail", "utf8");
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          'const fs = require("node:fs");',
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ env: process.env.FALLOW_MAX_FILE_SIZE, args: process.argv.slice(2) }) + "\\n");`,
          `if (fs.readFileSync(${JSON.stringify(modePath)}, "utf8").trim() === "fail") {`,
          '  process.stderr.write("boom\\n");',
          "  process.exit(2);",
          "}",
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      setWorkspaceRoot(dir);

      await expect(runAnalysis(workspaceContext, undefined, { backoff })).rejects.toThrow("boom");
      await expect(runAnalysis(workspaceContext, undefined, { backoff })).rejects.toThrow("boom");

      await writeFile(modePath, "empty", "utf8");
      await expect(runAnalysis(workspaceContext, undefined, { backoff })).resolves.toEqual({
        check: null,
        dupes: null,
        scope: null,
      });

      await writeFile(modePath, "fail", "utf8");
      await expect(runAnalysis(workspaceContext, undefined, { backoff })).rejects.toThrow("boom");
      await expect(runAnalysis(workspaceContext, undefined, { backoff })).rejects.toThrow("boom");
      await expect(runAnalysis(workspaceContext, undefined, { backoff })).rejects.toThrow("boom");
      await expect(runAnalysis(workspaceContext, undefined, { backoff })).rejects.toThrow(
        "automatic analysis is paused",
      );

      const calls = await readSpawnLog(logPath);
      expect(calls).toHaveLength(6);
    } finally {
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });
});

describe("runAudit type-aware compatibility", () => {
  beforeEach(() => {
    mockLspPath = "";
    mockLocalBinary = null;
    mockPathBinary = null;
    mockInstalledCli = null;
    mockDownloadedCli = null;
    mockExtensionVersion = null;
    mockBinaryVersions = {};
    mockAutoDownload = false;
    setWorkspaceRoot(null);
    resetBinarySkewToast();
    vi.clearAllMocks();
  });

  it("retries once without the complete type-aware flag group when version probing is unavailable", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-audit-old-cli-"));
    const script = join(dir, "fallow-cli.js");
    const logPath = join(dir, "spawn.log");
    const output = JSON.stringify({ command: "audit", verdict: "pass" });

    try {
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          "const fs = require('node:fs');",
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ args: process.argv.slice(2) }) + '\\n');`,
          "if (process.argv.includes('--type-aware')) {",
          "  console.error(\"error: unexpected argument '--type-aware' found\");",
          "  process.exit(2);",
          "}",
          `process.stdout.write(${JSON.stringify(output)});`,
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      mockTypeAwareSettings = {
        enabled: true,
        projects: ["tsconfig.json"],
        require: "complete",
      };
      setWorkspaceRoot(dir);

      await expect(runAudit(workspaceContext)).resolves.toMatchObject({
        command: "audit",
        verdict: "pass",
      });
      const calls = await readSpawnLog(logPath);
      expect(calls).toHaveLength(2);
      expect(calls[0]?.args).toEqual(
        expect.arrayContaining([
          "--type-aware",
          "--type-aware-project",
          "tsconfig.json",
          "--type-aware-require",
          "complete",
        ]),
      );
      expect(calls[1]?.args).not.toContain("--type-aware");
      expect(calls[1]?.args).not.toContain("--type-aware-project");
      expect(calls[1]?.args).not.toContain("--type-aware-require");
      expect(mockWindow.showWarningMessage).toHaveBeenCalledTimes(1);
      expect(mockWindow.showWarningMessage).toHaveBeenCalledWith(
        expect.stringContaining("enable fallow.autoDownload"),
      );
    } finally {
      mockAutoDownload = true;
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });
});

describe("applyFixes", () => {
  const writeFixScript = async (
    dir: string,
    logPath: string,
    result: object,
    exitCode: number,
  ): Promise<string> => {
    const script = join(dir, "fallow-cli.js");
    await writeFile(
      script,
      [
        "#!/usr/bin/env node",
        'const fs = require("node:fs");',
        `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ args: process.argv.slice(2) }) + "\\n");`,
        `process.stdout.write(${JSON.stringify(JSON.stringify(result))});`,
        `process.exitCode = ${exitCode};`,
      ].join("\n"),
      "utf8",
    );
    await chmod(script, 0o755);
    return script;
  };

  const withFixWorkspace = async (
    body: (logPath: string) => Promise<void>,
    result: object = { dry_run: false, fixes: [], total_fixed: 0 },
    exitCode = 0,
  ): Promise<void> => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-apply-fix-"));
    const logPath = join(dir, "spawn.log");
    try {
      const script = await writeFixScript(dir, logPath, result, exitCode);
      mockPathBinary = script;
      mockBinaryVersions = { [script]: "3.9.2" };
      setWorkspaceRoot(dir);
      await body(logPath);
    } finally {
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  };

  const spawnCount = async (logPath: string): Promise<number> =>
    (await readFile(logPath, "utf8").catch(() => "")).split("\n").filter(Boolean).length;

  beforeEach(() => {
    mockLspPath = "";
    mockLocalBinary = null;
    mockPathBinary = null;
    mockInstalledCli = null;
    mockDownloadedCli = null;
    mockExtensionVersion = null;
    mockBinaryVersions = {};
    mockAutoDownload = false;
    resetBinarySkewToast();
    vi.clearAllMocks();
  });

  const DEFAULT_FIX_PREVIEW_PLACEHOLDER =
    "Review fixes. Select 'Apply all fixes' to apply, or click a fix to navigate";

  const skipped = {
    type: "skipped",
    path: "src/member.ts",
    skipped: true,
    skip_reason: "low_confidence_off_graph",
  };

  it("shows the CLI applied count and the skipped entries", async () => {
    await withFixWorkspace(
      async () => {
        vi.mocked(mockWindow.showWarningMessage).mockResolvedValueOnce("Yes" as never);
        await applyFixes(workspaceContext, async () => {});
        expect(mockWindow.showInformationMessage).toHaveBeenCalledWith(
          "Fallow: applied 1 fix, skipped 1.",
        );
      },
      {
        dry_run: false,
        total_fixed: 1,
        fixes: [{ type: "remove_export", name: "unused", applied: true }, skipped],
      },
    );
  });

  it("reports partial fixes when the CLI exits with a write error", async () => {
    await withFixWorkspace(
      async () => {
        vi.mocked(mockWindow.showWarningMessage).mockResolvedValueOnce("Yes" as never);
        await applyFixes(workspaceContext, async () => {});
        expect(mockWindow.showErrorMessage).toHaveBeenCalledWith(
          expect.stringMatching(/applied 1 fix, skipped 1/),
        );
      },
      {
        dry_run: false,
        total_fixed: 1,
        fixes: [
          { type: "remove_export", name: "unused", applied: true },
          { ...skipped, skip_reason: "content_changed" },
        ],
      },
      2,
    );
  });

  it("reports the recovery advice when a preview skips a file with mixed line endings", async () => {
    const help = "Normalize this file to consistent LF or CRLF line endings.";
    await withFixWorkspace(
      async () => {
        await runFix(workspaceContext, true);
        expect(mockWindow.showErrorMessage).toHaveBeenCalledWith(
          expect.stringContaining("skipped 2"),
        );
        expect(mockWindow.showErrorMessage).toHaveBeenCalledWith(expect.stringContaining(help));
        expect(mockWindow.showErrorMessage).not.toHaveBeenCalledWith(
          expect.stringContaining("Intentional skip."),
        );
        expect(mockWindow.showQuickPick).not.toHaveBeenCalled();
      },
      {
        dry_run: true,
        total_fixed: 0,
        fixes: [
          { ...skipped, skip_reason: "low_confidence_off_graph", help: "Intentional skip." },
          { ...skipped, skip_reason: "mixed_line_endings", help },
        ],
      },
      2,
    );
  });

  it("shows available fixes in the preview with recovery advice when dry run exits with code 2", async () => {
    const help = "Normalize this file to consistent LF or CRLF line endings.";
    await withFixWorkspace(
      async () => {
        const result = await runFix(workspaceContext, true);
        expect(result?.fixes).toHaveLength(3);
        expect(mockWindow.showErrorMessage).not.toHaveBeenCalled();
        expect(mockWindow.showWarningMessage).toHaveBeenCalledOnce();
        expect(mockWindow.showWarningMessage).toHaveBeenCalledWith(
          `Fallow: the fix run skipped some files. src/b.ts ${help}`,
        );
        expect(mockWindow.showQuickPick).toHaveBeenCalledWith(
          expect.arrayContaining([
            expect.objectContaining({ detail: "src/a.ts:1" }),
            expect.objectContaining({ detail: "src/a.ts:4" }),
            expect.objectContaining({ action: "apply-all", description: "2 fixes" }),
          ]),
          expect.objectContaining({
            title: "Fallow: 2 fixes available, skipped 1",
            placeHolder: DEFAULT_FIX_PREVIEW_PLACEHOLDER,
          }),
        );
      },
      {
        dry_run: true,
        total_fixed: 0,
        fixes: [
          { type: "remove_export", name: "unusedA", path: "src/a.ts", line: 1 },
          { type: "remove_export", name: "unusedB", path: "src/a.ts", line: 4 },
          { ...skipped, path: "src/b.ts", skip_reason: "mixed_line_endings", help },
        ],
      },
      2,
    );
  });

  it("falls back to the CLI error text as the preview note when exit code 2 report lacks recovery help", async () => {
    await withFixWorkspace(
      async () => {
        const result = await runFix(workspaceContext, true);
        expect(result?.fixes).toHaveLength(2);
        expect(mockWindow.showErrorMessage).not.toHaveBeenCalled();
        expect(mockWindow.showWarningMessage).toHaveBeenCalledWith(
          expect.stringMatching(
            /^Fallow: the fix run skipped some files\. .*fallow exited with code 2/,
          ),
        );
        expect(mockWindow.showQuickPick).toHaveBeenCalledWith(
          expect.arrayContaining([
            expect.objectContaining({ detail: "src/a.ts:1" }),
            expect.objectContaining({ action: "apply-all", description: "1 fix" }),
          ]),
          expect.objectContaining({
            title: "Fallow: 1 fix available, skipped 1",
            placeHolder: DEFAULT_FIX_PREVIEW_PLACEHOLDER,
          }),
        );
      },
      {
        dry_run: true,
        total_fixed: 0,
        fixes: [
          { type: "remove_export", name: "unusedA", path: "src/a.ts", line: 1 },
          { ...skipped, path: "src/b.ts", skip_reason: "content_changed" },
        ],
      },
      2,
    );
  });

  it("offers no apply action for a preview that contains only skips", async () => {
    await withFixWorkspace(
      async () => {
        await runFix(workspaceContext, true);
        expect(mockWindow.showInformationMessage).toHaveBeenCalledWith(
          "Fallow: no fixes available, skipped 1.",
        );
        expect(mockWindow.showQuickPick).not.toHaveBeenCalled();
      },
      { dry_run: true, total_fixed: 0, fixes: [skipped] },
    );
  });

  it("counts only available actions in a mixed preview", async () => {
    await withFixWorkspace(
      async () => {
        await runFix(workspaceContext, true);
        expect(mockWindow.showQuickPick).toHaveBeenCalledWith(
          expect.arrayContaining([
            expect.objectContaining({ action: "apply-all", description: "1 fix" }),
          ]),
          expect.objectContaining({ title: "Fallow: 1 fix available, skipped 1" }),
        );
      },
      {
        dry_run: true,
        total_fixed: 0,
        fixes: [{ type: "remove_enum_member", name: "Unused", path: "src/member.ts" }, skipped],
      },
    );
  });

  it("saves nothing and refreshes nothing when the user declines", async () => {
    await withFixWorkspace(async (logPath) => {
      vi.mocked(mockWindow.showWarningMessage).mockResolvedValueOnce("No" as never);
      const refresh = vi.fn(async () => undefined);

      await applyFixes(workspaceContext, refresh);

      const [message] = vi.mocked(mockWindow.showWarningMessage).mock.calls[0]!;
      for (const change of [
        "unused enums",
        "class",
        "config",
        "catalog",
        "export",
        "dependencies",
      ]) {
        expect(message.toLowerCase()).toContain(change);
      }
      expect(mockWorkspace.saveAll).not.toHaveBeenCalled();
      expect(await spawnCount(logPath)).toBe(0);
      expect(refresh).not.toHaveBeenCalled();
    });
  });

  it("applies no fix and refreshes nothing when a file cannot be saved", async () => {
    await withFixWorkspace(async (logPath) => {
      vi.mocked(mockWindow.showWarningMessage).mockResolvedValueOnce("Yes" as never);
      vi.mocked(mockWorkspace.saveAll).mockResolvedValueOnce(false);
      const refresh = vi.fn(async () => undefined);

      await applyFixes(workspaceContext, refresh);

      expect(await spawnCount(logPath)).toBe(0);
      expect(refresh).not.toHaveBeenCalled();
      expect(mockWindow.showWarningMessage).toHaveBeenLastCalledWith(
        "Fallow: not all files could be saved. No fixes were applied.",
      );
    });
  });

  it("refreshes after a fix run that failed, since it can have changed files", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-apply-fix-fail-"));
    try {
      const script = join(dir, "fallow-cli.js");
      await writeFile(script, "#!/usr/bin/env node\nprocess.stdout.write('not json');\n", "utf8");
      await chmod(script, 0o755);
      mockPathBinary = script;
      mockBinaryVersions = { [script]: "3.9.2" };
      setWorkspaceRoot(dir);
      vi.mocked(mockWindow.showWarningMessage).mockResolvedValueOnce("Yes" as never);
      const refresh = vi.fn(async () => undefined);

      await applyFixes(workspaceContext, refresh);

      expect(mockWindow.showErrorMessage).toHaveBeenCalledOnce();
      expect(refresh).toHaveBeenCalledOnce();
    } finally {
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("shows a progress notification while the fix runs", async () => {
    await withFixWorkspace(async (logPath) => {
      vi.mocked(mockWindow.showWarningMessage).mockResolvedValueOnce("Yes" as never);
      const spawnsAround: number[] = [];
      vi.mocked(mockWindow.withProgress).mockImplementationOnce(async (_options, task) => {
        spawnsAround.push(await spawnCount(logPath));
        const value = await task({ report: () => undefined }, {} as never);
        spawnsAround.push(await spawnCount(logPath));
        return value;
      });

      await applyFixes(workspaceContext, async () => {});

      expect(mockWindow.withProgress).toHaveBeenCalledOnce();
      expect(vi.mocked(mockWindow.withProgress).mock.calls[0]?.[0]).toEqual({
        location: 15,
        title: "Fallow: Applying fixes...",
        cancellable: false,
      });
      expect(spawnsAround).toEqual([0, 1]);
    });
  });

  it("shows a preview progress notification during a dry run", async () => {
    await withFixWorkspace(async () => {
      await runFix(workspaceContext, true);

      expect(vi.mocked(mockWindow.withProgress).mock.calls[0]?.[0]).toEqual({
        location: 15,
        title: "Fallow: Previewing fixes...",
        cancellable: false,
      });
    });
  });

  it("shows no progress when the user declines", async () => {
    await withFixWorkspace(async () => {
      vi.mocked(mockWindow.showWarningMessage).mockResolvedValueOnce("No" as never);

      await applyFixes(workspaceContext, async () => {});

      expect(mockWindow.withProgress).not.toHaveBeenCalled();
    });
  });

  it("saves, applies the fix, and refreshes after the user confirms", async () => {
    await withFixWorkspace(async (logPath) => {
      vi.mocked(mockWindow.showWarningMessage).mockResolvedValueOnce("Yes" as never);
      const refresh = vi.fn(async () => undefined);

      await applyFixes(workspaceContext, refresh);

      expect(mockWorkspace.saveAll).toHaveBeenCalledWith(false);
      expect(await spawnCount(logPath)).toBe(1);
      expect(refresh).toHaveBeenCalledOnce();
    });
  });
});

describe("runFix type-aware integration", () => {
  beforeEach(() => {
    mockLspPath = "";
    mockLocalBinary = null;
    mockPathBinary = null;
    mockInstalledCli = null;
    mockDownloadedCli = null;
    mockExtensionVersion = null;
    mockBinaryVersions = {};
    mockAutoDownload = false;
    setWorkspaceRoot(null);
    resetBinarySkewToast();
    vi.clearAllMocks();
  });

  it("forwards guarded type-aware settings to fix preview", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-fix-type-aware-"));
    const script = join(dir, "fallow-cli.js");
    const logPath = join(dir, "spawn.log");

    try {
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          'const fs = require("node:fs");',
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ args: process.argv.slice(2) }) + "\\n");`,
          "process.stdout.write(JSON.stringify({ fixes: [] }));",
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      mockBinaryVersions = { [script]: "3.9.2" };
      mockTypeAwareSettings = {
        enabled: true,
        projects: ["tsconfig.app.json"],
        require: "complete",
      };
      setWorkspaceRoot(dir);

      await runFix(workspaceContext, true);

      const calls = await readSpawnLog(logPath);
      expect(calls).toHaveLength(1);
      expect(calls[0]?.args).toEqual([
        "fix",
        "--dry-run",
        "--format",
        "json",
        "--quiet",
        "--type-aware",
        "--type-aware-project",
        "tsconfig.app.json",
        "--type-aware-require",
        "complete",
      ]);
    } finally {
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });
});

describe("runHealthAnalysis no-workspace gate (#902)", () => {
  beforeEach(() => {
    setWorkspaceRoot(null);
    resetHealthNoWorkspaceWarning();
    vi.clearAllMocks();
  });

  it("returns null and warns exactly once across repeated reveals with no workspace folder", async () => {
    // The mocked vscode.workspace.workspaceFolders is undefined, so every call
    // hits the no-workspace path. The Health view re-spawns on every reveal
    // until it latches, so the warning must not repeat on each re-reveal.
    await expect(runHealthAnalysis(context)).resolves.toBeNull();
    await expect(runHealthAnalysis(context)).resolves.toBeNull();
    await expect(runHealthAnalysis(context)).resolves.toBeNull();

    expect(mockWindow.showWarningMessage).toHaveBeenCalledTimes(1);
    expect(mockWindow.showWarningMessage).toHaveBeenCalledWith("Fallow: no workspace folder open.");
  });

  it("warns again after the once-per-session gate is reset (reactivation)", async () => {
    await runHealthAnalysis(context);
    expect(mockWindow.showWarningMessage).toHaveBeenCalledTimes(1);

    resetHealthNoWorkspaceWarning();
    await runHealthAnalysis(context);
    expect(mockWindow.showWarningMessage).toHaveBeenCalledTimes(2);
  });
});

describe("runInspectActiveFile", () => {
  beforeEach(() => {
    mockLspPath = "";
    mockLocalBinary = null;
    mockPathBinary = null;
    mockInstalledCli = null;
    mockDownloadedCli = null;
    mockExtensionVersion = null;
    mockBinaryVersions = {};
    setWorkspaceRoot(null);
    setActiveEditor(null);
    vi.clearAllMocks();
  });

  it("runs inspect for the active file and writes the JSON bundle to the output channel", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-inspect-"));
    const script = join(dir, "fallow-cli.js");
    const filePath = join(dir, "src", "extension.ts");
    const logPath = join(dir, "spawn.log");
    const output = JSON.stringify({
      kind: "inspect_target",
      target: { type: "file", file: "src/extension.ts" },
      identity: { file: "src/extension.ts" },
      evidence: {},
      warnings: [],
    });
    const outputChannel = {
      appendLine: vi.fn(),
      show: vi.fn(),
    } as unknown as vscode.OutputChannel;

    try {
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          'const fs = require("node:fs");',
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ args: process.argv.slice(2) }) + "\\n");`,
          `process.stdout.write(${JSON.stringify(output)});`,
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      setWorkspaceRoot(dir);
      setActiveEditor(filePath);

      const result = await runInspectActiveFile(workspaceContext, outputChannel);
      const calls = await readSpawnLog(logPath);

      expect(result?.kind).toBe("inspect_target");
      expect(calls[0]?.args).toEqual([
        "inspect",
        "--file",
        "src/extension.ts",
        "--format",
        "json",
        "--quiet",
      ]);
      expect(outputChannel.appendLine).toHaveBeenCalledWith("Fallow inspect: src/extension.ts");
      expect(outputChannel.show).toHaveBeenCalled();
    } finally {
      setWorkspaceRoot(null);
      setActiveEditor(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("forwards inspect production false as --no-production", () => {
    expect(
      buildInspectArgs({
        filePath: "src/extension.ts",
        production: false,
        workspace: "app",
        configPath: "/repo/.fallowrc.json",
      }),
    ).toEqual([
      "inspect",
      "--file",
      "src/extension.ts",
      "--format",
      "json",
      "--quiet",
      "--workspace",
      "app",
      "--no-production",
      "--config",
      "/repo/.fallowrc.json",
    ]);
  });

  it("forwards type-aware settings for exact-symbol inspect", () => {
    expect(
      buildInspectArgs({
        filePath: "src/extension.ts",
        symbol: "activate",
        production: undefined,
        workspace: "",
        configPath: "",
        typeAware: {
          enabled: true,
          projects: ["tsconfig.json", "packages/app/tsconfig.json"],
          require: "complete",
        },
      }),
    ).toEqual([
      "inspect",
      "--symbol",
      "src/extension.ts:activate",
      "--format",
      "json",
      "--quiet",
      "--type-aware",
      "--type-aware-project",
      "tsconfig.json",
      "--type-aware-project",
      "packages/app/tsconfig.json",
      "--type-aware-require",
      "complete",
    ]);
  });

  it("inspects the exported symbol at the cursor with semantic settings", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-inspect-symbol-"));
    const script = join(dir, "fallow-cli.js");
    const filePath = join(dir, "src", "extension.ts");
    const logPath = join(dir, "spawn.log");

    try {
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          'const fs = require("node:fs");',
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ args: process.argv.slice(2) }) + "\\n");`,
          'process.stdout.write(\'{"kind":"inspect_target","warnings":[]}\');',
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      mockTypeAwareSettings = {
        enabled: true,
        projects: ["tsconfig.json"],
        require: "best-effort",
      };
      setWorkspaceRoot(dir);
      setActiveEditor(filePath, { symbol: "activate" });

      await expect(runInspectActiveSymbol(workspaceContext)).resolves.not.toBeNull();
      const calls = await readSpawnLog(logPath);
      expect(calls[0]?.args).toContain("src/extension.ts:activate");
      expect(calls[0]?.args).toContain("--type-aware");
    } finally {
      setWorkspaceRoot(null);
      setActiveEditor(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("resolves relative inspect config paths from the active editor workspace root", async () => {
    const firstRoot = await mkdtemp(join(tmpdir(), "fallow-vscode-root-a-"));
    const secondRoot = await mkdtemp(join(tmpdir(), "fallow-vscode-root-b-"));
    const script = join(secondRoot, "fallow-cli.js");
    const filePath = join(secondRoot, "src", "extension.ts");
    const logPath = join(secondRoot, "spawn.log");

    try {
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          'const fs = require("node:fs");',
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ args: process.argv.slice(2) }) + "\\n");`,
          'process.stdout.write(\'{"kind":"inspect_target","warnings":[]}\');',
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      mockConfigPathSetting = ".config/fallow.json";
      const workspace = mockWorkspace as {
        workspaceFolders: ReadonlyArray<{ readonly uri: { readonly fsPath: string } }>;
      };
      workspace.workspaceFolders = [
        { uri: { fsPath: firstRoot } },
        { uri: { fsPath: secondRoot } },
      ];
      setActiveEditor(filePath);

      await expect(runInspectActiveFile(workspaceContext)).resolves.not.toBeNull();
      const calls = await readSpawnLog(logPath);

      expect(mockResolvedConfigRoots).toContain(secondRoot);
      expect(calls[0]?.args).toContain(join(secondRoot, ".config/fallow.json"));
    } finally {
      setWorkspaceRoot(null);
      setActiveEditor(null);
      await rm(firstRoot, { recursive: true, force: true });
      await rm(secondRoot, { recursive: true, force: true });
    }
  });

  it("retries inspect with the managed CLI when the resolved CLI rejects the subcommand", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-inspect-managed-"));
    const staleScript = join(dir, "stale-fallow.js");
    const managedScript = join(dir, "managed-fallow.js");
    const filePath = join(dir, "src", "extension.ts");
    const logPath = join(dir, "spawn.log");
    const outputChannel = {
      appendLine: vi.fn(),
      show: vi.fn(),
    } as unknown as vscode.OutputChannel;

    try {
      await writeFile(
        staleScript,
        [
          "#!/usr/bin/env node",
          'process.stderr.write("error: unrecognized subcommand \\"inspect\\"\\n");',
          "process.exit(2);",
        ].join("\n"),
        "utf8",
      );
      await writeFile(
        managedScript,
        [
          "#!/usr/bin/env node",
          'const fs = require("node:fs");',
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ args: process.argv.slice(2) }) + "\\n");`,
          'process.stdout.write(\'{"kind":"inspect_target","warnings":[]}\');',
        ].join("\n"),
        "utf8",
      );
      await chmod(staleScript, 0o755);
      await chmod(managedScript, 0o755);

      mockPathBinary = staleScript;
      mockInstalledCli = managedScript;
      setWorkspaceRoot(dir);
      setActiveEditor(filePath);

      const result = await runInspectActiveFile(workspaceContext, outputChannel);
      const calls = await readSpawnLog(logPath);

      expect(result?.kind).toBe("inspect_target");
      expect(calls).toHaveLength(1);
      expect(outputChannel.appendLine).toHaveBeenCalledWith(
        "Fallow: resolved CLI does not support inspect; switched to the managed CLI.",
      );
    } finally {
      setWorkspaceRoot(null);
      setActiveEditor(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("saves a dirty active file before running inspect", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-inspect-save-"));
    const script = join(dir, "fallow-cli.js");
    const filePath = join(dir, "src", "extension.ts");
    const logPath = join(dir, "spawn.log");
    const save = vi.fn<() => Promise<boolean>>().mockResolvedValue(true);

    try {
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          'const fs = require("node:fs");',
          `fs.appendFileSync(${JSON.stringify(logPath)}, JSON.stringify({ args: process.argv.slice(2) }) + "\\n");`,
          'process.stdout.write(\'{"kind":"inspect_target","warnings":[]}\');',
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      setWorkspaceRoot(dir);
      setActiveEditor(filePath, { isDirty: true, save });

      const result = await runInspectActiveFile(workspaceContext);
      const calls = await readSpawnLog(logPath);

      expect(save).toHaveBeenCalledOnce();
      expect(result?.kind).toBe("inspect_target");
      expect(calls[0]?.args).toContain("src/extension.ts");
    } finally {
      setWorkspaceRoot(null);
      setActiveEditor(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("does not run inspect when saving a dirty active file fails", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-inspect-save-fail-"));
    const script = join(dir, "fallow-cli.js");
    const filePath = join(dir, "src", "extension.ts");
    const logPath = join(dir, "spawn.log");
    const save = vi.fn<() => Promise<boolean>>().mockResolvedValue(false);

    try {
      await writeFile(script, "#!/usr/bin/env node\n", "utf8");
      await chmod(script, 0o755);

      mockPathBinary = script;
      setWorkspaceRoot(dir);
      setActiveEditor(filePath, { isDirty: true, save });

      const result = await runInspectActiveFile(workspaceContext);

      expect(result).toBeNull();
      expect(save).toHaveBeenCalledOnce();
      expect(mockWindow.showWarningMessage).toHaveBeenCalledWith(
        "Fallow inspect cancelled because src/extension.ts could not be saved.",
      );
      await expect(readSpawnLog(logPath)).rejects.toThrow();
    } finally {
      setWorkspaceRoot(null);
      setActiveEditor(null);
      await rm(dir, { recursive: true, force: true });
    }
  });
});

describe("runHealthAnalysis return type (envelope reachable)", () => {
  beforeEach(() => {
    mockLspPath = "";
    mockLocalBinary = null;
    mockPathBinary = null;
    mockInstalledCli = null;
    mockDownloadedCli = null;
    mockExtensionVersion = null;
    mockBinaryVersions = {};
    mockComplexityBreakdownEnabled = false;
    setWorkspaceRoot(null);
    resetHealthNoWorkspaceWarning();
    vi.clearAllMocks();
  });

  // The declared return type is `HealthOutput | null`, not `HealthReport | null`.
  // `HealthOutput` is the envelope flattened over the report body, so the
  // envelope fields (`schema_version`, `version`, `next_steps`) must be
  // reachable on the resolved value WITHOUT a cast. Reading them here would not
  // type-check if the declaration narrowed back to the report body.
  it("resolves a value whose envelope fields are typed and present", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-health-envelope-"));
    const script = join(dir, "fallow-cli.js");
    const output = JSON.stringify({
      schema_version: 7,
      version: "9.9.9-test",
      elapsed_ms: 12,
      findings: [],
      summary: {},
      next_steps: [{ id: "health-clean", title: "Project is healthy", command: "fallow health" }],
    });

    try {
      await writeFile(
        script,
        ["#!/usr/bin/env node", `process.stdout.write(${JSON.stringify(output)});`].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      setWorkspaceRoot(dir);

      const report = await runHealthAnalysis(workspaceContext);
      expect(report).not.toBeNull();
      // Envelope-level access only compiles when the return type is HealthOutput.
      expect(report?.schema_version).toBe(7);
      expect(report?.version).toBe("9.9.9-test");
      expect(report?.next_steps?.[0]?.id).toBe("health-clean");
    } finally {
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("retries without complexity breakdown when an older CLI rejects the flag", async () => {
    const dir = await mkdtemp(join(tmpdir(), "fallow-vscode-health-old-cli-"));
    const script = join(dir, "fallow-cli.js");
    const logPath = join(dir, "spawn.log");
    const output = JSON.stringify({
      schema_version: 7,
      version: "9.9.9-test",
      elapsed_ms: 12,
      findings: [],
      summary: {},
      next_steps: [],
    });

    try {
      await writeFile(
        script,
        [
          "#!/usr/bin/env node",
          "const fs = require('node:fs');",
          `fs.appendFileSync(${JSON.stringify(logPath)}, process.argv.slice(2).join(' ') + '\\n');`,
          "if (process.argv.includes('--complexity-breakdown')) {",
          "  console.error(\"error: unexpected argument '--complexity-breakdown' found\");",
          "  process.exit(2);",
          "}",
          `process.stdout.write(${JSON.stringify(output)});`,
        ].join("\n"),
        "utf8",
      );
      await chmod(script, 0o755);

      mockPathBinary = script;
      mockComplexityBreakdownEnabled = true;
      setWorkspaceRoot(dir);

      const report = await runHealthAnalysis(workspaceContext);
      expect(report?.version).toBe("9.9.9-test");

      const calls = (await readFile(logPath, "utf8")).trim().split("\n");
      expect(calls).toHaveLength(2);
      expect(calls[0]).toContain("--complexity-breakdown");
      expect(calls[1]).not.toContain("--complexity-breakdown");
    } finally {
      mockComplexityBreakdownEnabled = false;
      setWorkspaceRoot(null);
      await rm(dir, { recursive: true, force: true });
    }
  });
});

describe("lazy view input keys", () => {
  const pkgContext = {
    workspaceState: {
      get: () => "pkg-a",
    },
  } as unknown as vscode.ExtensionContext;

  it("K1: the health key changes with the picker scope", () => {
    expect(healthInputKey(workspaceContext)).not.toBe(healthInputKey(pkgContext));
  });

  it("K2: the health key changes with fallow.production", () => {
    const before = healthInputKey(workspaceContext);
    mockProductionOverride = true;
    expect(healthInputKey(workspaceContext)).not.toBe(before);
  });

  it("K3: the health key changes with fallow.configPath", () => {
    const before = healthInputKey(workspaceContext);
    mockConfigPathSetting = "custom.json";
    expect(healthInputKey(workspaceContext)).not.toBe(before);
  });

  it("K4: the health key is stable when no input changes", () => {
    expect(healthInputKey(workspaceContext)).toBe(healthInputKey(workspaceContext));
  });

  it("K5: the security key follows the scope and changedSince, not production", () => {
    const base = securityInputKey(workspaceContext);
    expect(securityInputKey(pkgContext)).not.toBe(base);

    mockProductionOverride = true;
    expect(securityInputKey(workspaceContext)).toBe(base);

    mockChangedSince = "main";
    expect(securityInputKey(workspaceContext)).not.toBe(base);
  });
});
