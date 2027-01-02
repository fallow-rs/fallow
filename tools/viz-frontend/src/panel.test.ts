import { describe, expect, it } from "vitest";
import {
  MAX_RENDERED_RANK_ROWS,
  filePanelModel,
  fileFindingRows,
  panelRenderKey,
  rankRowsFor,
  rankRowsForRender,
  searchPanelModel,
  triageUnitText,
} from "./panel";
import {
  exceededRulesText,
  groupHealthFunctions,
  healthActionText,
  healthFileHeading,
  healthFileReason,
} from "./panel-health";
import {
  unusedExportVerifyCommand,
  unusedFileVerifyCommand,
  unusedPackageCount,
  unusedPackageUsage,
  unusedPackageVerifyCommand,
} from "./panel-unused";
import { shellQuote } from "./shell-quote";
import { buildIndex, unusedPackageFindings } from "./data";
import type { GenericFindingView } from "./data";
import { getTheme } from "./theme";
import type { AppState } from "./state";
import type { Lens, VizData, VizFile } from "./types";

const file = (path: string, over: Partial<VizFile> = {}): VizFile => ({
  path,
  size: 100,
  status: "clean",
  export_count: 1,
  unused_export_count: 0,
  is_entry: false,
  importer_count: 1,
  import_count: 0,
  fn_count: 1,
  max_cyclomatic: 1,
  max_cognitive: 1,
  react_hooks: 0,
  jsx_depth: 0,
  dup_lines: 0,
  in_cycle: false,
  ...over,
});

const stateFor = (lens: Lens, files: VizFile[], over: Partial<VizData> = {}): AppState => {
  const data: VizData = {
    root: "demo",
    files,
    edges: [],
    summary: {
      total_files: files.length,
      total_size: 0,
      total_edges: 0,
      unused_files: 0,
      unused_exports: 0,
      unused_types: 0,
      unused_deps: 0,
      unresolved_imports: 0,
      circular_deps: 0,
      clone_groups: 0,
      duplicated_lines: 0,
      boundary_violations: 0,
      hotspot_files: 0,
    },
    workspaces: [],
    zones: [
      { name: "app", files: 1 },
      { name: "shared", files: 1 },
    ],
    cycles: [],
    clones: [],
    violations: [],
    architecture: {
      availability: { state: "complete", count: 0, unit: "violations" },
      findings: [],
    },
    dependencies: {
      availability: { state: "complete", count: 0, unit: "findings" },
      findings: [],
    },
    health: {
      availability: { state: "complete", count: 0, unit: "files" },
      capabilities: {
        complexity: { state: "complete", count: 0, unit: "findings" },
        maintainability: { state: "complete", count: 0, unit: "files" },
        crap: { state: "complete", count: 0, unit: "files" },
        coverage: { state: "complete", count: 0, unit: "gaps" },
        runtime: { state: "unavailable", count: 0, unit: "observations" },
        churn: { state: "unavailable", count: 0, unit: "files" },
        hotspots: { state: "unavailable", count: 0, unit: "files" },
        ownership: { state: "unavailable", count: 0, unit: "files" },
      },
      files: [],
      findings: [],
    },
    security: {
      availability: { state: "complete", count: 0, unit: "candidates" },
      runtime_availability: { state: "unavailable", count: 0, unit: "observations" },
      candidates: [],
      blind_spot_count: 0,
      blind_spots: [],
    },
    frameworks: {
      availability: { state: "complete", count: 0, unit: "findings" },
      detector_availability: { state: "complete", count: 0, unit: "detectors" },
      findings: [],
      detected_frameworks: [],
      detectors: [],
    },
    styling: {
      availability: { state: "complete", count: 0, unit: "findings" },
      findings: [],
    },
    feature_flags: {
      availability: { state: "complete", count: 0, unit: "flags" },
      findings: [],
    },
    ...over,
  };
  // The ranking only touches data, index, and the active lens.
  return {
    lens,
    activeAnalysis: null,
    data,
    index: buildIndex(data),
    theme: getTheme(true),
  } as AppState;
};

