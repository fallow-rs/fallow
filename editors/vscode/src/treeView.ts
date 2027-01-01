import * as path from "node:path";
// VS Code calls TreeDataProvider members through the registered provider.
// fallow-ignore-file unused-class-member
// VS Code injects this module into the extension host at runtime.
// fallow-ignore-next-line unlisted-dependency
import * as vscode from "vscode";
import { countDiagnosticErrorFindings, countEnforcedFindings } from "./analysis-utils.js";
import { middleElidePath, sortCloneGroupsBySize } from "./treeView-utils.js";
import { resolveWorkspaceFilePath } from "./workspaceRoot.js";
import { openFileCommand } from "./openFileCommand.js";
import type {
  CloneGroupFinding,
  FallowCheckResult,
  FallowDuplicationResult,
  FindingCategory,
} from "./types.js";
import { FINDING_CATEGORY_LABELS } from "./types.js";

/** Shown on a package cycle whose package group has more cycles than the CLI lists. */
const PACKAGE_GROUP_TRUNCATED_NOTE = "this package group has more cycles than listed";

/** Icons per finding category. */
const CATEGORY_ICONS: Record<FindingCategory, string> = {
  "unused-files": "file-code",
  "unused-exports": "symbol-method",
  "unused-types": "symbol-interface",
  "private-type-leaks": "symbol-interface",
  "unused-dependencies": "package",
  "unused-dev-dependencies": "package",
  "unused-optional-dependencies": "package",
  "unused-enum-members": "symbol-enum-member",
  "unused-class-members": "symbol-field",
  "unused-namespace-member": "symbol-namespace",
  "unused-protected-class-member": "symbol-field",
  "unused-frozen-object-member": "symbol-field",
  "namespace-escape": "symbol-namespace",
  "test-only-export": "beaker",
  "test-only-file": "beaker",
  "unconsumed-workspace-export": "package",
  "unused-package-import": "package",
  "missing-package-target": "error",
  "low-signal-test": "beaker",
  "missing-unique-constraint": "database",
  "unused-store-member": "symbol-field",
  "unused-server-action": "symbol-method",
  "unused-load-data-keys": "symbol-property",
  "unused-component-prop": "symbol-property",
  "absent-component-prop": "symbol-property",
  "constant-parameter": "symbol-parameter",
  "unused-return-key": "symbol-key",
  "unused-argument-key": "symbol-key",
  "absent-component-slot": "symbol-property",
  "absent-component-listener": "symbol-event",
  "unused-component-emit": "symbol-event",
  "unused-component-input": "symbol-property",
  "unused-component-output": "symbol-event",
  "unused-svelte-event": "symbol-event",
  "unused-effect-layer": "layers",
  "unused-tagged-error": "error",
  "unproduced-catch-tag": "debug-disconnect",
  "unrendered-component": "symbol-misc",
  "unprovided-inject": "plug",
  "write-outside-transaction": "database",
  "invalid-client-export": "error",
  "mixed-client-server-barrel": "files",
  "misplaced-directive": "warning",
  "route-collision": "git-merge",
  "dynamic-segment-name-conflict": "git-merge",
  "unresolved-imports": "error",
  "unlisted-dependencies": "package",
  "unlisted-binaries": "terminal",
  "duplicate-exports": "files",
  "duplicate-export-aliases": "references",
  "type-only-dependencies": "symbol-interface",
  "test-only-dependencies": "beaker",
  "dev-dependencies-in-production": "package",
  "circular-dependencies": "sync",
  "re-export-cycles": "sync-ignored",
  "package-cycles": "sync",
  "boundary-violation": "symbol-namespace",
  "boundary-coverage": "symbol-namespace",
  "boundary-call-violation": "symbol-namespace",
  "policy-violations": "symbol-namespace",
  "stale-suppressions": "trash",
  "unused-catalog-entries": "package",
  "empty-catalog-groups": "package",
  "unresolved-catalog-references": "error",
  "unused-dependency-overrides": "package",
  "misconfigured-dependency-overrides": "error",
  "prop-drilling": "symbol-property",
  "thin-wrapper": "symbol-misc",
  "duplicate-prop-shape": "symbol-structure",
};

/** Icons for individual finding items. Only these categories use a different icon. */
const FINDING_ICONS: Record<FindingCategory, string> = {
  ...CATEGORY_ICONS,
  "unused-files": "file",
  "duplicate-exports": "copy",
  "type-only-dependencies": "package",
};

