// VS Code injects this module into the extension host at runtime.
// fallow-ignore-next-line unlisted-dependency
import * as vscode from "vscode";
import {
  type DiagnosticProviderShape,
  LanguageClient,
  LanguageClientOptions,
  ServerOptions,
  State,
  type StaticFeature,
  TransportKind,
} from "vscode-languageclient/node";
import { DocumentDiagnosticRequest, Trace } from "vscode-languageserver-protocol";
import {
  getTraceLevel,
  getRules,
  getChangedSince,
  getPackageBaselines,
  getResolvedConfigPath,
  getAllowRemoteExtends,
  getCodeConfigTrust,
  getProductionOverride,
  getTypeAwareSettings,
  getTypeAwareTimeoutSeconds,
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
  getMutedDiagnosticCategories,
} from "./config.js";
import { typeAwareTimeoutEnv } from "./analysisBackoff.js";
import { selectBinaries } from "./binarySession.js";
import type { ResolvedLspBinary } from "./binary-utils.js";
import type { DiagnosticFilter } from "./diagnosticFilter.js";
import type { LspInitializationOptions } from "./generated/lsp-initialization-options.js";
import type { AnalysisCompleteParams } from "./statusBar-utils.js";
import {
  parseDiagnosticCategories,
  resetDiagnosticCategories,
  setDiagnosticCategories,
} from "./diagnosticFilter.js";
import { fallowChildEnvironment } from "./typeAwareCompanion.js";
import { getWorkspaceRoot } from "./workspaceRoot.js";

/**
 * The commands that the code lenses of the server can run. `extension.ts`
 * registers them. The server gives a lens a command only when the client
 * lists it, so a new lens command must be added here too.
 */
const LENS_COMMANDS = ["fallow.noop", "fallow.showReferences"] as const;

const lensCommandsFeature: StaticFeature = {
  fillClientCapabilities: (capabilities) => {
    capabilities.experimental = {
      ...capabilities.experimental,
      commands: { commands: [...LENS_COMMANDS] },
    };
  },
  initialize: () => {},
  getState: () => ({ kind: "static" }),
  clear: () => {},
};

let client: LanguageClient | null = null;
let deactivated = false;
let restartEpoch = 0;
let activeStartInterrupt: (() => void) | null = null;

// Serializes starts and restarts. Two config changes (or a config change
// arriving during initial activation) would otherwise race two server
// processes or double-stop one client. Chaining every start and restart onto
// this queue makes them strictly sequential.
let restartQueue: Promise<LanguageClient | null> = Promise.resolve(null);

const STARTING_STOP_TIMEOUT_MS = 10_000;

/** Reset module lifecycle state on extension activation. */
export const markActivated = (): void => {
  deactivated = false;
};

/** Mark the extension deactivated so in-flight starts dispose and abort. */
export const markDeactivated = (): void => {
  deactivated = true;
  activeStartInterrupt?.();
};

export const isDeactivated = (): boolean => deactivated;

const teardownAbandonedClient = async (abandoned: LanguageClient): Promise<void> => {
  if (abandoned.state === State.Running) {
    await abandoned.stop().catch(() => {});
  }
  await abandoned.dispose().catch(() => {});
  if (client === abandoned) {
    client = null;
  }
};

export const createInitializationOptions = (): LspInitializationOptions => {
  return {
    rules: getRules(),
    changedSince: getChangedSince(),
    packageBaselines: getPackageBaselines(),
    configPath: getResolvedConfigPath(),
    allowRemoteExtends: getAllowRemoteExtends(),
    codeConfig: getCodeConfigTrust(),
    production: getProductionOverride(),
    typeAware: getTypeAwareSettings(),
    // `fallow.health.inlineComplexity` is rendered by the extension's own
    // ComplexityLensProvider (so the lens can toggle the per-line breakdown), so
    // it is NOT forwarded to the LSP. The LSP complexity lens stays opt-in for
    // other editors (Neovim/Zed/Helix) via their own initializationOptions; this
    // avoids a double lens in VS Code without removing the editor-agnostic path.
    duplication: {
      mode: getDuplicationModeOverride(),
      near: getDuplicationNearOverride(),
      threshold: getDuplicationThresholdOverride(),
      minTokens: getDuplicationMinTokensOverride(),
      minLines: getDuplicationMinLinesOverride(),
      minOccurrences: getDuplicationMinOccurrencesOverride(),
      skipLocal: getDuplicationSkipLocalOverride(),
      crossLanguage: getDuplicationCrossLanguageOverride(),
      ignoreImports: getDuplicationIgnoreImportsOverride(),
      ignoreSymlinks: getDuplicationIgnoreSymlinksOverride(),
    },
  };
};