describe("panelRenderKey", () => {
  it("changes on selection and lens changes, not on hover", () => {
    const state = stateFor("overview", [file("src/a.ts")]);
    state.selected = null;
    state.selectedClone = null;
    state.selectedRoad = null;
    const base = panelRenderKey(state);
    state.graphHovered = 0;
    expect(panelRenderKey(state)).toBe(base);
    state.selected = 0;
    const selectedKey = panelRenderKey(state);
    expect(selectedKey).not.toBe(base);
    state.selected = null;
    state.lens = "unused";
    expect(panelRenderKey(state)).not.toBe(base);
    state.lens = "overview";
    state.activeAnalysis = "dependencies";
    expect(panelRenderKey(state)).not.toBe(base);
  });

  it("changes when the search query changes", () => {
    const state = stateFor("overview", [file("src/a.ts")]);
    state.selected = null;
    state.selectedClone = null;
    state.selectedRoad = null;
    state.search = "";
    const base = panelRenderKey(state);
    state.search = "cal";
    expect(panelRenderKey(state)).not.toBe(base);
  });

  it("identifies a selected road by its endpoint keys", () => {
    const state = stateFor("overview", [file("src/a.ts")]);
    state.selected = null;
    state.selectedClone = null;
    state.selectedRoad = null;
    const base = panelRenderKey(state);
    state.selectedRoad = {
      srcKey: "src",
      dstKey: "lib",
      count: 1,
      violations: 0,
      cycleEdges: 0,
      pairs: [],
    };
    expect(panelRenderKey(state)).not.toBe(base);
  });
});

describe("filePanelModel", () => {
  it("puts the active lens first while retaining supporting file signals", () => {
    const state = stateFor(
      "security" as Lens,
      [file("src/a.ts", { status: "unused", clone_groups: [0] })],
      {
        clones: [
          {
            lines: 4,
            tokens: 12,
            instances: [{ file: 0, start_line: 1, end_line: 4 }],
            preview: "",
            highlight_start: 0,
            highlight_lines: 0,
          },
        ],
      },
    );
    state.data = {
      ...state.data,
      security: {
        availability: { state: "complete", count: 1, unit: "candidates" },
        runtime_availability: { state: "unavailable", count: 0, unit: "observations" },
        blind_spot_count: 0,
        blind_spots: [],
        candidates: [
          {
            id: "candidate-1",
            kind: "injection",
            file: 0,
            path: "src/a.ts",
            line: 2,
            col: 1,
            evidence: "input reaches sink",
            severity: "high",
            crosses_boundary: true,
            client_server_boundary: false,
            cross_module_boundary: false,
            trace: [],
            actions: [],
          },
        ],
      },
      architecture: {
        availability: { state: "complete", count: 0, unit: "violations" },
        findings: [],
      },
      dependencies: {
        availability: { state: "complete", count: 0, unit: "findings" },
        findings: [],
      },
      health: {
        availability: { state: "complete", count: 0, unit: "files" },
        files: [],
        findings: [],
      },
      frameworks: {
        availability: { state: "unavailable", count: 0, unit: "findings" },
        findings: [],
      },
      styling: {
        availability: { state: "notApplicable", count: 0, unit: "findings" },
        findings: [],
      },
      feature_flags: {
        availability: { state: "disabled", count: 0, unit: "flags" },
        findings: [],
      },
    } as unknown as VizData;
    state.index = buildIndex(state.data);
    const model = filePanelModel(state, 0);
    expect(model.active).toBe("security");
    expect(model.signals.find((signal) => signal.id === "security")).toMatchObject({
      count: 1,
      state: "complete",
      active: true,
    });
    expect(model.signals.find((signal) => signal.id === "unused")?.count).toBe(1);
    expect(model.signals.find((signal) => signal.id === "duplication")?.count).toBe(1);
    expect(model.signals.find((signal) => signal.id === "frameworks")?.state).toBe("unavailable");
    expect(model.signals.find((signal) => signal.id === "styling")?.state).toBe("notApplicable");
    expect(model.signals.find((signal) => signal.id === "flags")?.state).toBe("disabled");
  });

  it("keeps complete zero distinct from unavailable for the selected file", () => {
    const state = stateFor("health" as Lens, [file("src/a.ts")]);
    state.data = {
      ...state.data,
      health: {
        availability: { state: "complete", count: 0, unit: "files" },
        files: [],
        findings: [],
      },
      security: {
        availability: {
          state: "unavailable",
          count: 0,
          unit: "candidates",
          reason: "Security artifacts were not retained",
        },
        runtime_availability: { state: "unavailable", count: 0, unit: "observations" },
        candidates: [],
        blind_spot_count: 0,
        blind_spots: [],
      },
    } as unknown as VizData;
    const model = filePanelModel(state, 0);
    expect(model.signals.find((signal) => signal.id === "health")).toMatchObject({
      state: "complete",
      count: 0,
    });
    expect(model.signals.find((signal) => signal.id === "security")).toMatchObject({
      state: "unavailable",
      count: 0,
    });
  });

  it("makes a More-menu analysis active for ranking and selected-file detail", () => {
    const state = stateFor("overview", [file("src/a.ts")], {
      dependencies: {
        availability: { state: "complete", count: 2, unit: "findings" },
        findings: [
          {
            kind: "unlisted-dependency",
            title: "Unlisted dependency",
            file: 0,
            path: "src/a.ts",
            line: 3,
            description: "Package is imported but not declared",
            actions: [],
          },
          {
            kind: "unused-override",
            title: "Unused dependency override",
            path: "package.json",
            description: "Override does not affect the resolved graph",
            actions: [],
          },
        ],
      },
    });
    state.activeAnalysis = "dependencies";
    expect(filePanelModel(state, 0)).toMatchObject({ active: "dependencies" });
    expect(
      filePanelModel(state, 0).signals.find((signal) => signal.id === "dependencies"),
    ).toMatchObject({ active: true, count: 1, state: "complete" });
    expect(rankRowsFor(state).rows[0]).toMatchObject({
      label: "a.ts",
      metric: "Unlisted dependency",
    });
    expect(rankRowsFor(state).rows[1]).toMatchObject({
      label: "package.json",
      fileIndex: null,
      metric: "Unused dependency override",
    });
  });
});

