import { describe, expect, it } from "vitest";
import {
  buildAnalysisArgs,
  buildCleanAnalysisSummary,
  countCheckFindings,
  countDuplicationGroups,
  describeAnalysisFailure,
} from "../src/analysis-utils.js";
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
      duplicationMode: "exact",
      duplicationIgnoreImports: false,
    });
    expect(result.args).toEqual(buildAnalysisArgs(baseOptions).args);
    expect(result.needsDuplicationConfig).toBe(true);
  });

  it("sidebar argv includes --allow-remote-extends when the setting is on", () => {
    expect(buildAnalysisArgs(baseOptions).args).not.toContain("--allow-remote-extends");
    const { args } = buildAnalysisArgs({ ...baseOptions, allowRemoteExtends: true });
    expect(args).toContain("--allow-remote-extends");
  });


  it("forwards --no-package-baselines only when the setting is off", () => {
    expect(buildAnalysisArgs(baseOptions).args).not.toContain("--no-package-baselines");
    const { args } = buildAnalysisArgs({ ...baseOptions, packageBaselines: false });
    expect(args).toContain("--no-package-baselines");
  });


  it("does not emit duplication overrides when VS Code settings are unconfigured", () => {
    expect(buildAnalysisArgs(baseOptions)).toEqual({
      args: ["--format", "json", "--quiet", "--skip-analyses", "health"],
      needsDuplicationConfig: false,
    });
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
    const { args } = buildAnalysisArgs({
      ...baseOptions,
      production: false,
    });
    expect(args).toContain("--no-production");
    expect(args).not.toContain("--production");
  });


  it("forwards type-aware arguments", () => {
    const result = buildAnalysisArgs({
      ...baseOptions,
      typeAware: {
        enabled: true,
        projects: ["tsconfig.app.json"],
        require: "complete",
      },
    });

    expect(result.args).toContain("--type-aware");
    expect(result.args[result.args.indexOf("--type-aware-project") + 1]).toBe("tsconfig.app.json");
    expect(result.args[result.args.indexOf("--type-aware-require") + 1]).toBe("complete");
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