export const loadDiagnosticCategories = async (
  lspClient: LanguageClient,
  outputChannel: vscode.OutputChannel,
): Promise<void> => {
  try {
    const response = await lspClient.sendRequest<unknown>("fallow/rules");
    const categories = parseDiagnosticCategories(response);
    if (!categories) {
      resetDiagnosticCategories();
      outputChannel.appendLine(
        "fallow/rules returned an invalid response; using bundled diagnostic categories.",
      );
      return;
    }
    setDiagnosticCategories(categories);
    outputChannel.appendLine(`Loaded ${categories.length} diagnostic categories from fallow-lsp.`);
  } catch (err) {
    resetDiagnosticCategories();
    const message = err instanceof Error ? err.message : String(err);
    outputChannel.appendLine(
      `fallow/rules unavailable (${message}); using bundled diagnostic categories.`,
    );
  }
};

/** Custom request that asks fallow-lsp to re-drive `workspace/diagnostic/refresh`. */
const REFRESH_DIAGNOSTICS_METHOD = "fallow/refreshDiagnostics";

/**
 * Force VS Code to re-pull `textDocument/diagnostic` for every open document
 * by firing each open document's pull provider directly.
 *
 * This is the client-side fast path. It is gated
 * per document by `getProvider(document)`, which matches the document against
 * the pull registration's `documentSelector`; if that match returns nothing
 * (selector skew, a provider registered without our selector, timing) the fire
 * is silently a no-op and the un-hide does not re-render. `requestServerRefresh`
 * covers that gap by routing through the server's `getAllProviders()` path.
 *
 * No-op when the pull feature is not registered (push-only server, or pull not
 * yet initialized) or when no open document matches the fallow selector.
 */
export const triggerPullDiagnosticRefresh = (lspClient: LanguageClient): void => {
  const feature = lspClient.getFeature(DocumentDiagnosticRequest.method);
  if (!feature) {
    return;
  }
  // `getProvider(document)` returns the same provider instance for every
  // matching document, and one `fire()` re-pulls all of them; dedupe so we
  // fire each unique provider exactly once.
  const fired = new Set<DiagnosticProviderShape>();
  for (const document of vscode.workspace.textDocuments) {
    if (document.uri.scheme !== "file") {
      continue;
    }
    const provider = feature.getProvider(document);
    if (provider && !fired.has(provider)) {
      fired.add(provider);
      provider.onDidChangeDiagnosticsEmitter.fire();
    }
  }
};

/**
 * Ask fallow-lsp to re-send `workspace/diagnostic/refresh`.
 *
 * The server handler fires EVERY registered pull provider via
 * `getAllProviders()`, the same mechanism it uses after analysis and on
 * `document open` (the latter is the close-and-reopen workaround users fall
 * back to). Unlike the client-side `triggerPullDiagnosticRefresh`, this is not
 * gated by a per-document `getProvider(document)` selector match, so it
 * re-renders open-file squiggles reliably when a mute toggle is undone
 * (discussion #287).
 *
 * The local refresh still runs if the server is shutting down.
 */
export const requestServerDiagnosticRefresh = async (lspClient: LanguageClient): Promise<void> => {
  try {
    await lspClient.sendRequest(REFRESH_DIAGNOSTICS_METHOD);
  } catch {
    // The local refresh already ran.
  }
};