const staleSuppressionLabel = (
  origin: NonNullable<FallowCheckResult["stale_suppressions"]>[number]["origin"],
): string => {
  if (origin.type === "jsdoc_tag") {
    return `@expected-unused ${origin.export_name}`;
  }
  if (origin.finding_kind) {
    if (origin.is_range) {
      return `range ${origin.finding_kind}`;
    }
    return origin.is_file_level ? `file ${origin.finding_kind}` : origin.finding_kind;
  }
  if (origin.is_range) {
    return "range suppression";
  }
  return origin.is_file_level ? "file suppression" : "line suppression";
};

type DeadCodeItem = CategoryItem | FindingItem | CycleItem;

class CategoryItem extends vscode.TreeItem {
  readonly items: ReadonlyArray<FindingItem | CycleItem>;

  /**
   * `findings` is the count of the label. It is less than the row count when
   * one finding has a row for each site. `counted` is the
   * part of `findings` that the total counts: a component health finding
   * counts only at `error` severity. The counted parts of the labels sum to
   * the count of the "found N findings" notification and the status bar, and
   * the row says when the total leaves findings out.
   */
  constructor(
    readonly category: FindingCategory,
    items: ReadonlyArray<FindingItem | CycleItem>,
    findings: number = items.length,
    counted: number = findings,
  ) {
    super(
      `${FINDING_CATEGORY_LABELS[category]} (${findings})`,
      vscode.TreeItemCollapsibleState.Collapsed,
    );
    // A stable id keeps the expansion state when a refresh changes the count in the label.
    this.id = `category:${category}`;
    this.items = items;
    this.contextValue = "category";
    this.iconPath = new vscode.ThemeIcon(CATEGORY_ICONS[category] ?? "warning");
    if (counted === 0) {
      this.description = "advisory";
      this.tooltip = "Advisory findings. The finding total does not count them.";
    } else if (counted < findings) {
      this.description = `${counted} counted`;
      this.tooltip =
        "The finding total counts only the findings at error severity. The others are advisory.";
    }
  }
}

class FindingItem extends vscode.TreeItem {
  constructor(
    label: string,
    readonly filePath: string,
    readonly line: number,
    readonly col: number,
    category: FindingCategory,
  ) {
    super(label, vscode.TreeItemCollapsibleState.None);

    const { absolute, relative } = resolveWorkspaceFilePath(filePath);

    this.description = `${middleElidePath(relative)}:${line}`;
    this.tooltip = `${label}\n${absolute}:${line}:${col}`;
    this.contextValue = "finding";

    this.command = openFileCommand(absolute, line, col);

    this.iconPath = new vscode.ThemeIcon(FINDING_ICONS[category] ?? "warning");
  }
}

/**
 * A dependency cycle (circular dependency or re-export cycle). Collapsible: the
 * label summarizes the cycle (`N files`) and the children are every file in the
 * cycle, each clickable, so the whole loop is visible rather than just the
 * entry file.
 */
class CycleItem extends vscode.TreeItem {
  readonly fileItems: ReadonlyArray<FindingItem>;

  constructor(label: string, files: ReadonlyArray<string>, category: FindingCategory) {
    super(
      label,
      files.length > 0
        ? vscode.TreeItemCollapsibleState.Collapsed
        : vscode.TreeItemCollapsibleState.None,
    );
    this.fileItems = files.map((f) => new FindingItem(path.basename(f), f, 1, 0, category));
    const { relative } = resolveWorkspaceFilePath(files[0] ?? "");
    this.description = relative ? middleElidePath(relative) : undefined;
    this.tooltip = files.map((f) => resolveWorkspaceFilePath(f).absolute).join("\n");
    this.contextValue = "cycle";
    this.iconPath = new vscode.ThemeIcon(FINDING_ICONS[category] ?? "warning");
  }
}

export class DeadCodeTreeProvider implements vscode.TreeDataProvider<DeadCodeItem> {
  private result: FallowCheckResult | null = null;
  private view: vscode.TreeView<DeadCodeItem> | null = null;

  private readonly _onDidChangeTreeData = new vscode.EventEmitter<
    DeadCodeItem | undefined | null | void
  >();
  readonly onDidChangeTreeData = this._onDidChangeTreeData.event;

  setView(view: vscode.TreeView<DeadCodeItem>): void {
    this.view = view;
  }

