// `npm/fallow/capabilities.json` holds the count of built-in plugins.
// Maintainer rules must not copy that count. Each public "over N" claim must name
// the largest multiple of PUBLIC_CLAIM_STEP that is below the count.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (path) => readFileSync(join(repoRoot, path), "utf8");

const PUBLIC_CLAIM_STEP = 50;
const PUBLIC_CLAIM_FILES = ["README.md", "npm/fallow/README.md", "npm/fallow/package.json"];
const RULE_ROOTS = [".agents/rules", ".claude/rules"];
const PUBLIC_CLAIM = /\bover (\d+) (?:built-in \[?framework plugins|frameworks)\b/giu;
const RULE_COUNT = /\b\d{2,}\+?\**\s+(?:[\w-]+\s+){0,2}plugins\b|\bplugins\s*\(\d{2,}\)/giu;

const expectedClaim = (count) => Math.floor((count - 1) / PUBLIC_CLAIM_STEP) * PUBLIC_CLAIM_STEP;
const ruleCounts = (text) => text.match(RULE_COUNT) ?? [];

const pluginCount = () => {
  const capabilities = JSON.parse(read("npm/fallow/capabilities.json"));
  const { count, names } = capabilities.plugins;
  assert.equal(count, names.length, "capabilities.json plugins.count must match plugins.names");
  return count;
};

test("public plugin claims match the capabilities count", () => {
  const expected = expectedClaim(pluginCount());
  for (const file of PUBLIC_CLAIM_FILES) {
    const claims = [...read(file).matchAll(PUBLIC_CLAIM)].map((match) => Number(match[1]));
    assert.ok(claims.length > 0, `${file} has no "over N" plugin claim`);
    for (const claim of claims) {
      assert.equal(
        claim,
        expected,
        `${file} says "Over ${claim}"; capabilities.json gives "Over ${expected}"`,
      );
    }
  }
});

test("maintainer rules do not hard-code a plugin count", () => {
  for (const root of RULE_ROOTS) {
    for (const name of readdirSync(join(repoRoot, root))) {
      if (!name.endsWith(".md")) continue;
      const path = `${root}/${name}`;
      const counts = ruleCounts(read(path));
      assert.deepEqual(
        counts,
        [],
        `${path} hard-codes a plugin count; refer to npm/fallow/capabilities.json`,
      );
    }
  }
});

test("an exact multiple of the step gives a lower claim", () => {
  assert.equal(expectedClaim(160), 150);
  assert.equal(expectedClaim(200), 150);
  assert.equal(expectedClaim(201), 200);
});

test("the rule check finds each common count wording", () => {
  for (const text of [
    "156 built-in plugins",
    "160+ built-in plugins",
    "**156** built-in plugins",
    "26 rich-config plugins",
    "Rich config parsing (26 plugins)",
    "plugins (156)",
    "156 built-in\nplugins",
  ]) {
    assert.equal(ruleCounts(text).length, 1, text);
  }
  assert.deepEqual(ruleCounts("one of 3 plugins that read tsconfig"), []);
});
