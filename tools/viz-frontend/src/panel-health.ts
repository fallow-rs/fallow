// The Health tab of one file: the reason, the score tiles and each function to fix.
import type { AppState } from "./state";
import type { VizFile, VizHealthFile } from "./types";
import { analysisAvailability, findingsForFile, formatCount } from "./data";
import type { FindingActionView, GenericFindingView } from "./data";
import { el } from "./dom";
import { healthReason, severityRank } from "./explain";
import { availabilityMessage, commandHint, genericFindingEl, sectionEl } from "./panel-parts";

/** Plain next step for a Health action id, falling back to its own text. */
export const healthActionText = (action: FindingActionView): string | null => {
  const key = action.label.toLowerCase();
  if (key.startsWith("refactor")) return "Make it easier to read";
  if (key.startsWith("add tests")) return "Add tests";
  if (key.startsWith("increase coverage")) return "Add tests for the branches without coverage";
  if (key.startsWith("suppress")) return null;
  return action.description ?? null;
};

/** A metric tile: value, unit, and a tone that says whether it is a problem. */
const metricTile = (
  label: string,
  value: string,
  tone: "error" | "warn" | "ok" | "",
): HTMLElement => {
  const tile = el("div", `metric-tile${tone ? ` tone-${tone}` : ""}`);
  tile.appendChild(el("span", "mt-value", value));
  tile.appendChild(el("span", "mt-label", label));
  return tile;
};

/** Metric chips of a flagged function, keyed by the lower-cased fact label. */
const FUNCTION_METRIC_CHIPS: ReadonlyArray<{
  fact: string;
  text: (value: string) => string;
  hint: string;
}> = [
  {
    fact: "cyclomatic",
    text: (value) => `${value} branches`,
    hint: "Cyclomatic complexity: the number of paths through the function.",
  },
  {
    fact: "cognitive",
    text: (value) => `difficulty ${value}`,
    hint: "Cognitive complexity: how hard the function is to follow.",
  },
  {
    fact: "line count",
    text: (value) => `${value} lines`,
    hint: "Lines of code in the function.",
  },
];

/** Coverage chip per coverage tier; a fully covered function gets none. */
const COVERAGE_CHIPS = new Map<string, { text: string; hint: string }>([
  ["none", { text: "no tests", hint: "No test covers this function." }],
  ["partial", { text: "some tests", hint: "Tests cover part of this function." }],
]);

/** The chip row of one flagged function, or null when no fact applies. */
const functionChips = (facts: Map<string, string>): HTMLElement | null => {
  const chips = el("div", "fn-chips");
  const chip = (text: string, hint: string): void => {
    const node = el("span", "fn-chip", text);
    node.dataset.tip = hint;
    chips.appendChild(node);
  };
  for (const spec of FUNCTION_METRIC_CHIPS) {
    const value = facts.get(spec.fact);
    if (value) chip(spec.text(value), spec.hint);
  }
  const coverage = COVERAGE_CHIPS.get(facts.get("coverage tier") ?? "");
  if (coverage) chip(coverage.text, coverage.hint);
  return chips.childNodes.length > 0 ? chips : null;
};

/** The collapsed suppress hint of a finding, or null without a command. */
const suppressDetails = (finding: GenericFindingView): HTMLElement | null => {
  const suppress = finding.actions.find((action) =>
    action.label.toLowerCase().startsWith("suppress"),
  );
  if (!suppress?.command) return null;
  const more = el("details", "finding-more") as HTMLDetailsElement;
  more.appendChild(el("summary", undefined, "Suppress"));
  more.appendChild(commandHint("comment", suppress.command));
  return more;
};

/** Card level of a severity rank: 2 severe, 1 mild, 0 none. */
const rankLevel = (rank: number): number => {
  if (rank >= 3) return 2;
  return rank >= 2 ? 1 : 0;
};

/** One function Health flagged: where it is, why, and what to do. */
const healthFunctionEl = (finding: GenericFindingView): HTMLElement => {
  const facts = new Map(finding.metrics.map(([label, value]) => [label.toLowerCase(), value]));
  const rank = severityRank(finding.severity ?? "");
  const card = el("article", `fn-card lvl-${rankLevel(rank)}`);
  const head = el("div", "fn-head");
  head.appendChild(el("span", "fn-title", facts.get("name") ?? finding.title));
  if (finding.line !== null) head.appendChild(el("span", "finding-line", `line ${finding.line}`));
  card.appendChild(head);
  const chips = functionChips(facts);
  if (chips) card.appendChild(chips);
  const steps = finding.actions
    .map(healthActionText)
    .filter((text): text is string => text !== null);
  if (steps.length > 0) {
    card.appendChild(el("p", "fn-fix", [...new Set(steps)].join(", or ")));
  }
  const more = suppressDetails(finding);
  if (more) card.appendChild(more);
  return card;
};

/** Tone of a value where lower is worse. */
const lowIsBadTone = (value: number, error: number, warn: number): "error" | "warn" | "ok" => {
  if (value < error) return "error";
  return value < warn ? "warn" : "ok";
};

/** Tone of a value where higher is worse. */
const highIsBadTone = (value: number, error: number, warn: number): "error" | "warn" | "ok" => {
  if (value >= error) return "error";
  return value >= warn ? "warn" : "ok";
};

/** The three numbers that say how bad a file's health is. */
const healthMetricTiles = (file: VizFile, fileHealth: VizHealthFile): HTMLElement => {
  const mi = fileHealth.maintainability_index;
  const risk = fileHealth.crap_max;
  const tiles = el("div", "metric-tiles");
  tiles.appendChild(metricTile("maintainability", mi.toFixed(0), lowIsBadTone(mi, 50, 70)));
  tiles.appendChild(
    metricTile("change risk", formatCount(Math.round(risk)), highIsBadTone(risk, 30, 10)),
  );
  tiles.appendChild(metricTile("imported by", formatCount(file.importer_count), ""));
  return tiles;
};

/** The "Functions to fix" list of a file, appended to `section`. */
const appendHealthFunctions = (section: HTMLElement, functions: GenericFindingView[]): void => {
  if (functions.length === 0) return;
  section.appendChild(el("h4", "sub-head", `Functions to fix (${formatCount(functions.length)})`));
  for (const finding of functions) section.appendChild(healthFunctionEl(finding));
};

/**
 * The Health tab for one file: why the file is listed, three numbers that
 * say how bad it is, then each function to fix with its next step. Raw
 * analyzer fields stay out; the function table below keeps the detail.
 */
export const healthFileSection = (state: AppState, file: VizFile, fileIdx: number): HTMLElement => {
  const availability = analysisAvailability(state.data, "health");
  const section = sectionEl("Health");
  if (availability.state !== "complete") {
    section.appendChild(availabilityMessage("health", availability));
    return section;
  }
  const fileHealth = state.data.health.files.find((entry) => entry.file === fileIdx);
  const findings = findingsForFile(state.data, "health", fileIdx);
  const functions = findings.filter((finding) =>
    finding.metrics.some(([label]) => label.toLowerCase() === "name"),
  );
  const other = findings.filter(
    (finding) => !functions.includes(finding) && finding.kind !== "file-health",
  );
  const fallback = findings.length > 0 ? "Health threshold exceeded" : "No Health findings";
  section.appendChild(el("p", "health-reason", healthReason(fileHealth, fallback)));
  if (fileHealth) section.appendChild(healthMetricTiles(file, fileHealth));
  appendHealthFunctions(section, functions);
  for (const finding of other) section.appendChild(genericFindingEl(finding));
  return section;
};