  update(result: FallowCheckResult | null): void {
    this.result = result;
    this._onDidChangeTreeData.fire();
    this.updateBadge();
  }

  private updateBadge(): void {
    if (!this.view) {
      return;
    }
    if (!this.result) {
      this.view.badge = undefined;
      return;
    }
    const count = countDiagnosticErrorFindings(this.result);

    this.view.badge =
      count > 0 ? { value: count, tooltip: `${count} error${count === 1 ? "" : "s"}` } : undefined;
  }

  getTreeItem(element: DeadCodeItem): vscode.TreeItem {
    return element;
  }

  getChildren(element?: DeadCodeItem): DeadCodeItem[] {
    if (element instanceof CategoryItem) {
      return [...element.items];
    }

    if (element instanceof CycleItem) {
      return [...element.fileItems];
    }

    if (!this.result) {
      return [];
    }

    const categories: DeadCodeItem[] = [];

    const addCategory = (
      category: FindingCategory,
      items: ReadonlyArray<FindingItem | CycleItem>,
      findings?: number,
      counted?: number,
    ): void => {
      if (items.length > 0) {
        categories.push(new CategoryItem(category, items, findings, counted));
      }
    };

    addCategory(
      "unused-files",
      this.result.unused_files.map(
        (f) => new FindingItem(path.basename(f.path), f.path, 1, 0, "unused-files"),
      ),
    );

    addCategory(
      "unused-exports",
      this.result.unused_exports.map(
        (e) => new FindingItem(e.export_name, e.path, e.line, e.col, "unused-exports"),
      ),
    );

    addCategory(
      "unused-types",
      this.result.unused_types.map(
        (e) => new FindingItem(e.export_name, e.path, e.line, e.col, "unused-types"),
      ),
    );

    addCategory(
      "private-type-leaks",
      (this.result.private_type_leaks ?? []).map(
        (l) =>
          new FindingItem(
            `${l.export_name} -> ${l.type_name}`,
            l.path,
            l.line,
            l.col,
            "private-type-leaks",
          ),
      ),
    );

    addCategory(
      "unused-dependencies",
      this.result.unused_dependencies.map(
        (d) => new FindingItem(d.package_name, d.path, d.line, 0, "unused-dependencies"),
      ),
    );

    addCategory(
      "unused-dev-dependencies",
      this.result.unused_dev_dependencies.map(
        (d) => new FindingItem(d.package_name, d.path, d.line, 0, "unused-dev-dependencies"),
      ),
    );

    if (this.result.unused_optional_dependencies) {
      addCategory(
        "unused-optional-dependencies",
        this.result.unused_optional_dependencies.map(
          (d) => new FindingItem(d.package_name, d.path, d.line, 0, "unused-optional-dependencies"),
        ),
      );
    }

    addCategory(
      "unused-enum-members",
      this.result.unused_enum_members.map(
        (m) =>
          new FindingItem(
            `${m.parent_name}.${m.member_name}`,
            m.path,
            m.line,
            m.col,
            "unused-enum-members",
          ),
      ),
    );

    addCategory(
      "unused-class-members",
      this.result.unused_class_members.map(
        (m) =>
          new FindingItem(
            `${m.parent_name}.${m.member_name}`,
            m.path,
            m.line,
            m.col,
            "unused-class-members",
          ),
      ),
    );

    if (this.result.unused_store_members) {
      addCategory(
        "unused-store-member",
        this.result.unused_store_members.map(
          (m) =>
            new FindingItem(
              `${m.parent_name}.${m.member_name}`,
              m.path,
              m.line,
              m.col,
              "unused-store-member",
            ),
        ),
      );
    }
    if (this.result.unused_namespace_members) {
      addCategory(
        "unused-namespace-member",
        this.result.unused_namespace_members.map(
          (m) =>
            new FindingItem(
              `${m.parent_name}.${m.member_name}`,
              m.path,
              m.line,
              m.col,
              "unused-namespace-member",
            ),
        ),
      );
    }
    if (this.result.unused_protected_class_members) {
      addCategory(
        "unused-protected-class-member",
        this.result.unused_protected_class_members.map(
          (m) =>
            new FindingItem(
              `${m.parent_name}.${m.member_name}`,
              m.path,
              m.line,
              m.col,
              "unused-protected-class-member",
            ),
        ),
      );
    }
    if (this.result.unused_frozen_object_members) {
      addCategory(
        "unused-frozen-object-member",
        this.result.unused_frozen_object_members.map(
          (m) =>
            new FindingItem(
              `${m.parent_name}.${m.member_name}`,
              m.path,
              m.line,
              m.col,
              "unused-frozen-object-member",
            ),
        ),
      );
    }
    if (this.result.namespace_escapes) {
      addCategory(
        "namespace-escape",
        this.result.namespace_escapes.map(
          (e) => new FindingItem(e.local_name, e.path, e.line, e.col, "namespace-escape"),
        ),
      );
    }
    if (this.result.test_only_exports) {
      addCategory(
        "test-only-export",
        this.result.test_only_exports.map(
          (e) => new FindingItem(e.export_name, e.path, e.line, e.col, "test-only-export"),
        ),
      );
    }
    if (this.result.test_only_files) {
      addCategory(
        "test-only-file",
        this.result.test_only_files.map(
          (f) => new FindingItem(f.path, f.path, 1, 0, "test-only-file"),
        ),
      );
    }
    if (this.result.unconsumed_workspace_exports) {
      addCategory(
        "unconsumed-workspace-export",
        this.result.unconsumed_workspace_exports.map(
          (e) =>
            new FindingItem(
              `${e.package_name} ${e.subpath}`,
              e.path,
              e.line,
              0,
              "unconsumed-workspace-export",
            ),
        ),
      );
    }
    if (this.result.unused_package_imports) {
      addCategory(
        "unused-package-import",
        this.result.unused_package_imports.map(
          (u) =>
            new FindingItem(
              `${u.package_name} ${u.specifier}`,
              u.path,
              u.line,
              0,
              "unused-package-import",
            ),
        ),
      );
    }
    if (this.result.missing_package_targets) {
      addCategory(
        "missing-package-target",
        this.result.missing_package_targets.map(
          (m) =>
            new FindingItem(
              `${m.package_name} ${m.field}[${m.specifier}] -> ${m.target}`,
              m.path,
              m.line,
              0,
              "missing-package-target",
            ),
        ),
      );
    }
    if (this.result.low_signal_tests) {
      addCategory(
        "low-signal-test",
        this.result.low_signal_tests.map(
          (t) =>
            new FindingItem(
              `${t.category}: ${t.evidence}`,
              t.path,
              t.line,
              t.col,
              "low-signal-test",
            ),
        ),
      );
    }
    if (this.result.missing_unique_constraints) {
      addCategory(
        "missing-unique-constraint",
        this.result.missing_unique_constraints.map(
          (c) =>
            new FindingItem(
              `${c.model}(${c.fields.join(", ")})`,
              c.path,
              c.line,
              c.col,
              "missing-unique-constraint",
            ),
        ),
      );
    }

    if (this.result.unused_server_actions) {
      addCategory(
        "unused-server-action",
        this.result.unused_server_actions.map(
          (a) => new FindingItem(a.action_name, a.path, a.line, a.col, "unused-server-action"),
        ),
      );
    }

    if (this.result.unused_load_data_keys) {
      addCategory(
        "unused-load-data-keys",
        this.result.unused_load_data_keys.map(
          (k) => new FindingItem(k.key_name, k.path, k.line, k.col, "unused-load-data-keys"),
        ),
      );
    }

    if (this.result.unused_component_props) {
      addCategory(
        "unused-component-prop",
        this.result.unused_component_props.map(
          (p) =>
            new FindingItem(
              `${p.component_name}.${p.prop_name}`,
              p.path,
              p.line,
              p.col,
              "unused-component-prop",
            ),
        ),
      );
    }

    if (this.result.absent_component_props) {
      addCategory(
        "absent-component-prop",
        this.result.absent_component_props.map(
          (p) =>
            new FindingItem(
              `${p.component_name}.${p.prop_name} (review)`,
              p.path,
              p.line,
              p.col,
              "absent-component-prop",
            ),
        ),
      );
    }

    if (this.result.constant_parameters) {
      addCategory(
        "constant-parameter",
        this.result.constant_parameters.map(
          (p) =>
            new FindingItem(
              `${p.function_name}(${p.parameter_name}) (review)`,
              p.path,
              p.line,
              p.col,
              "constant-parameter",
            ),
        ),
      );
    }

    if (this.result.unused_return_keys) {
      addCategory(
        "unused-return-key",
        this.result.unused_return_keys.map(
          (p) =>
            new FindingItem(
              `${p.function_name}().${p.key_name} (review)`,
              p.path,
              p.line,
              p.col,
              "unused-return-key",
            ),
        ),
      );
    }

    if (this.result.unused_argument_keys) {
      addCategory(
        "unused-argument-key",
        this.result.unused_argument_keys.map(
          (p) =>
            new FindingItem(
              `${p.function_name}(${p.parameter_name ? `${p.parameter_name}.${p.key_name}` : `{ ${p.key_name} }`}) (review)`,
              p.path,
              p.line,
              p.col,
              "unused-argument-key",
            ),
        ),
      );
    }

    if (this.result.absent_component_slots) {
      addCategory(
        "absent-component-slot",
        this.result.absent_component_slots.map(
          (p) =>
            new FindingItem(
              `${p.component_name}#${p.slot_name} (review)`,
              p.path,
              p.line,
              p.col,
              "absent-component-slot",
            ),
        ),
      );
    }

    if (this.result.absent_component_listeners) {
      addCategory(
        "absent-component-listener",
        this.result.absent_component_listeners.map(
          (p) =>
            new FindingItem(
              `${p.component_name}.${p.emit_name} (review)`,
              p.path,
              p.line,
              p.col,
              "absent-component-listener",
            ),
        ),
      );
    }

    if (this.result.unused_component_emits) {
      addCategory(
        "unused-component-emit",
        this.result.unused_component_emits.map(
          (e) =>
            new FindingItem(
              `${e.component_name}.${e.emit_name}`,
              e.path,
              e.line,
              e.col,
              "unused-component-emit",
            ),
        ),
      );
    }

    if (this.result.unused_component_inputs) {
      addCategory(
        "unused-component-input",
        this.result.unused_component_inputs.map(
          (i) =>
            new FindingItem(
              `${i.component_name}.${i.input_name}`,
              i.path,
              i.line,
              i.col,
              "unused-component-input",
            ),
        ),
      );
    }

    if (this.result.unused_component_outputs) {
      addCategory(
        "unused-component-output",
        this.result.unused_component_outputs.map(
          (o) =>
            new FindingItem(
              `${o.component_name}.${o.output_name}`,
              o.path,
              o.line,
              o.col,
              "unused-component-output",
            ),
        ),
      );
    }

    if (this.result.unused_svelte_events) {
      addCategory(
        "unused-svelte-event",
        this.result.unused_svelte_events.map(
          (e) =>
            new FindingItem(
              `${e.component_name}.${e.event_name}`,
              e.path,
              e.line,
              e.col,
              "unused-svelte-event",
            ),
        ),
      );
    }

    if (this.result.unused_effect_layers) {
      addCategory(
        "unused-effect-layer",
        this.result.unused_effect_layers.map(
          (layer) =>
            new FindingItem(layer.name, layer.path, layer.line, layer.col, "unused-effect-layer"),
        ),
      );
    }

    if (this.result.unused_tagged_errors) {
      addCategory(
        "unused-tagged-error",
        this.result.unused_tagged_errors.map(
          (error) =>
            new FindingItem(error.name, error.path, error.line, error.col, "unused-tagged-error"),
        ),
      );
    }

    if (this.result.unproduced_catch_tags) {
      addCategory(
        "unproduced-catch-tag",
        this.result.unproduced_catch_tags.map(
          (catchTag) =>
            new FindingItem(
              catchTag.tag,
              catchTag.path,
              catchTag.line,
              catchTag.col,
              "unproduced-catch-tag",
            ),
        ),
      );
    }

    if (this.result.unrendered_components) {
      addCategory(
        "unrendered-component",
        this.result.unrendered_components.map(
          (c) => new FindingItem(c.component_name, c.path, c.line, c.col, "unrendered-component"),
        ),
      );
    }

    if (this.result.unprovided_injects) {
      addCategory(
        "unprovided-inject",
        this.result.unprovided_injects.map(
          (i) => new FindingItem(i.key_name, i.path, i.line, i.col, "unprovided-inject"),
        ),
      );
    }

    if (this.result.writes_outside_transaction) {
      addCategory(
        "write-outside-transaction",
        this.result.writes_outside_transaction.map(
          (w) => new FindingItem(w.callee, w.path, w.line, w.col, "write-outside-transaction"),
        ),
      );
    }

    if (this.result.invalid_client_exports) {
      addCategory(
        "invalid-client-export",
        this.result.invalid_client_exports.map(
          (e) => new FindingItem(e.export_name, e.path, e.line, e.col, "invalid-client-export"),
        ),
      );
    }

    if (this.result.mixed_client_server_barrels) {
      addCategory(
        "mixed-client-server-barrel",
        this.result.mixed_client_server_barrels.map(
          (b) =>
            new FindingItem(
              `${b.client_origin} + ${b.server_origin}`,
              b.path,
              b.line,
              b.col,
              "mixed-client-server-barrel",
            ),
        ),
      );
    }

    if (this.result.misplaced_directives) {
      addCategory(
        "misplaced-directive",
        this.result.misplaced_directives.map(
          (d) => new FindingItem(d.directive, d.path, d.line, d.col, "misplaced-directive"),
        ),
      );
    }

    if (this.result.route_collisions) {
      addCategory(
        "route-collision",
        this.result.route_collisions.map(
          (r) => new FindingItem(r.url, r.path, r.line, r.col, "route-collision"),
        ),
      );
    }

    if (this.result.dynamic_segment_name_conflicts) {
      addCategory(
        "dynamic-segment-name-conflict",
        this.result.dynamic_segment_name_conflicts.map(
          (c) =>
            new FindingItem(
              `${c.position} (${c.conflicting_segments.join(" vs ")})`,
              c.path,
              c.line,
              c.col,
              "dynamic-segment-name-conflict",
            ),
        ),
      );
    }

    addCategory(
      "unresolved-imports",
      this.result.unresolved_imports.map(
        (i) => new FindingItem(i.specifier, i.path, i.line, i.col, "unresolved-imports"),
      ),
    );

    addCategory(
      "unlisted-dependencies",
      this.result.unlisted_dependencies.flatMap((d) =>
        d.imported_from.map(
          (site) =>
            new FindingItem(
              d.package_name,
              site.path,
              site.line,
              site.col,
              "unlisted-dependencies",
            ),
        ),
      ),
      this.result.unlisted_dependencies.length,
    );

    addCategory(
      "unlisted-binaries",
      (this.result.unlisted_binaries ?? []).flatMap((b) =>
        b.used_in.map(
          (site) =>
            new FindingItem(b.binary_name, site.path, site.line, site.col, "unlisted-binaries"),
        ),
      ),
      this.result.unlisted_binaries?.length,
    );

    addCategory(
      "duplicate-exports",
      this.result.duplicate_exports.flatMap((d) =>
        d.locations.map(
          (loc) => new FindingItem(d.export_name, loc.path, loc.line, loc.col, "duplicate-exports"),
        ),
      ),
      this.result.duplicate_exports.length,
    );

    if (this.result.duplicate_export_aliases) {
      addCategory(
        "duplicate-export-aliases",
        this.result.duplicate_export_aliases.map(
          (alias) =>
            new FindingItem(
              `${alias.local_name} as ${alias.export_names.join(", ")}`,
              alias.path,
              alias.line,
              alias.col,
              "duplicate-export-aliases",
            ),
        ),
      );
    }

    if (this.result.type_only_dependencies) {
      addCategory(
        "type-only-dependencies",
        this.result.type_only_dependencies.map(
          (d) => new FindingItem(d.package_name, d.path, d.line, 0, "type-only-dependencies"),
        ),
      );
    }

    if (this.result.test_only_dependencies) {
      addCategory(
        "test-only-dependencies",
        this.result.test_only_dependencies.map(
          (d) => new FindingItem(d.package_name, d.path, d.line, 0, "test-only-dependencies"),
        ),
      );
    }

    if (this.result.dev_dependencies_in_production) {
      addCategory(
        "dev-dependencies-in-production",
        this.result.dev_dependencies_in_production.map(
          (d) =>
            new FindingItem(d.package_name, d.path, d.line, 0, "dev-dependencies-in-production"),
        ),
      );
    }

    if (this.result.circular_dependencies) {
      addCategory(
        "circular-dependencies",
        this.result.circular_dependencies.map(
          (c) => new CycleItem(`${c.length} files`, c.files, "circular-dependencies"),
        ),
      );
    }

    if (this.result.re_export_cycles) {
      addCategory(
        "re-export-cycles",
        this.result.re_export_cycles.map(
          (c) =>
            new CycleItem(
              c.kind === "self-loop" ? "Self-loop" : `${c.files.length} files`,
              c.files,
              "re-export-cycles",
            ),
        ),
      );
    }

    if (this.result.package_cycles) {
      addCategory(
        "package-cycles",
        this.result.package_cycles.map(
          (c) =>
            new CycleItem(
              [...c.packages, c.packages[0]].join(" -> ") +
                (c.group_truncated ? ` (${PACKAGE_GROUP_TRUNCATED_NOTE})` : ""),
              c.edges.map((edge) => edge.path),
              "package-cycles",
            ),
        ),
      );
    }

    addCategory(
      "boundary-violation",
      (this.result.boundary_violations ?? []).map(
        (v) =>
          new FindingItem(
            `${v.from_zone} -> ${v.to_zone}`,
            v.from_path,
            v.line,
            v.col,
            "boundary-violation",
          ),
      ),
    );
    addCategory(
      "boundary-coverage",
      (this.result.boundary_coverage_violations ?? []).map(
        (v) =>
          new FindingItem("Unmatched boundary zone", v.path, v.line, v.col, "boundary-coverage"),
      ),
    );
    addCategory(
      "boundary-call-violation",
      (this.result.boundary_call_violations ?? []).map(
        (v) =>
          new FindingItem(
            `${v.zone}: ${v.callee}`,
            v.path,
            v.line,
            v.col,
            "boundary-call-violation",
          ),
      ),
    );

    if (this.result.policy_violations) {
      addCategory(
        "policy-violations",
        this.result.policy_violations.map(
          (v) =>
            new FindingItem(`${v.pack}/${v.rule_id}`, v.path, v.line, v.col, "policy-violations"),
        ),
      );
    }

    if (this.result.stale_suppressions) {
      addCategory(
        "stale-suppressions",
        this.result.stale_suppressions.map(
          (s) =>
            new FindingItem(
              staleSuppressionLabel(s.origin),
              s.path,
              s.line,
              s.col,
              "stale-suppressions",
            ),
        ),
      );
    }

    if (this.result.unused_catalog_entries) {
      addCategory(
        "unused-catalog-entries",
        this.result.unused_catalog_entries.map(
          (entry) =>
            new FindingItem(
              entry.catalog_name === "default"
                ? entry.entry_name
                : `${entry.entry_name} (${entry.catalog_name})`,
              entry.path,
              entry.line,
              0,
              "unused-catalog-entries",
            ),
        ),
      );
    }

    if (this.result.empty_catalog_groups) {
      addCategory(
        "empty-catalog-groups",
        this.result.empty_catalog_groups.map(
          (group) =>
            new FindingItem(group.catalog_name, group.path, group.line, 0, "empty-catalog-groups"),
        ),
      );
    }

    if (this.result.unresolved_catalog_references) {
      addCategory(
        "unresolved-catalog-references",
        this.result.unresolved_catalog_references.map(
          (finding) =>
            new FindingItem(
              finding.catalog_name === "default"
                ? finding.entry_name
                : `${finding.entry_name} (${finding.catalog_name})`,
              finding.path,
              finding.line,
              0,
              "unresolved-catalog-references",
            ),
        ),
      );
    }

    if (this.result.unused_dependency_overrides) {
      addCategory(
        "unused-dependency-overrides",
        this.result.unused_dependency_overrides.map(
          (finding) =>
            new FindingItem(
              `${finding.raw_key} (${finding.source})`,
              finding.path,
              finding.line,
              0,
              "unused-dependency-overrides",
            ),
        ),
      );
    }

    if (this.result.misconfigured_dependency_overrides) {
      addCategory(
        "misconfigured-dependency-overrides",
        this.result.misconfigured_dependency_overrides.map(
          (finding) =>
            new FindingItem(
              `${finding.raw_key} (${finding.source})`,
              finding.path,
              finding.line,
              0,
              "misconfigured-dependency-overrides",
            ),
        ),
      );
    }

    this.addComponentHealthCategories(addCategory);

    return categories;
  }

