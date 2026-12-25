import type * as vscode from "vscode";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  warning: vi.fn(),
  error: vi.fn(),
  version: vi.fn<(path: string) => Promise<string | null>>(),
  localCli: vi.fn<() => string | null>(),
  localLsp: vi.fn<() => { command: string; args: string[] } | null>(),
  path: vi.fn<(name: string) => string | null>(),
  configured: vi.fn<() => string>(),
  managedCli: vi.fn<() => Promise<string | null>>(),
  managedLsp: vi.fn<() => Promise<string | null>>(),
  download: vi.fn(),
  auto: vi.fn(),
  isTrusted: true,
}));

vi.mock("vscode", () => ({
  ExtensionMode: { Test: 3 },
  window: { showWarningMessage: mocks.warning, showErrorMessage: mocks.error },
  workspace: {
    get isTrusted() {
      return mocks.isTrusted;
    },
  },
}));
vi.mock("../src/binary-utils.js", () => ({
  findLocalBinary: mocks.localCli,
  findLocalLspBinary: mocks.localLsp,
  findBinaryInPath: mocks.path,
  resolveConfiguredBinaryPath: (dir: string, name: string) => `${dir}/${name}`,
}));
vi.mock("../src/config.js", () => ({
  getLspPath: mocks.configured,
  getAutoDownload: mocks.auto,
}));
vi.mock("../src/download.js", () => ({
  announceReleaseGap: vi.fn(),
  getBinaryVersion: mocks.version,
  getInstalledCliPath: mocks.managedCli,
  getInstalledBinaryPath: mocks.managedLsp,
  downloadBinary: mocks.download,
  downloadCliBinary: mocks.download,
}));

import { getActiveCli, selectBinaries } from "../src/binarySession.js";

const select = () =>
  selectBinaries(
    {} as vscode.ExtensionContext,
    { appendLine: vi.fn() } as unknown as vscode.OutputChannel,
  );

