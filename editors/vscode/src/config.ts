import * as path from "node:path";
// VS Code injects this module into the extension host at runtime.
// fallow-ignore-next-line unlisted-dependency
import * as vscode from "vscode";
import { clampMinLines, clampMinOccurrences } from "./duplication-utils.js";
import type {
  AuditGate,
  AuditWorsened,
  DiagnosticSeveritySetting,
  DuplicationMode,
  RuleConfig,
  TraceLevel,
} from "./types.js";
import { getDiagnosticCategories } from "./diagnosticFilter.js";
import { RULE_DEFAULTS } from "./generated/rules.js";
import { legacyRuleEntries, ruleEntries, warnLegacyIssueTypes } from "./legacyIssueTypes.js";

const SECTION = "fallow";

const getMachineConfig = (): vscode.WorkspaceConfiguration =>
  vscode.workspace.getConfiguration(SECTION);

const getConfig = (
  resource: vscode.Uri | undefined = vscode.workspace.workspaceFolders?.[0]?.uri,
): vscode.WorkspaceConfiguration => vscode.workspace.getConfiguration(SECTION, resource);

const getConfiguredValue = <T>(key: string, resource?: vscode.Uri): T | undefined => {
  const inspected = getConfig(resource).inspect<T>(key);
  return (
    inspected?.workspaceFolderLanguageValue ??
    inspected?.workspaceLanguageValue ??
    inspected?.globalLanguageValue ??
    inspected?.workspaceFolderValue ??
    inspected?.workspaceValue ??
    inspected?.globalValue
  );
};

export const getLspPath = (): string => {
  const inspected = getMachineConfig().inspect<string>("lspPath");
  return typeof inspected?.globalValue === "string" ? inspected.globalValue : "";
};

export const getAllowRemoteExtendsSetting = (): boolean =>
  getMachineConfig().inspect<boolean>("allowRemoteExtends")?.globalValue === true;

export const getAllowRemoteExtends = (): boolean =>
  vscode.workspace.isTrusted === true && getAllowRemoteExtendsSetting();

export type CodeConfigTrust = "allow" | "deny";

export const getCodeConfigSetting = (): CodeConfigTrust =>
  getMachineConfig().inspect<string>("codeConfig")?.globalValue === "allow" ? "allow" : "deny";

export const getCodeConfigTrust = (): CodeConfigTrust =>
  vscode.workspace.isTrusted === true && getCodeConfigSetting() === "allow" ? "allow" : "deny";

type TypeAwareRequireSetting = "best-effort" | "complete";

export interface TypeAwareSettings {
  readonly enabled: boolean;
  readonly projects: readonly string[];
  readonly require: TypeAwareRequireSetting;
}

export const getTypeAwareSettings = (resource?: vscode.Uri): TypeAwareSettings => ({
  enabled: getConfig(resource).get<boolean>("typeAware.enabled", false),
  projects: getConfig(resource)
    .get<readonly string[]>("typeAware.projects", [])
    .map((project) => project.trim())
    .filter((project) => project.length > 0),
  require: getConfig(resource).get<TypeAwareRequireSetting>("typeAware.require", "best-effort"),
});

/**
 * Wall clock in seconds allowed for one semantic sidecar request, forwarded as
 * `FALLOW_TYPE_AWARE_TIMEOUT_SECS`. `0` keeps the CLI default. A semantic query
 * scans the whole TypeScript program, so a very large program can need more
 * than the default, and the editor is the surface where that is least
 * discoverable.
 */
export const getTypeAwareTimeoutSeconds = (resource?: vscode.Uri): number => {
  const configured = getConfig(resource).get<number>("typeAware.timeoutSeconds", 0);
  return Number.isInteger(configured) && configured > 0 ? configured : 0;
};

const getConfigPath = (resource?: vscode.Uri): string =>
  getConfig(resource).get<string>("configPath", "").trim();

export const getResolvedConfigPath = (workspaceRootOverride?: string): string => {
  const resource = workspaceRootOverride ? vscode.Uri.file(workspaceRootOverride) : undefined;
  const configPath = getConfigPath(resource);
  if (!configPath || path.isAbsolute(configPath)) {
    return configPath;
  }

  const workspaceRoot = workspaceRootOverride ?? vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  return workspaceRoot ? path.resolve(workspaceRoot, configPath) : configPath;
};

export const getAutoDownload = (): boolean => getConfig().get<boolean>("autoDownload", true);

/**
 * The rules that the editor shows. An explicit `fallow.rules` setting wins as a
 * whole. Without it, a v3 `fallow.issueTypes` setting still applies, because the
 * extension can update before the user migrates the settings.
 */
export const getRules = (): RuleConfig => {
  const legacy = getConfig().get<unknown>("issueTypes");
  if (legacy !== undefined) {
    void warnLegacyIssueTypes();
  }
  const useLegacy = legacy !== undefined && getConfiguredValue<unknown>("rules") === undefined;
  const entries = useLegacy
    ? legacyRuleEntries(legacy)
    : ruleEntries(getConfig().get<unknown>("rules"));
  return { ...RULE_DEFAULTS, ...Object.fromEntries(entries) };
};