  /**
   * The opt-in component health signals. Each item sits at the component the
   * CLI anchors the finding to: the source hop of a prop drilling chain, the
   * wrapper, or the component with the shared prop shape.
   */
  private addComponentHealthCategories(
    addCategory: (
      category: FindingCategory,
      items: ReadonlyArray<FindingItem>,
      findings?: number,
      counted?: number,
    ) => void,
  ): void {
    if (!this.result) {
      return;
    }
    if (this.result.prop_drilling_chains) {
      addCategory(
        "prop-drilling",
        this.result.prop_drilling_chains.flatMap((chain) => {
          const source = chain.hops[0];
          if (!source) {
            return [];
          }
          const trail = chain.hops.map((hop) => hop.component).join(" -> ");
          return [
            new FindingItem(
              `${chain.prop}: ${trail}`,
              source.file,
              source.line,
              0,
              "prop-drilling",
            ),
          ];
        }),
        this.result.prop_drilling_chains.length,
        countEnforcedFindings(this.result, "prop_drilling_chains"),
      );
    }
    if (this.result.thin_wrappers) {
      addCategory(
        "thin-wrapper",
        this.result.thin_wrappers.map(
          (wrapper) =>
            new FindingItem(
              `${wrapper.component} -> ${wrapper.child_component}`,
              wrapper.file,
              wrapper.line,
              0,
              "thin-wrapper",
            ),
        ),
        this.result.thin_wrappers.length,
        countEnforcedFindings(this.result, "thin_wrappers"),
      );
    }
    if (this.result.duplicate_prop_shapes) {
      addCategory(
        "duplicate-prop-shape",
        this.result.duplicate_prop_shapes.map(
          (shape) =>
            new FindingItem(
              `${shape.component} {${shape.shape.join(", ")}}`,
              shape.file,
              shape.line,
              0,
              "duplicate-prop-shape",
            ),
        ),
        this.result.duplicate_prop_shapes.length,
        countEnforcedFindings(this.result, "duplicate_prop_shapes"),
      );
    }
  }