describe("rankRowsFor", () => {
  it("ranks unused files by size before partially unused files", () => {
    const rows = rankRowsFor(
      stateFor("unused", [
        file("src/small.ts", { status: "unused", size: 10 }),
        file("src/big.ts", { status: "unused", size: 900 }),
        file("src/partial.ts", { unused_export_count: 3 }),
      ]),
    ).rows;
    expect(rows[0].label).toBe("big.ts");
    expect(rows[1].label).toBe("small.ts");
    expect(rows[2].metric).toContain("exports");
  });

  it("ranks complexity by risk, not raw cyclomatic", () => {
    const rows = rankRowsFor(
      stateFor(
        "health",
        [
          file("src/lonely.ts", { max_cyclomatic: 23, importer_count: 0 }),
          file("src/popular.ts", { max_cyclomatic: 14, importer_count: 36 }),
        ],
        {
          health: {
            availability: { state: "complete", count: 2, unit: "files" },
            capabilities: {
              complexity: { state: "complete", count: 2, unit: "findings" },
              maintainability: { state: "complete", count: 2, unit: "files" },
              crap: { state: "complete", count: 2, unit: "files" },
              coverage: { state: "unavailable", count: 0, unit: "gaps" },
              runtime: { state: "unavailable", count: 0, unit: "observations" },
              churn: { state: "unavailable", count: 0, unit: "files" },
              hotspots: { state: "unavailable", count: 0, unit: "files" },
              ownership: { state: "unavailable", count: 0, unit: "files" },
            },
            files: [
              {
                file: 0,
                path: "src/lonely.ts",
                maintainability_index: 70,
                crap_max: 12,
                complexity_density: 0.3,
                fan_in: 0,
                fan_out: 1,
              },
              {
                file: 1,
                path: "src/popular.ts",
                maintainability_index: 40,
                crap_max: 44,
                complexity_density: 0.8,
                fan_in: 36,
                fan_out: 4,
              },
            ],
            findings: [
              {
                kind: "health-finding",
                title: "Health threshold exceeded",
                file: 0,
                path: "src/lonely.ts",
                severity: "warning",
                actions: [],
              },
              {
                kind: "health-finding",
                title: "Health threshold exceeded",
                file: 1,
                path: "src/popular.ts",
                severity: "warning",
                actions: [],
              },
            ],
          },
        },
      ),
    ).rows;
    expect(rows[0].label).toBe("popular.ts");
    expect(rows[0].metric).toContain("CRAP 44");
  });

  it("ranks retained Architecture records beyond import boundaries", () => {
    const rows = rankRowsFor(
      stateFor("architecture", [file("src/a.ts"), file("lib/b.ts")], {
        architecture: {
          availability: { state: "complete", count: 1, unit: "violations" },
          findings: [
            {
              kind: "boundary-call",
              title: "Forbidden call",
              file: 0,
              path: "src/a.ts",
              line: 5,
              description: "app cannot call the data layer directly",
              actions: [],
            },
          ],
        },
      }),
    ).rows;
    expect(rows[0].label).toBe("a.ts");
    expect(rows[0].metric).toBe("Forbidden call");
  });

  it("drops malformed clone groups instead of throwing", () => {
    const rows = rankRowsFor(
      stateFor("duplication", [file("src/a.ts")], {
        clones: [
          {
            lines: 9,
            tokens: 40,
            instances: [],
            preview: "",
            highlight_start: 0,
            highlight_lines: 0,
          },
          {
            lines: 5,
            tokens: 20,
            instances: [{ file: 99, start_line: 1, end_line: 5 }],
            preview: "",
            highlight_start: 0,
            highlight_lines: 0,
          },
          {
            lines: 3,
            tokens: 12,
            instances: [{ file: 0, start_line: 1, end_line: 3 }],
            preview: "",
            highlight_start: 0,
            highlight_lines: 0,
          },
        ],
      }),
    ).rows;
    expect(rows).toHaveLength(1);
    expect(rows[0].label).toContain("a.ts");
  });

  it("keeps project findings discoverable when their file index is stale", () => {
    const rows = rankRowsFor(
      stateFor("architecture", [file("src/a.ts")], {
        architecture: {
          availability: { state: "complete", count: 1, unit: "violations" },
          findings: [
            {
              kind: "policy-violation",
              title: "Policy violation",
              file: 99,
              actions: [],
            },
          ],
        },
      }),
    ).rows;
    expect(rows[0]).toMatchObject({ label: "Policy violation", fileIndex: null });
  });

  it("shows Duplication for each file in a clone group", () => {
    const state = stateFor(
      "overview",
      [
        file("src/first.ts", { clone_groups: [0] }),
        file("src/second.ts", { clone_groups: [0] }),
        file("src/other.ts"),
      ],
      {
        clones: [
          {
            lines: 12,
            tokens: 80,
            instances: [
              { file: 0, start_line: 1, end_line: 12 },
              { file: 1, start_line: 4, end_line: 15 },
            ],
            preview: "",
            highlight_start: 0,
            highlight_lines: 0,
          },
        ],
      },
    );
    const lensNames = (index: number): string[] =>
      fileFindingRows(state, index).map(({ lens }) => lens.name);
    expect(lensNames(0)).toEqual(["Duplication"]);
    expect(lensNames(1)).toEqual(["Duplication"]);
    expect(lensNames(2)).toEqual([]);
  });

  it("carries the clone group index so rows open the clone panel", () => {
    const rows = rankRowsFor(
      stateFor("duplication", [file("src/a.ts"), file("src/b.ts")], {
        clones: [
          {
            lines: 12,
            tokens: 80,
            instances: [
              { file: 0, start_line: 1, end_line: 12 },
              { file: 1, start_line: 4, end_line: 15 },
            ],
            preview: "",
            highlight_start: 0,
            highlight_lines: 0,
          },
        ],
      }),
    ).rows;
    expect(rows[0].clone).toBe(0);
    expect(rows[0].metric).toBe("12 lines");
  });

  it("caps rendered ranking rows and reports the omitted count", () => {
    const files = Array.from({ length: MAX_RENDERED_RANK_ROWS + 3 }, (_, index) =>
      file(`src/file-${index}.ts`, { importer_count: index + 1 }),
    );
    const ranked = rankRowsFor(stateFor("overview", files)).rows;
    const visible = rankRowsForRender(ranked);
    expect(visible.rows).toHaveLength(MAX_RENDERED_RANK_ROWS);
    expect(visible.truncated).toBe(3);
    expect(visible.rows[0].label).toBe(`file-${MAX_RENDERED_RANK_ROWS + 2}.ts`);
  });
});

