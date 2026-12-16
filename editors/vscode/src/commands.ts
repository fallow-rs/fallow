import { parseReport, visibleRuleCounts } from "./report.js";
import * as child_process from "node:child_process";
import { randomUUID } from "node:crypto";
import * as path from "node:path";
// VS Code injects this module into the extension host at runtime.
// fallow-ignore-next-line unlisted-dependency
import * as vscode from "vscode";
import {
  getAllowRemoteExtends,
  getLspPath,
  getProductionOverride,
  getAuditGate,
  getAuditWorsened,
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
  getHealthHotspots,
  getHealthTopFindings,
  getComplexityBreakdownEnabled,
  getComplexityDecorationCap,
  getRules,
  getChangedSince,
  getPackageBaselines,
  getResolvedConfigPath,
  getAutoDownload,
  getTypeAwareSettings,
  getTypeAwareTimeoutSeconds,
  type TypeAwareSettings,
} from "./config.js";
import {
  buildAnalysisArgs,
  countCheckFindings,
  countFindings,
  describeAnalysisFailure,
  RULE_FILTERS,
  parseUnexpectedArgument,
  planDegradation,
  type CheckFindingKey,
} from "./analysis-utils.js";
import {
  AnalysisBackoffBlockedError,
  AnalysisFailureBackoff,
  buildAnalysisBackoffKey,
  buildAnalysisProcessEnv,
  type ChildEnvOverrides,
} from "./analysisBackoff.js";
import { buildAuditArgs, parseAuditOutput } from "./audit-utils.js";
import { showBinarySkewToastOnce } from "./binary-skew.js";
import { findBinaryInPath, findLocalBinary, resolveConfiguredBinaryPath } from "./binary-utils.js";
import {
  downloadCliBinary,
  getBinaryVersion,
  getExtensionVersion,
  getInstalledCliPath,
} from "./download.js";
import { appendCommonScopeArgs, buildWorkspacesArgs, compareVersions } from "./cli-args-utils.js";
import {
  buildFixArgs,
  createFixPreviewItems,
  resolveFixLocation,
  zeroAppliedAdvice,
} from "./fix-utils.js";
import {
  buildHealthArgs,
  parseUnknownHealthSubcommand,
  type HealthArgsOptions,
} from "./health-utils.js";
import { registerChild, unregisterChild } from "./process-registry.js";
import {
  buildSecurityArgs,
  parseUnknownSubcommand,
  type SecurityArgsOptions,
} from "./security-utils.js";
import { appendTypeAwareArgs, TYPE_AWARE_MIN_CLI_VERSION } from "./type-aware-utils.js";
import { fallowChildEnvironment } from "./typeAwareCompanion.js";
import { noteTypeAwareDegradation, typeAwareDegradationWarnings } from "./typeAwareDegradation.js";
import { getWorkspaceRoot } from "./workspaceRoot.js";
import type { WorkspacesOutput } from "./workspacePicker-utils.js";
import {
  cacheWorkspacesOutput,
  getCachedWorkspacesOutput,
  parseWorkspacesOutput,
  resolveActiveWorkspaceScope,
} from "./workspacePicker.js";
import type {
  AuditOutput,
  FallowAnalysisScope,
  FallowCheckResult,
  FallowCombinedResult,
  FallowDuplicationResult,
  FallowInspectResult,
  FallowFixResult,
  FixAction,
  HealthOutput,
  SecurityOutput,
} from "./types.js";

export const findCliBinary = async (context: vscode.ExtensionContext): Promise<string | null> => {
  const lspPath = getLspPath();
  if (lspPath) {
    // Resolve the `fallow` CLI sibling of the configured `fallow.lspPath`,
    // tolerating a directory or an extensionless Windows path the same way the
    // LSP resolver does, so a manually set lspPath also locates the CLI.
    const sibling = resolveConfiguredBinaryPath(lspPath, "fallow");
    if (sibling) {
      return sibling;
    }
  }

  const local = findLocalBinary("fallow");
  if (local) {
    return local;
  }

  const inPath = findBinaryInPath("fallow");
  if (inPath) {
    return inPath;
  }

  const installed = await getInstalledCliPath(context);
  if (installed) {
    return installed;
  }

  return null;
};

export const resolveCliBinary = async (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
): Promise<string | null> => {
  const existing = await findCliBinary(context);
  if (existing) {
    return existing;
  }

  if (!getAutoDownload()) {
    return null;
  }

  return downloadCliBinary(context, outputChannel);
};

/**
 * Rejection carried by {@link execFallow} on a non-zero exit (other than 1).
 * Preserves the child's `exitCode` and captured `stdout` so a caller can recover
 * the structured `{error:true,message,exit_code}` JSON envelope the CLI writes to
 * stdout under `--format json` (e.g. the coverage license/sidecar gate, exit
 * 3/4/5). Existing callers that only read `.message` keep working unchanged.
 */
export class FallowExecError extends Error {
  constructor(
    message: string,
    readonly exitCode: number | null,
    readonly stdout: string,
  ) {
    super(message);
    this.name = "FallowExecError";
  }
}

interface ExecFallowOptions {
  readonly stdin?: string;
  readonly environment?: NodeJS.ProcessEnv;
  readonly env?: ChildEnvOverrides;
}

/**
 * Ceiling on captured `stdout` (and, symmetrically, `stderr`) for a single
 * `execFallow` spawn. The `spawn` rewrite dropped the original `maxBuffer`, so
 * without this the strings grow unbounded; a runaway CLI (or `--format json`
 * over a pathological monorepo) would balloon the extension-host heap until the
 * host crashes. 50MB matches the prior `maxBuffer` and comfortably exceeds the
 * largest real JSON payloads the JSON call sites parse.
 */
const MAX_STDOUT_BYTES = 50 * 1024 * 1024;