export const getDuplicationThresholdOverride = (): number | undefined =>
  getConfiguredValue<number>("duplication.threshold");

export const getDuplicationMinTokensOverride = (): number | undefined =>
  getConfiguredValue<number>("duplication.minTokens");

export const getDuplicationMinLinesOverride = (): number | undefined => {
  const value = getConfiguredValue<number>("duplication.minLines");
  return value === undefined ? undefined : clampMinLines(value);
};

const DUPLICATION_MODES: ReadonlySet<string> = new Set<DuplicationMode>([
  "exact",
  "structural",
  "loose",
]);

const REMOVED_DUPLICATION_MODE_REPLACEMENTS: ReadonlyMap<string, string> = new Map([
  ["strict", "`exact`"],
  ["mild", "`exact`"],
  [
    "weak",
    "`exact` with `duplication.normalization.ignoreStringValues: true` in your Fallow config",
  ],
  [
    "semantic",
    "`loose` (set `duplication.normalization.consistentIdentifiers: false` in your Fallow config to keep v3 matches)",
  ],
]);

const warnedRemovedDuplicationModes = new Set<string>();

const warnRemovedDuplicationMode = (mode: string, replacement: string): void => {
  if (warnedRemovedDuplicationModes.has(mode)) {
    return;
  }
  warnedRemovedDuplicationModes.add(mode);
  void vscode.window.showWarningMessage(
    `Fallow: \`fallow.duplication.mode\` value \`${mode}\` was removed in v4. Use ${replacement}.`,
  );
};

export const getDuplicationModeOverride = (): DuplicationMode | undefined => {
  const value = getConfiguredValue<unknown>("duplication.mode");
  if (typeof value !== "string") {
    return undefined;
  }
  if (DUPLICATION_MODES.has(value)) {
    return value as DuplicationMode;
  }
  const normalized = value.trim().toLowerCase();
  const replacement = REMOVED_DUPLICATION_MODE_REPLACEMENTS.get(normalized);
  if (replacement !== undefined) {
    warnRemovedDuplicationMode(normalized, replacement);
  }
  return undefined;
};

export const getDuplicationNearOverride = (): boolean | undefined =>
  getConfiguredValue<boolean>("duplication.near");

export const getDuplicationMinOccurrencesOverride = (): number | undefined => {
  const value = getConfiguredValue<number>("duplication.minOccurrences");
  return value === undefined ? undefined : clampMinOccurrences(value);
};

export const getDuplicationSkipLocalOverride = (): boolean | undefined =>
  getConfiguredValue<boolean>("duplication.skipLocal");

export const getDuplicationCrossLanguageOverride = (): boolean | undefined =>
  getConfiguredValue<boolean>("duplication.crossLanguage");

export const getDuplicationIgnoreImportsOverride = (): boolean | undefined =>
  getConfiguredValue<boolean>("duplication.ignoreImports");

export const getDuplicationIgnoreSymlinksOverride = (): boolean | undefined =>
  getConfiguredValue<boolean>("duplication.ignoreSymlinks");

/**
 * Resolve `fallow.production` to a production-mode override forwarded to BOTH
 * the CLI-driven sidebar AND the LSP so the two editor surfaces agree. `true`
 * (`"on"`) forces production on, `false` (`"off"`) forces it off, `undefined`
 * (`"auto"`, the default, or unset) defers to the project `.fallowrc.json`. Uses
 * the inspect-based override pattern (like the `duplication.*` getters) so an
 * unset editor value never overrides project config, and accepts a legacy
 * stored boolean (the pre-enum setting shape) as on/off (issue #1055).
 */
export const getProductionOverride = (resource?: vscode.Uri): boolean | undefined => {
  const value = getConfiguredValue<string | boolean>("production", resource);
  if (value === "on" || value === true) {
    return true;
  }
  if (value === "off" || value === false) {
    return false;
  }
  return undefined;
};

const getCoverageCapturePath = (): string =>
  getConfig().get<string>("coverage.capturePath", "").trim();

/**
 * Resolve `fallow.coverage.capturePath` to an absolute path against the
 * workspace root, mirroring `getResolvedConfigPath`. Empty when unset.
 */
export const getCoveragePath = (): string => {
  const capturePath = getCoverageCapturePath();
  if (!capturePath || path.isAbsolute(capturePath)) {
    return capturePath;
  }

  const workspaceRoot = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  return workspaceRoot ? path.resolve(workspaceRoot, capturePath) : capturePath;
};

/** `--top N` cap on hot paths and findings; `0` (default) means no cap. */
export const getCoverageTop = (): number => getConfig().get<number>("coverage.top", 0);

/**
 * Which findings affect the audit verdict. Mirrors `fallow audit --gate`:
 * `new-only` (default) fails on findings introduced by the current change set,
 * `all` fails on every finding in changed files.
 */
export const getAuditGate = (): AuditGate => getConfig().get<AuditGate>("audit.gate", "new-only");

