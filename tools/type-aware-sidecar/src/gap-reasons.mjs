// The order and the next action of each reason for a partial or unavailable
// result.

const REASON_ACTIONS = new Map([
  ["dynamic-behavior", "Review dynamic imports and registrations before changing this symbol."],
  [
    "virtual-dispatch",
    "Inspect interface, inherited, and virtual call sites before changing this implementation.",
  ],
  [
    "unresolved-types",
    "Repair type errors or unresolved imports affecting member accesses on this declaration and retry.",
  ],
  [
    "dynamic-member-access",
    "Replace or review computed, reflective, and string-dispatched member access before retrying.",
  ],
  [
    "decorated-declaration",
    "Review the class or member decorator contract before removing this declaration.",
  ],
  [
    "optional-contract",
    "Review the optional interface or inherited contract before removing this declaration.",
  ],
  [
    "accessor-pair",
    "Retain paired accessors unless the getter and setter are analyzed and removed together.",
  ],
  [
    "overload-set",
    "Retain overloaded members unless every declaration in the overload set is changed together.",
  ],
  ["abstract-declaration", "Retain abstract declarations because they define a class contract."],
  [
    "incomplete-project-coverage",
    "Repair every owning TypeScript project or select the complete project set and retry.",
  ],
  [
    "framework-contract-provenance",
    "Use a project layout that exposes the framework declaration's exact package provenance.",
  ],
  [
    "ambiguous-project",
    "Select projects that resolve this declaration to one consistent symbol identity.",
  ],
  [
    "blocking-diagnostics",
    "Repair structural TypeScript diagnostics in every selected project and retry.",
  ],
  [
    "svelte-virtual-module-exports",
    "Run svelte-check for framework diagnostics. See https://fallow.tools/docs/analysis/type-aware/#svelte-virtual-module-exports for supported Svelte project setup.",
  ],
  [
    "unknown-entry-point",
    "Refresh the package entry points or pass project-relative source entry points.",
  ],
  [
    "no-api-entry-point",
    "Point a package.json exports, main, module, or types field at a TypeScript source file of the public API, or select the tsconfig.json of each package that has one, then retry.",
  ],
]);
const DEFAULT_REASON_ACTION =
  "Narrow the query to a specific symbol, entry point, or healthy TypeScript project and retry.";
export const REASON_PRIORITY = new Map([
  ["blocking-diagnostics", 0],
  ["svelte-virtual-module-exports", 1],
  ["incomplete-project-coverage", 2],
  ["framework-contract-provenance", 3],
  ["ambiguous-project", 4],
  ["unknown-symbol", 5],
  ["unknown-entry-point", 6],
  ["no-api-entry-point", 6],
  ["decorated-declaration", 7],
  ["optional-contract", 8],
  ["accessor-pair", 9],
  ["overload-set", 10],
  ["abstract-declaration", 11],
  ["unresolved-types", 12],
  ["dynamic-member-access", 13],
  ["virtual-dispatch", 14],
  ["dynamic-behavior", 15],
  ["evidence-limit", 16],
]);

export const actionForReason = (reasonCode) =>
  REASON_ACTIONS.get(reasonCode) ?? DEFAULT_REASON_ACTION;