export const execFallow = (
  binary: string | null,
  args: ReadonlyArray<string>,
  cwd: string,
  options: ExecFallowOptions = {},
): Promise<string> =>
  new Promise((resolve, reject) => {
    if (!binary) {
      reject(
        new Error(
          "fallow CLI binary not found. Checked fallow.lspPath sibling, local node_modules/.bin, PATH, managed extension storage, and auto-download.",
        ),
      );
      return;
    }

    const child = child_process.spawn(binary, [...args], {
      cwd,
      env: options.environment ?? {
        ...fallowChildEnvironment(binary, getWorkspaceRoot()),
        ...options.env,
      },
      stdio: [options.stdin === undefined ? "ignore" : "pipe", "pipe", "pipe"],
    });
    registerChild(child);
    let inputError: Error | undefined;
    if (options.stdin !== undefined && child.stdin) {
      // A rejected plan can close stdin early. Prefer the CLI diagnostic on exit.
      child.stdin.on("error", (error) => {
        inputError = error;
      });
      child.stdin.end(options.stdin);
    }

    let stdout = "";
    let stderr = "";
    let stdoutBytes = 0;
    let stderrBytes = 0;
    // Guards a single reject path: chunks can still arrive (and `close` can
    // fire) after we kill the child, so the first overflow wins and the rest
    // are dropped without re-rejecting an already-settled promise.
    let overflowed = false;

    const rejectOnOverflow = (): void => {
      overflowed = true;
      child.kill();
      reject(
        new Error(
          `fallow output exceeded ${MAX_STDOUT_BYTES / (1024 * 1024)} MB and was aborted. Add large generated files to ignorePatterns, or scope the analysis (e.g. --changed-since), then retry.`,
        ),
      );
    };

    child.stdout?.setEncoding("utf8");
    child.stdout?.on("data", (chunk: string) => {
      if (overflowed) {
        return;
      }
      stdoutBytes += Buffer.byteLength(chunk, "utf8");
      if (stdoutBytes > MAX_STDOUT_BYTES) {
        rejectOnOverflow();
        return;
      }
      stdout += chunk;
    });

    child.stderr?.setEncoding("utf8");
    child.stderr?.on("data", (chunk: string) => {
      if (overflowed) {
        return;
      }
      stderrBytes += Buffer.byteLength(chunk, "utf8");
      if (stderrBytes > MAX_STDOUT_BYTES) {
        rejectOnOverflow();
        return;
      }
      stderr += chunk;
    });

    child.on("error", (error) => {
      unregisterChild(child);
      if (overflowed) {
        return;
      }
      reject(error);
    });

    child.on("close", (code, signal) => {
      unregisterChild(child);
      if (overflowed) {
        return;
      }

      if (signal) {
        const sizeLimit = options.env?.FALLOW_MAX_FILE_SIZE;
        const hint = sizeLimit
          ? ` The analysis process used FALLOW_MAX_FILE_SIZE=${sizeLimit}; lower it or add large generated files to ignorePatterns if memory pressure persists.`
          : "";
        reject(new Error(`fallow exited via signal ${signal}.${hint}`));
        return;
      }

      if (code !== null && code !== 0 && code !== 1) {
        // Preserve stdout so the caller can recover the structured JSON error
        // envelope (`{error:true,message,exit_code}`) the CLI writes there under
        // `--format json`; stderr remains the message for plain consumers.
        reject(
          new FallowExecError(stderr.trim() || `fallow exited with code ${code}`, code, stdout),
        );
        return;
      }

      if (inputError) {
        reject(inputError);
        return;
      }
      resolve(stdout);
    });
  });

/**
 * Resolve the fallow CLI to actually run, self-healing when the binary found on
 * PATH or in `node_modules` is older than the extension itself.
 *
 * The extension and the CLI are versioned and distributed independently, so a
 * user can have a stale global `fallow` (npm, Homebrew, cargo) on PATH that
 * predates flags this extension emits, which silently turns settings such as
 * `duplication.minOccurrences` into no-ops. When auto-download is enabled (the
 * default), switch to the managed CLI, which is pinned to the extension version,
 * so those settings take effect. The managed binary is reused from disk when
 * already present (no network) and fetched once otherwise. An equal-or-newer
 * resolved CLI is always used as-is: this never downgrades, and with
 * auto-download off the stale binary is kept so the caller can degrade loudly.
 *
 * Probe each selected binary directly. A download can replace the executable
 * at the same path while another command is still reading its old version.
 */
export const resolveCliForRun = async (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
): Promise<{ binary: string | null; version: string | null }> => {
  const found = await findCliBinary(context);
  if (!found) {
    const downloaded = await resolveCliBinary(context, outputChannel);
    return { binary: downloaded, version: downloaded ? await getBinaryVersion(downloaded) : null };
  }

  const version = await getBinaryVersion(found);
  const required = getExtensionVersion();
  const tooOld = required !== null && version !== null && compareVersions(version, required) < 0;

  if (tooOld && getAutoDownload()) {
    const managed =
      (await getInstalledCliPath(context, outputChannel)) ??
      (await downloadCliBinary(context, outputChannel));
    if (managed) {
      const managedVersion = await getBinaryVersion(managed);
      if (managed !== found || managedVersion !== version)
        outputChannel?.appendLine(
          `Fallow: resolved CLI v${version} predates the extension (v${required}); switched to the managed CLI v${managedVersion ?? "unknown"} so your settings apply.`,
        );
      return { binary: managed, version: managedVersion };
    }
  }

  return { binary: found, version };
};

/**
 * Record that the resolved CLI is older than the extension for some option.
 * Logs the specifics to the output channel on every occurrence (auditable), and
 * surfaces a single actionable toast per session.
 */
const noteBinarySkew = (
  detail: string,
  binaryPath: string | null,
  outputChannel?: vscode.OutputChannel,
): void => {
  outputChannel?.appendLine(`Fallow: ${detail}`);

  const where = binaryPath ? ` (resolved binary: ${binaryPath})` : "";
  showBinarySkewToastOnce(
    `Fallow: the resolved CLI does not support all requested options, so affected settings were not applied${where}. Update the fallow binary, or enable fallow.autoDownload to use the managed CLI. See the Fallow output channel for details.`,
  );
};

const noteSkippedCapabilities = (
  skipped: ReadonlyArray<{ flag: string; requires: string; cliVersion: string }>,
  binaryPath: string | null,
  outputChannel?: vscode.OutputChannel,
): void => {
  for (const skip of skipped) {
    noteBinarySkew(
      `omitted ${skip.flag} (your setting is not applied): resolved CLI v${skip.cliVersion} predates v${skip.requires}.`,
      binaryPath,
      outputChannel,
    );
  }
};

/**
 * Run the analysis, tolerating an older resolved CLI that rejects a flag the
 * extension emits. Version-gated flags are normally omitted up front (see
 * `buildAnalysisArgs`); this is the backstop for when the CLI version could not
 * be probed. On a clap "unexpected argument" naming a known version-gated flag,
 * the flag is stripped and the run retried; every other failure propagates
 * untouched so genuine errors stay loud.
 */
