// The Unused lens parts of the file panel.
import type { AppState } from "./state";
import type { VizFile } from "./types";
import {
  dirname,
  findingPackageName,
  formatCount,
  isUnusedPackageFinding,
  unusedPackageFindings,
} from "./data";
import type { GenericFindingView } from "./data";
import { el } from "./dom";
import { commandHint, findingActions, sectionEl } from "./panel-parts";

/**
 * Quote one shell argument for a POSIX shell. A path with a space or a shell
 * character stays one argument; a plain path stays unquoted.
 */
export const shellQuote = (value: string): string =>
  /^[\w@%+=:,./-]+$/.test(value) ? value : `'${value.replaceAll("'", `'\\''`)}'`;

/** The command that reports whether an unused file is reachable from an entry point. */
export const unusedFileVerifyCommand = (path: string): string =>
  `fallow dead-code --trace-file ${shellQuote(path)}`;

/** The command that reports whether any file uses an unused export. */
export const unusedExportVerifyCommand = (path: string, exportName: string): string =>
  `fallow dead-code --trace ${shellQuote(`${path}:${exportName}`)}`;

/** The command that reports where a package dependency is used. */
export const unusedPackageVerifyCommand = (packageName: string): string =>
  `fallow dead-code --trace-dependency ${shellQuote(packageName)}`;

/** Dead-code evidence: the unused file itself, or its unused exports. */
export const deadCodeSection = (file: VizFile): HTMLElement | null => {
  if (file.status === "unused") {
    // The "why" now rides the "Unused file" status label on hover; this section
    // is just the verify command.
    const dead = sectionEl("Dead code");
    dead.appendChild(commandHint("Verify", unusedFileVerifyCommand(file.path)));
    return dead;
  }
  if (file.unused_exports && file.unused_exports.length > 0) {
    const dead = sectionEl("Unused exports");
    const tags = el("div", "tag-list");
    for (const name of file.unused_exports.slice(0, 20)) {
      tags.appendChild(el("span", "tag", name));
    }
    if (file.unused_exports.length > 20) {
      tags.appendChild(el("span", "muted", `… ${file.unused_exports.length - 20} more`));
    }
    dead.appendChild(tags);
    dead.appendChild(
      commandHint("Verify", unusedExportVerifyCommand(file.path, file.unused_exports[0])),
    );
    return dead;
  }
  return null;
};

/** `path:line` of a finding, or null without a path. */
const manifestLocation = (finding: GenericFindingView): string | null =>
  finding.path === null
    ? null
    : `${finding.path}${finding.line === null ? "" : `:${finding.line}`}`;

/**
 * The row fields of an unused package in a ranked list, or no fields for any
 * other finding. A package row names the package, and its manifest line says
 * where to remove it, so the row does not read as one more package.json finding.
 */
export const unusedPackageRowFields = (
  finding: GenericFindingView,
  path: string | null,
): { label?: string; dir?: string; why?: string; cells?: { value: string; cls: string }[] } => {
  const packageName = isUnusedPackageFinding(finding) ? findingPackageName(finding) : null;
  if (packageName === null) return {};
  return {
    label: packageName,
    dir: path ? dirname(path) : "",
    cells: [{ value: finding.title, cls: "sev-warn" }],
    why: `No source file imports it, listed in ${manifestLocation(finding) ?? "package.json"}`,
  };
};

/** How many unused packages a lens shows beside its file rows. */
export const unusedPackageCount = (state: AppState, lensId: string): number =>
  lensId === "unused" ? unusedPackageFindings(state.data).length : 0;

/** The empty-state copy of the Unused file list. */
export const unusedEmptyCopy = (state: AppState): string =>
  unusedPackageCount(state, "unused") > 0 ? "No unused files or exports" : "Nothing is unreachable";

/**
 * Fill a triage card figure with the unused package count when a lens has no
 * file rows but still has unused packages. Returns false when there are none.
 */
export const appendUnusedPackageFigure = (
  state: AppState,
  lensId: string,
  figure: HTMLElement,
): boolean => {
  const packages = unusedPackageCount(state, lensId);
  if (packages === 0) return false;
  figure.appendChild(el("span", "tc-num", formatCount(packages)));
  figure.appendChild(
    el("span", "tc-unit", packages === 1 ? "unused dependency" : "unused dependencies"),
  );
  return true;
};

/** An unused package entry: its name, where it is listed, and how to check it. */
const unusedPackageEl = (finding: GenericFindingView): HTMLElement => {
  const name = findingPackageName(finding) ?? finding.title;
  const article = el("article", "analysis-finding");
  article.appendChild(el("h4", undefined, name));
  const where = manifestLocation(finding);
  article.appendChild(el("div", "muted", where ? `${finding.title} in ${where}` : finding.title));
  const actions = findingActions(finding.actions);
  if (actions) article.appendChild(actions);
  article.appendChild(commandHint("Verify", unusedPackageVerifyCommand(name)));
  return article;
};

/**
 * Append the findings section of a lens. The Unused lens also gets its unused
 * package entries: they are not source files, so the file count leaves them
 * out, but the CLI reports them as dead code and the lens must show them.
 */
export const appendLensSection = (
  state: AppState,
  panel: HTMLElement,
  section: HTMLElement,
  analysisId: string,
): void => {
  panel.appendChild(section);
  const packages = analysisId === "unused" ? unusedPackageFindings(state.data) : [];
  if (packages.length === 0) return;
  const list = sectionEl(`Unused dependencies (${formatCount(packages.length)})`);
  list.appendChild(
    el(
      "p",
      "brief-purpose",
      "Listed in a package.json, but no source file imports them. The file count above leaves them out.",
    ),
  );
  for (const finding of packages) list.appendChild(unusedPackageEl(finding));
  panel.appendChild(list);
};
