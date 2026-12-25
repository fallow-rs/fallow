export const RESTART_CONFIG_KEYS = [
  "fallow.lspPath",
  "fallow.configPath",
  "fallow.allowRemoteExtends",
  "fallow.codeConfig",
  "fallow.trace.server",
  "fallow.rules",
  // `getRules` reads this v3 setting when `fallow.rules` is not set.
  "fallow.issueTypes",
  "fallow.changedSince",
  "fallow.packageBaselines",
  "fallow.duplication",
  "fallow.typeAware",
  // `fallow.production` is forwarded to the LSP via initializationOptions, which
  // the server only reads at startup, so a change must restart it (issue #1055).
  "fallow.production",
  // Recheck PATH and the managed installation when download policy changes.
  "fallow.autoDownload",
] as const;

export const REANALYSIS_CONFIG_KEYS = [
  "fallow.configPath",
  "fallow.allowRemoteExtends",
  "fallow.codeConfig",
  "fallow.production",
  "fallow.duplication",
  "fallow.rules",
  "fallow.issueTypes",
  "fallow.changedSince",
  "fallow.packageBaselines",
  "fallow.typeAware",
  // A pinned workspace-scope change re-runs the dead-code/duplication sidebar + status
  // bar so they reflect the new scope. Deliberately NOT in RESTART_CONFIG_KEYS:
  // the LSP is not workspace-scoped, so a workspace change must not restart it.
  "fallow.workspace",
] as const;

// Health settings change how the extension renders health data: the context
// key, the status bar and the complexity decorations. None of them restart the
// LSP. This list does not decide when the health spawn starts again:
// `healthInputKey` in commands.ts decides that. `fallow.health.inlineComplexity`
// and `fallow.complexity.afterText` are render-only and handled in extension.ts.
export const HEALTH_CONFIG_KEYS = [
  "fallow.health.enabled",
  "fallow.health.hotspots",
  "fallow.health.topFindings",
  "fallow.health.statusBar",
  // The inline complexity breakdown renders from the same health report.
  "fallow.complexity.breakdownEnabled",
  "fallow.complexity.decorationCap",
  "fallow.typeAware",
] as const;

export const DIAGNOSTIC_RENDER_CONFIG_KEYS = ["fallow.diagnostics.severity"] as const;

interface ConfigurationChangeLike {
  affectsConfiguration: (key: string) => boolean;
}

export const affectsAnyConfiguration = (
  event: ConfigurationChangeLike,
  keys: readonly string[],
): boolean => keys.some((key) => event.affectsConfiguration(key));
