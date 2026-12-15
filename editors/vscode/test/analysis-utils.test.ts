import { describe, expect, it } from "vitest";
import {
  buildAnalysisArgs,
  buildCleanAnalysisSummary,
  countCheckFindings,
  countDuplicationGroups,
  describeAnalysisFailure,
  parseUnexpectedArgument,
  planDegradation,
  stripArgument,
} from "../src/analysis-utils.js";
import { compareVersions } from "../src/cli-args-utils.js";
import type { FallowCheckResult, FallowDuplicationResult } from "../src/types.js";
import { emptyCheck } from "./checkFixtures.js";

const baseOptions = {
  // `undefined` is the "auto"/defer state: no production flag is forwarded.
  production: undefined as boolean | undefined,
  changedSince: "",
  packageBaselines: true,
  workspace: "",
  configPath: "",
  allowRemoteExtends: false,
  duplicationMode: undefined,
  duplicationNear: undefined,
  duplicationThreshold: undefined,
  duplicationMinTokens: undefined,
  duplicationMinLines: undefined,
  minOccurrences: undefined,
  duplicationSkipLocal: undefined,
  duplicationCrossLanguage: undefined,
  duplicationIgnoreImports: undefined,
  duplicationIgnoreSymlinks: undefined,
  cliVersion: null,
};

const duplicationResult = (
  cloneGroups: number,
  totalFiles: number,
  duplicationPercentage: number,
): FallowDuplicationResult => ({
  clone_groups: [],
  summary: { by_rule: { "code-duplication": cloneGroups }, total_findings: cloneGroups },
  near_clone_groups: [],
  clone_families: [],
  stats: {
    total_files: totalFiles,
    files_with_clones: cloneGroups > 0 ? 1 : 0,
    total_lines: 100,
    duplicated_lines: duplicationPercentage > 0 ? 10 : 0,
    total_tokens: 1000,
    duplicated_tokens: duplicationPercentage > 0 ? 100 : 0,
    clone_groups: cloneGroups,
    clone_families: cloneGroups > 0 ? 1 : 0,
    clone_instances: cloneGroups * 2,
    duplication_percentage: duplicationPercentage,
    clone_groups_below_min_occurrences: 0,
  },
});

