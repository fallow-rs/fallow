import * as vscode from "vscode";
import { RULE_DEFAULTS, type RuleKey } from "./generated/rules.js";
import { openSettingsSearch } from "./openSettings.js";

const isRuleKey = (value: string): value is RuleKey => Object.hasOwn(RULE_DEFAULTS, value);

/** The v3 names whose v4 code is not the singular form of the name. */
const IRREGULAR_NAMES: ReadonlyMap<string, RuleKey> = new Map([
  ["boundary-calls", "boundary-call-violation"],
  ["boundary-coverage-violations", "boundary-coverage"],
  ["catalog", "unused-catalog-entry"],
  ["duplicate-export-aliases", "duplicate-export-alias"],
  ["empty-catalog", "empty-catalog-group"],
  ["misconfigured-override", "misconfigured-dependency-override"],
  ["misconfigured-overrides", "misconfigured-dependency-override"],
  ["reexport-cycle", "re-export-cycle"],
  ["reexport-cycles", "re-export-cycle"],
  ["unresolved-catalog", "unresolved-catalog-reference"],
  ["unused-dev-deps", "unused-dev-dependency"],
  ["unused-optional-deps", "unused-optional-dependency"],
  ["unused-override", "unused-dependency-override"],
  ["unused-overrides", "unused-dependency-override"],
]);

/** In v3, each boundary name controlled all three boundary rules. */
const BOUNDARY_RULES: readonly RuleKey[] = [
  "boundary-violation",
  "boundary-coverage",
  "boundary-call-violation",
];

/** The v4 rules that a v3 `fallow.issueTypes` key controlled. */
const rulesOfIssueType = (issueType: string): readonly RuleKey[] => {
  const singular = issueType.replace(/ies(?=-|$)/, "y").replace(/s$/, "");
  const rule = IRREGULAR_NAMES.get(issueType) ?? [issueType, singular].find(isRuleKey);
  if (rule === undefined) {
    return [];
  }
  return BOUNDARY_RULES.includes(rule) ? BOUNDARY_RULES : [rule];
};

const toggles = (configured: unknown): ReadonlyArray<readonly [string, boolean]> =>
  typeof configured === "object" && configured !== null
    ? Object.entries(configured).filter(
        (entry): entry is [string, boolean] => typeof entry[1] === "boolean",
      )
    : [];

/** The entries of a rule setting that Fallow can use. A settings file can hold any JSON value. */
export const ruleEntries = (configured: unknown): ReadonlyArray<readonly [RuleKey, boolean]> =>
  toggles(configured).flatMap(([key, enabled]) =>
    isRuleKey(key) ? [[key, enabled] as const] : [],
  );

/** The entries of a v3 `fallow.issueTypes` value, under their v4 rule codes. */
export const legacyRuleEntries = (
  configured: unknown,
): ReadonlyArray<readonly [RuleKey, boolean]> =>
  toggles(configured).flatMap(([key, enabled]) =>
    rulesOfIssueType(key).map((rule) => [rule, enabled] as const),
  );

const OPEN_SETTINGS = "Open Settings";
let warned = false;

/** Tells the user one time per session that `fallow.rules` replaces `fallow.issueTypes`. */
export const warnLegacyIssueTypes = async (): Promise<void> => {
  if (warned) {
    return;
  }
  warned = true;
  const choice = await vscode.window.showWarningMessage(
    "Fallow: `fallow.rules` replaces the `fallow.issueTypes` setting. Move your values to `fallow.rules` and use the rule codes, for example `unused-export`. Then remove `fallow.issueTypes` from settings.json. Fallow ignores the old setting when `fallow.rules` is set.",
    OPEN_SETTINGS,
  );
  if (choice === OPEN_SETTINGS) {
    await openSettingsSearch("fallow.rules");
  }
};