describe("rankRowsFor overview", () => {
  it("ranks the most depended-on files first", () => {
    const rows = rankRowsFor(
      stateFor("overview", [
        file("src/a.ts", { importer_count: 2 }),
        file("src/hub.ts", { importer_count: 40 }),
        file("src/leaf.ts", { importer_count: 0 }),
      ]),
    ).rows;
    expect(rows[0].label).toBe("hub.ts");
    expect(rows[0].metric).toBe("used by 40");
    expect(rows.some((r) => r.label === "leaf.ts")).toBe(false);
  });
});

describe("searchPanelModel", () => {
  it("ranks matches and affected files most-depended-on first", () => {
    const state = stateFor("overview", [
      file("src/calendar/grid.ts", { importer_count: 3 }),
      file("src/calendar/index.ts", { importer_count: 30 }),
      file("src/app.ts", { importer_count: 0 }),
    ]);
    state.search = "calendar";
    state.searchMatches = new Set([0, 1]);
    state.searchReach = new Set([2]);
    const model = searchPanelModel(state);
    expect(model.query).toBe("calendar");
    // index.ts (used by 30) ranks before grid.ts (used by 3).
    expect(model.matches).toEqual([1, 0]);
    expect(model.affected).toEqual([2]);
  });

  it("trims the query and reports an empty match set", () => {
    const state = stateFor("overview", [file("src/a.ts")]);
    state.search = "  none  ";
    state.searchMatches = new Set();
    state.searchReach = new Set();
    const model = searchPanelModel(state);
    expect(model.query).toBe("none");
    expect(model.matches).toEqual([]);
    expect(model.affected).toEqual([]);
  });
});

