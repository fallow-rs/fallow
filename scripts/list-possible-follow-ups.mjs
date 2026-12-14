#!/usr/bin/env node

// Lists the "Possible follow-ups" of merged pull requests. Agents record an
// improvement idea with no known need in that section instead of an issue, so
// the issue tracker holds only needed work. The maintainer reads this list when
// planning, and opens an issue for each idea that is worth the work.
//
// Run: node scripts/list-possible-follow-ups.mjs [--since YYYY-MM-DD] [--limit N] [--format json]

import { spawnSync } from "node:child_process";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const DEFAULT_REPOSITORY = "fallow-rs/fallow";
const DEFAULT_LIMIT = 100;
const DATE = /^\d{4}-\d{2}-\d{2}$/u;
const POSITIVE_INTEGER = /^[1-9]\d*$/u;
const FORMATS = new Set(["text", "json"]);
const ANY_HEADING = /^#{1,6}\s/u;
const BOLD_HEADING = /^(?:\*\*(.+?)\*\*|__(.+?)__):?$/u;
const EXCLUDED_HEADING =
  /^#{1,6}\s*(?:not in this (?:change|pr)\b|(?:what (?:is|was) )?not (?:yet )?(?:covered|in scope|handled|addressed|done|fixed|included|implemented)\b|follow-?ups?\b(?! after review)(?!.*\bin this (?:change|pr)\b)|out of scope\b|deferred\b|(?:remaining|future) work\b|left out\b)/iu;
const OUTSIDE_CHANGE_HEADING = /^#{1,6}\s.*\b(?:not in|outside(?: of)?) this (?:change|pr)\b/iu;
const POSSIBLE_HEADING = /^#{1,6}\s*possible follow-?ups?\b/iu;
const OPEN_BLOCK_KINDS = new Set(["start", "continue"]);
const TABLE_ROW = /^\|/u;
const LIST_ITEM = /^[ \t]*(?:[-*+]|\d+[.)])[ \t]/u;

const stripHtmlComments = (text) => {
  let current = text;
  let previous = "";
  while (current !== previous) {
    previous = current;
    current = current.replace(/<!--[\s\S]*?-->/gu, "");
  }
  return current;
};