describe("binary selection at activation and restart", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    mocks.configured.mockReturnValue("");
    mocks.localCli.mockReturnValue(null);
    mocks.localLsp.mockReturnValue(null);
    mocks.path.mockReturnValue(null);
    mocks.managedCli.mockResolvedValue(null);
    mocks.managedLsp.mockResolvedValue(null);
    mocks.version.mockResolvedValue("4.0.0");
    mocks.auto.mockReturnValue(true);
    mocks.isTrusted = true;
  });

  it("skips workspace-local binaries in Restricted Mode and uses PATH instead", async () => {
    mocks.isTrusted = false;
    mocks.localCli.mockReturnValue("/untrusted-repo/node_modules/.bin/fallow");
    mocks.localLsp.mockReturnValue({
      command: "/untrusted-repo/node_modules/.bin/fallow-lsp",
      args: [],
    });
    mocks.path.mockImplementation((name) => `/usr/local/bin/${name}`);
    expect(await select()).toEqual({ command: "/usr/local/bin/fallow-lsp", args: [] });
    expect(getActiveCli()).toBe("/usr/local/bin/fallow");
    expect(mocks.localCli).not.toHaveBeenCalled();
    expect(mocks.localLsp).not.toHaveBeenCalled();
  });

  it.each(["3.59.0", "4.0.0-alpha.1", null])(
    "stops on a project pin reporting %s without substituting a download",
    async (version) => {
      mocks.localCli.mockReturnValue("/project/node_modules/.bin/fallow");
      mocks.version.mockResolvedValue(version);
      expect(await select()).toBeNull();
      expect(mocks.warning).toHaveBeenCalledTimes(1);
      const message = mocks.warning.mock.calls[0][0];
      expect(message).toContain(version ?? "Could not read");
      expect(message).toContain("v4.0.0 or newer");
      expect(message).toContain("npm install");
      expect(mocks.download).not.toHaveBeenCalled();
      expect(getActiveCli).toThrow();
    },
  );

  it("accepts a release candidate of the minimum version", async () => {
    mocks.localCli.mockReturnValue("/project/node_modules/.bin/fallow");
    mocks.localLsp.mockReturnValue({ command: "/project/fallow-lsp", args: [] });
    mocks.version.mockResolvedValue("4.0.0-rc.1");
    expect(await select()).toEqual({ command: "/project/fallow-lsp", args: [] });
    expect(mocks.warning).not.toHaveBeenCalled();
  });

  it("probes a bundled multicall binary once and rechecks it on restart", async () => {
    const command = "/project/node_modules/@fallow-cli/linux-x64-gnu/fallow";
    mocks.localCli.mockReturnValue(command);
    mocks.localLsp.mockReturnValue({ command, args: ["lsp-server"] });
    mocks.version.mockResolvedValue("4.0.0+local");
    expect(await select()).toEqual({ command, args: ["lsp-server"] });
    expect(getActiveCli()).toBe(command);
    expect(mocks.version).toHaveBeenCalledTimes(1);
    mocks.version.mockResolvedValue("3.58.0");
    expect(await select()).toBeNull();
    expect(getActiveCli).toThrow();
  });

  it("checks a configured server independently of its CLI sibling", async () => {
    mocks.configured.mockReturnValue("/custom");
    mocks.version.mockResolvedValueOnce("4.0.0").mockResolvedValueOnce("3.59.0");
    expect(await select()).toBeNull();
    expect(mocks.warning).toHaveBeenCalledWith(expect.stringContaining("/custom/fallow-lsp"));
    expect(mocks.localCli).not.toHaveBeenCalled();
    expect(mocks.download).not.toHaveBeenCalled();
  });

  it("checks a separately downloaded CLI even when the managed server is current", async () => {
    mocks.managedLsp.mockResolvedValue("/storage/fallow-lsp");
    mocks.download.mockResolvedValue("/storage/fallow");
    mocks.version.mockResolvedValueOnce("4.0.0").mockResolvedValueOnce("3.59.0");
    expect(await select()).toBeNull();
    expect(mocks.warning).toHaveBeenCalledWith(expect.stringContaining("3.59.0"));
    expect(getActiveCli).toThrow();
  });

  it("handles a missing installation with downloads disabled", async () => {
    mocks.auto.mockReturnValue(false);
    expect(await select()).toBeNull();
    expect(mocks.error).toHaveBeenCalledTimes(1);
    expect(mocks.download).not.toHaveBeenCalled();
    expect(mocks.version).not.toHaveBeenCalled();
  });

  it("uses supported PATH binaries ahead of managed storage", async () => {
    mocks.path.mockImplementation((name) => `/bin/${name}`);
    mocks.version.mockResolvedValue("4.1.0-dev.1");
    expect(await select()).toEqual({ command: "/bin/fallow-lsp", args: [] });
    expect(getActiveCli()).toBe("/bin/fallow");
    expect(mocks.managedCli).not.toHaveBeenCalled();
    expect(mocks.managedLsp).not.toHaveBeenCalled();
  });

  it("skips an obsolete global install when managed updates are enabled", async () => {
    mocks.path.mockImplementation((name) => `/bin/${name}`);
    mocks.version.mockImplementation(async (path) =>
      path.startsWith("/bin/") ? "3.59.0" : "4.0.0",
    );
    mocks.managedLsp.mockResolvedValue("/storage/fallow-lsp");
    mocks.managedCli.mockResolvedValue("/storage/fallow");
    expect(await select()).toEqual({ command: "/storage/fallow-lsp", args: [] });
    expect(getActiveCli()).toBe("/storage/fallow");
    expect(mocks.warning).not.toHaveBeenCalled();
    expect(mocks.version).toHaveBeenCalledTimes(4);
  });

  it("reports an obsolete global install when downloads are disabled", async () => {
    mocks.auto.mockReturnValue(false);
    mocks.path.mockImplementation((name) => `/bin/${name}`);
    mocks.version.mockResolvedValue("3.59.0");
    expect(await select()).toBeNull();
    expect(mocks.warning).toHaveBeenCalledWith(expect.stringContaining("3.59.0"));
    expect(mocks.download).not.toHaveBeenCalled();
  });
});
