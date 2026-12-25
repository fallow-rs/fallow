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

/**
 * The collapsed suppress hints of a card, one per distinct comment, or null
 * without a command. A function over several limits needs one comment per
 * rule, so each comment stays visible.
 */
const suppressDetails = (actions: FindingActionView[]): HTMLElement | null => {
  const commands = [
    ...new Set(
      actions
        .filter((action) => action.label.toLowerCase().startsWith("suppress"))
        .flatMap((action) => (action.command ? [action.command] : [])),
    ),
  ];
  if (commands.length === 0) return null;
  const more = el("details", "finding-more") as HTMLDetailsElement;
  more.appendChild(el("summary", undefined, "Suppress"));
  for (const command of commands) more.appendChild(commandHint("comment", command));
  return more;
};

/** Readable rule names of a Health `exceeded` value. */
const EXCEEDED_RULES: Readonly<Record<string, readonly string[]>> = {
  cyclomatic: ["cyclomatic complexity"],
  cognitive: ["cognitive complexity"],
  crap: ["CRAP score"],
  both: ["cyclomatic complexity", "cognitive complexity"],
  cyclomatic_crap: ["cyclomatic complexity", "CRAP score"],
  cognitive_crap: ["cognitive complexity", "CRAP score"],
  all: ["cyclomatic complexity", "cognitive complexity", "CRAP score"],
  file_lines: ["file length"],
};

/** One function that Health flagged, with every rule it breaks merged into one card. */
interface HealthFunctionCard {
  name: string;
  line: number | null;
  severity: string | null;
  metrics: Array<[string, string]>;
  rules: string[];
  actions: FindingActionView[];
}

const metricValue = (finding: GenericFindingView, label: string): string | null =>
  finding.metrics.find(([key]) => key.toLowerCase() === label)?.[1] ?? null;

const sameAction = (left: FindingActionView, right: FindingActionView): boolean =>
  left.label === right.label &&
  left.command === right.command &&
  left.description === right.description;

/**
 * Health emits one record per rule. A function over three limits arrives as
 * three records with the same file, position and name. Merge them into one
 * card that lists each rule and keeps each distinct action.
 */
export const groupHealthFunctions = (functions: GenericFindingView[]): HealthFunctionCard[] => {
  const cards = new Map<string, HealthFunctionCard>();
  for (const finding of functions) {
    const name = metricValue(finding, "name") ?? finding.title;
    const key = JSON.stringify([
      finding.path ?? finding.fileIndex,
      finding.line,
      metricValue(finding, "col"),
      name,
    ]);
    const exceeded = metricValue(finding, "exceeded");
    const rules = exceeded ? (EXCEEDED_RULES[exceeded] ?? [exceeded.replaceAll("_", " ")]) : [];
    let card = cards.get(key);
    if (!card) {
      card = {
        name,
        line: finding.line,
        severity: finding.severity,
        metrics: finding.metrics,
        rules: [],
        actions: [],
      };
      cards.set(key, card);
    } else if (severityRank(finding.severity ?? "") > severityRank(card.severity ?? "")) {
      card.severity = finding.severity;
    }
    for (const rule of rules) {
      if (!card.rules.includes(rule)) card.rules.push(rule);
    }
    for (const action of finding.actions) {
      if (!card.actions.some((known) => sameAction(known, action))) card.actions.push(action);
    }
  }
  return [...cards.values()];
};

/** "a", "a and b", "a, b and c". */
const listText = (items: readonly string[]): string =>
  items.length < 2 ? (items[0] ?? "") : `${items.slice(0, -1).join(", ")} and ${items.at(-1)}`;

/** The sentence that names every limit a function exceeds. */
export const exceededRulesText = (rules: readonly string[]): string | null =>
  rules.length === 0 ? null : `Exceeds the limit for ${listText(rules)}`;

/** Card level of a severity rank: 2 severe, 1 mild, 0 none. */
const rankLevel = (rank: number): number => {
  if (rank >= 3) return 2;
  return rank >= 2 ? 1 : 0;
};

