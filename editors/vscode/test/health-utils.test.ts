import { describe, expect, it } from "vitest";
import {
  buildHealthArgs,
  formatComplexityOffense,
  formatHealthStatusPart,
  formatHotspotDescription,
  formatScoreLabel,
  topPenalties,
} from "../src/health-utils.js";
import type { HealthReport, HealthScorePenalties } from "../src/types.js";

const baseArgs = {
  hotspots: false,
  topFindings: 20,
  configPath: "",
  changedSince: "",
  production: false,
  allowRemoteExtends: false,
};

const healthArgs = (options: Parameters<typeof buildHealthArgs>[0] = baseArgs): string[] =>
  buildHealthArgs(options);

describe("buildHealthArgs", () => {
  it("includes --allow-remote-extends when the setting is on", () => {
    expect(healthArgs()).not.toContain("--allow-remote-extends");
    const args = buildHealthArgs({ ...baseArgs, allowRemoteExtends: true });
    expect(args).toContain("--allow-remote-extends");
  });


  it("always requests the cheap health sections and never --skip-analyses", () => {
    const args = healthArgs();
    expect(args).toEqual([
      "health",
      "--format",
      "json",
      "--quiet",
      "--score",
      "--complexity",
      "--targets",
      "--top",
      "20",
    ]);
    expect(args).not.toContain("--skip-analyses");
    expect(args).not.toContain("--hotspots");
  });

  it("forwards --config, --changed-since, and --production only when set", () => {
    const none = healthArgs();
    expect(none).not.toContain("--config");
    expect(none).not.toContain("--changed-since");
    expect(none).not.toContain("--production");

    const all = healthArgs({
      ...baseArgs,
      hotspots: true,
      configPath: "/repo/.fallowrc.json",
      changedSince: "main",
      production: true,
    });
    expect(all).toEqual([
      "health",
      "--format",
      "json",
      "--quiet",
      "--score",
      "--complexity",
      "--targets",
      "--hotspots",
      "--top",
      "20",
      "--production",
      "--changed-since",
      "main",
      "--config",
      "/repo/.fallowrc.json",
    ]);
  });

  it("floors and omits a non-positive --top", () => {
    expect(healthArgs({ ...baseArgs, topFindings: 7.9 })).toContain("7");
    expect(healthArgs({ ...baseArgs, topFindings: 0 })).not.toContain("--top");
    expect(healthArgs({ ...baseArgs, topFindings: -5 })).not.toContain("--top");
  });

  it("forwards --workspace only when a workspace scope is set (#906 C2)", () => {
    expect(healthArgs()).not.toContain("--workspace");
    expect(healthArgs({ ...baseArgs, workspace: "" })).not.toContain("--workspace");
    const scoped = healthArgs({ ...baseArgs, workspace: "pkg-a" });
    expect(scoped).toContain("--workspace");
    expect(scoped[scoped.indexOf("--workspace") + 1]).toBe("pkg-a");
  });

  it("forwards coupling with type-aware flags", () => {
    const result = buildHealthArgs({
      ...baseArgs,
      typeAware: {
        enabled: true,
        projects: ["tsconfig.json"],
        require: "complete",
      },
    });

    expect(result).toEqual(expect.arrayContaining(["--type-coupling", "--type-aware","--type-aware-project","tsconfig.json","--type-aware-require","complete"]));
  });
});

describe("formatScoreLabel", () => {
  it("rounds the score and pairs it with the grade", () => {
    expect(formatScoreLabel(82.4, "B")).toBe("B (82)");
    expect(formatScoreLabel(89.9, "A")).toBe("A (90)");
  });

});

describe("formatHealthStatusPart", () => {
  it("returns null when there is no score", () => {
    expect(formatHealthStatusPart(null)).toBeNull();
    expect(
      formatHealthStatusPart({ findings: [], summary: {} } as unknown as HealthReport),
    ).toBeNull();
  });
});

describe("formatComplexityOffense", () => {
  it("shows the line count and the limit for a file-length finding", () => {
    expect(
      formatComplexityOffense({
        name: "<file>",
        cyclomatic: 0,
        cognitive: 0,
        exceeded: "file_lines",
        line_count: 1240,
        max_file_lines: 800,
      }),
    ).toBe("1240 lines · limit 800");
  });

  it("shows only the line count when a file-length finding has no limit", () => {
    expect(
      formatComplexityOffense({
        name: "<file>",
        cyclomatic: 0,
        cognitive: 0,
        exceeded: "file_lines",
        line_count: 1240,
      }),
    ).toBe("1240 lines");
  });

  it("leads with the function and abbreviates the metrics", () => {
    expect(
      formatComplexityOffense({ name: "parseArgs", cyclomatic: 24, cognitive: 18, crap: 31 }),
    ).toBe("parseArgs · 24 cyc · 18 cog · CRAP 31");
  });

  it("omits the CRAP segment when there is no score", () => {
    expect(
      formatComplexityOffense({ name: "render", cyclomatic: 9, cognitive: 7, crap: null }),
    ).toBe("render · 9 cyc · 7 cog");
    expect(formatComplexityOffense({ name: "render", cyclomatic: 9, cognitive: 7 })).toBe(
      "render · 9 cyc · 7 cog",
    );
  });

});

describe("topPenalties", () => {
  it("sorts non-zero penalties descending and drops null/zero", () => {
    const penalties: HealthScorePenalties = {
      dead_files: 0,
      dead_exports: null,
      complexity: 5,
      p90_complexity: 0,
      maintainability: 12,
      hotspots: null,
      unused_deps: 3,
      circular_deps: null,
      unit_size: 10,
      coupling: null,
      duplication: 0.1,
    };
    const result = topPenalties(penalties);
    expect(result.map((p) => p.key)).toEqual([
      "Maintainability",
      "Unit size",
      "Complexity",
      "Unused dependencies",
      "Duplication",
    ]);
    expect(result.every((p) => p.points > 0)).toBe(true);
  });

  it("respects the limit and handles missing penalties", () => {
    expect(topPenalties(null)).toEqual([]);
    expect(topPenalties(undefined)).toEqual([]);
    const penalties = { complexity: 5, unit_size: 10, coupling: 3 } as HealthScorePenalties;
    expect(topPenalties(penalties, 2).map((p) => p.key)).toEqual(["Unit size", "Complexity"]);
  });
});

describe("formatHotspotDescription", () => {
  it("pluralizes commits and rounds the score", () => {
    expect(formatHotspotDescription(12.6, 1)).toBe("score 13 · 1 commit");
    expect(formatHotspotDescription(4, 7)).toBe("score 4 · 7 commits");
  });
});