describe("triageUnitText", () => {
  const files = ["file", "files"] as const;

  it("shows only the unit when the tab and the card agree", () => {
    expect(triageUnitText(files, 12, { value: 12, unit: "files" })).toBe("files");
  });

  it("names both counts when the tab counts another unit", () => {
    expect(triageUnitText(files, 61, { value: 128, unit: "candidates" })).toBe(
      "files, 128 candidates",
    );
  });

  it("shows the rows as a part of the tab count when both count files", () => {
    expect(triageUnitText(files, 528, { value: 6135, unit: "files" })).toBe("of 6,135 files");
  });
});

describe("healthActionText", () => {
  it("asks for a function that is easier to read, not for a split", () => {
    const text = healthActionText({ label: "refactor-function" });
    expect(text).toBe("Make it easier to read");
  });
});

describe("Unused verify commands", () => {
  it("traces an unused file with --trace-file", () => {
    expect(unusedFileVerifyCommand("src/unused.ts")).toBe(
      "fallow dead-code --trace-file=src/unused.ts",
    );
  });

  it("traces an unused export as one FILE:EXPORT argument", () => {
    expect(unusedExportVerifyCommand("src/lib.ts", "unusedValue")).toBe(
      "fallow dead-code --trace=src/lib.ts:unusedValue",
    );
  });

  it("keeps a path with spaces as one shell argument", () => {
    expect(unusedFileVerifyCommand("src/with space/unused file.ts")).toBe(
      "fallow dead-code --trace-file='src/with space/unused file.ts'",
    );
    expect(unusedExportVerifyCommand("src/with space/used file.ts", "spacedUnused")).toBe(
      "fallow dead-code --trace='src/with space/used file.ts:spacedUnused'",
    );
  });

  it("escapes a single quote inside a quoted argument", () => {
    expect(shellQuote("src/it's.ts")).toBe("'src/it'\\''s.ts'");
    expect(shellQuote("")).toBe("''");
  });

  it("joins a value that starts with a hyphen to its flag", () => {
    expect(unusedFileVerifyCommand("-dash.ts")).toBe("fallow dead-code --trace-file=-dash.ts");
    expect(unusedExportVerifyCommand("-dash.ts", "value")).toBe(
      "fallow dead-code --trace=-dash.ts:value",
    );
    expect(unusedPackageVerifyCommand("-pkg")).toBe("fallow dead-code --trace-dependency=-pkg");
    expect(unusedFileVerifyCommand("-dash file.ts")).toBe(
      "fallow dead-code --trace-file='-dash file.ts'",
    );
  });

  it("traces an unused package by name", () => {
    expect(unusedPackageVerifyCommand("@scope/left-pad")).toBe(
      "fallow dead-code --trace-dependency=@scope/left-pad",
    );
  });
});

const healthFinding = (over: Partial<GenericFindingView>): GenericFindingView => ({
  kind: "health-finding",
  title: "Health threshold exceeded",
  detail: null,
  severity: "warning",
  fileIndex: 0,
  fileIndices: [0],
  path: "src/lib.ts",
  paths: ["src/lib.ts"],
  line: 3,
  metrics: [],
  actions: [],
  ...over,
});