const execFallowTolerant = async (
  initialArgs: ReadonlyArray<string>,
  cwd: string,
  binaryPath: string | null,
  outputChannel?: vscode.OutputChannel,
  options: ExecFallowOptions = {},
): Promise<string> => {
  let args: string[] = [...initialArgs];

  for (;;) {
    try {
      return await execFallow(binaryPath, args, cwd, options);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      const skipIndex = args.indexOf("--skip-analyses");
      // Two builds can report the same version and accept different options.
      // Keep health out of the sidebar on CLIs that only accept the v3 spelling.
      if (
        err instanceof FallowExecError &&
        err.exitCode === 2 &&
        skipIndex >= 0 &&
        parseUnexpectedArgument(describeAnalysisFailure(err.stdout, message)) === "--skip-analyses"
      ) {
        args[skipIndex] = "--skip";
        continue;
      }
      const plan = planDegradation(message, args);
      if (plan.kind === "rethrow") {
        throw err;
      }

      noteBinarySkew(
        `dropped ${plan.dropped} after the resolved CLI rejected it; this run uses the CLI default for it.`,
        binaryPath,
        outputChannel,
      );
      args = plan.args;
    }
  }
};

const execInspectWithManagedFallback = async (
  context: vscode.ExtensionContext,
  initialBinary: string | null,
  args: ReadonlyArray<string>,
  cwd: string,
  outputChannel?: vscode.OutputChannel,
): Promise<string> => {
  try {
    return await execFallowTolerant(args, cwd, initialBinary, outputChannel);
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    if (!parseUnknownSubcommand(message, "inspect")) {
      throw err;
    }

    if (getAutoDownload()) {
      const managed =
        (await getInstalledCliPath(context, outputChannel)) ??
        (await downloadCliBinary(context, outputChannel));
      if (managed && managed !== initialBinary) {
        outputChannel?.appendLine(
          "Fallow: resolved CLI does not support inspect; switched to the managed CLI.",
        );
        return execFallowTolerant(args, cwd, managed, outputChannel);
      }
    }

    throw new Error(
      "The resolved fallow CLI does not support `fallow inspect`. Update the fallow binary, or enable fallow.autoDownload so the extension can use the managed CLI.",
      { cause: err },
    );
  }
};

interface RunAnalysisOptions {
  readonly force?: boolean;
  readonly backoff?: AnalysisFailureBackoff;
  /**
   * A background run that the user did not start: a failure shows no
   * message. The failure still counts for the backoff and goes to the output
   * channel.
   */
  readonly silent?: boolean;
}

interface InspectArgsOptions {
  readonly filePath: string;
  readonly symbol?: string;
  readonly production: boolean | undefined;
  readonly workspace: string;
  readonly configPath: string;
  readonly typeAware?: TypeAwareSettings;
  readonly cliVersion?: string | null;
}

export const buildInspectArgs = (options: InspectArgsOptions): string[] => {
  const targetArgs = options.symbol
    ? ["--symbol", `${options.filePath}:${options.symbol}`]
    : ["--file", options.filePath];
  const args = ["inspect", ...targetArgs, "--format", "json", "--quiet"];

  if (options.workspace) {
    args.push("--workspace", options.workspace);
  }

  if (options.production === true) {
    args.push("--production");
  } else if (options.production === false) {
    args.push("--no-production");
  }

  if (options.configPath) {
    args.push("--config", options.configPath);
  }

  if (options.symbol) {
    appendTypeAwareArgs(args, options.typeAware, options.cliVersion ?? null);
  }

  return args;
};

const analysisBackoff = new AnalysisFailureBackoff();

const showAnalysisPausedMessage = (failures: number, cause: string | null): void => {
  const suffix = cause ? ` Last failure: ${cause}` : "";
  void vscode.window
    .showErrorMessage(
      `Fallow analysis paused after ${failures} failed attempts for this workspace input. Automatic retries are stopped until you run analysis manually.${suffix}`,
      "Retry now",
    )
    .then((choice) => {
      if (choice === "Retry now") {
        void vscode.commands.executeCommand("fallow.analyze");
      }
      return undefined;
    });
};

const summarizeCheckResult = (
  result: FallowCheckResult,
  totalFindings: number,
): FallowCheckResult["summary"] => {
  const count = (...keys: CheckFindingKey[]): number => countFindings(result, keys);
  return {
    ...visibleRuleCounts(result),
    total_findings: totalFindings,
    unused_files: count("unused_files"),
    unused_exports: count("unused_exports"),
    unused_types: count("unused_types"),
    private_type_leaks: count("private_type_leaks"),
    // The extension has no deprecated-export surface in v1, and
    // countCheckFindings does not count these findings.
    deprecated_exports_in_use: 0,
    unused_dependencies: count(
      "unused_dependencies",
      "unused_dev_dependencies",
      "unused_optional_dependencies",
    ),
    unused_enum_members: count("unused_enum_members"),
    unused_class_members: count("unused_class_members"),
    absent_component_props: count("absent_component_props"),
    constant_parameters: count("constant_parameters"),
    unresolved_imports: count("unresolved_imports"),
    unlisted_dependencies: count("unlisted_dependencies"),
    unlisted_binaries: count("unlisted_binaries"),
    duplicate_exports: count("duplicate_exports"),
    type_only_dependencies: count("type_only_dependencies"),
    test_only_dependencies: count("test_only_dependencies"),
    dev_dependencies_in_production: count("dev_dependencies_in_production"),
    circular_dependencies: count("circular_dependencies"),
    re_export_cycles: count("re_export_cycles"),
    package_cycles: count("package_cycles"),
    boundary_violations: count("boundary_violations"),
    boundary_coverage_violations: count("boundary_coverage_violations"),
    boundary_call_violations: count("boundary_call_violations"),
    policy_violations: count("policy_violations"),
    stale_suppressions: count("stale_suppressions"),
    unused_catalog_entries: count("unused_catalog_entries"),
    empty_catalog_groups: count("empty_catalog_groups"),
    unresolved_catalog_references: count("unresolved_catalog_references"),
    unused_dependency_overrides: count("unused_dependency_overrides"),
    misconfigured_dependency_overrides: count("misconfigured_dependency_overrides"),
  };
};

/** Filter check results based on the user's rules configuration. */
const filterCheckResult = (result: FallowCheckResult): FallowCheckResult => {
  const types = getRules();
  const filtered: FallowCheckResult = {
    ...result,
    ...Object.fromEntries(RULE_FILTERS.map(([key, type]) => [key, types[type] ? result[key] : []])),
  };
  const totalFindings = countCheckFindings(filtered);
  return {
    ...filtered,
    total_findings: totalFindings,
    summary: summarizeCheckResult(filtered, totalFindings),
  };
};