const stripNonProse = (body) =>
  stripHtmlComments(body ?? "").replace(/^(`{3,}|~{3,})[^\n]*\n[\s\S]*?^\1[^\n]*$/gmu, "");

const normalizeHeading = (line) => {
  const bold = BOLD_HEADING.exec(line.trim());
  return bold ? `## ${bold[1] ?? bold[2]}` : line;
};

const lineKind = (line, headingLine, open) => {
  if (line.trim() === "") return "blank";
  if (ANY_HEADING.test(headingLine)) return "heading";
  if (LIST_ITEM.test(line) || !open) return "start";
  return "continue";
};

const toBlock = (kind, line, headingLine) =>
  kind === "heading"
    ? { text: headingLine.trim(), heading: true }
    : { text: line.trim(), heading: false };

const splitBlocks = (body) => {
  const blocks = [];
  let open = false;
  for (const line of body.split(/\r?\n/u)) {
    const headingLine = normalizeHeading(line);
    const kind = lineKind(line, headingLine, open);
    if (kind === "continue") blocks.at(-1).text += ` ${line.trim()}`;
    else if (kind !== "blank") blocks.push(toBlock(kind, line, headingLine));
    open = OPEN_BLOCK_KINDS.has(kind);
  }
  return blocks;
};

const sectionKind = (heading) => {
  if (EXCLUDED_HEADING.test(heading) || OUTSIDE_CHANGE_HEADING.test(heading)) return "excluded";
  if (POSSIBLE_HEADING.test(heading)) return "possible";
  return null;
};

const nextSections = (heading, sections) => {
  const level = /^#+/u.exec(heading)[0].length;
  const open = sections.filter((section) => section.level < level);
  const kind = sectionKind(heading);
  return kind === null ? open : [...open, { kind, level }];
};

// An excluded section wins over an enclosing or nested "Possible follow-ups"
// section, so historical PR descriptions with needed-work subsections do not
// show up as optional ideas.
const effectiveKind = (sections) => {
  const kinds = new Set(sections.map((section) => section.kind));
  if (kinds.has("excluded")) return "excluded";
  return sections.at(-1)?.kind ?? null;
};

/**
 * Returns the items of every "Possible follow-ups" section of a description.
 * @param {string | undefined} body
 * @returns {string[]}
 */
export const findPossibleFollowUps = (body) => {
  const items = [];
  let sections = [];
  for (const block of splitBlocks(stripNonProse(body))) {
    if (block.heading) sections = nextSections(block.text, sections);
    else if (effectiveKind(sections) === "possible" && !TABLE_ROW.test(block.text)) {
      items.push(block.text);
    }
  }
  return items;
};

/**
 * Returns one entry for each pull request that has possible follow-ups,
 * newest merge first.
 * @param {{ number: number, title: string, url: string, mergedAt: string, body: string }[]} pulls
 * @returns {{ number: number, title: string, url: string, mergedAt: string, items: string[] }[]}
 */
export const collectPossibleFollowUps = (pulls) =>
  pulls
    .map(({ number, title, url, mergedAt, body }) => ({
      number,
      title,
      url,
      mergedAt,
      items: findPossibleFollowUps(body),
    }))
    .filter((pull) => pull.items.length > 0)
    .toSorted((a, b) => b.mergedAt.localeCompare(a.mergedAt));

/**
 * Renders the entries as plain text, one block for each pull request.
 * @param {ReturnType<typeof collectPossibleFollowUps>} entries
 * @returns {string}
 */
export const formatText = (entries) => {
  if (entries.length === 0) return "No possible follow-ups found.";
  return entries
    .map((entry) =>
      [
        `#${entry.number} ${entry.title} (${entry.mergedAt.slice(0, 10)})`,
        entry.url,
        ...entry.items,
      ].join("\n"),
    )
    .join("\n\n");
};

/**
 * Builds the GitHub search query for merged pull requests with the section.
 * @param {string | undefined} since
 * @returns {string}
 */
export const searchQuery = (since) =>
  ['"Possible follow-ups" OR "Possible follow-up" in:body', since ? `merged:>=${since}` : ""]
    .filter(Boolean)
    .join(" ");

/**
 * Validates the command-line options.
 * @param {string[]} argv
 * @returns {{ ok: true, data: { repo: string, since: string | undefined, limit: number, format: string } } | { ok: false, error: string }}
 */
export const parseOptions = (argv) => {
  const { values } = parseArgs({
    args: argv,
    options: {
      repo: { type: "string", default: DEFAULT_REPOSITORY },
      since: { type: "string" },
      limit: { type: "string", default: String(DEFAULT_LIMIT) },
      format: { type: "string", default: "text" },
    },
    strict: true,
  });
  if (values.since !== undefined && !DATE.test(values.since)) {
    return { ok: false, error: "--since must be a date in the format YYYY-MM-DD." };
  }
  if (!POSITIVE_INTEGER.test(values.limit)) {
    return { ok: false, error: "--limit must be a positive integer." };
  }
  if (!FORMATS.has(values.format)) return { ok: false, error: "--format must be text or json." };
  return {
    ok: true,
    data: {
      repo: values.repo,
      since: values.since,
      limit: Number(values.limit),
      format: values.format,
    },
  };
};

const fetchMergedPulls = ({ repo, since, limit }) => {
  const run = spawnSync(
    "gh",
    [
      "pr",
      "list",
      "--repo",
      repo,
      "--state",
      "merged",
      "--search",
      searchQuery(since),
      "--limit",
      String(limit),
      "--json",
      "number,title,url,mergedAt,body",
    ],
    { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  if (run.error) throw new Error(`Could not run gh: ${run.error.message}`);
  if (run.status !== 0) throw new Error(run.stderr.trim() || `gh exited with ${run.status}.`);
  return JSON.parse(run.stdout);
};

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    const options = parseOptions(process.argv.slice(2));
    if (!options.ok) {
      console.error(options.error);
      process.exitCode = 2;
    } else {
      const entries = collectPossibleFollowUps(fetchMergedPulls(options.data));
      console.log(
        options.data.format === "json" ? JSON.stringify(entries, null, 2) : formatText(entries),
      );
    }
  } catch (error) {
    console.error(error.message);
    process.exitCode = 2;
  }
}
