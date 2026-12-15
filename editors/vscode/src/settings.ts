/**
 * VS Code settings types. These shape `settings.json` entries under the
 * `fallow.*` namespace.
 */

export type { RuleConfig } from "./generated/rules.js";

export type DuplicationMode =
  | "exact"
  | "structural"
  | "loose"
  | "strict"
  | "mild"
  | "weak"
  | "semantic";

export type DiagnosticSeveritySetting = "warning" | "information" | "hint";

export type TraceLevel = "off" | "messages" | "verbose";