interface FixQuickPickItem extends vscode.QuickPickItem {
  readonly action: "navigate" | "apply-all";
  readonly fix?: FixAction;
}

const confirmApplyFixes = async (): Promise<boolean> => {
  const confirm = await vscode.window.showWarningMessage(
    "Fallow can remove export keywords, unused enums, individual enum and class members, dependencies, and catalog entries. It can also create or update Fallow config files. Apply these fixes?",
    "Yes",
    "No",
  );

  return confirm === "Yes";
};

/** Each read-only editor belongs to one preview, including concurrent reviews. */
const reviewFixJson = async (raw: string): Promise<boolean> => {
  const scheme = `fallow-fix-${randomUUID()}`;
  const uri = vscode.Uri.parse(`${scheme}:/fix-preview.json`);
  const provider = vscode.workspace.registerTextDocumentContentProvider(scheme, {
    provideTextDocumentContent: () => raw,
  });
  const listener = vscode.workspace.onDidCloseTextDocument((document) => {
    if (document.uri.scheme === scheme) {
      listener.dispose();
      provider.dispose();
    }
  });
  try {
    const editor = await vscode.window.showTextDocument(uri);
    return (await confirmApplyFixes()) && !editor.document.isClosed;
  } catch (error) {
    listener.dispose();
    provider.dispose();
    throw error;
  }
};

const hasUnsavedFiles = (root: string): boolean => {
  const dirty = vscode.workspace.textDocuments.some(
    (doc) =>
      doc.isDirty &&
      doc.uri.scheme === "file" &&
      vscode.workspace.getWorkspaceFolder(doc.uri)?.uri.fsPath === root,
  );
  if (!dirty) {
    return false;
  }
  void vscode.window.showWarningMessage(
    "Fallow: save your changes and preview the fixes again. No fixes were applied.",
  );
  return true;
};

const openFixLocation = async (root: string, fix: FixAction | undefined): Promise<void> => {
  if (!fix) {
    return;
  }

  const location = resolveFixLocation(root, fix);
  if (!location) {
    return;
  }

  await vscode.window.showTextDocument(vscode.Uri.file(location.absolutePath), {
    selection: new vscode.Range(location.line, 0, location.line, 0),
  });
};

const fixCountLabel = (count: number): string => `${count} fix${count === 1 ? "" : "es"}`;

const skippedFixLabel = (count: number): string => (count > 0 ? `, skipped ${count}` : "");

const fixSummary = (result: FallowFixResult): string => {
  const skipped = result.fixes.filter((fix) => fix.skipped).length;
  const count = result.dry_run
    ? `${fixCountLabel(result.fixes.length - skipped)} available`
    : `applied ${fixCountLabel(result.total_fixed)}`;
  return count + skippedFixLabel(skipped);
};

// Only these skips make the CLI exit with code 2. Intentional skips also carry help text.
const RECOVERABLE_SKIP_REASONS: ReadonlySet<string> = new Set([
  "content_changed",
  "mixed_line_endings",
]);

const parsePartialFixResult = (error: unknown): FallowFixResult | null => {
  if (!(error instanceof FallowExecError) || error.exitCode !== 2) {
    return null;
  }
  try {
    const result = JSON.parse(error.stdout) as FallowFixResult;
    if (
      typeof result.dry_run === "boolean" &&
      Number.isInteger(result.total_fixed) &&
      Array.isArray(result.fixes)
    ) {
      return result;
    }
  } catch {
    // The CLI can fail before it emits a fix report.
  }
  return null;
};

const formatRecoverableSkipAdvice = (result: FallowFixResult): string => {
  const entries = result.fixes
    .filter(
      (fix) =>
        fix.skipped &&
        fix.help &&
        fix.skip_reason !== undefined &&
        RECOVERABLE_SKIP_REASONS.has(fix.skip_reason),
    )
    .map((fix) => `${fix.path ?? ""} ${fix.help}`.trim())
    .filter((entry) => entry.length > 0);
  return [...new Set(entries)].join("; ");
};

const partialFixSummary = (error: unknown): string => {
  const result = parsePartialFixResult(error);
  if (!result) {
    return "";
  }
  const advice = formatRecoverableSkipAdvice(result);
  return ` (${fixSummary(result)})${advice ? `. ${advice}` : ""}`;
};

const showDryRunPreview = async (
  root: string,
  result: FallowFixResult,
  raw: string | null,
  warningNote?: string,
): Promise<boolean> => {
  const available = result.fixes.filter((fix) => !fix.skipped);
  const skipped = skippedFixLabel(result.fixes.length - available.length);
  if (available.length === 0) {
    void vscode.window.showInformationMessage(`Fallow: no fixes available${skipped}.`);
    return false;
  }

  if (warningNote) {
    void vscode.window.showWarningMessage(`Fallow: the fix run skipped some files. ${warningNote}`);
  }

  const canApply =
    raw !== null &&
    result.dry_run === true &&
    result.plan?.version === 1 &&
    Array.isArray(result.plan.files) &&
    result.plan.files.length > 0;
  if (!canApply && !warningNote) {
    void vscode.window.showWarningMessage(
      "Fallow: no bound plan in this preview. Update the CLI and preview the fixes again.",
    );
  }
  const quickPickItems: FixQuickPickItem[] = [];
  for (const item of createFixPreviewItems(available)) {
    if (item.action === "apply-all") {
      if (!canApply) continue;
      quickPickItems.push({
        label: "",
        kind: vscode.QuickPickItemKind.Separator,
        action: "navigate",
      });
      quickPickItems.push({
        label: `$(json) ${item.label}`,
        description: item.description,
        action: item.action,
      });
      continue;
    }

    quickPickItems.push({
      label: `$(wrench) ${item.label}`,
      description: item.description,
      detail: item.detail,
      action: item.action,
      fix: item.fix,
    });
  }

  const picked = await vscode.window.showQuickPick(quickPickItems, {
    title: `Fallow: ${fixCountLabel(available.length)} available${skipped}`,
    placeHolder: canApply
      ? "Select a fix to navigate, or review the JSON plan before confirming"
      : "Select a fix to navigate. This preview cannot be applied.",
  });

  if (!picked) {
    return false;
  }

  if (picked.action === "apply-all") {
    return canApply && (await reviewFixJson(raw));
  }

  await openFixLocation(root, picked.fix);
  return false;
};

