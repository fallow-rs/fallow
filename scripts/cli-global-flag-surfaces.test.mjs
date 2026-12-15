/**
 * Guards the generated agent-facing contract surfaces against a new global clap
 * flag that lands in `crates/cli/src/cli_args_root.rs` without a contract regeneration
 * (issue #2010). `fallow schema` reflects the clap command, so the committed
 * capability manifest and the generated CLI reference both go stale silently.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { cliReferenceFiles } from "./generate-agent-docs.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const CLI_SOURCE = join(REPO_ROOT, "crates/cli/src/cli_args_root.rs");
const CAPABILITIES = join(REPO_ROOT, "npm/fallow/capabilities.json");
const CLI_REFERENCE = join(REPO_ROOT, "docs/cli-reference.json");
const SKILL_DIR = join(REPO_ROOT, "npm/fallow/skills/fallow");

/** `--help` and `--version` are clap builtins that `build_cli_schema` drops. */
const SCHEMA_EXCLUDED_FLAGS = new Set(["--help", "--version"]);

const ARG_FIELD = /#\[arg\(([\s\S]*?)\)\]\s*(?:#\[[\s\S]*?\]\s*)*(?:pub\s+)?([a-z0-9_]+)\s*:/g;

const FLATTEN_FIELD =
  /#\[command\(flatten\)\]\s*pub\s+[a-z0-9_]+\s*:\s*(?:crate::([a-z0-9_]+)::)?([A-Za-z0-9_]+)\s*,/;

/** Body of `pub struct <name>` in `source`, from the declaration to its closing brace. */
const structBody = (source, name, file) => {
  const start = source.indexOf(`\npub struct ${name} {`);
  assert.notEqual(start, -1, `${file} should declare \`struct ${name}\``);
  return source.slice(start, source.indexOf("\n}\n", start));
};

/** Long flag names declared on the root `Cli` struct, in declaration order. */
const declaredGlobalFlags = () => {
  const source = readFileSync(CLI_SOURCE, "utf8");
  const pending = [{ file: CLI_SOURCE, text: structBody(source, "Cli", CLI_SOURCE) }];
  let body = "";
  let expansions = 0;
  while (pending.length) {
    const { file, text } = pending.pop();
    const match = text.match(FLATTEN_FIELD);
    if (!match) {
      body += text;
      continue;
    }
    const [field, module, name] = match;
    expansions += 1;
    assert.ok(expansions <= 64, `possible flatten cycle at ${name} in ${file}`);
    // Expand the nested struct before the rest of its parent. Unqualified types
    // belong to the file that declares the field.
    const target = module ? join(dirname(CLI_SOURCE), `${module}.rs`) : file;
    body += text.slice(0, match.index);
    pending.push({ file, text: text.slice(match.index + field.length) });
    pending.push({ file: target, text: structBody(readFileSync(target, "utf8"), name, target) });
  }
  const names = [];
  for (const [, attributes, field] of body.matchAll(ARG_FIELD)) {
    const explicit = attributes.match(/\blong\s*=\s*"([^"]+)"/);
    if (explicit) {
      const name = `--${explicit[1]}`;
      if (!SCHEMA_EXCLUDED_FLAGS.has(name)) {
        names.push(name);
      }
      continue;
    }
    if (/\blong\b/.test(attributes)) {
      names.push(`--${field.replaceAll("_", "-")}`);
      continue;
    }
    // Bare positionals (e.g. `[PATH]`) carry `value_name` instead of `long`
    // and surface in the manifest under their clap id.
    if (/\bvalue_name\b/.test(attributes)) {
      names.push(field);
    }
  }
  assert.ok(names.length > 10, "root flag extraction should find the global flag block");
  return names;
};

const capabilityGlobalFlags = () =>
  JSON.parse(readFileSync(CAPABILITIES, "utf8")).global_flags ?? [];

const referenceSection = (id) => {
  const text = cliReferenceFiles(SKILL_DIR)
    .map((file) => readFileSync(join(SKILL_DIR, file), "utf8"))
    .join("\n");
  const start = text.indexOf(`<!-- generated:${id}:start -->`);
  const end = text.indexOf(`<!-- generated:${id}:end -->`);
  assert.ok(start !== -1 && end > start, `cli-reference should carry the ${id} section`);
  return text.slice(start, end);
};

test("every global CLI flag reaches the committed capability manifest", () => {
  const declared = declaredGlobalFlags();
  const published = capabilityGlobalFlags().map((flag) => flag.name);
  const missing = declared.filter((name) => !published.includes(name));
  assert.deepEqual(
    missing,
    [],
    "run `npm run generate:contracts` after adding a global flag to `struct Cli`",
  );
  const extra = published.filter((name) => !declared.includes(name));
  assert.deepEqual(extra, [], "capability manifest lists flags the CLI no longer declares");
});

test("every published global flag has a CLI reference row with a description", () => {
  const rows = referenceSection("flags:global")
    .split("\n")
    .filter((line) => line.startsWith("| "))
    .map((line) =>
      line
        .split(/(?<!\\)\|/)
        .slice(1, -1)
        .map((cell) => cell.trim()),
    );
  for (const flag of capabilityGlobalFlags()) {
    // Curated cells may merge sibling flags into one `Flag` cell.
    const row = rows.find(([name]) =>
      name
        .replaceAll("`", "")
        .split(/[\s,/]+/)
        .includes(flag.name),
    );
    assert.ok(row, `cli-reference global flags table is missing a row for ${flag.name}`);
    assert.ok(row.at(-1), `cli-reference row for ${flag.name} has an empty description`);
  }
});

test("every published global flag carries command_support matching cli-reference", () => {
  const flags = capabilityGlobalFlags();
  const referenceGlobals = new Map(
    (JSON.parse(readFileSync(CLI_REFERENCE, "utf8")).global_options ?? []).map((option) => [
      option.long,
      option.command_support,
    ]),
  );

  for (const flag of flags) {
    assert.ok(
      Object.hasOwn(flag, "command_support"),
      `capabilities.json global_flags entry ${flag.name} is missing command_support`,
    );
    if (referenceGlobals.has(flag.name)) {
      assert.deepEqual(
        flag.command_support,
        referenceGlobals.get(flag.name),
        `command_support mismatch for ${flag.name} between capabilities.json and cli-reference.json`,
      );
    } else {
      assert.equal(
        flag.command_support,
        null,
        `non-global root argument ${flag.name} should have null command_support`,
      );
    }
  }
});

test("the health flags section points at the baseline global flags", () => {
  const section = referenceSection("flags:health");
  for (const flag of ["--baseline", "--baseline-mode", "--save-baseline"]) {
    assert.ok(
      section.includes(`[\`${flag}\`](global-flags.md)`),
      `health section should reference ${flag}`,
    );
  }
});
