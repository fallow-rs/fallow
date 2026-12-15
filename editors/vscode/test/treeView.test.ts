import { describe, expect, it, vi } from "vitest";

vi.mock("vscode", async () => {
  const { createTreeViewVscodeMock } = await import("./vscodeTreeMock.js");
  return createTreeViewVscodeMock("/workspace");
});

import { emptyCheck } from "./checkFixtures.js";
import type { TestRange, TestTreeItem } from "./vscodeTreeMock.js";
import { DeadCodeTreeProvider } from "../src/treeView.js";
import { OPEN_FILE_COMMAND, type OpenFileCommandArgs } from "../src/openFileCommand.js";

const findCategory = (categories: ReadonlyArray<TestTreeItem>, label: string): TestTreeItem => {
  const category = categories.find((item) => item.label === label);
  expect(category).toBeDefined();
  return category as TestTreeItem;
};

const firstFinding = (provider: DeadCodeTreeProvider, category: TestTreeItem): TestTreeItem => {
  const findings = provider.getChildren(category as never) as TestTreeItem[];
  expect(findings).toHaveLength(1);
  return findings[0] as TestTreeItem;
};

const commandArgsOf = (item: TestTreeItem): OpenFileCommandArgs => {
  expect(item.command?.command).toBe(OPEN_FILE_COMMAND);
  const args = item.command?.arguments[0] as OpenFileCommandArgs | undefined;
  expect(args).toBeDefined();
  return args as OpenFileCommandArgs;
};

const selectionOf = (item: TestTreeItem): TestRange => {
  const args = commandArgsOf(item);
  return {
    startLine: Math.max(0, args.line - 1),
    startCharacter: Math.max(0, args.col),
    endLine: Math.max(0, (args.endLine ?? args.line) - 1),
    endCharacter: Math.max(0, args.endCol ?? args.col),
  };
};

