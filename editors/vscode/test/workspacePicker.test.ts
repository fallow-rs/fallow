import { beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkspacesOutput } from "../src/types.js";

vi.mock("vscode", () => ({
  QuickPickItemKind: { Default: 0, Separator: -1 },
  window: {
    showWarningMessage: vi.fn(),
    showInformationMessage: vi.fn(),
    showQuickPick: vi.fn(),
  },
}));

vi.mock("../src/config.js", () => ({
  getWorkspaceScope: () => "",
}));

vi.mock("../src/statusBar.js", () => ({
  setStatusBarWorkspace: vi.fn(),
}));

import {
  cacheWorkspacesOutput,
  clearWorkspacesCache,
  getCachedWorkspacesOutput,
} from "../src/workspacePicker.js";

const makeOutput = (name: string): WorkspacesOutput => ({
  schema_version: 1,
  protocol_version: 1,
  exit_code: 0,
  type_aware: { enabled: false, version: null },
  workspace_count: 2,
  workspaces: [
    { name: `${name}-a`, path: "packages/a", is_internal_dependency: false },
    { name: `${name}-b`, path: "packages/b", is_internal_dependency: false },
  ],
  workspace_diagnostics: [],
});

describe("workspacesCache multi-root isolation", () => {
  beforeEach(() => {
    clearWorkspacesCache();
  });

  it("keys cached workspace lists by binary path and workspace root", () => {
    const outA = makeOutput("repo-a");
    const outB = makeOutput("repo-b");

    cacheWorkspacesOutput("/bin/fallow", "/workspace/repo-a", outA);
    cacheWorkspacesOutput("/bin/fallow", "/workspace/repo-b", outB);

    expect(getCachedWorkspacesOutput("/bin/fallow", "/workspace/repo-a")).toBe(outA);
    expect(getCachedWorkspacesOutput("/bin/fallow", "/workspace/repo-b")).toBe(outB);
    expect(getCachedWorkspacesOutput("/other/fallow", "/workspace/repo-a")).toBeUndefined();
  });

  it("clears all cached workspace lists via clearWorkspacesCache", () => {
    cacheWorkspacesOutput("/bin/fallow", "/workspace/repo-a", makeOutput("repo-a"));
    cacheWorkspacesOutput("/bin/fallow", "/workspace/repo-b", makeOutput("repo-b"));

    clearWorkspacesCache();

    expect(getCachedWorkspacesOutput("/bin/fallow", "/workspace/repo-a")).toBeUndefined();
    expect(getCachedWorkspacesOutput("/bin/fallow", "/workspace/repo-b")).toBeUndefined();
  });
});