describe("healthFileHeading", () => {
  const fileHealth = healthFinding({ kind: "file-health", title: "File health", line: null });
  const fileGap = healthFinding({ kind: "coverage-gap-file", title: "File has no test path" });
  const exportGap = healthFinding({
    kind: "coverage-gap-export",
    title: "Export has no test path",
  });

  it("does not call a file with only coverage gaps a threshold breach", () => {
    expect(healthFileHeading([fileHealth, fileGap, exportGap])).toBe("No test reaches this file");
    expect(healthFileHeading([fileHealth, exportGap, exportGap])).toBe("No test reaches 2 exports");
  });

  it("keeps the coverage reason when the scores describe complexity", () => {
    const scores = {
      file: 0,
      path: "src/lib.ts",
      maintainability_index: 40,
      crap_max: 45,
      complexity_density: 1,
      fan_in: 0,
      fan_out: 0,
    };
    expect(healthFileReason(scores, [fileHealth, fileGap, exportGap])).toBe(
      "No test reaches this file",
    );
    expect(healthFileReason(scores, [fileHealth, healthFinding({})])).not.toBe(
      "Health threshold exceeded",
    );
  });

  it("names the threshold when a limit is exceeded", () => {
    expect(healthFileHeading([fileHealth, fileGap, healthFinding({})])).toBe(
      "Health threshold exceeded",
    );
  });

  it("reports no finding for a file with only scores", () => {
    expect(healthFileHeading([fileHealth])).toBe("No Health findings");
  });
});

describe("groupHealthFunctions", () => {
  const record = (exceeded: string, actions: GenericFindingView["actions"]): GenericFindingView =>
    healthFinding({
      severity: exceeded === "crap" ? "critical" : "warning",
      metrics: [
        ["Name", "complex"],
        ["Col", "7"],
        ["Cyclomatic", "24"],
        ["Exceeded", exceeded],
      ],
      actions,
    });
  const refactor = { label: "Refactor Function", description: "Refactor `complex`" };

  it("merges one function over several limits into one card", () => {
    const cards = groupHealthFunctions([
      record("cyclomatic", [
        refactor,
        {
          label: "Suppress Line",
          command: "// fallow-ignore-next-line high-cyclomatic-complexity",
        },
      ]),
      record("cognitive", [
        refactor,
        { label: "Suppress Line", command: "// fallow-ignore-next-line high-cognitive-complexity" },
      ]),
      record("crap", [
        { label: "Add Tests", description: "Add test coverage for `complex`" },
        refactor,
        { label: "Suppress Line", command: "// fallow-ignore-next-line high-crap-score" },
      ]),
    ]);
    expect(cards).toHaveLength(1);
    expect(cards[0].name).toBe("complex");
    expect(cards[0].line).toBe(3);
    expect(cards[0].severity).toBe("critical");
    expect(cards[0].rules).toEqual(["cyclomatic complexity", "cognitive complexity", "CRAP score"]);
    expect(cards[0].actions.map((action) => action.label)).toEqual([
      "Refactor Function",
      "Suppress Line",
      "Suppress Line",
      "Add Tests",
      "Suppress Line",
    ]);
    expect(exceededRulesText(cards[0].rules)).toBe(
      "Exceeds the limit for cyclomatic complexity, cognitive complexity and CRAP score",
    );
  });

  it("keeps functions with the same name at different positions apart", () => {
    const other = { ...record("cyclomatic", []), line: 40 };
    expect(groupHealthFunctions([record("cyclomatic", []), other])).toHaveLength(2);
  });

  it("counts one Health card per function on the file tab", () => {
    const fnRecord = (exceeded: string) => ({
      kind: "health-finding",
      title: "Health threshold exceeded",
      file: 0,
      path: "src/lib.ts",
      line: 3,
      facts: [
        { label: "name", value: "complex" },
        { label: "col", value: "7" },
        { label: "exceeded", value: exceeded },
      ],
      actions: [],
    });
    const state = stateFor("health", [file("src/lib.ts")]);
    state.data.health.files = [
      {
        file: 0,
        path: "src/lib.ts",
        maintainability_index: 79,
        crap_max: 600,
        complexity_density: 2,
        fan_in: 1,
        fan_out: 0,
      },
    ];
    state.data.health.findings = [
      fnRecord("cyclomatic"),
      fnRecord("cognitive"),
      fnRecord("crap"),
      {
        kind: "coverage-gap-file",
        title: "File has no test path",
        file: 0,
        path: "src/lib.ts",
        actions: [],
      },
    ];
    const health = filePanelModel(state, 0).signals.find((signal) => signal.id === "health");
    expect(health?.count).toBe(2);
  });

  it("keeps the Health tab of a file with scores but no finding", () => {
    const state = stateFor("overview", [
      file("src/a.ts", {
        functions: [
          {
            name: "a",
            line: 1,
            cyclomatic: 2,
            cognitive: 1,
            lines: 3,
            hooks: 0,
            jsx_depth: 0,
            props: 0,
          },
        ],
      }),
      file("src/b.ts"),
    ]);
    state.data.health.files = [
      {
        file: 0,
        path: "src/a.ts",
        maintainability_index: 90,
        crap_max: 2,
        complexity_density: 0.1,
        fan_in: 1,
        fan_out: 0,
      },
    ];
    const health = (index: number) =>
      filePanelModel(state, index).signals.find((signal) => signal.id === "health");
    expect(health(0)?.count).toBe(0);
    expect(health(0)?.hidden).toBe(false);
    expect(health(1)?.hidden).toBe(true);
  });
});

