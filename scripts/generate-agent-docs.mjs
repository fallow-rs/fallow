#!/usr/bin/env node
/**
 * Generate the agent-facing doc tables in the fallow skill tree from the
 * `fallow schema` capability manifest (issues #1188 and #1189).
 *
 * Targets: `<target>/SKILL.md` and, when present,
 * `<target>/references/cli-reference.md` (the command index), every
 * `<target>/references/cli/*.md` file (one per command or shared topic),
 * `<target>/references/issue-types.md` and `<target>/references/mcp.md`.
 * SKILL.md sections:
 *
 *   <!-- generated:commands:start -->    ... <!-- generated:commands:end -->
 *   <!-- generated:issue-types:start --> ... <!-- generated:issue-types:end -->
 *   <!-- generated:task-matrix:start --> ... <!-- generated:task-matrix:end -->
 *
 * references/mcp.md carries the `generated:mcp-tools:*` section (moved out of
 * SKILL.md so the always-loaded entry file stays lean; SKILL.md keeps only a
 * pointer) and the `generated:mcp-resources:*` section (the resource
 * catalogue the server lists under resources/list and
 * resources/templates/list). CLI reference sections use `generated:flags:*` markers for global
 * flags, bare `fallow` combined-mode flags, command-local flags, and the
 * dead-code issue filter table. The CLI reference is split over several files
 * so that each file fits in one MCP response; a section lives in exactly one of
 * them, and a section that two files carry fails the run.
 *
 * A target whose text contains NEITHER marker of a section has not adopted
 * that section and is skipped; a half-present marker pair still fails loudly.
 *
 * Merge-splice contract:
 * - IDENTITY columns are always regenerated from the manifest (row set, ids,
 *   filter flags, fixable, suppress comments; kind/license/key-params on
 *   mcp-tools; name/MIME/template on mcp-resources; Type, Default and
 *   Description on flag tables). A flag Description is the long help of the
 *   flag when it has one, else the short help, so the clap doc comment is the
 *   one source of flag prose.
 * - CURATED columns (`Purpose` and `Key Flags` on commands, `Description` on
 *   issue-types, mcp-tools, and mcp-resources) are hand-owned: existing cells are preserved
 *   across regenerations, keyed by the row id in the first column. New rows
 *   seed the curated cell from the manifest; rows whose id left the manifest
 *   are dropped. Note the asymmetry: `Key params` on mcp-tools regenerates
 *   every run, while `Key Flags` on commands is seeded ONCE from the flag
 *   list and never auto-updated afterwards (hand-edit it to change it).
 * - Commands rows whose key contains a space (e.g. `coverage
 *   upload-source-maps`) document nested subcommands the schema does not
 *   enumerate; they are preserved verbatim after their parent row as long as
 *   the parent command still exists.
 * - Everything OUTSIDE the markers is hand-written and never touched. Markers
 *   live on their own lines, outside table rows.
 *
 * Curated-cell staleness gate: preserving a curated cell forever hides the case
 * where the manifest text it was written from later changes, leaving published
 * prose that describes a surface that has moved. Every run records the seed of
 * each curated cell in `scripts/agent-doc-curated-seeds.json` (outside the
 * vendored skill tree, so the public skills surface is untouched). `--check`
 * fails when a recorded seed no longer matches, naming the cell and printing
 * both seeds; a plain run re-records them, so re-accepting a seed is one
 * command. One check survives re-recording: when a `Key Flags` seed gains a
 * flag, the curated cell must name that flag, or every run fails and keeps the
 * old seed. A cell may still drop seed flags that are not new.
 *
 * Cell escaping contract: `|` becomes `\|`, newline/whitespace runs collapse
 * to one space, backticks and angle brackets pass through untouched (they
 * render fine inside table cells). Curated cells must keep pipes escaped as
 * `\|`; the row parser splits on unescaped pipes only.
 *
 * Usage:
 *   node scripts/generate-agent-docs.mjs --fallow <path-to-fallow-binary> \
 *     --target <skills-tree-dir> [--target <dir> ...] [--check] \
 *     [--expect-version <x.y.z>]
 *   node scripts/generate-agent-docs.mjs --schema <schema.json> --target <dir>
 *     --output-target <staging-dir> --seed-record-output <staging-record.json>
 *
 * `--check` renders in memory and exits 1 listing drifted sections, writing
 * nothing. `--expect-version` guards against a stale binary: the manifest's
 * `version` field must match exactly. `--seed-record` overrides the seed record
 * read for comparison, and `--seed-record-output` sends the rewritten record to
 * a staging path (required with `--output-target`).
 *
 * Run during /fallow-release (step 5c) against the canonical fallow-skills
 * tree before re-vendoring npm/fallow/skills. Zero dependencies; Node >= 18.
 */

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/** Committed record of the seed every curated cell was last accepted against.
 * It lives beside the generator, outside the vendored skill tree, so the
 * staleness gate never touches the public skills surface. */
export const CURATED_SEED_RECORD_PATH = "scripts/agent-doc-curated-seeds.json";

const SKILL_SECTION_IDS = ["task-matrix"];
// mcp-tools moved out of SKILL.md into references/mcp.md: the full 20+ tool
// catalogue is reference-grade and (when the server is connected) already
// advertised via live tool schemas, so it does not belong in the always-loaded
// entry file. SKILL.md keeps only a short pointer section.
const MCP_REFERENCE_SECTION_IDS = ["mcp-tools", "mcp-resources"];
// commands and issue-types followed mcp-tools out for the same reason: both are
// row-per-entity catalogues an agent consults on demand, and both are already
// reachable live (`fallow <command> --help`, `fallow schema`, `fallow explain
// <issue-type>`, the `fallow://issue-types` resource). SKILL.md keeps the two
// conventions an agent would otherwise invent, the dead-code filter flags and
// the suppression comment form, plus a pointer to each catalogue.
const ISSUE_TYPE_REFERENCE_SECTION_IDS = ["issue-types"];
const CLI_REFERENCE_SECTION_IDS = [
  "commands",
  "flags:global",
  "flags:fallow-combined",
  "flags:dead-code",
  "flags:dead-code-filters",
  "flags:dupes",
  "flags:fix",
  "flags:list",
  "flags:init",
  "flags:migrate",
  "flags:health",
  "flags:audit",
  "flags:trace",
  "flags:decision-surface",
  "flags:flags",
  "flags:security",
  "flags:config",
];
const SECTION_IDS = [
  ...SKILL_SECTION_IDS,
  ...MCP_REFERENCE_SECTION_IDS,
  ...ISSUE_TYPE_REFERENCE_SECTION_IDS,
  ...CLI_REFERENCE_SECTION_IDS,
];