describe("buildAnalysisArgs", () => {
  it("uses project duplication settings with the v4 combined command", () => {
    const result = buildAnalysisArgs({
      ...baseOptions,
      cliVersion: "4.0.0",
      duplicationMode: "exact",
      duplicationIgnoreImports: false,
    });
    expect(result.args).toEqual(buildAnalysisArgs(baseOptions).args);
    expect(result.needsDuplicationConfig).toBe(true);
  });

  it("sidebar argv includes --allow-remote-extends when the setting is on", () => {
    expect(buildAnalysisArgs(baseOptions).args).not.toContain("--allow-remote-extends");
    const { args, skipped } = buildAnalysisArgs({ ...baseOptions, allowRemoteExtends: true });
    expect(args).toContain("--allow-remote-extends");
    expect(skipped).toEqual([]);
  });

  it("skips --allow-remote-extends on a CLI that predates it", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      allowRemoteExtends: true,
      cliVersion: "3.4.1",
    });
    expect(args).not.toContain("--allow-remote-extends");
    expect(skipped).toEqual([
      { flag: "--allow-remote-extends", requires: "3.4.2", cliVersion: "3.4.1" },
    ]);
  });

  it("forwards --no-package-baselines only when the setting is off", () => {
    expect(buildAnalysisArgs(baseOptions).args).not.toContain("--no-package-baselines");
    const { args, skipped } = buildAnalysisArgs({ ...baseOptions, packageBaselines: false });
    expect(args).toContain("--no-package-baselines");
    expect(skipped).toEqual([]);
  });

  it("skips --no-package-baselines on a CLI that predates it", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      packageBaselines: false,
      cliVersion: "3.30.0",
    });
    expect(args).not.toContain("--no-package-baselines");
    expect(skipped).toEqual([
      { flag: "--no-package-baselines", requires: "3.31.0", cliVersion: "3.30.0" },
    ]);
  });

  it.each(["3.58.0", "3.59.0", "4.0.0"])("uses the analysis list with CLI %s", (cliVersion) => {
    const { args } = buildAnalysisArgs({ ...baseOptions, cliVersion });
    expect(args.slice(-2)).toEqual(["--skip-analyses", "health"]);
  });

  it("does not emit duplication overrides when VS Code settings are unconfigured", () => {
    expect(buildAnalysisArgs(baseOptions)).toEqual({
      args: ["--format", "json", "--quiet", "--skip-analyses", "health"],
      skipped: [],
    });
  });

  it("forwards every configured duplication knob when enabled", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      duplicationMode: "mild",
      duplicationNear: true,
      duplicationThreshold: 0,
      duplicationMinTokens: 80,
      duplicationMinLines: 8,
      minOccurrences: 3,
      duplicationSkipLocal: true,
      duplicationCrossLanguage: true,
      duplicationIgnoreImports: true,
      cliVersion: "3.15.0",
    });

    expect(args).toEqual([
      "--format",
      "json",
      "--quiet",
      "--skip-analyses",
      "health",
      "--dupes-mode",
      "mild",
      "--dupes-near",
      "--dupes-threshold",
      "0",
      "--dupes-min-tokens",
      "80",
      "--dupes-min-lines",
      "8",
      "--dupes-min-occurrences",
      "3",
      "--dupes-skip-local",
      "--dupes-cross-language",
      "--dupes-ignore-imports",
    ]);
    expect(skipped).toEqual([]);
  });

  it("omits near detection for older CLI versions", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      duplicationNear: true,
      cliVersion: "3.14.0",
    });

    expect(args).not.toContain("--dupes-near");
    expect(skipped).toEqual([{ flag: "--dupes-near", requires: "3.15.0", cliVersion: "3.14.0" }]);
  });

  it("forwards --dupes-no-ignore-imports when the user opts out (false) on a new CLI", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      duplicationIgnoreImports: false,
      cliVersion: "2.96.0",
    });
    expect(args).toContain("--dupes-no-ignore-imports");
    expect(args).not.toContain("--dupes-ignore-imports");
    expect(skipped).toEqual([]);
  });

  it("skips --dupes-no-ignore-imports on an older CLI (default was already count-imports)", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      duplicationIgnoreImports: false,
      cliVersion: "2.95.0",
    });
    expect(args).not.toContain("--dupes-no-ignore-imports");
    expect(skipped.some((s) => s.flag === "--dupes-no-ignore-imports")).toBe(true);
  });

  it("forwards --dupes-ignore-symlinks when the setting is true", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      duplicationIgnoreSymlinks: true,
      cliVersion: "3.32.0",
    });
    expect(args).toContain("--dupes-ignore-symlinks");
    expect(args).not.toContain("--dupes-no-ignore-symlinks");
    expect(skipped).toEqual([]);
  });

  it("forwards --dupes-no-ignore-symlinks when the user opts out (false)", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      duplicationIgnoreSymlinks: false,
      cliVersion: "3.32.0",
    });
    expect(args).toContain("--dupes-no-ignore-symlinks");
    expect(args).not.toContain("--dupes-ignore-symlinks");
    expect(skipped).toEqual([]);
  });

  it("skips the symlink flags on a CLI without symlink support", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      duplicationIgnoreSymlinks: true,
      cliVersion: "3.31.0",
    });
    expect(args).not.toContain("--dupes-ignore-symlinks");
    expect(skipped).toEqual([
      { flag: "--dupes-ignore-symlinks", requires: "3.32.0", cliVersion: "3.31.0" },
    ]);
  });

  it("forwards --dupes-min-occurrences at the floor when explicitly configured", () => {
    const { args, skipped } = buildAnalysisArgs({ ...baseOptions, minOccurrences: 2 });
    expect(args[args.indexOf("--dupes-min-occurrences") + 1]).toBe("2");
    expect(skipped).toEqual([]);
  });

  it("omits --dupes-min-occurrences and records the skip when the CLI predates it", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      duplicationMinTokens: 50,
      duplicationMinLines: 5,
      minOccurrences: 5,
      duplicationSkipLocal: true,
      cliVersion: "2.87.0",
    });
    expect(args).not.toContain("--dupes-min-tokens");
    expect(args).not.toContain("--dupes-min-lines");
    expect(args).not.toContain("--dupes-min-occurrences");
    expect(args).not.toContain("--dupes-skip-local");
    expect(skipped).toEqual([
      { flag: "--dupes-min-tokens", requires: "2.88.3", cliVersion: "2.87.0" },
      { flag: "--dupes-min-lines", requires: "2.88.3", cliVersion: "2.87.0" },
      { flag: "--dupes-min-occurrences", requires: "2.88.0", cliVersion: "2.87.0" },
      { flag: "--dupes-skip-local", requires: "2.88.3", cliVersion: "2.87.0" },
    ]);
  });

  it("appends production, changed-since, and config flags when set", () => {
    const { args } = buildAnalysisArgs({
      ...baseOptions,
      production: true,
      changedSince: "main",
      configPath: "/abs/.fallowrc.json",
    });
    expect(args).toContain("--production");
    expect(args[args.indexOf("--changed-since") + 1]).toBe("main");
    expect(args[args.indexOf("--config") + 1]).toBe("/abs/.fallowrc.json");
  });

  it("forwards --no-production to force production off (#1055)", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      production: false,
      cliVersion: "2.90.0",
    });
    expect(args).toContain("--no-production");
    expect(args).not.toContain("--production");
    expect(skipped).toEqual([]);
  });

  it("omits --no-production and reports the skip when the resolved CLI is too old", () => {
    const { args, skipped } = buildAnalysisArgs({
      ...baseOptions,
      production: false,
      cliVersion: "2.89.0",
    });
    expect(args).not.toContain("--no-production");
    expect(skipped).toEqual([
      { flag: "--no-production", requires: "2.90.0", cliVersion: "2.89.0" },
    ]);
  });

  it("forwards type-aware arguments at the v3.9.2 compatibility floor", () => {
    const result = buildAnalysisArgs({
      ...baseOptions,
      cliVersion: "3.9.2",
      typeAware: {
        enabled: true,
        projects: ["tsconfig.app.json"],
        require: "complete",
      },
    });

    expect(result.args).toContain("--type-aware");
    expect(result.args[result.args.indexOf("--type-aware-project") + 1]).toBe("tsconfig.app.json");
    expect(result.args[result.args.indexOf("--type-aware-require") + 1]).toBe("complete");
    expect(result.skipped).toEqual([]);
  });

  it("omits type-aware arguments as one capability for v3.9.1", () => {
    const result = buildAnalysisArgs({
      ...baseOptions,
      cliVersion: "3.9.1",
      typeAware: {
        enabled: true,
        projects: ["tsconfig.app.json"],
        require: "complete",
      },
    });

    expect(result.args).not.toContain("--type-aware");
    expect(result.args).not.toContain("--type-aware-project");
    expect(result.args).not.toContain("--type-aware-require");
    expect(result.skipped).toEqual([
      { flag: "--type-aware", requires: "3.9.2", cliVersion: "3.9.1" },
    ]);
  });
});