  dispose(): void {
    this._onDidChangeTreeData.dispose();
  }
}

type DuplicateItem = CloneFamilyItem | CloneInstanceItem;

class CloneFamilyItem extends vscode.TreeItem {
  readonly instances: ReadonlyArray<CloneInstanceItem>;

  constructor(group: CloneGroupFinding) {
    const instanceItems = group.instances.map(
      (inst) => new CloneInstanceItem(inst.file, inst.start_line, inst.end_line),
    );
    // Name the clone by what it is: fallow's dominant repeated identifier (e.g.
    // a shared `parseCsv` function), falling back to the first instance's file
    // basename when the clone has no clear name. The list is already ordered by
    // impact, so an opaque "Clone #N" ordinal is not needed.
    const name =
      group.suggested_name ??
      (group.instances[0] ? path.basename(group.instances[0].file) : "Duplicated code");
    const count = group.instances.length;
    super(name, vscode.TreeItemCollapsibleState.Collapsed);
    this.description = `${group.line_count} lines · ${count} instance${count === 1 ? "" : "s"}`;
    this.tooltip = `${name}\n${group.line_count} lines · ${count} instance${count === 1 ? "" : "s"} · ${group.fingerprint}`;
    this.instances = instanceItems;
    this.contextValue = "cloneFamily";
    this.iconPath = new vscode.ThemeIcon("files");
  }
}

