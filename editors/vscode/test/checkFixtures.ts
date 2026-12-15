import type { FallowCheckResult } from "../src/types.js";
import { RESULT_KEYS } from "../src/generated/rules.js";

const summaryKeys = [
  "total_findings",
  "unused_files",
  "unused_exports",
  "unused_types",
  "private_type_leaks",
  "unused_dependencies",
  "unused_enum_members",
  "unused_class_members",
  "unresolved_imports",
  "unlisted_dependencies",
  "duplicate_exports",
  "type_only_dependencies",
  "test_only_dependencies",
  "circular_dependencies",
  "boundary_violations",
  "stale_suppressions",
  "unused_catalog_entries",
  "empty_catalog_groups",
  "unresolved_catalog_references",
  "unused_dependency_overrides",
  "misconfigured_dependency_overrides",
] as const satisfies ReadonlyArray<keyof FallowCheckResult["summary"]>;

const emptySummary = (): FallowCheckResult["summary"] =>
  Object.fromEntries(summaryKeys.map((key) => [key, 0])) as unknown as FallowCheckResult["summary"];

type FindingCollections = Pick<FallowCheckResult, (typeof RESULT_KEYS)[keyof typeof RESULT_KEYS]>;

const emptyFindingCollections = (): FindingCollections =>
  Object.fromEntries(Object.values(RESULT_KEYS).map((key) => [key, []])) as unknown as FindingCollections;

export const emptyCheck = (): FallowCheckResult => ({
  schema_version: 1,
  version: "0.0.0-test",
  elapsed_ms: 0,
  total_findings: 0,
  ...emptyFindingCollections(),
  summary: emptySummary(),
});