describe("DeadCodeTreeProvider", () => {
  it("counts only diagnostic errors in the view badge", () => {
    const provider = new DeadCodeTreeProvider();
    const view: { badge?: { value: number; tooltip: string } } = {};
    provider.setView(view as never);

    provider.update({
      ...emptyCheck(),
      unused_files: [{ path: "unused.ts", finding_id: "fixture-1", actions: [] }],
      unlisted_dependencies: [
        {
          package_name: "left-pad",
          imported_from: [{ path: "src/app.ts", line: 1, col: 0 }],
          finding_id: "fixture-2",
          actions: [],
        },
      ],
      unprovided_injects: [
        {
          key_name: "theme",
          path: "src/App.vue",
          framework: "vue",
          line: 2,
          col: 1,
          finding_id: "fixture-3",
          actions: [],
        },
      ],
      invalid_client_exports: [
        {
          export_name: "metadata",
          path: "src/app/page.tsx",
          directive: "use client",
          line: 3,
          col: 0,
          finding_id: "fixture-4",
          actions: [],
        },
      ],
      mixed_client_server_barrels: [
        {
          path: "src/components/index.ts",
          line: 4,
          col: 0,
          client_origin: "src/components/button.tsx",
          server_origin: "src/components/data.ts",
          finding_id: "fixture-5",
          actions: [],
        },
      ],
      misplaced_directives: [
        {
          directive: "use client",
          path: "src/components/button.tsx",
          line: 5,
          col: 0,
          finding_id: "fixture-6",
          actions: [],
        },
      ],
      unresolved_imports: [
        {
          path: "src/app.ts",
          specifier: "missing",
          line: 1,
          col: 0,
          specifier_col: 15,
          finding_id: "fixture-7",
          actions: [],
        },
      ],
      route_collisions: [
        {
          path: "src/app/(marketing)/about/page.tsx",
          url: "/about",
          conflicting_paths: ["src/app/about/page.tsx"],
          line: 1,
          col: 0,
          finding_id: "fixture-8",
          actions: [],
        },
      ],
      dynamic_segment_name_conflicts: [
        {
          path: "src/app/shop/[id]/page.tsx",
          position: "/shop",
          conflicting_segments: ["[id]", "[slug]"],
          conflicting_paths: ["src/app/shop/[slug]/page.tsx"],
          line: 1,
          col: 0,
          finding_id: "fixture-9",
          actions: [],
        },
      ],
      policy_violations: [
        {
          path: "src/shell.ts",
          line: 3,
          col: 2,
          pack: "local",
          rule_id: "no-exec",
          kind: "banned-call",
          matched: "child_process.exec",
          severity: "error",
          finding_id: "fixture-10",
          actions: [],
        },
        {
          path: "src/legacy.ts",
          line: 4,
          col: 2,
          pack: "local",
          rule_id: "avoid-legacy",
          kind: "banned-import",
          matched: "legacy",
          severity: "warn",
          finding_id: "fixture-11",
          actions: [],
        },
      ],
      unresolved_catalog_references: [
        {
          entry_name: "react",
          catalog_name: "default",
          path: "package.json",
          line: 8,
          available_in_catalogs: [],
          finding_id: "fixture-12",
          actions: [],
        },
      ],
      misconfigured_dependency_overrides: [
        {
          raw_key: "react@<18",
          raw_value: "",
          reason: "empty-value",
          source: "pnpm-workspace.yaml",
          path: "package.json",
          line: 12,
          finding_id: "fixture-13",
          actions: [],
        },
      ],
    });

    // The four RSC structural findings above (unprovided_injects,
    // invalid_client_exports, mixed_client_server_barrels, misplaced_directives)
    // render at LSP WARNING severity, so they are excluded from the "errors"
    // badge. Only the six true-ERROR categories count: unresolved_imports,
    // route_collisions, dynamic_segment_name_conflicts, one error-severity
    // policy_violation, unresolved_catalog_references, and
    // misconfigured_dependency_overrides.
    expect(view.badge).toEqual({ value: 6, tooltip: "6 errors" });

    provider.update({
      ...emptyCheck(),
      unused_files: [{ path: "unused.ts", finding_id: "fixture-14", actions: [] }],
      policy_violations: [
        {
          path: "src/legacy.ts",
          line: 4,
          col: 2,
          pack: "local",
          rule_id: "avoid-legacy",
          kind: "banned-import",
          matched: "legacy",
          severity: "warn",
          finding_id: "fixture-15",
          actions: [],
        },
      ],
    });

    expect(view.badge).toBeUndefined();
  });

  it("renders new schema categories and navigates to their reported locations", () => {
    const provider = new DeadCodeTreeProvider();
    provider.update({
      ...emptyCheck(),
      private_type_leaks: [
        {
          path: "api.ts",
          export_name: "makeWidget",
          type_name: "WidgetState",
          line: 2,
          col: 9,
          span_start: 12,
          finding_id: "fixture-16",
          actions: [],
        },
      ],
      test_only_dependencies: [
        {
          package_name: "vitest",
          path: "package.json",
          line: 7,
          finding_id: "fixture-17",
          actions: [],
        },
      ],
      boundary_violations: [
        {
          from_path: "ui/button.ts",
          to_path: "db/client.ts",
          from_zone: "ui",
          to_zone: "data",
          import_specifier: "../db/client",
          line: 3,
          col: 4,
          finding_id: "fixture-18",
          actions: [],
        },
      ],
      stale_suppressions: [
        {
          path: "src/index.ts",
          line: 5,
          col: 2,
          origin: {
            type: "comment",
            finding_kind: "unused-export",
            is_file_level: false,
          },
          finding_id: "fixture-19",
          actions: [],
        },
      ],
    });

    const categories = provider.getChildren() as TestTreeItem[];
    const privateLeak = firstFinding(provider, findCategory(categories, "Private Type Leaks (1)"));
    const testOnlyDep = firstFinding(
      provider,
      findCategory(categories, "Test-Only Dependencies (1)"),
    );
    const boundaryViolation = firstFinding(
      provider,
      findCategory(categories, "Boundary Violations (1)"),
    );
    const staleSuppression = firstFinding(
      provider,
      findCategory(categories, "Stale Suppressions (1)"),
    );

    expect(privateLeak.label).toBe("makeWidget -> WidgetState");
    expect(privateLeak.description).toBe("api.ts:2");
    expect(selectionOf(privateLeak)).toMatchObject({
      startLine: 1,
      startCharacter: 9,
    });

    expect(testOnlyDep.label).toBe("vitest");
    expect(testOnlyDep.description).toBe("package.json:7");
    expect(selectionOf(testOnlyDep)).toMatchObject({
      startLine: 6,
      startCharacter: 0,
    });

    expect(boundaryViolation.label).toBe("ui -> data");
    expect(boundaryViolation.description).toBe("ui/button.ts:3");
    expect(selectionOf(boundaryViolation)).toMatchObject({
      startLine: 2,
      startCharacter: 4,
    });

    expect(staleSuppression.label).toBe("unused-export");
    expect(staleSuppression.description).toBe("src/index.ts:5");
    expect(selectionOf(staleSuppression)).toMatchObject({
      startLine: 4,
      startCharacter: 2,
    });
  });

  it("keeps bracketed dynamic route paths decoded in open commands", () => {
    const provider = new DeadCodeTreeProvider();
    provider.update({
      ...emptyCheck(),
      unused_files: [
        {
          path: "src/app/[productId]/page.tsx",
          finding_id: "fixture-20",
          actions: [],
        },
      ],
    });

    const categories = provider.getChildren() as TestTreeItem[];
    const dynamicRoute = firstFinding(provider, findCategory(categories, "Unused Files (1)"));
    const args = commandArgsOf(dynamicRoute);

    expect(dynamicRoute.description).toBe("src/app/[productId]/page.tsx:1");
    expect(args.absolutePath).toBe("/workspace/src/app/[productId]/page.tsx");
    expect(args.absolutePath).not.toContain("%5B");
    expect(args.absolutePath).not.toContain("%5D");
  });

  it("normalizes encoded dynamic route paths in open commands", () => {
    const provider = new DeadCodeTreeProvider();
    provider.update({
      ...emptyCheck(),
      unused_files: [
        {
          path: "src/app/%5BproductId%5D/page.tsx",
          finding_id: "fixture-21",
          actions: [],
        },
      ],
    });

    const categories = provider.getChildren() as TestTreeItem[];
    const dynamicRoute = firstFinding(provider, findCategory(categories, "Unused Files (1)"));
    const args = commandArgsOf(dynamicRoute);

    expect(dynamicRoute.description).toBe("src/app/[productId]/page.tsx:1");
    expect(args.absolutePath).toBe("/workspace/src/app/[productId]/page.tsx");
    expect(args.absolutePath).not.toContain("%5B");
    expect(args.absolutePath).not.toContain("%5D");
  });

  it("labels stale suppressions by origin variant", () => {
    const provider = new DeadCodeTreeProvider();
    provider.update({
      ...emptyCheck(),
      stale_suppressions: [
        {
          path: "a.ts",
          line: 1,
          col: 0,
          origin: { type: "jsdoc_tag", export_name: "Widget" },
          finding_id: "fixture-22",
          actions: [],
        },
        {
          path: "b.ts",
          line: 2,
          col: 0,
          origin: {
            type: "comment",
            finding_kind: "unused-export",
            is_file_level: true,
          },
          finding_id: "fixture-23",
          actions: [],
        },
        {
          path: "c.ts",
          line: 3,
          col: 0,
          origin: { type: "comment", is_file_level: false },
          finding_id: "fixture-24",
          actions: [],
        },
        {
          path: "d.ts",
          line: 4,
          col: 0,
          origin: { type: "comment", is_file_level: true },
          finding_id: "fixture-25",
          actions: [],
        },
        {
          path: "e.ts",
          line: 5,
          col: 0,
          origin: {
            type: "comment",
            finding_kind: "code-duplication",
            is_file_level: false,
            is_range: true,
          },
          finding_id: "fixture-26",
          actions: [],
        },
      ],
    });

    const categories = provider.getChildren() as TestTreeItem[];
    const category = findCategory(categories, "Stale Suppressions (5)");
    const findings = provider.getChildren(category as never) as TestTreeItem[];
    expect(findings.map((i) => i.label)).toEqual([
      "@expected-unused Widget",
      "file unused-export",
      "line suppression",
      "file suppression",
      "range code-duplication",
    ]);
  });

  it("marks a package cycle whose package group has more cycles", () => {
    const provider = new DeadCodeTreeProvider();
    const hop = (from: string, to: string, file: string) => ({
      from_package: from,
      to_package: to,
      path: file,
      target_path: file,
      line: 1,
      col: 0,
      type_only: false,
    });
    const cycle = (group_truncated: boolean) => ({
      packages: ["a", "b"],
      package_roots: ["packages/a", "packages/b"],
      length: 2,
      edges: [hop("a", "b", "packages/a/x.ts"), hop("b", "a", "packages/b/y.ts")],
      group_truncated,
      finding_id: group_truncated ? "partial-cycle" : "full-cycle",
      actions: [],
    });
    provider.update({ ...emptyCheck(), package_cycles: [cycle(true), cycle(false)] });

    const categories = provider.getChildren() as TestTreeItem[];
    const category = findCategory(categories, "Package Cycles (2)");
    const findings = provider.getChildren(category as never) as TestTreeItem[];
    expect(findings.map((i) => i.label)).toEqual([
      "a -> b -> a (this package group has more cycles than listed)",
      "a -> b -> a",
    ]);
  });

  it("counts findings, not import sites, in a category label", () => {
    // The label counted one per site, so the labels summed to more than the
    // "found N findings" count and the status bar.
    const provider = new DeadCodeTreeProvider();
    const site = (path: string): { path: string; line: number; col: number } => ({
      path,
      line: 1,
      col: 0,
    });
    provider.update({
      ...emptyCheck(),
      unlisted_dependencies: [
        {
          package_name: "left-pad",
          imported_from: [site("src/a.ts"), site("src/b.ts"), site("src/c.ts")],
          finding_id: "fixture-28",
          actions: [],
        },
      ],
      duplicate_exports: [
        {
          export_name: "Button",
          locations: [site("src/a.ts"), site("src/b.ts")],
          finding_id: "fixture-29",
          actions: [],
        },
      ] as never,
    });

    const categories = provider.getChildren() as TestTreeItem[];
    const unlisted = findCategory(categories, "Unlisted Dependencies (1)");
    expect(provider.getChildren(unlisted as never)).toHaveLength(3);
    findCategory(categories, "Duplicate Exports (1)");
  });

  it("marks the advisory categories that the total does not count", () => {
    const provider = new DeadCodeTreeProvider();
    provider.update({
      ...emptyCheck(),
      unused_files: [{ path: "a.ts", finding_id: "fixture-30", actions: [] }],
      thin_wrappers: [
        { component: "Wrapper", child_component: "Button", file: "src/w.tsx", line: 1 },
      ],
    } as never);
    const categories = provider.getChildren() as TestTreeItem[];
    expect(findCategory(categories, "Unused Files (1)").description).toBeUndefined();
    const advisory = categories.find((item) => String(item.label).startsWith("Thin"));
    expect(advisory?.description).toBe("advisory");
  });

  it("does not call a category advisory when its findings are at error severity", () => {
    // `thin-wrapper: "error"` gates the CLI run and counts in the total.
    const wrapper = (severity: string): Record<string, unknown> => ({
      component: "Wrapper",
      child_component: "Button",
      file: "src/w.tsx",
      line: 1,
      effective_severity: severity,
    });
    const provider = new DeadCodeTreeProvider();
    const thin = (): TestTreeItem | undefined =>
      (provider.getChildren() as TestTreeItem[]).find((item) =>
        String(item.label).startsWith("Thin"),
      );

    provider.update({ ...emptyCheck(), thin_wrappers: [wrapper("error")] } as never);
    expect(thin()?.description).toBeUndefined();

    provider.update({
      ...emptyCheck(),
      thin_wrappers: [wrapper("error"), wrapper("warn")],
    } as never);
    expect(thin()?.description).toBe("1 counted");
  });

  it("keeps a stable category id when the finding count changes", () => {
    const provider = new DeadCodeTreeProvider();
    provider.update({ ...emptyCheck(), unused_files: [{ path: "a.ts", finding_id: "fixture-31", actions: [] }] });
    const before = findCategory(provider.getChildren() as TestTreeItem[], "Unused Files (1)");

    provider.update({
      ...emptyCheck(),
      unused_files: [
        { path: "a.ts", finding_id: "fixture-32", actions: [] },
        { path: "b.ts", finding_id: "fixture-33", actions: [] },
      ],
    });
    const after = findCategory(provider.getChildren() as TestTreeItem[], "Unused Files (2)");

    expect(before.id).toBeDefined();
    expect(after.id).toBe(before.id);
  });
});