/**
 * How a worsened complexity finding affects the audit verdict. Mirrors
 * `fallow audit --worsened`. `undefined` (`"auto"`, the default, or unset)
 * defers to `audit.worsened` in the project config. Uses the inspect-based
 * override pattern so an unset editor value never overrides project config.
 */
export const getAuditWorsened = (): AuditWorsened | undefined => {
  const value = getConfiguredValue<string>("audit.worsened");
  return value === "warn" || value === "error" || value === "off" ? value : undefined;
};

/**
 * Whether the Fallow status bar item shows the audit verdict. Default on; the
 * setting controls only the display, not the cost: no audit runs until the
 * user asks for one.
 */
export const getAuditEnabled = (): boolean =>
  getConfig().get<boolean>("audit.statusBar.enabled", true);

export const getDiagnosticSeverity = (): DiagnosticSeveritySetting => {
  const value = getConfig().get<string>("diagnostics.severity", "warning");
  return value === "information" || value === "hint" ? value : "warning";
};

export const getMutedDiagnosticCategories = (): ReadonlySet<string> => {
  const configured = getConfig().get<unknown>("diagnostics.mutedCategories", []);
  if (!Array.isArray(configured)) {
    return new Set();
  }

  const known = new Set(getDiagnosticCategories().map(({ code }) => code));
  const muted = new Set<string>();
  for (const value of configured) {
    if (typeof value === "string" && known.has(value)) {
      muted.add(value);
    }
  }
  return muted;
};

/**
 * Whether to re-run the audit on save of a JS/TS file. Default OFF so it cannot
 * regress idle latency; the command and the status bar menu are the primary entry
 * points.
 */
export const getAuditRunOnSave = (): boolean => getConfig().get<boolean>("audit.runOnSave", false);

export const getChangedSince = (): string => getConfig().get<string>("changedSince", "").trim();

/** `false` turns `workspaces.changedSince` off, as `--no-package-baselines` does. */
export const getPackageBaselines = (): boolean =>
  getConfig().get<boolean>("packageBaselines", true);

export const getHealthEnabled = (): boolean => getConfig().get<boolean>("health.enabled", true);

export const getHealthHotspots = (): boolean => getConfig().get<boolean>("health.hotspots", true);

export const getHealthTopFindings = (): number => {
  const value = getConfig().get<number>("health.topFindings", 20);
  return Number.isFinite(value) && value > 0 ? Math.floor(value) : 20;
};

export const getHealthStatusBar = (): boolean => getConfig().get<boolean>("health.statusBar", true);

export const getHealthInlineComplexity = (): boolean =>
  getConfig().get<boolean>("health.inlineComplexity", true);

/** Whether the inline complexity breakdown (per-line markers + hover) is shown. */
export const getComplexityBreakdownEnabled = (): boolean =>
  getConfig().get<boolean>("complexity.breakdownEnabled", true);

/**
 * Whether the inline `+N` after-text tier is rendered. When false the hover
 * still attaches, so a user can keep the quiet tier without the dense per-line
 * text. Inert unless `complexity.breakdownEnabled` is on.
 */
export const getComplexityAfterText = (): boolean =>
  getConfig().get<boolean>("complexity.afterText", false);

/**
 * How many top complexity findings to fetch for inline decorations when the
 * breakdown is enabled, decoupled from the tree's `health.topFindings` so an
 * open file outside the tree's top-N still gets decorated. The health spawn
 * requests `max(topFindings, decorationCap)`; the tree still displays only
 * `topFindings`.
 */
export const getComplexityDecorationCap = (): number => {
  const value = getConfig().get<number>("complexity.decorationCap", 200);
  return Number.isFinite(value) && value > 0 ? Math.floor(value) : 200;
};

/**
 * The pinned `fallow.workspace` setting (a monorepo package name). Empty =
 * whole project. A per-folder `workspaceState` override set via the picker
 * takes precedence over this; see `resolveWorkspaceScope`.
 */
export const getWorkspaceScope = (resource?: vscode.Uri): string =>
  getConfig(resource).get<string>("workspace", "").trim();

export const getTraceLevel = (): TraceLevel => getConfig().get<TraceLevel>("trace.server", "off");

/**
 * Whether the opt-in Security Candidates view is enabled. Off by default: no
 * `fallow security` process runs and no security view work happens until the
 * user turns this on AND opens the Security Candidates view (#902 latency
 * protection; #903 enable toggle).
 */
export const getSecurityEnabled = (): boolean =>
  getConfig().get<boolean>("security.enabled", false);

export const getLicenseShowStatusBar = (): boolean =>
  getConfig().get<boolean>("license.showStatusBar", true);

export const getLicenseRefreshOnStartup = (): boolean =>
  getConfig().get<boolean>("license.refreshOnStartup", false);

export const onConfigChange = (
  callback: (e: vscode.ConfigurationChangeEvent) => void,
): vscode.Disposable =>
  vscode.workspace.onDidChangeConfiguration((e) => {
    if (e.affectsConfiguration(SECTION)) {
      callback(e);
    }
  });