export const runAnalysis = async (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
  options: RunAnalysisOptions = {},
): Promise<{
  check: FallowCheckResult | null;
  duplication: FallowDuplicationResult | null;
  scope: FallowAnalysisScope | null;
}> => {
  const root = getWorkspaceRoot();
  if (!root) {
    if (options.silent !== true) {
      void vscode.window.showWarningMessage("Fallow: no workspace folder open.");
    }
    return { check: null, duplication: null, scope: null };
  }

  let check: FallowCheckResult | null = null;
  let duplication: FallowDuplicationResult | null = null;
  let scope: FallowAnalysisScope | null = null;
  let backoffKey: string | null = null;
  const backoff = options.backoff ?? analysisBackoff;

  try {
    // Resolve the CLI to run, self-healing to the managed binary when the one
    // found on PATH/node_modules is older than the extension (otherwise its
    // settings would be silent no-ops). The probed version belongs to the
    // binary we will actually spawn, so version-gated flags are forwarded only
    // when accepted; a null version means "unknown" and we forward optimistically
    // and lean on execFallowTolerant as the backstop.
    const { binary: cliBinary, version: cliVersion } = await resolveCliForRun(
      context,
      outputChannel,
    );

    const {
      args: analysisArgs,
      skipped,
      needsDuplicationConfig,
    } = buildAnalysisArgs({
      production: getProductionOverride(),
      changedSince: getChangedSince(),
      packageBaselines: getPackageBaselines(),
      workspace: resolveActiveWorkspaceScope(context),
      configPath: getResolvedConfigPath(),
      allowRemoteExtends: getAllowRemoteExtends(),
      duplicationMode: getDuplicationModeOverride(),
      duplicationNear: getDuplicationNearOverride(),
      duplicationThreshold: getDuplicationThresholdOverride(),
      duplicationMinTokens: getDuplicationMinTokensOverride(),
      duplicationMinLines: getDuplicationMinLinesOverride(),
      minOccurrences: getDuplicationMinOccurrencesOverride(),
      duplicationSkipLocal: getDuplicationSkipLocalOverride(),
      duplicationCrossLanguage: getDuplicationCrossLanguageOverride(),
      duplicationIgnoreImports: getDuplicationIgnoreImportsOverride(),
      duplicationIgnoreSymlinks: getDuplicationIgnoreSymlinksOverride(),
      typeAware: getTypeAwareSettings(),
      cliVersion,
    });
    backoffKey = buildAnalysisBackoffKey(root, analysisArgs);
    const blocked = backoff.blockedNotice(backoffKey, options.force === true);
    if (blocked) {
      if (blocked.shouldNotify && options.silent !== true) {
        showAnalysisPausedMessage(blocked.failures, null);
      }
      throw new AnalysisBackoffBlockedError(blocked.failures);
    }

    noteSkippedCapabilities(skipped, cliBinary, outputChannel);
    if (needsDuplicationConfig) {
      showBinarySkewToastOnce(
        "Fallow v4 uses the duplication section of your project config for combined analysis. Move your duplication settings there to apply them in the sidebar.",
      );
    }

    const output = await execFallowTolerant(analysisArgs, root, cliBinary, outputChannel, {
      env: buildAnalysisProcessEnv(process.env, getTypeAwareTimeoutSeconds()),
    });

    if (output.trim().length === 0) {
      // execFallow already rejects on non-zero exit codes (other than 0/1);
      // an empty stdout on a successful exit means there was nothing to
      // report. Leave check/duplication null and return without raising.
      backoff.recordSuccess(backoffKey);
      return { check, duplication, scope };
    }

    const result = parseReport(output) as FallowCombinedResult;
    noteTypeAwareDegradation(typeAwareDegradationWarnings(result), outputChannel);
    check = result.check ? filterCheckResult(result.check) : null;
    duplication = result.duplication ?? null;
    scope = {
      request_outcomes: result.request_outcomes,
      package_baselines: result.package_baselines,
    };
    backoff.recordSuccess(backoffKey);
  } catch (err) {
    if (err instanceof AnalysisBackoffBlockedError) {
      throw err;
    }
    // Under `--format json` the CLI's diagnostic is the stdout envelope, not
    // stderr, so the FallowExecError message alone would report a bare exit
    // code and drop the reason (issue #2499).
    const message =
      err instanceof FallowExecError
        ? describeAnalysisFailure(err.stdout, err.message)
        : err instanceof Error
          ? err.message
          : String(err);
    const paused =
      backoffKey !== null && options.force !== true ? backoff.recordFailure(backoffKey) : null;
    if (options.silent === true) {
      outputChannel?.appendLine(`Fallow analysis failed: ${message}`);
    } else if (paused) {
      if (paused.shouldNotify) {
        showAnalysisPausedMessage(paused.failures, message);
      }
    } else {
      void vscode.window.showErrorMessage(`Fallow analysis failed: ${message}`);
    }
    throw err;
  }

  return { check, duplication, scope };
};

/**
 * List monorepo workspace packages via `fallow project workspaces --format json`,
 * populating the workspace picker. Cached per resolved binary path for the
 * session (the package list is stable within a session); `forceRefresh`
 * busts the cache. On a missing-subcommand failure (an old CLI), shows an
 * actionable toast and returns null so the picker leaves scope unchanged.
 * Not routed through `planDegradation` (its allowlist is analysis flags).
 *
 * `silent` suppresses every user-facing toast (errors still go to the output
 * channel). The background single-package-visibility probe (n2) passes it so a
 * passive scope check never nags about an old CLI or a missing binary; the
 * user-initiated picker path leaves it false so genuine failures stay loud.
 */