describe("buildCleanAnalysisSummary", () => {
  it("summarizes a clean dead-code and duplication run without claiming non-JS languages", () => {
    const summary = buildCleanAnalysisSummary(emptyCheck(), duplicationResult(0, 63, 0));

    expect(summary.notification).toBe(
      "Fallow: no findings found in analyzed JS/TS files (63 analyzed JS/TS files).",
    );
    expect(summary.outputLines).toEqual([
      "Fallow analysis summary:",
      "- Dead code: no findings found in analyzed JS/TS files.",
      "- Duplication: no duplicate-code groups found across 63 analyzed JS/TS files (0% duplicated lines).",
    ]);
  });

  it("does not imply duplication passed when duplication output is unavailable", () => {
    const summary = buildCleanAnalysisSummary(emptyCheck(), null);

    expect(summary.notification).toBe(
      "Fallow: no dead-code findings found in analyzed JS/TS files. Duplication summary unavailable.",
    );
    expect(summary.outputLines).toContain("- Duplication: summary unavailable.");
  });

  it("does not imply dead-code analysis passed when check output is unavailable", () => {
    const summary = buildCleanAnalysisSummary(null, null);

    expect(summary.notification).toBe(
      "Fallow: analysis completed, but no dead-code summary was available.",
    );
    expect(summary.outputLines).toContain("- Dead code: summary unavailable.");
  });
});

describe("countCheckFindings", () => {
  it("returns zero without a check result", () => {
    expect(countCheckFindings(null)).toBe(0);
  });

  it("counts arrays that an older CLI omits as zero", () => {
    const check = {
      ...emptyCheck(),
      unused_files: [{}],
      unused_exports: [{}, {}],
      private_type_leaks: undefined,
      unused_optional_dependencies: undefined,
    } as unknown as FallowCheckResult;

    expect(countCheckFindings(check)).toBe(3);
  });

  it("does not count advisory arrays", () => {
    const check = {
      ...emptyCheck(),
      unused_types: [{}],
      prop_drilling_chains: [{}],
      thin_wrappers: [{}],
      duplicate_prop_shapes: [{}],
    } as unknown as FallowCheckResult;

    expect(countCheckFindings(check)).toBe(1);
  });
});

describe("countDuplicationGroups", () => {
  it("uses duplication stats for duplicate-group notification routing", () => {
    expect(countDuplicationGroups(duplicationResult(2, 5, 12.5))).toBe(2);
    expect(countDuplicationGroups(null)).toBe(0);
  });
});

describe("compareVersions", () => {
  it("orders by major, minor, then patch", () => {
    expect(compareVersions("2.88.0", "2.87.9")).toBeGreaterThan(0);
    expect(compareVersions("2.87.0", "2.88.0")).toBeLessThan(0);
    expect(compareVersions("2.88.0", "2.88.0")).toBe(0);
    expect(compareVersions("10.0.0", "9.99.99")).toBeGreaterThan(0);
  });

  it("treats missing segments as zero and ignores pre-release suffixes", () => {
    expect(compareVersions("2.88", "2.88.0")).toBe(0);
    expect(compareVersions("2.88.0-beta", "2.88.0")).toBe(0);
  });
});