/** Security family rows kept in the SKILL.md issue-types table; the ~47
 * per-CWE catalogue categories collapse under tainted-sink there. */
const SECURITY_FAMILY_IDS = new Set(["tainted-sink", "client-server-leak", "hardcoded-secret"]);

const MAX_SEEDED_KEY_FLAGS = 8;

const COMBINED_MODE_FLAGS = [
  "--only",
  "--skip",
  "--production",
  "--no-production",
  "--production-dead-code",
  "--production-health",
  "--production-dupes",
  "--dupes-mode",
  "--dupes-threshold",
  "--dupes-min-tokens",
  "--dupes-min-lines",
  "--dupes-min-occurrences",
  "--dupes-skip-local",
  "--dupes-cross-language",
  "--dupes-ignore-imports",
  "--score",
  "--trend",
  "--save-snapshot",
  "--coverage",
  "--coverage-root",
];

const CLI_REFERENCE_FLAG_SECTIONS = {
  "flags:dead-code": {
    command: "dead-code",
    excludeIssueFilters: true,
    globalRefs: [
      "--format",
      "--quiet",
      "--output-file",
      "--changed-since",
      "--max-file-size",
      "--production",
      "--no-production",
      "--production-dead-code",
      "--baseline",
      "--save-baseline",
      "--workspace",
      "--changed-workspaces",
      "--include-entry-exports",
    ],
  },
  "flags:dupes": {
    command: "dupes",
    globalRefs: [
      "--format",
      "--quiet",
      "--changed-since",
      "--baseline",
      "--save-baseline",
      "--workspace",
      "--changed-workspaces",
      "--group-by",
      "--explain-skipped",
    ],
  },
  "flags:fix": { command: "fix", globalRefs: ["--format", "--quiet"] },
  "flags:list": { command: "list", globalRefs: ["--format", "--quiet"] },
  "flags:init": { command: "init", globalRefs: ["--root", "--config"] },
  "flags:migrate": { command: "migrate", globalRefs: ["--root", "--config"] },
  "flags:health": {
    command: "health",
    globalRefs: [
      "--format",
      "--quiet",
      "--changed-since",
      "--churn-file",
      "--workspace",
      "--group-by",
      "--baseline",
      "--baseline-mode",
      "--save-baseline",
      "--production",
      "--no-production",
      "--explain",
    ],
  },
  "flags:audit": {
    command: "audit",
    globalRefs: [
      "--format",
      "--quiet",
      "--changed-since",
      "--diff-file",
      "--diff-stdin",
      "--workspace",
      "--changed-workspaces",
      "--group-by",
      "--output-file",
    ],
  },
  "flags:trace": {
    command: "trace",
    globalRefs: ["--format", "--quiet", "--root", "--config"],
  },
  "flags:decision-surface": {
    command: "decision-surface",
    globalRefs: ["--changed-since", "--format", "--quiet", "--workspace", "--root", "--config"],
  },
  "flags:flags": {
    command: "flags",
    globalRefs: ["--format", "--quiet", "--changed-since", "--workspace"],
  },
  "flags:security": {
    command: "security",
    globalRefs: [
      "--format",
      "--quiet",
      "--changed-since",
      "--diff-file",
      "--diff-stdin",
      "--workspace",
      "--changed-workspaces",
    ],
  },
  "flags:config": { command: "config", globalRefs: ["--format", "--quiet", "--config", "--root"] },
};

/** Collapse whitespace and escape unescaped pipes so a cell cannot break the table. */
export const escapeCell = (text) =>
  String(text ?? "")
    .replace(/\s+/g, " ")
    .trim()
    .replace(/\\\|/g, "|")
    .replace(/\|/g, "\\|");

/** First sentence of a description (cut at ". " followed by more text). */
export const firstSentence = (text) => {
  const collapsed = String(text ?? "")
    .replace(/\s+/g, " ")
    .trim();
  const cut = collapsed.indexOf(". ");
  return cut === -1 ? collapsed : collapsed.slice(0, cut + 1);
};

const code = (text) => `\`${text}\``;
const codeOrDash = (text) => (text ? code(text) : "-");
const yesOrDash = (flag) => (flag ? "yes" : "-");

const LONG_FLAG_PATTERN = /--[a-z][a-z0-9-]*/g;