export const runWorkspaces = async (
  context: vscode.ExtensionContext,
  forceRefresh: boolean,
  outputChannel?: vscode.OutputChannel,
  silent = false,
): Promise<WorkspacesOutput | null> => {
  const root = getWorkspaceRoot();
  if (!root) {
    if (!silent) {
      void vscode.window.showWarningMessage("Fallow: no workspace folder open.");
    }
    return null;
  }

  const { binary, version: cliVersion } = await resolveCliForRun(context, outputChannel);
  if (!binary) {
    if (!silent) {
      void vscode.window.showErrorMessage(
        "Fallow: CLI binary not found. Enable fallow.autoDownload or set fallow.lspPath.",
      );
    }
    return null;
  }

  if (!forceRefresh) {
    const cached = getCachedWorkspacesOutput(binary);
    if (cached) {
      return cached;
    }
  }

  try {
    const { args, skipped } = buildWorkspacesArgs(getAllowRemoteExtends(), cliVersion);
    if (!silent) {
      noteSkippedCapabilities(skipped, binary, outputChannel);
    }
    const output = await execFallow(binary, args, root);
    const parsed = parseWorkspacesOutput(output);
    if (!parsed) {
      outputChannel?.appendLine(
        "Fallow: `fallow project workspaces` returned no parseable JSON; workspace scoping unavailable.",
      );
      return null;
    }
    cacheWorkspacesOutput(binary, parsed);
    return parsed;
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    outputChannel?.appendLine(`Fallow: failed to list workspaces: ${message}`);
    if (silent) {
      return null;
    }
    if (/unrecognized subcommand|unexpected argument|wasn't expected/i.test(message)) {
      void vscode.window.showWarningMessage(
        "Fallow: this CLI version does not support `fallow project workspaces`. Update the fallow binary to scope analysis to a monorepo package.",
      );
    } else {
      void vscode.window.showErrorMessage(`Fallow: failed to list workspaces: ${message}`);
    }
    return null;
  }
};

/**
 * Single-flight guard for the audit run. A second invocation while one is in
 * flight is ignored, preventing overlapping base-snapshot worktree-cache
 * contention when a user spams the command or rapid save-triggers fire.
 */
let auditInFlight = false;

/**
 * Run `fallow audit --format json` against the workspace and parse the verdict
 * envelope. Mirrors `runAnalysis`: resolves the self-healing managed CLI,
 * builds a lean argv (only flags that shipped with the `audit` command, so no
 * version-gated degradation is needed), spawns via `execFallow`, and returns
 * the parsed `AuditOutput`.
 *
 * Returns null when there is no workspace, the run is already in flight, or the
 * output is not a parseable audit envelope. Audit exits 1 on a `fail` verdict,
 * which `execFallow` resolves as success, so a failing verdict still returns a
 * non-null result. On a spawn error the error toast surfaces and the error is
 * rethrown so the caller can flip the status bar to its error state.
 */
export const runAudit = async (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
): Promise<AuditOutput | null> => {
  const root = getWorkspaceRoot();
  if (!root) {
    void vscode.window.showWarningMessage("Fallow: no workspace folder open.");
    return null;
  }

  if (auditInFlight) {
    return null;
  }
  auditInFlight = true;

  try {
    const { binary: cliBinary, version: cliVersion } = await resolveCliForRun(
      context,
      outputChannel,
    );
    const { args: auditArgs, skipped } = buildAuditArgs({
      production: getProductionOverride(),
      changedSince: getChangedSince(),
      workspace: resolveActiveWorkspaceScope(context),
      configPath: getResolvedConfigPath(),
      allowRemoteExtends: getAllowRemoteExtends(),
      gate: getAuditGate(),
      worsened: getAuditWorsened(),
      typeAware: getTypeAwareSettings(),
      cliVersion,
    });

    noteSkippedCapabilities(skipped, cliBinary, outputChannel);
    const output = await execFallowTolerant(auditArgs, root, cliBinary, outputChannel);
    return parseAuditOutput(output);
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    void vscode.window.showErrorMessage(`Fallow audit failed: ${message}`);
    throw err;
  } finally {
    auditInFlight = false;
  }
};

const activeEditorInspectTarget = (): {
  readonly document: vscode.TextDocument;
  readonly root: string;
  readonly filePath: string;
} | null => {
  const editor = vscode.window.activeTextEditor;
  if (!editor) {
    void vscode.window.showWarningMessage("Fallow: no active editor to inspect.");
    return null;
  }

  if (editor.document.uri.scheme !== "file") {
    void vscode.window.showWarningMessage("Fallow: active editor is not a file on disk.");
    return null;
  }

  const folder = vscode.workspace.getWorkspaceFolder(editor.document.uri);
  const root = folder?.uri.fsPath ?? getWorkspaceRoot();
  if (!root) {
    void vscode.window.showWarningMessage("Fallow: no workspace folder open.");
    return null;
  }

  const relative = path.relative(root, editor.document.uri.fsPath);
  if (relative.startsWith("..") || path.isAbsolute(relative)) {
    void vscode.window.showWarningMessage("Fallow: active editor is outside the workspace.");
    return null;
  }

  return {
    document: editor.document,
    root,
    filePath: relative.split(path.sep).join(path.posix.sep),
  };
};

export const runInspectActiveFile = async (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
  symbol?: string,
): Promise<FallowInspectResult | null> => {
  const target = activeEditorInspectTarget();
  if (!target) {
    return null;
  }

  try {
    if (target.document.isDirty) {
      const saved = await target.document.save();
      if (!saved) {
        void vscode.window.showWarningMessage(
          `Fallow inspect cancelled because ${target.filePath} could not be saved.`,
        );
        return null;
      }
    }

    const { binary, version: cliVersion } = await resolveCliForRun(context, outputChannel);
    const typeAware = getTypeAwareSettings();
    const args = buildInspectArgs({
      filePath: target.filePath,
      symbol,
      production: getProductionOverride(),
      workspace: resolveActiveWorkspaceScope(context),
      configPath: getResolvedConfigPath(target.root),
      typeAware,
      cliVersion,
    });
    if (
      symbol &&
      typeAware.enabled &&
      cliVersion !== null &&
      compareVersions(cliVersion, TYPE_AWARE_MIN_CLI_VERSION) < 0
    ) {
      noteSkippedCapabilities(
        [
          {
            flag: "--type-aware",
            requires: TYPE_AWARE_MIN_CLI_VERSION,
            cliVersion,
          },
        ],
        binary,
        outputChannel,
      );
    }

    const output = await execInspectWithManagedFallback(
      context,
      binary,
      args,
      target.root,
      outputChannel,
    );
    if (output.trim().length === 0) {
      void vscode.window.showWarningMessage("Fallow inspect returned no output.");
      return null;
    }

    const result = JSON.parse(output) as FallowInspectResult;
    const label = symbol ? `${target.filePath}:${symbol}` : target.filePath;
    outputChannel?.appendLine(`Fallow inspect: ${label}`);
    outputChannel?.appendLine(JSON.stringify(result, null, 2));
    outputChannel?.show();
    void vscode.window.showInformationMessage(`Fallow inspect complete: ${label}`);
    return result;
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    void vscode.window.showErrorMessage(`Fallow inspect failed: ${message}`);
    return null;
  }
};