describe("parseUnexpectedArgument", () => {
  it("extracts the offending long flag from a modern clap error", () => {
    expect(
      parseUnexpectedArgument(
        "error: unexpected argument '--dupes-min-occurrences' found tip: a similar argument exists",
      ),
    ).toBe("--dupes-min-occurrences");
  });

  it("extracts the flag from legacy clap 3.x / early-4.x wording", () => {
    expect(
      parseUnexpectedArgument(
        "error: Found argument '--dupes-min-occurrences' which wasn't expected, or isn't valid in this context",
      ),
    ).toBe("--dupes-min-occurrences");
  });

  it("returns null for unrelated failures", () => {
    expect(parseUnexpectedArgument("fallow exited with code 101: panic")).toBeNull();
  });

  it("ignores a positional unexpected argument that is not a flag", () => {
    expect(parseUnexpectedArgument("unexpected argument 'foo' found")).toBeNull();
  });
});

describe("stripArgument", () => {
  it("drops a space-separated flag and its value", () => {
    expect(
      stripArgument(
        ["--format", "json", "--dupes-min-occurrences", "3", "--quiet"],
        "--dupes-min-occurrences",
      ),
    ).toEqual(["--format", "json", "--quiet"]);
  });

  it("drops an --flag=value spelling", () => {
    expect(
      stripArgument(["--format", "json", "--dupes-min-occurrences=3"], "--dupes-min-occurrences"),
    ).toEqual(["--format", "json"]);
  });

  it("does not consume a following flag as a value", () => {
    expect(stripArgument(["--production", "--quiet"], "--production")).toEqual(["--quiet"]);
  });

  it("returns an equal-length vector when the flag is absent", () => {
    const args = ["--format", "json", "--quiet"];
    expect(stripArgument(args, "--missing")).toEqual(args);
  });
});

describe("planDegradation", () => {
  const argv = ["--format", "json", "--quiet", "--skip-analyses", "health", "--dupes-min-occurrences", "3"];

  it("retries with a known version-gated flag stripped (modern wording)", () => {
    const plan = planDegradation("unexpected argument '--dupes-min-occurrences' found", argv);
    expect(plan).toEqual({
      kind: "retry",
      dropped: "--dupes-min-occurrences",
      args: ["--format", "json", "--quiet", "--skip-analyses", "health"],
    });
  });

  it("retries an audit run with --worsened and its value stripped for older CLIs", () => {
    const plan = planDegradation("unexpected argument '--worsened' found", [
      "audit",
      "--format",
      "json",
      "--quiet",
      "--worsened",
      "error",
    ]);
    expect(plan).toEqual({
      kind: "retry",
      dropped: "--worsened",
      args: ["audit", "--format", "json", "--quiet"],
    });
  });

  it("drops the complete type-aware flag group in one retry", () => {
    const plan = planDegradation("unexpected argument '--type-aware' found", [
      "audit",
      "--format",
      "json",
      "--type-coupling",
      "--type-aware",
      "--type-aware-project",
      "tsconfig.json",
      "--type-aware-require",
      "complete",
    ]);
    expect(plan).toEqual({
      kind: "retry",
      dropped: "type-aware flags",
      args: ["audit", "--format", "json"],
    });
  });

  it("rethrows when the offending flag is not on the version-gated allowlist", () => {
    // A flag the extension did not intend to be auto-stripped must stay loud, so
    // a real bug or corrupt binary is not silently masked.
    expect(planDegradation("unexpected argument '--dupes-mode' found", argv)).toEqual({
      kind: "rethrow",
    });
  });

  it("rethrows when the gated flag is named but not actually present in argv", () => {
    expect(
      planDegradation("unexpected argument '--dupes-min-occurrences' found", ["--format", "json"]),
    ).toEqual({ kind: "rethrow" });
  });
});

describe("describeAnalysisFailure", () => {
  it("recovers the CLI message from the stdout error envelope", () => {
    const stdout = JSON.stringify({
      error: true,
      message: "Type-aware analysis failed: semantic companion timed out after 120s",
      exit_code: 2,
    });

    expect(describeAnalysisFailure(stdout, "fallow exited with code 2")).toBe(
      "Type-aware analysis failed: semantic companion timed out after 120s",
    );
  });

  it("falls back when stdout is not a structured error envelope", () => {
    expect(describeAnalysisFailure('{"check":{}}', "fallow exited with code 2")).toBe(
      "fallow exited with code 2",
    );
    expect(describeAnalysisFailure("not json at all", "fallow exited with code 2")).toBe(
      "fallow exited with code 2",
    );
  });
});