class CloneInstanceItem extends vscode.TreeItem {
  constructor(
    readonly filePath: string,
    readonly startLine: number,
    readonly endLine: number,
  ) {
    const basename = path.basename(filePath);
    super(`${basename}:${startLine}-${endLine}`, vscode.TreeItemCollapsibleState.None);

    const { absolute, relative } = resolveWorkspaceFilePath(filePath);

    this.description = middleElidePath(relative);
    this.tooltip = `${absolute}:${startLine}-${endLine}`;
    this.contextValue = "cloneInstance";

    this.command = openFileCommand(absolute, startLine, 0, endLine, 0);

    this.iconPath = new vscode.ThemeIcon("copy");
  }
}

export class DuplicationTreeProvider implements vscode.TreeDataProvider<DuplicateItem> {
  private result: FallowDuplicationResult | null = null;

  private readonly _onDidChangeTreeData = new vscode.EventEmitter<
    DuplicateItem | undefined | null | void
  >();
  readonly onDidChangeTreeData = this._onDidChangeTreeData.event;

  update(result: FallowDuplicationResult | null): void {
    this.result = result;
    this._onDidChangeTreeData.fire();
  }

  getTreeItem(element: DuplicateItem): vscode.TreeItem {
    return element;
  }

  getChildren(element?: DuplicateItem): DuplicateItem[] {
    if (element instanceof CloneFamilyItem) {
      return [...element.instances];
    }

    if (!this.result) {
      return [];
    }

    return sortCloneGroupsBySize(this.result.clone_groups).map(
      (group) => new CloneFamilyItem(group),
    );
  }

  dispose(): void {
    this._onDidChangeTreeData.dispose();
  }
}
