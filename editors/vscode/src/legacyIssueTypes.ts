import * as vscode from "vscode";
import { RULE_DEFAULTS, type RuleKey } from "./generated/rules.js";
import { openSettingsSearch } from "./openSettings.js";

const isRuleKey = (value: string): value is RuleKey => Object.hasOwn(RULE_DEFAULTS, value);

/** Recognized v3 `fallow.issueTypes` names and aliases mapped to v4 rule codes. */
const LEGACY_ISSUE_TYPES: ReadonlyMap<string, RuleKey> = new Map([
  ["absent-component-props", "absent-component-prop"],
  ["boundary-calls", "boundary-call-violation"],
  ["boundary-coverage-violations", "boundary-coverage"],
  ["boundary-violations", "boundary-violation"],
  ["catalog", "unused-catalog-entry"],
  ["circular-dependencies", "circular-dependency"],
  ["constant-parameters", "constant-parameter"],
  ["dev-dependencies-in-production", "dev-dependency-in-production"],
  ["duplicate-export-aliases", "duplicate-export-alias"],
  ["duplicate-exports", "duplicate-export"],
  ["duplicate-prop-shapes", "duplicate-prop-shape"],
  ["dynamic-segment-name-conflicts", "dynamic-segment-name-conflict"],
  ["empty-catalog", "empty-catalog-group"],
  ["empty-catalog-groups", "empty-catalog-group"],
  ["invalid-client-exports", "invalid-client-export"],
  ["low-signal-tests", "low-signal-test"],
  ["misconfigured-dependency-overrides", "misconfigured-dependency-override"],
  ["misconfigured-override", "misconfigured-dependency-override"],
  ["misconfigured-overrides", "misconfigured-dependency-override"],
  ["misplaced-directives", "misplaced-directive"],
  ["mixed-client-server-barrels", "mixed-client-server-barrel"],
  ["namespace-escapes", "namespace-escape"],
  ["package-cycles", "package-cycle"],
  ["policy-violations", "policy-violation"],
  ["private-type-leaks", "private-type-leak"],
  ["re-export-cycles", "re-export-cycle"],
  ["reexport-cycle", "re-export-cycle"],
  ["reexport-cycles", "re-export-cycle"],
  ["route-collisions", "route-collision"],
  ["stale-suppressions", "stale-suppression"],
  ["test-only-dependencies", "test-only-dependency"],
  ["test-only-exports", "test-only-export"],
  ["thin-wrappers", "thin-wrapper"],
  ["type-only-dependencies", "type-only-dependency"],
  ["unlisted-binaries", "unlisted-binary"],
  ["unlisted-dependencies", "unlisted-dependency"],
  ["unproduced-catch-tags", "unproduced-catch-tag"],
  ["unprovided-injects", "unprovided-inject"],
  ["unrendered-components", "unrendered-component"],
  ["unresolved-catalog", "unresolved-catalog-reference"],
  ["unresolved-catalog-references", "unresolved-catalog-reference"],
  ["unresolved-imports", "unresolved-import"],
  ["unused-catalog-entries", "unused-catalog-entry"],
  ["unused-class-members", "unused-class-member"],
  ["unused-component-emits", "unused-component-emit"],
  ["unused-component-inputs", "unused-component-input"],
  ["unused-component-outputs", "unused-component-output"],
  ["unused-component-props", "unused-component-prop"],
  ["unused-dependencies", "unused-dependency"],
  ["unused-dependency-overrides", "unused-dependency-override"],
  ["unused-dev-dependencies", "unused-dev-dependency"],
  ["unused-dev-deps", "unused-dev-dependency"],
  ["unused-effect-layers", "unused-effect-layer"],
  ["unused-enum-members", "unused-enum-member"],
  ["unused-exports", "unused-export"],
  ["unused-files", "unused-file"],
  ["unused-load-data-keys", "unused-load-data-key"],
  ["unused-namespace-members", "unused-namespace-member"],
  ["unused-optional-dependencies", "unused-optional-dependency"],
  ["unused-optional-deps", "unused-optional-dependency"],
  ["unused-override", "unused-dependency-override"],
  ["unused-overrides", "unused-dependency-override"],
  ["unused-protected-class-members", "unused-protected-class-member"],
  ["unused-server-actions", "unused-server-action"],
  ["unused-store-members", "unused-store-member"],
  ["unused-svelte-events", "unused-svelte-event"],
  ["unused-tagged-errors", "unused-tagged-error"],
  ["unused-types", "unused-type"],
]);

/** In v3, `boundary-violation` controlled all three boundary rules. */
const BOUNDARY_RULES: readonly RuleKey[] = [
  "boundary-violation",
  "boundary-coverage",
  "boundary-call-violation",
];

/** The v4 rules that a recognized v3 `fallow.issueTypes` key controlled. */
const rulesOfIssueType = (issueType: string): readonly RuleKey[] => {
  const rule = LEGACY_ISSUE_TYPES.get(issueType) ?? (isRuleKey(issueType) ? issueType : undefined);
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
