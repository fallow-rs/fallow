import gte from "semver/functions/gte";
// VS Code injects this module into the extension host at runtime.
// fallow-ignore-next-line unlisted-dependency
import * as vscode from "vscode";
import {
  findBinaryInPath,
  findLocalBinary,
  findLocalLspBinary,
  resolveConfiguredBinaryPath,
  type ResolvedLspBinary,
} from "./binary-utils.js";
import { getAutoDownload, getLspPath } from "./config.js";
import {
  announceReleaseGap,
  downloadBinary,
  downloadCliBinary,
  getBinaryVersion,
  getInstalledBinaryPath,
  getInstalledCliPath,
} from "./download.js";
import { openSettingsSearch } from "./openSettings.js";

const MIN_BINARY_VERSION = "4.0.0";
// Semver orders a release candidate before its release. A release candidate of
// the minimum version has the contract that this extension needs.
const MIN_RELEASE_CANDIDATE = `${MIN_BINARY_VERSION}-rc.1`;
let activeCli: string | null = null;

export const getActiveCli = (): string => {
  if (!activeCli) throw new Error("Fallow is unavailable. Update Fallow and reload the window.");
  return activeCli;
};

const offerDownload = async (
  context: vscode.ExtensionContext,
  output: vscode.OutputChannel,
): Promise<void> => {
  const message = `Fallow: fallow-lsp v${MIN_BINARY_VERSION} or newer was not found. Download it or set fallow.lspPath and reload the window.`;
  output.appendLine(message);
  const choice = await vscode.window.showErrorMessage(
    message,
    "Download and Reload",
    "Set Path",
    "Cancel",
  );
  if (choice === "Set Path") void openSettingsSearch("fallow.lspPath");
  if (choice === "Download and Reload" && (await downloadBinary(context, output))) {
    await vscode.commands.executeCommand("workbench.action.reloadWindow");
  }
};

type Source = "pinned" | "PATH" | "managed";

/** Resolve once per activation or restart. Commands use only the checked CLI. */
const resolveBinaries = async (
  context: vscode.ExtensionContext,
  output: vscode.OutputChannel,
): Promise<{ cli: string; lsp: ResolvedLspBinary } | null> => {
  const configured = getLspPath();
  const versions = new Map<string, string>();
  const options = { autoDownload: getAutoDownload(), versions };
  const compatible = async (path: string, source: Source): Promise<boolean> => {
    const version = versions.get(path) ?? (await getBinaryVersion(path));
    if (version && gte(version, MIN_RELEASE_CANDIDATE)) return true;
    // The real-process test host runs a source build before the release version bump.
    if (
      version &&
      context.extensionMode === vscode.ExtensionMode.Test &&
      version === process.env.FALLOW_TEST_SOURCE_VERSION
    )
      return true;
    const found = version ? `Found Fallow v${version}` : "Could not read the Fallow version";
    const reason = `${found} at "${path}". This extension requires v${MIN_BINARY_VERSION} or newer.`;
    if (source === "PATH" && options.autoDownload) {
      output.appendLine(`${reason} Checking for a managed binary.`);
      return false;
    }
    const action =
      source === "managed"
        ? options.autoDownload
          ? "Reload the window to retry once the matching Fallow release is available."
          : "Enable fallow.autoDownload and reload the window to update Fallow."
        : "Update Fallow (npm install -D fallow@latest for a project install) or change fallow.lspPath, then reload the window.";
    const message = `${reason} ${action}`;
    output.appendLine(message);
    void vscode.window.showWarningMessage(message);
    return false;
  };

  const workspaceTrusted = vscode.workspace?.isTrusted === true;
  let cli =
    (configured && resolveConfiguredBinaryPath(configured, "fallow")) ||
    (workspaceTrusted ? findLocalBinary("fallow") : null);
  if (cli) {
    if (!(await compatible(cli, "pinned"))) return null;
  } else {
    cli = findBinaryInPath("fallow");
    if (cli && !(await compatible(cli, "PATH"))) {
      if (!options.autoDownload) return null;
      cli = null;
    }
  }

  const standalone = (command: string): ResolvedLspBinary => ({ command, args: [] });
  let lsp: ResolvedLspBinary | null;
  if (configured) {
    const command = resolveConfiguredBinaryPath(configured, "fallow-lsp");
    if (!command) {
      const message = `Fallow: no fallow-lsp found at "${configured}". Set fallow.lspPath to a valid installation (v${MIN_BINARY_VERSION} or newer) and reload the window.`;
      output.appendLine(message);
      void vscode.window.showWarningMessage(message);
      return null;
    }
    lsp = standalone(command);
  } else {
    lsp = workspaceTrusted ? findLocalLspBinary() : null;
  }
  if (lsp) {
    if (lsp.command !== cli && !(await compatible(lsp.command, "pinned"))) return null;
  } else {
    const command = findBinaryInPath("fallow-lsp");
    if (command && (await compatible(command, "PATH"))) lsp = standalone(command);
    else if (command && !options.autoDownload) return null;
  }
  if (!lsp) {
    let managed = await getInstalledBinaryPath(context, output, options);
    if (!managed) {
      if (!options.autoDownload) {
        void offerDownload(context, output);
        return null;
      }
      managed = await downloadBinary(context, output);
    }
    if (!managed || !(await compatible(managed, "managed"))) return null;
    lsp = standalone(managed);
  }

  // Downloading the server can also install its CLI sibling.
  const selected =
    cli ??
    (await getInstalledCliPath(context, output, options)) ??
    (options.autoDownload ? await downloadCliBinary(context, output) : null);
  if (!selected) {
    if (!options.autoDownload) {
      const message = `Fallow CLI not found. Install Fallow v${MIN_BINARY_VERSION} or newer or enable fallow.autoDownload, then reload the window.`;
      output.appendLine(message);
      void vscode.window.showWarningMessage(message);
    }
    return null;
  }
  if (!cli && !(await compatible(selected, "managed"))) return null;
  announceReleaseGap();
  output.appendLine(`Using Fallow CLI: ${selected}`);
  return { cli: selected, lsp };
};

// Keep the last checked path available during a restart, then revoke it on failure.
export const selectBinaries = async (
  context: vscode.ExtensionContext,
  output: vscode.OutputChannel,
): Promise<ResolvedLspBinary | null> => {
  const resolved = await resolveBinaries(context, output);
  activeCli = resolved?.cli ?? null;
  return resolved?.lsp ?? null;
};