export const runInspectActiveSymbol = async (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
): Promise<FallowInspectResult | null> => {
  const editor = vscode.window.activeTextEditor;
  if (!editor || editor.document.uri.scheme !== "file") {
    void vscode.window.showWarningMessage("Fallow: no active file to inspect.");
    return null;
  }
  const range = editor.document.getWordRangeAtPosition(editor.selection.active);
  const symbol = range ? editor.document.getText(range).trim() : "";
  if (!symbol) {
    void vscode.window.showWarningMessage(
      "Fallow: place the cursor on an exported symbol to inspect it.",
    );
    return null;
  }
  return runInspectActiveFile(context, outputChannel, symbol);
};

/**
 * Show the preview for a dry run that exited with code 2 but still has
 * eligible fixes. Return `null` when the report has no eligible fix, so the
 * caller keeps the error message.
 */
const showPartialDryRunPreview = async (
  root: string,
  err: unknown,
  message: string,
): Promise<FallowFixResult | null> => {
  const partial = parsePartialFixResult(err);
  if (!partial || !partial.fixes.some((fix) => !fix.skipped)) {
    return null;
  }
  const note = formatRecoverableSkipAdvice(partial) || message;
  await showDryRunPreview(root, partial, null, note);
  return partial;
};

/**
 * Show the result of an apply run. A run that applied no fix but skipped some
 * is a warning with the reason and the next step, so the user can act on it.
 */
const showApplySummary = (result: FallowFixResult): void => {
  const advice = zeroAppliedAdvice(result);
  if (advice) {
    void vscode.window.showWarningMessage(`Fallow: ${fixSummary(result)}. ${advice}`);
    return;
  }
  void vscode.window.showInformationMessage(`Fallow: ${fixSummary(result)}.`);
};

/** Capture the scope and policy once. Neither invocation may retry with fewer flags. */
const prepareFix = async (context: vscode.ExtensionContext, root: string) => {
  const { binary, version } = await resolveCliForRun(context);
  const production = getProductionOverride();
  const allowRemote = getAllowRemoteExtends();
  const preview = buildFixArgs(true, production, allowRemote, version);
  const apply = buildFixArgs(false, production, allowRemote, version);
  const scope: string[] = [];
  appendCommonScopeArgs(scope, {
    changedSince: getChangedSince(),
    workspace: resolveActiveWorkspaceScope(context),
    configPath: getResolvedConfigPath(root),
  });
  const skipped = appendTypeAwareArgs(scope, getTypeAwareSettings(), version);
  if (preview.skipped.length || skipped) {
    noteSkippedCapabilities(skipped ? [...preview.skipped, skipped] : preview.skipped, binary);
  }
  const environment = binary ? fallowChildEnvironment(binary, root) : undefined;
  return (stdin?: string) =>
    vscode.window.withProgress(
      {
        location: vscode.ProgressLocation.Notification,
        title: stdin === undefined ? "Fallow: Previewing fixes..." : "Fallow: Applying fixes...",
        cancellable: false,
      },
      () =>
        execFallow(binary, [...(stdin === undefined ? preview : apply).args, ...scope], root, {
          environment,
          stdin,
        }),
    );
};

/** Both commands review one preview. Only an apply attempt needs a refresh. */
export const runFix = async (
  context: vscode.ExtensionContext,
  dryRun: boolean,
  afterRun?: () => Promise<void>,
): Promise<FallowFixResult | null> => {
  const root = getWorkspaceRoot();
  if (!root) {
    void vscode.window.showWarningMessage("Fallow: no workspace folder open.");
    return null;
  }

  let applying = false;
  try {
    const execute = await prepareFix(context, root);
    const raw = await execute();
    const preview = JSON.parse(raw) as FallowFixResult;
    if (!(await showDryRunPreview(root, preview, raw))) {
      return dryRun ? preview : null;
    }
    if (hasUnsavedFiles(root)) {
      return null;
    }
    applying = true;
    const result = JSON.parse(await execute(raw)) as FallowFixResult;
    showApplySummary(result);
    return result;
  } catch (err) {
    const message =
      err instanceof FallowExecError
        ? describeAnalysisFailure(err.stdout, err.message)
        : err instanceof Error
          ? err.message
          : String(err);
    const partial = applying ? null : await showPartialDryRunPreview(root, err, message);
    if (partial) {
      return dryRun ? partial : null;
    }
    const next = applying ? " Run Preview Fixes again before retrying." : "";
    void vscode.window.showErrorMessage(
      `Fallow fix failed: ${message}${partialFixSummary(err)}${next}`,
    );
    return null;
  } finally {
    if (applying) await afterRun?.();
  }
};

export const applyFixes = async (
  context: vscode.ExtensionContext,
  refresh: () => Promise<void>,
): Promise<void> => {
  await runFix(context, false, refresh);
};

/**
 * Whether the per-session "no workspace folder" warning has already been shown
 * for the Health view. The Health view re-spawns on every reveal until it
 * latches a completed run, so without this gate a workspace-less window would
 * repeat the same toast on every re-reveal (#902).
 */
let healthNoWorkspaceWarned = false;

/** Test-only: reset the once-per-session no-workspace gate. */
export const resetHealthNoWorkspaceWarning = (): void => {
  healthNoWorkspaceWarned = false;
};

/** The settings and scope that one `fallow health` run forwards to the CLI. */
const readHealthInputs = (
  context: vscode.ExtensionContext,
): Omit<HealthArgsOptions, "cliVersion"> => {
  // When the inline breakdown is on, fetch a larger top-N so files outside
  // the tree's top-N still get decorated; the tree slices back to
  // `getHealthTopFindings()` for display.
  const breakdownEnabled = getComplexityBreakdownEnabled();
  const topFindings = breakdownEnabled
    ? Math.max(getHealthTopFindings(), getComplexityDecorationCap())
    : getHealthTopFindings();

  return {
    hotspots: getHealthHotspots(),
    topFindings,
    configPath: getResolvedConfigPath(),
    changedSince: getChangedSince(),
    production: getProductionOverride(),
    workspace: resolveActiveWorkspaceScope(context),
    complexityBreakdown: breakdownEnabled,
    allowRemoteExtends: getAllowRemoteExtends(),
    typeAware: getTypeAwareSettings(),
  };
};

/**
 * One string for all inputs of a `fallow health` run. The Health view loads
 * again when this value changes. It reads the same values as the run, so a
 * new argument cannot be absent from the key.
 */
