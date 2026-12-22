#!/usr/bin/env node
/**
 * Keep the version strings fallow emits about itself in lockstep with the
 * workspace version.
 *
 * Fallow stamps its own version into JSON output under `version` and
 * `fallow_version`. Those strings are copied into published examples (the npm
 * skill contract) and into the MCP Registry server card. Nothing recompiles
 * them, so they rot silently: a released package can claim a version several
 * releases behind the binary it ships with.
 *
 * Detection targets fallow's own output shape and nothing else. A `version` or
 * `fallow_version` string counts only when the JSON object that directly holds
 * it also carries `schema_version`, which every fallow payload does and no
 * third-party manifest example does. A dependency version nested inside a
 * fallow payload sits in its own object and is left alone.
 *
 * Each numeric `schema_version` must equal the value that the current source
 * emits. The gate reads it from `docs/output-schema.json`: a root object by its
 * `kind`, and a nested section by the property that holds it. A document
 * without `kind` names its definition on the fence:
 * "```json schema=SimilarCodeVerdictInput". An example that the gate cannot
 * identify fails the check.
 *
 * Usage:
 *   node scripts/sync-emitted-versions.mjs                  rewrite to the workspace version
 *   node scripts/sync-emitted-versions.mjs --check          fail when a string is stale
 *   node scripts/sync-emitted-versions.mjs --version 3.22.0 rewrite to an explicit version
 *   node scripts/sync-emitted-versions.mjs --check docs     add a markdown tree
 *
 * `scripts/sync-npm-versions.sh` calls the rewrite mode during a release, so
 * the release commit and the gate share one definition of the surface set.
 */

import { readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { runCliMain } from "./cli-main.mjs";

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");

const VERSION_KEYS = new Set(["version", "fallow_version"]);
const OUTPUT_ANCHOR_KEY = "schema_version";
const SEMVER = /^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/u;
const JSON_LANGUAGES = new Set(["json", "jsonc", "json5"]);

/** Documentation trees whose fenced JSON examples are fallow output. */
export const MARKDOWN_SURFACES = ["npm/fallow/skills"];

/** JSON documents whose version fields describe fallow itself. */
export const JSON_SURFACES = ["server.json"];

const readJsonString = (text, start) => {
  let index = start + 1;
  let value = "";
  while (index < text.length) {
    const character = text[index];
    if (character === "\\") {
      value += text[index + 1] ?? "";
      index += 2;
      continue;
    }
    if (character === '"') {
      return { value, end: index + 1, valueStart: start + 1, valueEnd: index };
    }
    if (character === "\n") {
      return null;
    }
    value += character;
    index += 1;
  }
  return null;
};

const skipWhitespace = (text, index) => {
  let cursor = index;
  while (cursor < text.length && /\s/u.test(text[cursor])) {
    cursor += 1;
  }
  return cursor;
};

const readJsonToken = (text, start) => {
  if (text[start] === '"') {
    const value = readJsonString(text, start);
    return value && { raw: text.slice(start, value.end), start, end: value.end };
  }
  const number = /^-?\d+(?:\.\d+)?/u.exec(text.slice(start));
  return number && { raw: number[0], start, end: start + number[0].length };
};

// JSON_LANGUAGES admits `jsonc` and `json5`, so a fenced block may carry
// comments. Skip them outright rather than scanning their text: a comment
// that merely quotes `"version":` would otherwise register as a real key,
// and a commented-out third-party pin inside a genuine fallow envelope
// would be rewritten to the workspace version. Both were reproduced before
// this guard existed.
const commentEnd = (text, index) => {
  if (text[index] !== "/") {
    return null;
  }
  if (text[index + 1] === "/") {
    const lineEnd = text.indexOf("\n", index);
    return lineEnd === -1 ? text.length : lineEnd + 1;
  }
  if (text[index + 1] === "*") {
    const blockEnd = text.indexOf("*/", index + 2);
    return blockEnd === -1 ? text.length : blockEnd + 2;
  }
  return null;
};

const recordAnchor = (scope, text, valueStart, offset) => {
  const token = readJsonToken(text, valueStart);
  scope.anchored = true;
  scope.schemaVersion = token && {
    raw: token.raw,
    start: offset + token.start,
    end: offset + token.end,
  };
};

/** Record one key of an example object: the anchor, `kind`, or a version string. */
const recordKey = (scope, key, text, valueStart, offset) => {
  scope.keys.push(key);
  if (key === OUTPUT_ANCHOR_KEY) {
    recordAnchor(scope, text, valueStart, offset);
    return;
  }
  const value = text[valueStart] === '"' ? readJsonString(text, valueStart) : null;
  if (key === "kind") {
    scope.kind = value?.value ?? null;
  } else if (VERSION_KEYS.has(key) && value && SEMVER.test(value.value)) {
    scope.candidates.push({
      key,
      version: value.value,
      start: offset + value.valueStart,
      end: offset + value.valueEnd,
    });
  }
};

/**
 * Collect the fallow-emitted version strings and schema versions in one JSON
 * example body.
 *
 * Objects are tracked by brace depth so an anchor applies to its own object
 * only. A truncated example never closes its braces, so open scopes are
 * flushed at the end rather than dropped.
 */
const scanJsonExample = (text, offset) => {
  const emitted = [];
  const schemaVersions = [];
  const scopes = [];
  let pendingKey = null;
  const openScope = () => {
    scopes.push({
      anchored: false,
      candidates: [],
      key: pendingKey,
      keys: [],
      kind: null,
      parent: scopes.at(-1) ?? null,
      schemaVersion: null,
    });
    pendingKey = null;
  };
  const closeScope = () => {
    const scope = scopes.pop();
    if (scope?.anchored) {
      emitted.push(...scope.candidates);
    }
    if (scope?.schemaVersion) {
      schemaVersions.push({ ...scope.schemaVersion, scope });
    }
  };

  let index = 0;
  while (index < text.length) {
    const skipped = commentEnd(text, index);
    if (skipped !== null) {
      index = skipped;
      continue;
    }
    const character = text[index];
    if (character === "{") {
      openScope();
    } else if (character === "}") {
      closeScope();
    }
    const key = character === '"' ? readJsonString(text, index) : null;
    if (!key) {
      index += 1;
      continue;
    }
    const colon = skipWhitespace(text, key.end);
    if (text[colon] !== ":") {
      index = key.end;
      continue;
    }
    const valueStart = skipWhitespace(text, colon + 1);
    const scope = scopes.at(-1);
    if (scope) {
      recordKey(scope, key.value, text, valueStart, offset);
    }
    pendingKey = text[valueStart] === "{" ? key.value : null;
    index = valueStart;
  }

  while (scopes.length > 0) {
    closeScope();
  }
  return { emitted, schemaVersions };
};

/**
 * A fence such as "```json schema=SimilarCodeVerdictInput" names the output
 * schema definition of an example that has no `kind`, such as a verdict file.
 */
const SCHEMA_PIN = /(?:^|\s)schema=([A-Za-z0-9_]+)/u;

const openBlock = (fence, offset) => ({
  definition: fence[3].match(SCHEMA_PIN)?.[1] ?? null,
  language: fence[2].toLowerCase(),
  lines: [],
  marker: fence[1],
  offset,
});

const jsonExampleBlocks = (source) => {
  const blocks = [];
  let open = null;
  let offset = 0;

  const closeBlock = () => {
    if (JSON_LANGUAGES.has(open.language)) {
      blocks.push({
        definition: open.definition,
        offset: open.offset,
        text: open.lines.join("\n"),
      });
    }
    open = null;
  };

  for (const line of source.split("\n")) {
    const fence = line.match(/^\s*(`{3,})\s*(\S*)(.*)$/u);
    if (open === null) {
      open = fence && openBlock(fence, offset + line.length + 1);
    } else if (fence && fence[2] === "" && fence[1].length >= open.marker.length) {
      closeBlock();
    } else {
      open.lines.push(line);
    }
    offset += line.length + 1;
  }

  if (open !== null) {
    closeBlock();
  }
  return blocks;
};

const lineNumber = (source, offset) => source.slice(0, offset).split("\n").length;

/** Every fallow-emitted version string in a markdown document, in file order. */
export const findEmittedVersions = (source) =>
  jsonExampleBlocks(source)
    .flatMap((block) => scanJsonExample(block.text, block.offset).emitted)
    .map((entry) => ({ ...entry, line: lineNumber(source, entry.start) }))
    .toSorted((left, right) => left.start - right.start);

/** Rewrite every fallow-emitted version string in a markdown document. */
export const rewriteEmittedVersions = (source, version) => {
  let output = source;
  for (const entry of findEmittedVersions(source).toReversed()) {
    output = `${output.slice(0, entry.start)}${version}${output.slice(entry.end)}`;
  }
  return output;
};

/**
 * Released examples with a `schema_version` that differs from the command
 * output. The command prints the version that `expectedSchemaVersion` returns.
 * The check accepts only the listed value in the listed file. A write
 * corrects it.
 *
 * https://github.com/fallow-rs/fallow/pull/7103 corrects the released example.
 * Remove the entry when that pull request is on `main`.
 */
export const KNOWN_STALE_SCHEMA_VERSIONS = [
  {
    file: "npm/fallow/skills/fallow/references/cli/agent.md",
    kind: "agent-install",
    raw: "3",
  },
];

const isKnownStale = (site) =>
  site.path.length === 0 &&
  KNOWN_STALE_SCHEMA_VERSIONS.some(
    (known) => known.file === site.file && known.kind === site.kind && known.raw === site.raw,
  );

const OUTPUT_SCHEMA_PATH = "docs/output-schema.json";

/**
 * A `schema_version` such as `"fallow-security-verdict/v1"` names its format
 * and changes only with the name. The gate checks numeric versions only.
 */
const isNumericSchemaVersion = (raw) => /^(?:\d+|"\d+")$/u.test(raw);

/** Every numeric `schema_version` in a markdown document, with its object context. */
export const findSchemaVersions = (source) =>
  jsonExampleBlocks(source)
    .flatMap((block) =>
      scanJsonExample(block.text, block.offset).schemaVersions.map((entry) => ({
        ...entry,
        pinned: block.definition,
      })),
    )
    .filter((entry) => isNumericSchemaVersion(entry.raw))
    .map(({ scope, ...entry }) => {
      const path = [];
      let root = scope;
      while (root.kind === null && root.parent !== null) {
        path.unshift(root.key);
        root = root.parent;
      }
      return {
        ...entry,
        kind: root.kind,
        line: lineNumber(source, entry.start),
        path,
        // A pin names the definition of the outermost object of the block.
        pinned: root.parent === null && root.kind === null ? entry.pinned : null,
      };
    })
    .toSorted((left, right) => left.start - right.start);

const definitionName = (ref) => ref.replace("#/definitions/", "");

/** Follow a `$ref`, or the one non-null branch of an optional `anyOf`. */
const resolveNode = (schema, node) => {
  if (!node || typeof node !== "object") {
    return null;
  }
  if (typeof node.$ref === "string") {
    return schema.definitions[definitionName(node.$ref)] ?? null;
  }
  const branches = (node.anyOf ?? node.oneOf ?? []).filter((branch) => branch.type !== "null");
  if (branches.length === 1 && branches[0].$ref) {
    return resolveNode(schema, branches[0]);
  }
  return node;
};

const constValue = (schema, node) => {
  const resolved = resolveNode(schema, node);
  if (resolved?.const !== undefined) {
    return resolved.const;
  }
  return resolved?.enum?.length === 1 ? resolved.enum[0] : undefined;
};

/** The newest `schema_version` a definition admits, as a JSON token, or null. */
const currentSchemaVersion = (schema, definition) => {
  const node = resolveNode(schema, definition.properties?.schema_version);
  if (!node) {
    return null;
  }
  const values =
    node.const !== undefined
      ? [node.const]
      : (node.oneOf ?? node.anyOf ?? [])
          .map((branch) => branch.const)
          .filter((v) => v !== undefined);
  const enumValues = node.enum ?? [];
  const current = values.at(-1) ?? enumValues.at(-1);
  return current === undefined ? null : JSON.stringify(current);
};

/** Every definition that a schema node references, in any `oneOf` or `allOf`. */
const referencedDefinitions = (schema, node) => {
  if (typeof node?.$ref === "string") {
    return [schema.definitions[definitionName(node.$ref)]].filter(Boolean);
  }
  return [...(node?.oneOf ?? []), ...(node?.allOf ?? [])].flatMap((branch) =>
    referencedDefinitions(schema, branch),
  );
};

/** The definitions in the root branch of `kind`. Several kinds can share one. */
const rootBranchDefinitions = (schema, kind) =>
  (schema.definitions.FallowOutput?.oneOf ?? [])
    .filter((branch) => branch.allOf?.some((part) => part.properties?.kind?.const === kind))
    .flatMap((branch) => referencedDefinitions(schema, branch));

const rootDefinitions = (schema, site) => {
  if (site.kind !== null) {
    const root = rootBranchDefinitions(schema, site.kind);
    if (root.length > 0) {
      return root;
    }
    // A document outside `FallowOutput`, such as `InfoOutput`, has no branch.
    return Object.values(schema.definitions).filter(
      (definition) => constValue(schema, definition.properties?.kind) === site.kind,
    );
  }
  const pinned = site.pinned === null ? undefined : schema.definitions[site.pinned];
  return pinned ? [pinned] : [];
};

const definitionAtPath = (schema, definition, path) =>
  path.reduce(
    (current, key) => (key === null ? null : resolveNode(schema, current?.properties?.[key])),
    definition,
  );

const unidentifiedReason = (site, matches) => {
  const subject =
    site.kind !== null
      ? `kind \`${site.kind}\``
      : site.pinned !== null
        ? `\`schema=${site.pinned}\``
        : "a document without `kind` or a `schema=` fence pin";
  const segments = site.path.map((key) => key ?? "[]");
  const nested = segments.length > 0 ? ` at \`${segments.join(".")}\`` : "";
  return matches === 0
    ? `no output schema definition matches ${subject}${nested}`
    : `${subject}${nested} matches definitions with different versions`;
};

/**
 * The `schema_version` that the current source emits for one example object.
 *
 * Returns `{ ok: false }` when the gate cannot tell which envelope the object
 * shows, so an unknown example fails the check instead of passing unchecked.
 */
export const expectedSchemaVersion = (site, { schema }) => {
  const expected = new Set(
    rootDefinitions(schema, site)
      .map((definition) => definitionAtPath(schema, definition, site.path))
      .map((definition) => definition && currentSchemaVersion(schema, definition))
      .filter((current) => current !== null),
  );
  return expected.size === 1
    ? { ok: true, raw: [...expected][0] }
    : { ok: false, reason: unidentifiedReason(site, expected.size) };
};

/** Rewrite each identified `schema_version` to the value the source emits. */
export const rewriteSchemaVersions = (source, resolve) => {
  let output = source;
  for (const site of findSchemaVersions(source).toReversed()) {
    const expected = resolve(site);
    if (expected.ok && expected.raw !== site.raw) {
      output = `${output.slice(0, site.start)}${expected.raw}${output.slice(site.end)}`;
    }
  }
  return output;
};

export const loadOutputSchema = (root = REPO_ROOT) =>
  JSON.parse(readFileSync(join(root, OUTPUT_SCHEMA_PATH), "utf8"));

/**
 * Compare every numeric `schema_version` in the markdown surfaces with the
 * current schema constants.
 */
export const auditSchemaVersions = ({ root = REPO_ROOT, surfaces = [] } = {}) => {
  const schema = loadOutputSchema(root);
  const sites = [...MARKDOWN_SURFACES, ...surfaces].flatMap((surface) =>
    markdownFilesUnder(join(root, surface)).flatMap((file) => {
      const path = relative(root, file).split("\\").join("/");
      return findSchemaVersions(readFileSync(file, "utf8")).map((site) => ({
        ...site,
        expected: expectedSchemaVersion(site, { schema }),
        file: path,
      }));
    }),
  );
  return {
    drift: sites.filter(
      (site) => site.expected.ok && site.expected.raw !== site.raw && !isKnownStale(site),
    ),
    sites,
    unidentified: sites.filter((site) => !site.expected.ok),
  };
};

/** The version fields of the MCP Registry server card, top level and per package. */
export const serverCardVersions = (card) => [
  { label: "version", version: card.version },
  ...(card.packages ?? []).map((entry, index) => ({
    label: `packages[${index}].version`,
    version: entry.version,
  })),
];

/** Rewrite the server card version fields without disturbing key order. */
export const rewriteServerCard = (card, version) =>
  card.packages
    ? { ...card, version, packages: card.packages.map((entry) => ({ ...entry, version })) }
    : { ...card, version };

export const workspaceVersion = (root = REPO_ROOT) => {
  const manifest = readFileSync(join(root, "Cargo.toml"), "utf8");
  const version = manifest.match(/^\[workspace\.package\]\nversion = "([^"]+)"/mu)?.[1];
  if (!version) {
    throw new Error("Cargo.toml must declare workspace.package.version");
  }
  return version;
};

const markdownFilesUnder = (root) => {
  if (statSync(root).isFile()) {
    return root.endsWith(".md") ? [root] : [];
  }
  return readdirSync(root, { withFileTypes: true })
    .filter((entry) => !entry.name.startsWith("."))
    .flatMap((entry) => markdownFilesUnder(join(root, entry.name)))
    .toSorted();
};

const isJsonSurface = (path) => path.endsWith(".json");

const surfaceSites = (root, surface) => {
  const absolute = join(root, surface);
  if (isJsonSurface(surface)) {
    const card = JSON.parse(readFileSync(absolute, "utf8"));
    return serverCardVersions(card).map((site) => ({ ...site, path: surface }));
  }
  return markdownFilesUnder(absolute).flatMap((file) => {
    const source = readFileSync(file, "utf8");
    const path = relative(root, file).split("\\").join("/");
    return findEmittedVersions(source).map((entry) => ({
      label: `${entry.key} (line ${entry.line})`,
      path,
      version: entry.version,
    }));
  });
};

/**
 * Compare every emitted version string against the expected version.
 *
 * `sites` is reported alongside `drift` so a caller can fail when the surface
 * list matches nothing at all, which would make the gate vacuous.
 */
export const auditEmittedVersions = ({ root = REPO_ROOT, surfaces = [], version } = {}) => {
  const expected = version ?? workspaceVersion(root);
  const sites = [...MARKDOWN_SURFACES, ...JSON_SURFACES, ...surfaces].flatMap((surface) =>
    surfaceSites(root, surface),
  );
  return {
    drift: sites.filter((site) => site.version !== expected),
    sites,
    version: expected,
  };
};

/** Rewrite every emitted version string; returns the paths that changed. */
export const writeEmittedVersions = ({ root = REPO_ROOT, surfaces = [], version } = {}) => {
  const target = version ?? workspaceVersion(root);
  const schema = loadOutputSchema(root);
  const resolve = (site) => expectedSchemaVersion(site, { schema });
  const changed = [];

  for (const surface of [...MARKDOWN_SURFACES, ...surfaces]) {
    for (const file of markdownFilesUnder(join(root, surface))) {
      const source = readFileSync(file, "utf8");
      const updated = rewriteSchemaVersions(rewriteEmittedVersions(source, target), resolve);
      if (updated !== source) {
        writeFileSync(file, updated);
        changed.push(relative(root, file).split("\\").join("/"));
      }
    }
  }

  for (const surface of JSON_SURFACES) {
    const absolute = join(root, surface);
    const source = readFileSync(absolute, "utf8");
    const updated = `${JSON.stringify(rewriteServerCard(JSON.parse(source), target), null, 2)}\n`;
    if (updated !== source) {
      writeFileSync(absolute, updated);
      changed.push(surface);
    }
  }

  return changed;
};

const parseArguments = (args) => {
  const options = { check: false, surfaces: [], version: undefined };
  for (let index = 0; index < args.length; index += 1) {
    const argument = args[index];
    if (argument === "--check") {
      options.check = true;
    } else if (argument === "--version") {
      index += 1;
      // A trailing `--version` with nothing after it must not fall through to
      // the workspace version: the caller asked for a specific target and got
      // silently overridden.
      if (index >= args.length) {
        throw new Error("--version requires a value");
      }
      options.version = args[index];
    } else if (argument.startsWith("--version=")) {
      options.version = argument.slice("--version=".length);
    } else if (argument.startsWith("-")) {
      throw new Error(`unknown option: ${argument}`);
    } else if (isJsonSurface(argument)) {
      throw new Error(`extra surfaces must be markdown trees, got: ${argument}`);
    } else {
      options.surfaces.push(argument);
    }
  }
  if (options.version !== undefined && !SEMVER.test(options.version)) {
    throw new Error(`--version expects a semantic version, got: ${options.version ?? ""}`);
  }
  return options;
};

/** Print each drift and unidentified site; return the number of problems. */
const reportProblems = (result, schemaResult) => {
  for (const site of result.drift) {
    console.error(`${site.path}: ${site.label} is ${site.version}, expected ${result.version}`);
  }
  for (const site of schemaResult.drift) {
    console.error(
      `${site.file}: schema_version (line ${site.line}) is ${site.raw}, expected ${site.expected.raw}`,
    );
  }
  for (const site of schemaResult.unidentified) {
    console.error(`${site.file}: schema_version (line ${site.line}): ${site.expected.reason}`);
  }
  if (schemaResult.unidentified.length > 0) {
    console.error(
      "give each example the `kind` that the command emits, or pin a document without `kind` with a fence such as ```json schema=<Definition>",
    );
  }
  const drift = result.drift.length + schemaResult.drift.length;
  if (drift > 0) {
    console.error("re-run this command without --check to refresh these surfaces");
  }
  return drift + schemaResult.unidentified.length;
};

const checkSurfaces = (options) => {
  const result = auditEmittedVersions(options);
  const schemaResult = auditSchemaVersions(options);
  if (result.sites.length === 0 || schemaResult.sites.length === 0) {
    console.error(
      "no fallow-emitted version strings found: the surface list or the detector is wrong",
    );
    return 1;
  }
  if (reportProblems(result, schemaResult) > 0) {
    return 1;
  }
  console.log(
    `emitted version strings match the workspace version ${result.version}, and schema_version values match the output schema`,
  );
  return 0;
};

export const main = (args = process.argv.slice(2)) => {
  const options = parseArguments(args);

  if (!options.check) {
    const changed = writeEmittedVersions(options);
    const target = options.version ?? workspaceVersion();
    for (const path of changed) {
      console.log(`  Updated ${path}`);
    }
    if (changed.length === 0) {
      console.log(
        `  Emitted version strings already at ${target} and schema_version values current`,
      );
    }
    return 0;
  }

  return checkSurfaces(options);
};

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  runCliMain(main);
}