const startClientNow = async (
  context: vscode.ExtensionContext,
  outputChannel: vscode.LogOutputChannel,
  diagnosticFilter?: DiagnosticFilter,
  onAnalysisComplete?: (params: AnalysisCompleteParams) => void,
  selected?: ResolvedLspBinary,
): Promise<LanguageClient | null> => {
  const myEpoch = restartEpoch;
  if (deactivated) {
    return null;
  }

  const resolved = selected ?? (await selectBinaries(context, outputChannel));
  if (deactivated || restartEpoch !== myEpoch || !resolved) {
    return null;
  }

  const invocation =
    resolved.args.length > 0 ? `${resolved.command} ${resolved.args.join(" ")}` : resolved.command;
  outputChannel.appendLine(`Using fallow-lsp binary: ${invocation}`);
  const serverOptions: ServerOptions = {
    command: resolved.command,
    args: [...resolved.args],
    transport: TransportKind.stdio,
    // Each start resolves the companion again, so a restart with another binary
    // or another workspace does not reuse an old choice.
    // The server reads `FALLOW_TYPE_AWARE_TIMEOUT_SECS` as the CLI run of the
    // sidebar does, so a semantic pass that needs more time finishes on both.
    options: {
      env: {
        ...fallowChildEnvironment(
          resolved.command,
          getWorkspaceRoot(),
          process.env,
          vscode.workspace.isTrusted === true,
        ),
        ...typeAwareTimeoutEnv(getTypeAwareTimeoutSeconds()),
      },
    },
  };

  const traceLevel = getTraceLevel();

  const clientOptions: LanguageClientOptions = {
    documentSelector: [
      { scheme: "file", language: "javascript" },
      { scheme: "file", language: "javascriptreact" },
      { scheme: "file", language: "typescript" },
      { scheme: "file", language: "typescriptreact" },
      { scheme: "file", language: "vue" },
      { scheme: "file", language: "svelte" },
      { scheme: "file", language: "astro" },
      { scheme: "file", language: "mdx" },
      { scheme: "file", language: "json" },
    ],
    outputChannel,
    traceOutputChannel: outputChannel,
    initializationOptions: createInitializationOptions(),
    // VS Code may receive fallow diagnostics via push and LSP 3.17 pull. The
    // middleware keeps diagnostic muting applied before VS Code stores either.
    middleware: diagnosticFilter
      ? {
          handleDiagnostics: (uri, diagnostics, next) =>
            diagnosticFilter.handleDiagnostics(uri, diagnostics, next),
          provideDiagnostics: (document, previousResultId, token, next) =>
            diagnosticFilter.provideDiagnostics(document, previousResultId, token, next),
        }
      : undefined,
  };

  const nextClient = new LanguageClient(
    "fallow",
    "Fallow Language Server",
    serverOptions,
    clientOptions,
  );
  nextClient.registerFeature(lensCommandsFeature);
  client = nextClient;

  if (traceLevel !== "off") {
    void nextClient.setTrace(traceLevel === "verbose" ? Trace.Verbose : Trace.Messages);
  }

  try {
    const startPromise = nextClient.start();
    // Attach a rejection handler immediately so abandoning a hung startup on a
    // restart timeout or deactivation never emits an unhandled rejection when
    // dispose() tears down the connection.
    startPromise.catch(() => {});

    let interruptTimer: ReturnType<typeof setTimeout> | undefined;
    const outcome = await new Promise<"started" | "failed" | "timed-out">((resolve) => {
      let done = false;
      const finish = (result: "started" | "failed" | "timed-out"): void => {
        if (done) {
          return;
        }
        done = true;
        if (interruptTimer) {
          clearTimeout(interruptTimer);
          interruptTimer = undefined;
        }
        activeStartInterrupt = null;
        resolve(result);
      };
      const armTimeout = (): void => {
        if (done || interruptTimer) {
          return;
        }
        interruptTimer = setTimeout(() => finish("timed-out"), STARTING_STOP_TIMEOUT_MS);
      };
      activeStartInterrupt = armTimeout;
      if (restartEpoch !== myEpoch || deactivated) {
        armTimeout();
      }
      startPromise.then(
        () => finish("started"),
        () => finish("failed"),
      );
    });

    if (outcome === "failed") {
      await startPromise;
    }

    if (outcome === "timed-out") {
      outputChannel.appendLine(
        "Fallow: timed out waiting for language server startup; disposing client.",
      );
      await nextClient.dispose().catch(() => {});
      if (client === nextClient) {
        client = null;
      }
      return null;
    }

    if (deactivated || client !== nextClient) {
      await teardownAbandonedClient(nextClient);
      return null;
    }
    outputChannel.appendLine("Fallow language server started.");
    await loadDiagnosticCategories(nextClient, outputChannel);
    if (deactivated || client !== nextClient) {
      await teardownAbandonedClient(nextClient);
      return null;
    }
    diagnosticFilter?.updateBaselineMutedCategories(getMutedDiagnosticCategories());
    // Register the analysis-complete notification handler on THIS client, not
    // once in activate(). A restart builds a fresh client, so a handler bound to
    // the old client would silently stop firing after the first config-change
    // restart and freeze the status bar. The disposable is bounded by the
    // client's own lifetime (it is torn down when the client stops).
    if (onAnalysisComplete) {
      nextClient.onNotification("fallow/analysisComplete", onAnalysisComplete);
    }
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    outputChannel.appendLine(`Failed to start language server: ${message}`);
    if (!deactivated) {
      void vscode.window.showErrorMessage(
        `Fallow: failed to start language server. Check the output channel for details.`,
      );
    }
    await nextClient.dispose().catch(() => {});
    if (client === nextClient) {
      client = null;
    }
    return null;
  }

  diagnosticFilter?.attachClient({
    // Lazy getter: `LanguageClient.diagnostics` (the push collection) may not
    // exist until the server pushes its first diagnostics, so read it on each
    // refresh rather than snapshotting it here.
    get diagnostics() {
      return nextClient.diagnostics;
    },
    refreshPullDiagnostics: () => {
      // Fire the local providers first, then ask
      // the server to re-drive `workspace/diagnostic/refresh` so the un-hide
      // re-renders open files even when the per-document `getProvider` match
      // above fired nothing (discussion #287).
      triggerPullDiagnosticRefresh(nextClient);
      void requestServerDiagnosticRefresh(nextClient);
    },
  });

  return nextClient;
};