const canonicalRowKey = (cell) => {
  const stripped = cell.replace(/`/g, "").trim();
  const flags = stripped.match(LONG_FLAG_PATTERN);
  return flags?.at(-1) ?? stripped;
};

/** Split a markdown table row into raw cells, honoring `\|` escapes. */
const splitRow = (line) => {
  const cells = [];
  let current = "";
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (ch === "\\" && line[i + 1] === "|") {
      current += "\\|";
      i += 1;
    } else if (ch === "|") {
      cells.push(current.trim());
      current = "";
    } else {
      current += ch;
    }
  }
  cells.push(current.trim());
  // A well-formed row starts and ends with a pipe: drop the empty edges.
  return cells.slice(1, -1);
};

/** Parse the existing generated block into { headers, rows: Map<key, Map<header, cell>> }. */
export const parseExistingTable = (block) => {
  const lines = block.split("\n").filter((l) => l.trim().startsWith("|"));
  if (lines.length < 2) {
    return { headers: [], rows: new Map() };
  }
  const headers = splitRow(lines[0]);
  const rows = new Map();
  for (const line of lines.slice(2)) {
    const cells = splitRow(line);
    if (cells.length === 0) {
      continue;
    }
    const key = canonicalRowKey(cells[0]);
    const byHeader = new Map();
    headers.forEach((h, i) => byHeader.set(h, cells[i] ?? ""));
    rows.set(key, byHeader);
  }
  return { headers, rows };
};

const renderTable = (headers, rows) => {
  const lines = [
    `| ${headers.join(" | ")} |`,
    `|${headers.map(() => "---").join("|")}|`,
    ...rows.map((cells) => `| ${cells.join(" | ")} |`),
  ];
  return lines.join("\n");
};

/** Existing curated cell if present and non-empty, else the seed.
 *
 * The seed is reported to `existing.record` when the caller supplied one (see
 * `curatedSeeds`). A table parsed from a real file has no recorder, so normal
 * regeneration is unaffected. */
const curatedCell = (existing, key, header, seed) => {
  const escaped = escapeCell(seed);
  existing.record?.(key, header, escaped);
  const cell = existing.rows.get(key)?.get(header);
  return cell !== undefined && cell !== "" ? cell : escaped;
};

/** The flags that the manifest does not mark as deprecated. The tables list
 * only the current form; the manifest `deprecated` field names the
 * replacement of each deprecated flag. */
const currentFlags = (flags) => flags.filter((flag) => !flag.deprecated);

/** The Purpose seed of a command: the first sentence of its description, or
 * the replacement when the manifest marks the command as deprecated. */
const commandPurposeSeed = (command) => {
  const replacement = command.deprecated?.replacement;
  if (command.deprecated) {
    return replacement ? `Deprecated: use ${code(replacement)}` : "Deprecated";
  }
  return firstSentence(command.description ?? "");
};

const renderCommandsSection = (schema, existing) => {
  const headers = ["Command", "Purpose", "Key Flags"];
  const commandNames = new Set(schema.commands.map((c) => c.name));

  // Hand-added nested-subcommand rows (key contains a space), grouped by parent.
  const extrasByParent = new Map();
  for (const [key, cells] of existing.rows) {
    const parent = key.split(" ")[0];
    if (key.includes(" ") && (commandNames.has(parent) || parent === "fallow")) {
      const list = extrasByParent.get(parent) ?? [];
      list.push(headers.map((h) => cells.get(h) ?? ""));
      extrasByParent.set(parent, list);
    }
  }

  const rows = [];
  const pushCommand = (key, purposeSeed, keyFlagsSeed) => {
    rows.push([
      code(key),
      curatedCell(existing, key, "Purpose", purposeSeed),
      curatedCell(existing, key, "Key Flags", keyFlagsSeed),
    ]);
    for (const extra of extrasByParent.get(key) ?? []) {
      rows.push(extra);
    }
  };

  // Bare `fallow` (combined mode) is not in schema.commands[]; synthesize it.
  pushCommand("fallow", firstSentence(schema.default_behavior), "");
  for (const command of schema.commands) {
    const flagSeed = currentFlags(command.flags)
      .slice(0, MAX_SEEDED_KEY_FLAGS)
      .map((f) => code(f.name))
      .join(", ");
    pushCommand(command.name, commandPurposeSeed(command), flagSeed);
  }

  return [
    renderTable(headers, rows),
    "",
    "Run `fallow <command> --help` for the full flag list per command (see also the per-command files under references/cli/).",
  ].join("\n");
};

const issueTypeInTable = (issue) => {
  if (issue.license === "freemium") {
    return false;
  }
  if (issue.command === "security" && !SECURITY_FAMILY_IDS.has(issue.id)) {
    return false;
  }
  return true;
};

const renderIssueTypesSection = (schema, existing) => {
  const headers = ["Type", "Filter flag", "Fixable", "Suppress comment", "Description"];
  const rows = schema.issue_types.filter(issueTypeInTable).map((issue) => {
    const seed = issue.note ? `${issue.description}; ${issue.note}` : issue.description;
    return [
      code(issue.id),
      codeOrDash(issue.filter_flag),
      yesOrDash(issue.fixable),
      codeOrDash(issue.suppress_comment),
      curatedCell(existing, issue.id, "Description", seed),
    ];
  });

  return [
    renderTable(headers, rows),
    "",
    "Runtime-coverage verdicts and the full security sink catalogue are listed by `fallow schema` (`issue_types`).",
  ].join("\n");
};

const renderMcpToolsSection = (schema, existing) => {
  const headers = ["Tool", "Kind", "License", "CLI fallback", "Key params", "Description"];
  const rows = schema.mcp_tools.tools.map((tool) => [
    code(tool.name),
    tool.kind,
    tool.license,
    codeOrDash(tool.cli_command),
    tool.key_params.length > 0 ? tool.key_params.map(code).join(", ") : "-",
    curatedCell(existing, tool.name, "Description", tool.description),
  ]);
  return renderTable(headers, rows);
};

/** MCP resource catalogue: concrete resources and RFC 6570 templates the
 * server lists under resources/list and resources/templates/list. Identity
 * columns (URI, name, kind, MIME) regenerate every run; Description is curated
 * per URI like the mcp-tools table. */
const renderMcpResourcesSection = (schema, existing) => {
  const headers = ["Resource", "Name", "Kind", "MIME", "Description"];
  const rows = (schema.mcp_resources?.resources ?? []).map((resource) => [
    code(resource.uri),
    code(resource.name),
    resource.template ? "template" : "static",
    code(resource.mime_type),
    curatedCell(existing, resource.uri, "Description", resource.description),
  ]);
  return renderTable(headers, rows);
};

/** Agent task-to-command matrix (R2). Fully regenerated from the manifest;
 * no curated columns. The Run cell backticks the command and appends the note
 * after a semicolon when present. Same two-column table as the Rust
 * `render_task_matrix_markdown`, which renders the note as a parenthesized
 * suffix instead; only the note separator differs between the two surfaces. */
const renderTaskMatrixSection = (schema) => {
  const headers = ["When the agent is about to...", "Run"];
  const rows = (schema.task_matrix ?? []).map((row) => {
    const run = row.note ? `${code(row.command)}; ${row.note}` : code(row.command);
    return [escapeCell(row.task), run];
  });
  return renderTable(headers, rows);
};

const flagDisplaySeed = (flag) => (flag.short ? `${flag.short}, ${flag.name}` : flag.name);

const flagDisplayCell = (existing, flag) => {
  const key = flag.name;
  const cell = existing.rows.get(key)?.get("Flag");
  return cell !== undefined && cell !== "" ? cell : code(flagDisplaySeed(flag));
};

const flagTypeCell = (flag) => {
  const values = (flag.possible_values ?? []).filter(
    (value) => value !== "true" && value !== "false",
  );
  if (values.length > 0) {
    return code(escapeCell(values.join("|")));
  }
  return code(flag.type ?? "string");
};

const flagDefaultCell = (flag) => {
  if (flag.default !== undefined && flag.default !== null) {
    return code(flag.default);
  }
  if (flag.type === "bool") {
    return code("false");
  }
  return "-";
};

/** The Description cell of a flag: the long help when the flag has one, else
 * the short help. The cell joins the paragraphs on one line, so each paragraph
 * before the last ends as a sentence. */
const flagDescription = (flag) =>
  String(flag.long_description ?? flag.description ?? "")
    .split(/\n\s*\n/)
    .map((paragraph) => paragraph.replace(/\s+/g, " ").trim())
    .filter((paragraph) => paragraph !== "")
    .map((paragraph, index, paragraphs) =>
      index === paragraphs.length - 1 || /[.!?:]$/.test(paragraph) ? paragraph : `${paragraph}.`,
    )
    .join(" ");

const flagRows = (flags, existing) =>
  flags.map((flag) => [
    flagDisplayCell(existing, flag),
    flagTypeCell(flag),
    flagDefaultCell(flag),
    escapeCell(flagDescription(flag)),
  ]);

const commandByName = (schema, name) => {
  const command = schema.commands.find((candidate) => candidate.name === name);
  if (!command) {
    throw new Error(`schema is missing command '${name}'`);
  }
  return command;
};

const flagByName = (schema, name) => {
  const flags = [
    ...(schema.global_flags ?? []),
    ...schema.commands.flatMap((command) => command.flags ?? []),
  ];
  const flag = flags.find((candidate) => candidate.name === name);
  if (!flag) {
    throw new Error(`schema is missing flag '${name}'`);
  }
  return flag;
};

const flagRefs = (schema, names) =>
  names
    .map((name) => flagByName(schema, name).name)
    .map((name) => `[${code(name)}](global-flags.md)`)
    .join(", ");

const nonArgumentFlags = (flags) => flags.filter((flag) => flag.name.startsWith("--"));

const deadCodeFilterFlags = (schema) =>
  new Set(
    schema.issue_types
      .filter((issue) => issue.command === "dead-code" && issue.filter_flag)
      .map((issue) => issue.filter_flag),
  );

const renderGlobalFlagsSection = (schema, existing) =>
  renderTable(
    ["Flag", "Type", "Default", "Description"],
    flagRows(schema.global_flags ?? [], existing),
  );

const renderCombinedFlagsSection = (schema, existing) => {
  const flags = COMBINED_MODE_FLAGS.map((name) => flagByName(schema, name));
  return [
    renderTable(["Flag", "Type", "Default", "Description"], flagRows(flags, existing)),
    "",
    "These are global flags with behavior specific to bare `fallow` combined mode.",
  ].join("\n");
};

const issueFilterSet = (schema, config) => {
  if (!config.excludeIssueFilters) {
    return new Set();
  }
  return deadCodeFilterFlags(schema);
};

const globalFlagNote = (schema, names) => {
  if (!names?.length) {
    return "";
  }
  const refs = flagRefs(schema, names);
  if (!refs) {
    return "";
  }
  return `\n\nCommon global flags for this command: ${refs}.`;
};

const renderCommandFlags = (schema, existing, sectionId) => {
  const config = CLI_REFERENCE_FLAG_SECTIONS[sectionId];
  const command = commandByName(schema, config.command);
  const issueFilters = issueFilterSet(schema, config);
  const excludedFlags = new Set(config.excludedFlags ?? []);
  const flags = currentFlags(nonArgumentFlags(command.flags ?? [])).filter(
    (flag) => !issueFilters.has(flag.name) && !excludedFlags.has(flag.name),
  );
  const table = renderTable(["Flag", "Type", "Default", "Description"], flagRows(flags, existing));
  return `${table}${globalFlagNote(schema, config.globalRefs)}`;
};

const renderCommandFlagsSection = (sectionId) => (schema, existing) =>
  renderCommandFlags(schema, existing, sectionId);

const renderDeadCodeFiltersSection = (schema, existing) => {
  const flagsByName = new Map(
    nonArgumentFlags(commandByName(schema, "dead-code").flags ?? []).map((flag) => [
      flag.name,
      flag,
    ]),
  );
  const grouped = new Map();
  for (const issue of schema.issue_types.filter(
    (candidate) => candidate.command === "dead-code" && candidate.filter_flag,
  )) {
    const list = grouped.get(issue.filter_flag) ?? [];
    list.push(issue);
    grouped.set(issue.filter_flag, list);
  }
  const flagOrder = [...flagsByName.keys()];
  const rows = [...grouped]
    .toSorted(([a], [b]) => flagOrder.indexOf(a) - flagOrder.indexOf(b))
    .map(([filterFlag, issues]) => {
      const flag = flagsByName.get(filterFlag) ?? { name: filterFlag };
      const seed = [...new Set(issues.map((issue) => issue.description))].join("; ");
      return [
        flagDisplayCell(existing, flag),
        curatedCell(existing, filterFlag, "Issue Type", seed),
      ];
    });
  return renderTable(["Flag", "Issue Type"], rows);
};

const RENDERERS = {
  commands: renderCommandsSection,
  "issue-types": renderIssueTypesSection,
  "mcp-tools": renderMcpToolsSection,
  "mcp-resources": renderMcpResourcesSection,
  "task-matrix": renderTaskMatrixSection,
  "flags:global": renderGlobalFlagsSection,
  "flags:fallow-combined": renderCombinedFlagsSection,
  "flags:dead-code": renderCommandFlagsSection("flags:dead-code"),
  "flags:dead-code-filters": renderDeadCodeFiltersSection,
  "flags:dupes": renderCommandFlagsSection("flags:dupes"),
  "flags:fix": renderCommandFlagsSection("flags:fix"),
  "flags:list": renderCommandFlagsSection("flags:list"),
  "flags:init": renderCommandFlagsSection("flags:init"),
  "flags:migrate": renderCommandFlagsSection("flags:migrate"),
  "flags:health": renderCommandFlagsSection("flags:health"),
  "flags:audit": renderCommandFlagsSection("flags:audit"),
  "flags:trace": renderCommandFlagsSection("flags:trace"),
  "flags:decision-surface": renderCommandFlagsSection("flags:decision-surface"),
  "flags:flags": renderCommandFlagsSection("flags:flags"),
  "flags:security": renderCommandFlagsSection("flags:security"),
  "flags:config": renderCommandFlagsSection("flags:config"),
};

/** Stable identity of one curated cell: section, row key, column header. */
const curatedSeedKey = (section, row, column) => `${section}\u0000${row}\u0000${column}`;

/** A stand-in for a parsed table that owns no cells and reports every seed the
 * renderer reaches for. Renderers treat it exactly like an empty table, so
 * every curated column takes its seed path. */
const seedCollector = (section, seeds) => ({
  headers: [],
  rows: new Map(),
  record: (row, column, seed) => {
    seeds.set(curatedSeedKey(section, row, column), { section, row, column, seed });
  },
});

/** The seed text every curated cell in `sectionIds` would be born with, as a
 * pure function of the manifest. Sorted so the committed record is stable. */
export const curatedSeeds = (schema, sectionIds = SECTION_IDS) => {
  const seeds = new Map();
  for (const sectionId of sectionIds) {
    RENDERERS[sectionId](schema, seedCollector(sectionId, seeds));
  }
  return [...seeds.values()].toSorted(
    (left, right) =>
      left.section.localeCompare(right.section) ||
      left.row.localeCompare(right.row) ||
      left.column.localeCompare(right.column),
  );
};

const renderCuratedSeedRecord = (seeds) =>
  `${JSON.stringify(
    {
      schema_version: 1,
      source: "fallow schema, via scripts/generate-agent-docs.mjs",
      cells: seeds,
    },
    null,
    2,
  )}\n`;

export const readCuratedSeedRecord = (path) => {
  if (!existsSync(path)) {
    return [];
  }
  const parsed = JSON.parse(readFileSync(path, "utf8"));
  if (parsed.schema_version !== 1 || !Array.isArray(parsed.cells)) {
    throw new Error(
      `${path}: unsupported curated seed record (expected schema_version 1 and a cells array)`,
    );
  }
  return parsed.cells;
};

/** Split the recorded and current seed sets into changed, added, and removed
 * cells. A CHANGED cell is the staleness signal: hand-written prose is still
 * published, but the manifest text it was written from has moved on. */
export const compareCuratedSeeds = (recorded, current) => {
  const before = new Map(
    recorded.map((cell) => [curatedSeedKey(cell.section, cell.row, cell.column), cell]),
  );
  const after = new Map(
    current.map((cell) => [curatedSeedKey(cell.section, cell.row, cell.column), cell]),
  );
  const changed = [];
  const added = [];
  for (const [key, cell] of after) {
    const previous = before.get(key);
    if (!previous) {
      added.push(cell);
    } else if (previous.seed !== cell.seed) {
      changed.push({ ...cell, recordedSeed: previous.seed });
    }
  }
  const removed = [...before].filter(([key]) => !after.has(key)).map(([, cell]) => cell);
  return { added, changed, removed };
};

export const hasCuratedSeedDrift = ({ added, changed, removed }) =>
  added.length + changed.length + removed.length > 0;

const cellLabel = (cell) => `${cell.section} / ${cell.row} / ${cell.column}`;

const KEY_FLAGS_COLUMN = "Key Flags";

/** Backticked flag names in a `Key Flags` seed. Non-flag arguments are skipped. */
const seedFlags = (seed) => [...seed.matchAll(/`(-[^`\s]+)`/g)].map((match) => match[1]);

const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** True when `flag` occurs in `cell` as a whole flag name, so `--max-dead` is not
 * covered by `--max-dead-files`. Trailing values such as `<n>` are allowed. */
const cellNamesFlag = (cell, flag) =>
  new RegExp(`(?<![\\w-])${escapeRegExp(flag)}(?![\\w-])`).test(cell);

/** Changed `Key Flags` seeds whose curated cell does not name a flag that the
 * new seed has and the recorded seed did not. `publishedCells` is a list of
 * `{ file, rows }`, where `rows` maps a commands row key to its curated cell.
 * A cell may drop seed flags on purpose, so only NEW seed flags are required.
 * The seed holds only the first `MAX_SEEDED_KEY_FLAGS` flags, so an old flag
 * that moves into that window also counts as new. The record keeps no full flag
 * list to tell the two cases apart. */
const missingNewKeyFlags = (comparison, publishedCells) => {
  const gaps = [];
  for (const cell of comparison.changed) {
    if (cell.section !== "commands" || cell.column !== KEY_FLAGS_COLUMN) {
      continue;
    }
    const recorded = new Set(seedFlags(cell.recordedSeed));
    const newFlags = seedFlags(cell.seed).filter((flag) => !recorded.has(flag));
    for (const { file, rows } of publishedCells) {
      const published = rows.get(cell.row);
      if (published === undefined) {
        continue;
      }
      const missing = newFlags.filter((flag) => !cellNamesFlag(published, flag));
      if (missing.length > 0) {
        gaps.push({ ...cell, file, missing });
      }
    }
  }
  return gaps;
};

/** Print the gaps, if any. Returns true when the run must fail. */
const reportMissingNewKeyFlags = (gaps) => {
  if (gaps.length === 0) {
    return false;
  }
  console.error(formatMissingNewKeyFlags(gaps));
  return true;
};

const formatMissingNewKeyFlags = (gaps) =>
  [
    `CURATED KEY FLAGS GAP: ${gaps.length} curated cell(s) do not name a flag that is new in their seed`,
    ...gaps.flatMap((gap) => [
      `  ${cellLabel(gap)} in ${gap.file}`,
      `    missing: ${gap.missing.map(code).join(", ")}`,
    ]),
    "Add each missing flag to the curated cell, then run `npm run generate:contracts` again.",
    "The seed record keeps the old seed until the cell names every new flag.",
  ].join("\n");

/** Report per-cell curated seed drift.
 *
 * `recording` is whether this run rewrites the committed record, not whether it
 * is a `--check`. A staged run writes only into a temporary output tree, so
 * announcing that it is recording, and naming that temporary path, would tell
 * the reader to act on a file that will not survive the run. */
export const formatCuratedSeedDrift = (comparison, { recording = false, recordPath } = {}) => {
  const total = comparison.added.length + comparison.changed.length + comparison.removed.length;
  const lines = [
    recording
      ? `curated agent-doc cell seeds moved (${total}); recording them in ${recordPath}`
      : `CURATED SEED DRIFT: ${total} curated agent-doc cell(s) no longer match ${recordPath}`,
  ];
  for (const cell of comparison.changed) {
    lines.push(`  changed: ${cellLabel(cell)}`);
    lines.push(`    recorded seed: ${cell.recordedSeed}`);
    lines.push(`    current seed:  ${cell.seed}`);
  }
  for (const cell of comparison.added) {
    lines.push(`  new cell: ${cellLabel(cell)}`);
    lines.push(`    current seed:  ${cell.seed}`);
  }
  for (const cell of comparison.removed) {
    lines.push(`  dropped cell: ${cellLabel(cell)}`);
  }
  lines.push(
    "A changed seed means the published cell was curated against manifest text that has since",
    "moved. Rewrite the curated cell in the skill tree when its prose no longer matches;",
    "`npm run generate:contracts` records the current seeds.",
    "A rewritten cell under npm/fallow/skills/fallow must also land in fallow-rs/fallow-skills:",
    "merge the source change into main, then run `node scripts/sync-skills-companion.mjs`",
    "and push the signed companion commit. PR checks compare the published skill with",
    "the exact public base; push checks compare it with the current source.",
  );
  return lines.join("\n");
};

/** True when NEITHER marker is present: the target has not adopted the section
 * at all, so the orchestrator skips it gracefully. A half-present pair (exactly
 * one marker) returns false here and is left to `spliceSection`, which throws on
 * the missing partner. */
export const sectionIsAbsent = (text, sectionId) => {
  const start = `<!-- generated:${sectionId}:start -->`;
  const end = `<!-- generated:${sectionId}:end -->`;
  return !text.includes(start) && !text.includes(end);
};

/** Splice one generated section between its markers. Throws on marker misuse. */
export const spliceSection = (text, sectionId, schema, fileLabel, knownSections = SECTION_IDS) => {
  const start = `<!-- generated:${sectionId}:start -->`;
  const end = `<!-- generated:${sectionId}:end -->`;
  const fail = (reason) => {
    throw new Error(
      `${fileLabel}: ${reason} for section '${sectionId}'. Expected exactly one ` +
        `'${start}' ... '${end}' pair (markers on their own lines). ` +
        `Known sections: ${knownSections.join(", ")}.`,
    );
  };

  const startIdx = text.indexOf(start);
  const endIdx = text.indexOf(end);
  if (startIdx === -1 || endIdx === -1) {
    fail("missing marker");
  }
  if (text.indexOf(start, startIdx + 1) !== -1 || text.indexOf(end, endIdx + 1) !== -1) {
    fail("duplicated marker");
  }
  if (endIdx < startIdx) {
    fail("end marker before start marker");
  }

  const existingBlock = text.slice(startIdx + start.length, endIdx);
  const existing = parseExistingTable(existingBlock);
  const renderer = RENDERERS[sectionId];
  if (!renderer) {
    fail("unknown generated section");
  }
  const rendered = renderer(schema, existing);
  return `${text.slice(0, startIdx + start.length)}\n${rendered}\n${text.slice(endIdx)}`;
};

const regenerateSections = (text, schema, fileLabel, sectionIds) => {
  let out = text;
  for (const sectionId of sectionIds) {
    if (sectionIsAbsent(out, sectionId)) {
      continue;
    }
    out = spliceSection(out, sectionId, schema, fileLabel, sectionIds);
  }
  return out;
};

/** Regenerate every adopted section in a SKILL.md text; returns the new text.
 * A section whose markers are BOTH absent is skipped (target has not adopted
 * it); a half-present / duplicated / inverted marker pair still throws via
 * `spliceSection`. */
export const regenerateSkillMd = (text, schema, fileLabel = "SKILL.md") =>
  regenerateSections(text, schema, fileLabel, SKILL_SECTION_IDS);

export const regenerateCliReferenceMd = (text, schema, fileLabel = "references/cli-reference.md") =>
  regenerateSections(text, schema, fileLabel, CLI_REFERENCE_SECTION_IDS);

export const regenerateMcpReferenceMd = (text, schema, fileLabel = "references/mcp.md") =>
  regenerateSections(text, schema, fileLabel, MCP_REFERENCE_SECTION_IDS);

export const regenerateIssueTypeReferenceMd = (
  text,
  schema,
  fileLabel = "references/issue-types.md",
) => regenerateSections(text, schema, fileLabel, ISSUE_TYPE_REFERENCE_SECTION_IDS);

const changedSections = (before, schema, fileLabel, sectionIds) =>
  sectionIds.filter(
    (id) =>
      !sectionIsAbsent(before, id) &&
      spliceSection(before, id, schema, fileLabel, sectionIds) !== before,
  );

const processFile = ({ file, outputFile = file, before, after, schema, sectionIds, check }) => {
  if (after === before && outputFile === file) {
    console.log(`up to date: ${file}`);
    return false;
  }
  if (check) {
    const sections = changedSections(before, schema, file, sectionIds);
    console.error(`DRIFT: ${file} (sections: ${sections.join(", ")})`);
    return true;
  }
  mkdirSync(dirname(outputFile), { recursive: true });
  writeFileSync(outputFile, after);
  console.log(`${outputFile === file ? "regenerated" : "staged"}: ${outputFile}`);
  return false;
};

export const loadSchema = ({ fallowBin, schemaPath, expectVersion }) => {
  let raw;
  if (schemaPath) {
    raw = readFileSync(schemaPath, "utf8");
  } else if (fallowBin) {
    raw = execFileSync(fallowBin, ["schema"], {
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      env: { ...process.env, FALLOW_QUIET: "1" },
    });
  } else {
    throw new Error("pass --fallow <binary> or --schema <json file>");
  }
  const schema = JSON.parse(raw);
  if (schema.manifest_version !== "1") {
    throw new Error(`unsupported manifest_version: ${schema.manifest_version ?? "(absent)"}`);
  }
  if (expectVersion && schema.version !== expectVersion) {
    throw new Error(
      `schema came from fallow ${schema.version}, expected ${expectVersion}; ` +
        "rebuild the binary before generating docs",
    );
  }
  return schema;
};

const parseArgs = (argv) => {
  const opts = { targets: [], outputTargets: [], check: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = () => {
      i += 1;
      if (i >= argv.length) {
        throw new Error(`${arg} requires a value`);
      }
      return argv[i];
    };
    if (arg === "--fallow") {
      opts.fallowBin = next();
    } else if (arg === "--schema") {
      opts.schemaPath = next();
    } else if (arg === "--target") {
      opts.targets.push(next());
    } else if (arg === "--output-target") {
      opts.outputTargets.push(next());
    } else if (arg === "--expect-version") {
      opts.expectVersion = next();
    } else if (arg === "--seed-record") {
      opts.seedRecord = next();
    } else if (arg === "--seed-record-output") {
      opts.seedRecordOutput = next();
    } else if (arg === "--check") {
      opts.check = true;
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  if (opts.targets.length === 0) {
    throw new Error("pass at least one --target <skills-tree-dir>");
  }
  if (opts.outputTargets.length > 0 && opts.outputTargets.length !== opts.targets.length) {
    throw new Error("pass one --output-target for each --target");
  }
  if (opts.check && opts.outputTargets.length > 0) {
    throw new Error("--check cannot be combined with --output-target");
  }
  if (opts.check && opts.seedRecordOutput) {
    throw new Error("--check cannot be combined with --seed-record-output");
  }
  // Staging a run that still rewrote the committed seed record would leak
  // generated state out of the transaction, so stage both or neither.
  if (opts.outputTargets.length > 0 && !opts.seedRecordOutput) {
    throw new Error("--output-target requires --seed-record-output <path>");
  }
  return opts;
};

/** Compare the seeds the manifest produces now against the committed record,
 * report per-cell drift, and (outside `--check`) re-record them. Returns 1 when
 * `--check` found drift. */
const processCuratedSeeds = ({ adoptedSections, keyFlagCells, opts, schema }) => {
  const seeds = curatedSeeds(
    schema,
    SECTION_IDS.filter((sectionId) => adoptedSections.has(sectionId)),
  );
  const recordFile = opts.seedRecord ?? join(REPO_ROOT, CURATED_SEED_RECORD_PATH);
  const outputFile = opts.seedRecordOutput ?? recordFile;
  const inPlace = resolve(outputFile) === resolve(recordFile);
  const comparison = compareCuratedSeeds(readCuratedSeedRecord(recordFile), seeds);
  const drifted = hasCuratedSeedDrift(comparison);
  const gaps = missingNewKeyFlags(comparison, keyFlagCells);

  if (opts.check) {
    if (drifted) {
      console.error(
        formatCuratedSeedDrift(comparison, { recording: false, recordPath: recordFile }),
      );
      reportMissingNewKeyFlags(gaps);
      return 1;
    }
    console.log(`up to date: ${recordFile}`);
    return 0;
  }

  // Recording the new seed would silence `--check`, so keep the old record.
  if (reportMissingNewKeyFlags(gaps)) {
    return 1;
  }
  if (drifted) {
    // A staged run points at the committed record, because that is the file a
    // reader can inspect and `npm run generate:contracts` re-records.
    console.log(
      formatCuratedSeedDrift(comparison, {
        recording: inPlace,
        recordPath: inPlace ? outputFile : recordFile,
      }),
    );
  }
  mkdirSync(dirname(outputFile), { recursive: true });
  writeFileSync(outputFile, renderCuratedSeedRecord(seeds));
  console.log(`${inPlace ? "recorded" : "staged"}: ${outputFile}`);
  return 0;
};

/** Curated `Key Flags` cell per row of the commands table in a rendered file,
 * as a list with zero or one `{ file, rows }` entry. */
const publishedKeyFlagCells = (file, text) => {
  if (sectionIsAbsent(text, "commands")) {
    return [];
  }
  const start = "<!-- generated:commands:start -->";
  const block = text.slice(
    text.indexOf(start) + start.length,
    text.indexOf("<!-- generated:commands:end -->"),
  );
  const rows = new Map();
  for (const [key, cells] of parseExistingTable(block).rows) {
    rows.set(key, cells.get(KEY_FLAGS_COLUMN) ?? "");
  }
  return [{ file, rows }];
};

/** The CLI reference files of a target, relative to it: the command index
 * `references/cli-reference.md` and each `references/cli/*.md` file, sorted. */
export const cliReferenceFiles = (target) => {
  const files = [];
  if (existsSync(join(target, "references", "cli-reference.md"))) {
    files.push("references/cli-reference.md");
  }
  const cliDir = join(target, "references", "cli");
  if (existsSync(cliDir)) {
    files.push(
      ...readdirSync(cliDir)
        .filter((name) => name.endsWith(".md"))
        .toSorted()
        .map((name) => `references/cli/${name}`),
    );
  }
  return files;
};

/** Record the file that carries each CLI section; a second file with the same
 * section would make two copies that drift apart, so it fails the run. */
const claimCliSections = (text, file, owners) => {
  for (const sectionId of CLI_REFERENCE_SECTION_IDS) {
    if (sectionIsAbsent(text, sectionId)) {
      continue;
    }
    const owner = owners.get(sectionId);
    if (owner) {
      throw new Error(`section ${sectionId} is in both ${owner} and ${file}`);
    }
    owners.set(sectionId, file);
  }
};

const collectAdoptedSections = (text, sectionIds, adopted) => {
  for (const sectionId of sectionIds) {
    if (!sectionIsAbsent(text, sectionId)) {
      adopted.add(sectionId);
    }
  }
};

export const main = (argv = process.argv.slice(2)) => {
  const opts = parseArgs(argv);
  const schema = loadSchema(opts);

  let drifted = 0;
  const adoptedSections = new Set();
  const keyFlagCells = [];
  for (const [targetIndex, target] of opts.targets.entries()) {
    const outputTarget = opts.outputTargets[targetIndex] ?? target;
    const skillFile = join(target, "SKILL.md");
    const skillBefore = readFileSync(skillFile, "utf8");
    collectAdoptedSections(skillBefore, SKILL_SECTION_IDS, adoptedSections);
    const skillAfter = regenerateSkillMd(skillBefore, schema, skillFile);
    if (
      processFile({
        file: skillFile,
        outputFile: join(outputTarget, "SKILL.md"),
        before: skillBefore,
        after: skillAfter,
        schema,
        sectionIds: SKILL_SECTION_IDS,
        check: opts.check,
      })
    ) {
      drifted += 1;
    }

    const cliSectionOwners = new Map();
    for (const relativeFile of cliReferenceFiles(target)) {
      const cliReferenceFile = join(target, relativeFile);
      const cliBefore = readFileSync(cliReferenceFile, "utf8");
      claimCliSections(cliBefore, cliReferenceFile, cliSectionOwners);
      collectAdoptedSections(cliBefore, CLI_REFERENCE_SECTION_IDS, adoptedSections);
      const cliAfter = regenerateCliReferenceMd(cliBefore, schema, cliReferenceFile);
      keyFlagCells.push(...publishedKeyFlagCells(cliReferenceFile, cliAfter));
      if (
        processFile({
          file: cliReferenceFile,
          outputFile: join(outputTarget, relativeFile),
          before: cliBefore,
          after: cliAfter,
          schema,
          sectionIds: CLI_REFERENCE_SECTION_IDS,
          check: opts.check,
        })
      ) {
        drifted += 1;
      }
    }

    const issueTypeReferenceFile = join(target, "references", "issue-types.md");
    if (existsSync(issueTypeReferenceFile)) {
      const issueTypesBefore = readFileSync(issueTypeReferenceFile, "utf8");
      collectAdoptedSections(issueTypesBefore, ISSUE_TYPE_REFERENCE_SECTION_IDS, adoptedSections);
      const issueTypesAfter = regenerateIssueTypeReferenceMd(
        issueTypesBefore,
        schema,
        issueTypeReferenceFile,
      );
      if (
        processFile({
          file: issueTypeReferenceFile,
          outputFile: join(outputTarget, "references", "issue-types.md"),
          before: issueTypesBefore,
          after: issueTypesAfter,
          schema,
          sectionIds: ISSUE_TYPE_REFERENCE_SECTION_IDS,
          check: opts.check,
        })
      ) {
        drifted += 1;
      }
    }

    const mcpReferenceFile = join(target, "references", "mcp.md");
    if (existsSync(mcpReferenceFile)) {
      const mcpBefore = readFileSync(mcpReferenceFile, "utf8");
      collectAdoptedSections(mcpBefore, MCP_REFERENCE_SECTION_IDS, adoptedSections);
      const mcpAfter = regenerateMcpReferenceMd(mcpBefore, schema, mcpReferenceFile);
      if (
        processFile({
          file: mcpReferenceFile,
          outputFile: join(outputTarget, "references", "mcp.md"),
          before: mcpBefore,
          after: mcpAfter,
          schema,
          sectionIds: MCP_REFERENCE_SECTION_IDS,
          check: opts.check,
        })
      ) {
        drifted += 1;
      }
    }
  }

  drifted += processCuratedSeeds({ adoptedSections, keyFlagCells, opts, schema });
  return drifted === 0 ? 0 : 1;
};

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    process.exitCode = main();
  } catch (error) {
    console.error(`generate-agent-docs: ${error.message}`);
    process.exitCode = 2;
  }
}