/** One function Health flagged: where it is, which limits it exceeds, and what to do. */
const healthFunctionEl = (fn: HealthFunctionCard): HTMLElement => {
  const facts = new Map(fn.metrics.map(([label, value]) => [label.toLowerCase(), value]));
  const rank = severityRank(fn.severity ?? "");
  const card = el("article", `fn-card lvl-${rankLevel(rank)}`);
  const head = el("div", "fn-head");
  head.appendChild(el("span", "fn-title", fn.name));
  if (fn.line !== null) head.appendChild(el("span", "finding-line", `line ${fn.line}`));
  card.appendChild(head);
  const chips = functionChips(facts);
  if (chips) card.appendChild(chips);
  const rules = exceededRulesText(fn.rules);
  if (rules) card.appendChild(el("p", "fn-rules", rules));
  const steps = fn.actions.map(healthActionText).filter((text): text is string => text !== null);
  if (steps.length > 0) {
    card.appendChild(el("p", "fn-fix", [...new Set(steps)].join(", or ")));
  }
  const more = suppressDetails(fn.actions);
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
const appendHealthFunctions = (section: HTMLElement, functions: HealthFunctionCard[]): void => {
  if (functions.length === 0) return;
  section.appendChild(el("h4", "sub-head", `Functions to fix (${formatCount(functions.length)})`));
  for (const fn of functions) section.appendChild(healthFunctionEl(fn));
};

/** Health finding kinds that report a missing test path, not an exceeded limit. */
const COVERAGE_GAP_KINDS: ReadonlySet<string> = new Set([
  "coverage-gap-file",
  "coverage-gap-export",
]);

const isCoverageGap = (finding: GenericFindingView): boolean =>
  COVERAGE_GAP_KINDS.has(finding.kind);

/**
 * Why a file is in the Health list when its scores give no reason. A
 * coverage gap does not exceed a limit, so a file with only coverage gaps
 * says that no test reaches it instead of naming a threshold.
 */
export const healthFileHeading = (findings: GenericFindingView[]): string => {
  const signals = findings.filter((finding) => finding.kind !== "file-health");
  if (signals.some((finding) => !isCoverageGap(finding))) return "Health threshold exceeded";
  if (signals.some((finding) => finding.kind === "coverage-gap-file")) {
    return "No test reaches this file";
  }
  if (signals.length === 0) return "No Health findings";
  return `No test reaches ${formatCount(signals.length)} ${signals.length === 1 ? "export" : "exports"}`;
};

/**
 * The cards of a file's Health tab: functions merged per function, other
 * limit findings, and coverage gaps. The score row of the file is not a card.
 */
const healthCards = (
  findings: GenericFindingView[],
): {
  functions: HealthFunctionCard[];
  other: GenericFindingView[];
  gaps: GenericFindingView[];
} => {
  const named = findings.filter((finding) =>
    finding.metrics.some(([label]) => label.toLowerCase() === "name"),
  );
  return {
    functions: groupHealthFunctions(named),
    other: findings.filter(
      (finding) =>
        !named.includes(finding) && !isCoverageGap(finding) && finding.kind !== "file-health",
    ),
    gaps: findings.filter(isCoverageGap),
  };
};

/** How many cards the Health tab of a file shows. */
export const healthCount = (findings: GenericFindingView[]): number => {
  const { functions, other, gaps } = healthCards(findings);
  return functions.length + other.length + gaps.length;
};

/**
 * Whether the Health tab of a file has scores or function metrics to show.
 * A file with no Health finding can still have both, so the tab stays.
 */
export const healthShown = (state: AppState, id: string, fileIdx: number): boolean =>
  id === "health" &&
  (state.data.health.files.some((entry) => entry.file === fileIdx) ||
    (state.data.files[fileIdx]?.functions?.length ?? 0) > 0);

/**
 * Why a file is in the Health list. The score sentence of `healthReason`
 * describes complexity, so it does not replace the reason of a file whose
 * only findings are coverage gaps.
 */
export const healthFileReason = (
  fileHealth: VizHealthFile | undefined,
  findings: GenericFindingView[],
): string => {
  const heading = healthFileHeading(findings);
  const signals = findings.filter((finding) => finding.kind !== "file-health");
  const coverageOnly = signals.length > 0 && signals.every(isCoverageGap);
  return coverageOnly ? heading : healthReason(fileHealth, heading);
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
  const { functions, other, gaps } = healthCards(findings);
  section.appendChild(el("p", "health-reason", healthFileReason(fileHealth, findings)));
  if (fileHealth) section.appendChild(healthMetricTiles(file, fileHealth));
  appendHealthFunctions(section, functions);
  for (const finding of other) section.appendChild(genericFindingEl(finding));
  if (gaps.length > 0) {
    section.appendChild(el("h4", "sub-head", `Coverage gaps (${formatCount(gaps.length)})`));
    for (const finding of gaps) section.appendChild(genericFindingEl(finding));
  }
  return section;
};