describe("unused packages", () => {
  const packageFinding = (kind: string, title: string, name: string, line: number) => ({
    kind,
    title,
    path: "package.json",
    line,
    facts: [
      { label: "package_name", value: name },
      { label: "location", value: "dependencies" },
    ],
    actions: [],
  });

  const dependencyOnly = (lens: Lens): AppState =>
    stateFor(lens, [file("src/index.ts", { is_entry: true })], {
      dependencies: {
        availability: { state: "complete", count: 2, unit: "findings" },
        findings: [
          packageFinding("unused-dependency", "Unused dependency", "left-pad", 6),
          packageFinding("unused-dev-dependency", "Unused dev dependency", "unused-dev-tool", 7),
          {
            kind: "unresolved-import",
            title: "Unresolved import",
            file: 0,
            path: "src/index.ts",
            line: 1,
            actions: [],
          },
        ],
      },
    });

  it("lists unused package entries without counting them as files", () => {
    const state = dependencyOnly("unused");
    expect(rankRowsFor(state).rows).toEqual([]);
    expect(rankRowsFor(state).empty).toBe("No unused files or exports");
    expect(
      unusedPackageFindings(state.data).map((finding) => [finding.path, finding.line]),
    ).toEqual([
      ["package.json", 6],
      ["package.json", 7],
    ]);
  });

  it("labels Dependencies rows by package name with the manifest line", () => {
    const state = { ...dependencyOnly("overview"), activeAnalysis: "dependencies" } as AppState;
    const rows = rankRowsFor(state).rows;
    expect(rows.map((row) => row.label)).toEqual(["left-pad", "unused-dev-tool", "index.ts"]);
    expect(rows[0].why).toBe("Listed in package.json:6. No source file imports it");
    expect(rows[0].fileIndex).toBeNull();
  });

  it("names the importing workspace instead of saying no file imports the package", () => {
    const moved = {
      ...packageFinding("unused-dependency", "Unused dependency", "left-pad", 6),
      facts: [
        { label: "package_name", value: "left-pad" },
        { label: "used_in_workspaces", value: "packages/app" },
      ],
    };
    const declared = {
      ...packageFinding("unused-dependency", "Unused dependency", "react", 8),
      facts: [
        { label: "package_name", value: "react" },
        { label: "declared_and_imported_in", value: "packages/web" },
      ],
    };
    const state = stateFor("unused", [file("src/index.ts")], {
      dependencies: {
        availability: { state: "complete", count: 2, unit: "findings" },
        findings: [moved, declared],
      },
    });
    expect(unusedPackageFindings(state.data).map(unusedPackageUsage)).toEqual([
      "Imported from packages/app, not from the package that lists it",
      "Imported only where another package.json lists it: packages/web",
    ]);
  });

  it("counts every unused package when the payload caps the findings", () => {
    const state = dependencyOnly("unused");
    state.data.summary.unused_deps = 1200;
    expect(unusedPackageCount(state, "unused")).toBe(1200);
    expect(unusedPackageCount(state, "health")).toBe(0);
  });
});