export const startClient = (
  context: vscode.ExtensionContext,
  outputChannel: vscode.LogOutputChannel,
  diagnosticFilter?: DiagnosticFilter,
  onAnalysisComplete?: (params: AnalysisCompleteParams) => void,
  selected?: ResolvedLspBinary,
): Promise<LanguageClient | null> => {
  const doStart = (): Promise<LanguageClient | null> =>
    startClientNow(context, outputChannel, diagnosticFilter, onAnalysisComplete, selected);
  restartQueue = restartQueue.then(doStart, doStart);
  return restartQueue;
};

export const stopClient = async (outputChannel?: vscode.OutputChannel): Promise<void> => {
  const current = client;
  if (!current) {
    return;
  }

  try {
    if (current.state === State.Starting) {
      // Wait for the in-flight start to settle before stopping: the library
      // throws "Client is not running" if stop() is called while Starting.
      // 10s covers a slow first parse on a large monorepo; if it still hangs,
      // dispose the client below so fallow-lsp is not orphaned.
      let disposable: vscode.Disposable | undefined;
      let timer: ReturnType<typeof setTimeout> | undefined;
      try {
        await Promise.race([
          new Promise<void>((resolve) => {
            disposable = current.onDidChangeState((event) => {
              if (event.newState !== State.Starting) {
                disposable?.dispose();
                disposable = undefined;
                resolve();
              }
            });
          }),
          new Promise<void>((resolve) => {
            timer = setTimeout(resolve, STARTING_STOP_TIMEOUT_MS);
          }),
        ]);
      } finally {
        if (timer) {
          clearTimeout(timer);
        }
        disposable?.dispose();
      }
    }

    if (current.state === State.Running) {
      await current.stop();
    } else if (current.state === State.Starting) {
      outputChannel?.appendLine(
        "Fallow: timed out waiting for language server startup; disposing client.",
      );
      await current.dispose().catch(() => {});
    }
  } catch (err) {
    // The library's own shutdown can reject (e.g. "Stopping the server timed
    // out") when the process already died but onConnectionClosed has not fired.
    // Swallow it: an uncaught rejection here propagates through restartClient,
    // skips the subsequent startClient, and leaves a stale non-null `client`
    // (LSP permanently dead, silently). The finally below always clears it.
    const message = err instanceof Error ? err.message : String(err);
    outputChannel?.appendLine(`Fallow: error stopping language server: ${message}`);
    await current.dispose().catch(() => {});
  } finally {
    if (client === current) {
      client = null;
    }
  }
};

export const restartClient = (
  context: vscode.ExtensionContext,
  outputChannel: vscode.LogOutputChannel,
  diagnosticFilter?: DiagnosticFilter,
  onAnalysisComplete?: (params: AnalysisCompleteParams) => void,
): Promise<LanguageClient | null> => {
  // Release any hung in-flight start after the startup grace window so a
  // restart command or config change cannot block behind a wedged initialize.
  restartEpoch += 1;
  activeStartInterrupt?.();

  const doRestart = async (): Promise<LanguageClient | null> => {
    // Detach BEFORE stop so a user toggle that fires during the gap can't
    // call refresh() against a disposed DiagnosticCollection. startClient
    // re-attaches once the new client is up.
    diagnosticFilter?.detachClient();
    await stopClient(outputChannel);
    if (deactivated) {
      return null;
    }
    return startClientNow(context, outputChannel, diagnosticFilter, onAnalysisComplete);
  };
  // Chain onto the queue on BOTH the fulfilled and rejected paths so a prior
  // restart that somehow rejected cannot deadlock all future restarts.
  restartQueue = restartQueue.then(doRestart, doRestart);
  return restartQueue;
};