export const healthInputKey = (context: vscode.ExtensionContext): string =>
  JSON.stringify([getWorkspaceRoot(), readHealthInputs(context)]);

/**
 * Run a standalone `fallow health` analysis for the Health view. This is a
 * separate spawn from {@link runAnalysis}, fired lazily only when the Health
 * view is first revealed, so it never slows the latency-critical combined run
 * (which keeps `--skip-analyses health`). The hotspot section follows
 * `fallow.health.hotspots`; refactoring targets still read git history when
 * that section is hidden.
 *
 * Reuses the same binary resolution and spawn primitive as the combined run.
 * `execFallow` already tolerates exit 0/1 (health exits 1 when findings exist)
 * and rejects only on signal or other non-zero codes.
 *
 * Returns null for the non-retryable outcomes (no workspace, empty output, or a
 * resolved CLI that predates `fallow health`), so the caller latches the run as
 * complete and does not re-spawn or re-toast on the next reveal. A genuine
 * transient failure (spawn/parse error) is rethrown so the caller can reset its
 * latch and retry on a later reveal (#902).
 */
export const runHealthAnalysis = async (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
): Promise<HealthOutput | null> => {
  const root = getWorkspaceRoot();
  if (!root) {
    // Non-retryable until a folder is opened; warn once so re-reveals stay
    // quiet rather than repeating the toast on every Health-view visibility.
    if (!healthNoWorkspaceWarned) {
      healthNoWorkspaceWarned = true;
      void vscode.window.showWarningMessage("Fallow: no workspace folder open.");
    }
    return null;
  }

  try {
    const { binary, version: cliVersion } = await resolveCliForRun(context, outputChannel);
    const { args, skipped } = buildHealthArgs({ ...readHealthInputs(context), cliVersion });

    noteSkippedCapabilities(skipped, binary, outputChannel);
    const output = await execFallowTolerant(args, root, binary, outputChannel);

    if (output.trim().length === 0) {
      // A successful exit with empty stdout means there was nothing to report.
      return null;
    }

    return parseReport(output) as HealthOutput;
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);

    // An older CLI without the `health` subcommand is a known, non-retryable
    // state (mirrors runSecurityAnalysis): warn once with an actionable
    // message and render an empty view, rather than re-spawning on every
    // reveal or surfacing a raw clap stderr blob as an error.
    if (parseUnknownHealthSubcommand(message)) {
      outputChannel?.appendLine(
        `Fallow: the resolved CLI does not support \`fallow health\`. ${message}`,
      );
      void vscode.window.showWarningMessage(
        "Fallow: update the fallow CLI to analyze project health.",
      );
      return null;
    }

    // Genuine transient failure: surface it and rethrow so the caller resets
    // its latch and a later reveal retries.
    void vscode.window.showErrorMessage(`Fallow health analysis failed: ${message}`);
    throw err;
  }
};

/**
 * Outcome of a `fallow security` scan. The discriminant separates a genuinely
 * completed scan (which may legitimately have zero findings) from a scan that
 * never produced a verdict (no workspace, older CLI, or a transient failure).
 * The caller needs that distinction so it only paints the "No security
 * candidates found" all-clear after a real scan, never after a failure (#903).
 *
 * - `{ ok: true, data: SecurityOutput }`: scan ran, findings present.
 * - `{ ok: true, data: null }`: scan ran, genuinely nothing to report.
 * - `{ ok: false, retryable: false }`: non-retryable (no workspace, older CLI);
 *   the latch should hold so a re-reveal does not re-warn.
 * - `{ ok: false, retryable: true }`: transient failure; the latch should reset
 *   so a later reveal retries.
 */
type SecurityScanResult =
  | { readonly ok: true; readonly data: SecurityOutput | null }
  | { readonly ok: false; readonly retryable: boolean };

/** The settings and scope that one `fallow security` run forwards to the CLI. */
const readSecurityInputs = (context: vscode.ExtensionContext): SecurityArgsOptions => ({
  configPath: getResolvedConfigPath(),
  changedSince: getChangedSince(),
  workspace: resolveActiveWorkspaceScope(context),
});

/** One string for all inputs of a `fallow security` run. See {@link healthInputKey}. */
export const securityInputKey = (context: vscode.ExtensionContext): string =>
  JSON.stringify([getWorkspaceRoot(), readSecurityInputs(context)]);

/**
 * Run `fallow security --format json` and parse its `SecurityOutput` envelope.
 * This is a SEPARATE, independent process from the combined sidebar analysis
 * (security findings are `#[serde(skip)]` on `AnalysisResults` and never appear
 * under bare `fallow`), so the dead-code / duplication sidebar latency path is
 * untouched (#902).
 *
 * Findings are UNVERIFIED candidates, not confirmed vulnerabilities; the caller
 * frames them as such in every surface (#903). A resolved CLI that predates the
 * `security` subcommand degrades to a one-line "update fallow" warning and a
 * non-retryable failure result, rather than surfacing a raw clap stderr blob.
 * Returns a {@link SecurityScanResult} so the caller can tell a clean scan apart
 * from a failed one and avoid painting a false all-clear.
 */
export const runSecurityAnalysis = async (
  context: vscode.ExtensionContext,
  outputChannel?: vscode.OutputChannel,
): Promise<SecurityScanResult> => {
  const root = getWorkspaceRoot();
  if (!root) {
    void vscode.window.showWarningMessage("Fallow: no workspace folder open.");
    return { ok: false, retryable: false };
  }

  try {
    const { binary } = await resolveCliForRun(context, outputChannel);
    const args = buildSecurityArgs(readSecurityInputs(context));

    const output = await execFallow(binary, args, root);
    if (output.trim().length === 0) {
      return { ok: true, data: null };
    }

    return { ok: true, data: parseReport(output) as SecurityOutput };
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);

    // An older CLI without the `security` subcommand is a known, non-retryable
    // state: warn once with an actionable message and leave the actionable
    // enable/scan welcome in place, rather than surfacing a raw stderr blob or
    // a false "all-clear".
    if (parseUnknownSubcommand(message)) {
      outputChannel?.appendLine(
        `Fallow: the resolved CLI does not support security candidates. ${message}`,
      );
      void vscode.window.showWarningMessage(
        "Fallow: update the fallow CLI to scan for security candidates.",
      );
      return { ok: false, retryable: false };
    }

    void vscode.window.showErrorMessage(`Fallow security scan failed: ${message}`);
    return { ok: false, retryable: true };
  }
};
