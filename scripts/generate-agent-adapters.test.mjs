import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";

import { generateAgentAdapters } from "./generate-agent-adapters.mjs";
import { makeTempDir } from "./lib/temp-dir.mjs";

const createRepo = (root = makeTempDir("fallow-agent-adapters-")) => {
  const skill = join(root, ".agents", "skills", "review");
  mkdirSync(skill, { recursive: true });
  writeFileSync(
    join(skill, "SKILL.md"),
    "---\nname: review\ndescription: Review a Fallow change.\n---\n\n# Review\n",
  );
  const agents = join(root, ".agents", "agents");
  mkdirSync(agents, { recursive: true });
  writeFileSync(
    join(agents, "rust-reviewer.md"),
    "---\nname: rust-reviewer\ndescription: Reviews Rust changes.\ntools: Glob, Grep, Read, Bash\nmodel: sonnet\n---\n\nReview Rust code.\n",
  );
  writeFileSync(
    join(agents, "_template.md"),
    "---\nname: agent-name\ndescription: Template.\n---\n\nTemplate body.\n",
  );
  return root;
};

/**
 * `core.excludesFile` is neutralized so the machine's global ignore rules cannot
 * decide what the test repository tracks, and `-f` stages paths a repository
 * ignore rule would otherwise refuse.
 */
const git = (cwd, args) => {
  const result = spawnSync("git", ["-c", "core.excludesFile=/dev/null", ...args], {
    cwd,
    encoding: "utf8",
  });
  assert.equal(result.status, 0, `git ${args.join(" ")}: ${result.stderr}`);
};

/** A repository whose canonical sources are tracked and whose adapters are not. */
const createTrackedRepo = () => {
  const root = createRepo();
  git(root, ["init", "--quiet"]);
  git(root, ["add", "-f", "--", ".agents"]);
  return root;
};

const removeCanonicalSources = (repoRoot) => {
  rmSync(join(repoRoot, ".agents", "skills", "review"), { recursive: true });
  rmSync(join(repoRoot, ".agents", "agents", "rust-reviewer.md"));
};

test("generates Claude adapters from canonical Agent Skills", () => {
  const repoRoot = createRepo();
  const drifted = generateAgentAdapters({ repoRoot });
  assert.deepEqual(drifted, [
    ".claude/agents/rust-reviewer.md",
    ".claude/skills/review/SKILL.md",
    ".codex/agents/rust-reviewer.toml",
  ]);
  const generated = readFileSync(join(repoRoot, ".claude", "skills", "review", "SKILL.md"), "utf8");
  assert.match(generated, /Generated from \.agents\/skills/);
  assert.match(generated, /# Review/);
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), []);
});

test("check mode reports drift without overwriting it", () => {
  const repoRoot = createRepo();
  generateAgentAdapters({ repoRoot });
  const target = join(repoRoot, ".claude", "skills", "review", "SKILL.md");
  writeFileSync(target, "manually edited\n");
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), [
    ".claude/skills/review/SKILL.md",
  ]);
  assert.equal(readFileSync(target, "utf8"), "manually edited\n");
});

test("rejects directory and frontmatter name drift", () => {
  const repoRoot = createRepo();
  const target = join(repoRoot, ".agents", "skills", "review", "SKILL.md");
  writeFileSync(target, "---\nname: ship\ndescription: Review a Fallow change.\n---\n\n# Review\n");
  assert.throws(
    () => generateAgentAdapters({ repoRoot }),
    /name ship does not match directory review/,
  );
});

test("generates Claude reviewer-agent adapters from canonical .agents/agents, skipping the template", () => {
  const repoRoot = createRepo();
  generateAgentAdapters({ repoRoot });
  const destination = join(repoRoot, ".claude", "agents", "rust-reviewer.md");
  const generated = readFileSync(destination, "utf8");
  assert.match(generated, /^---\nname: rust-reviewer\n/);
  assert.match(generated, /Generated from \.agents\/agents/);
  assert.match(generated, /Review Rust code\./);
  // The frontmatter closing `---` must precede the marker so Claude Code still parses it first.
  const frontmatterEnd = generated.indexOf("\n---\n", 4);
  const markerStart = generated.indexOf("<!-- Generated from .agents/agents");
  assert.ok(frontmatterEnd > 0 && markerStart > frontmatterEnd);
  assert.equal(existsSync(join(repoRoot, ".claude", "agents", "_template.md")), false);
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), []);
});

test("generates Codex custom agents from canonical .agents/agents, skipping the template", () => {
  const repoRoot = createRepo();
  generateAgentAdapters({ repoRoot });
  const destination = join(repoRoot, ".codex", "agents", "rust-reviewer.toml");
  assert.equal(
    readFileSync(destination, "utf8"),
    [
      "# Generated from .agents/agents. Do not edit.",
      'name = "rust-reviewer"',
      'description = "Reviews Rust changes."',
      "developer_instructions = '''",
      "Review Rust code.",
      "'''",
      "",
    ].join("\n"),
  );
  assert.equal(existsSync(join(repoRoot, ".codex", "agents", "_template.toml")), false);
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), []);
});

test("escapes a Codex agent description and refuses a body that ends the literal string", () => {
  const repoRoot = createRepo();
  const source = join(repoRoot, ".agents", "agents", "rust-reviewer.md");
  writeFileSync(
    source,
    '---\nname: rust-reviewer\ndescription: Reviews "quoted" C:\\paths.\n---\n\nReview Rust code.\n',
  );
  generateAgentAdapters({ repoRoot });
  assert.match(
    readFileSync(join(repoRoot, ".codex", "agents", "rust-reviewer.toml"), "utf8"),
    /^description = "Reviews \\"quoted\\" C:\\\\paths\."$/m,
  );

  writeFileSync(source, "---\nname: rust-reviewer\ndescription: Reviews.\n---\n\nA ''' B\n");
  assert.throws(() => generateAgentAdapters({ repoRoot }), /contains '''/);
});

test("refuses a Codex agent description that is not a plain YAML scalar", () => {
  const repoRoot = createRepo();
  const source = join(repoRoot, ".agents", "agents", "rust-reviewer.md");
  for (const description of ['"Reviews: a, b"', "'Reviews'", ">-", "|"]) {
    writeFileSync(
      source,
      `---\nname: rust-reviewer\ndescription: ${description}\n---\n\nReview Rust code.\n`,
    );
    assert.throws(
      () => generateAgentAdapters({ repoRoot }),
      /description must be a plain one-line value/,
      description,
    );
  }
});

test("refuses a plain frontmatter value that is not valid YAML", () => {
  const repoRoot = createRepo();
  const sources = [
    [join(repoRoot, ".agents", "agents", "rust-reviewer.md"), "rust-reviewer"],
    [join(repoRoot, ".agents", "skills", "review", "SKILL.md"), "review"],
  ];
  const refused = [
    ["Reviews code (Rust): safety", /starts a mapping/],
    ["Reviews code:", /starts a mapping/],
    ["Reviews code # and docs", /starts a comment/],
    ...[..."&*!%@`#,]}"].map((first) => [`${first}Reviews code`, /first character is reserved/]),
    ["- Reviews code", /starts a list item or a key/],
    ["? Reviews code", /starts a list item or a key/],
  ];
  const accepted = ["Reviews a:b and C# (crates/**)", "-v and ?x flags", "Reviews https://x.y"];
  for (const [source, name] of sources) {
    const original = readFileSync(source, "utf8");
    const write = (description) =>
      writeFileSync(source, `---\nname: ${name}\ndescription: ${description}\n---\n\nBody.\n`);
    for (const [description, message] of refused) {
      write(description);
      assert.throws(() => generateAgentAdapters({ repoRoot }), message, description);
    }
    for (const description of accepted) {
      write(description);
      assert.doesNotThrow(() => generateAgentAdapters({ repoRoot }), description);
    }
    writeFileSync(source, original);
  }
});

test("refuses a Codex agent body with a control character", () => {
  const repoRoot = createRepo();
  writeFileSync(
    join(repoRoot, ".agents", "agents", "rust-reviewer.md"),
    "---\nname: rust-reviewer\ndescription: Reviews.\n---\n\nA \u001b[1m B\n",
  );
  assert.throws(() => generateAgentAdapters({ repoRoot }), /control character/);
});

test("agent check mode reports drift without overwriting it, and removes orphaned generated agents", () => {
  const repoRoot = createRepo();
  generateAgentAdapters({ repoRoot });
  const target = join(repoRoot, ".claude", "agents", "rust-reviewer.md");
  writeFileSync(target, "manually edited\n");
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), [
    ".claude/agents/rust-reviewer.md",
  ]);
  assert.equal(readFileSync(target, "utf8"), "manually edited\n");

  generateAgentAdapters({ repoRoot });
  rmSync(join(repoRoot, ".agents", "agents", "rust-reviewer.md"));
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), [
    ".claude/agents/rust-reviewer.md",
    ".codex/agents/rust-reviewer.toml",
  ]);
  generateAgentAdapters({ repoRoot });
  assert.equal(existsSync(target), false);
  assert.equal(existsSync(join(repoRoot, ".codex", "agents", "rust-reviewer.toml")), false);
});

test("leaves untracked generated adapters alone and names each one", () => {
  const repoRoot = createTrackedRepo();
  generateAgentAdapters({ repoRoot });
  removeCanonicalSources(repoRoot);

  const skipped = [];
  assert.deepEqual(
    generateAgentAdapters({ check: true, onSkip: (path) => skipped.push(path), repoRoot }),
    [],
  );
  assert.deepEqual(skipped.toSorted(), [
    ".claude/agents/rust-reviewer.md",
    ".claude/skills/review/SKILL.md",
    ".codex/agents/rust-reviewer.toml",
  ]);

  generateAgentAdapters({ repoRoot });
  assert.equal(existsSync(join(repoRoot, ".claude", "skills", "review", "SKILL.md")), true);
  assert.equal(existsSync(join(repoRoot, ".claude", "agents", "rust-reviewer.md")), true);
});

test("reports and removes a tracked adapter whose canonical source is gone", () => {
  const repoRoot = createTrackedRepo();
  generateAgentAdapters({ repoRoot });
  git(repoRoot, ["add", "-f", "--", ".claude", ".codex"]);
  removeCanonicalSources(repoRoot);

  const skipped = [];
  assert.deepEqual(
    generateAgentAdapters({ check: true, onSkip: (path) => skipped.push(path), repoRoot }),
    [
      ".claude/agents/rust-reviewer.md",
      ".claude/skills/review/SKILL.md",
      ".codex/agents/rust-reviewer.toml",
    ],
  );
  assert.deepEqual(skipped, []);

  generateAgentAdapters({ repoRoot });
  assert.equal(existsSync(join(repoRoot, ".claude", "skills", "review")), false);
  assert.equal(existsSync(join(repoRoot, ".claude", "agents", "rust-reviewer.md")), false);
});

test("retiring a tracked adapter keeps an untracked file in its folder", () => {
  const repoRoot = createTrackedRepo();
  generateAgentAdapters({ repoRoot });
  git(repoRoot, ["add", "-f", "--", ".claude", ".codex"]);
  const note = join(repoRoot, ".claude", "skills", "review", "notes", "local.md");
  mkdirSync(dirname(note), { recursive: true });
  writeFileSync(note, "local note\n");
  removeCanonicalSources(repoRoot);

  const skipped = [];
  assert.deepEqual(
    generateAgentAdapters({ check: true, onSkip: (path) => skipped.push(path), repoRoot }),
    [
      ".claude/agents/rust-reviewer.md",
      ".claude/skills/review/SKILL.md",
      ".codex/agents/rust-reviewer.toml",
    ],
  );
  assert.deepEqual(skipped, [".claude/skills/review/notes/local.md"]);

  generateAgentAdapters({ repoRoot });
  assert.equal(readFileSync(note, "utf8"), "local note\n");
  assert.equal(existsSync(join(repoRoot, ".claude", "skills", "review", "SKILL.md")), false);
});

test("retiring a tracked adapter removes its tracked companions and empty folders", () => {
  const repoRoot = createTrackedRepo();
  const reference = join(repoRoot, ".agents", "skills", "review", "references", "guide.md");
  mkdirSync(dirname(reference), { recursive: true });
  writeFileSync(reference, "guide\n");
  generateAgentAdapters({ repoRoot });
  git(repoRoot, ["add", "-f", "--", ".claude", ".codex"]);
  removeCanonicalSources(repoRoot);

  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), [
    ".claude/agents/rust-reviewer.md",
    ".claude/skills/review/SKILL.md",
    ".claude/skills/review/references/guide.md",
    ".codex/agents/rust-reviewer.toml",
  ]);
  generateAgentAdapters({ repoRoot });
  assert.equal(existsSync(join(repoRoot, ".claude", "skills", "review")), false);
});

test("without Git, retiring an adapter keeps every file but its marked SKILL.md", () => {
  const repoRoot = createRepo();
  generateAgentAdapters({ repoRoot });
  const note = join(repoRoot, ".claude", "skills", "review", "note.md");
  writeFileSync(note, "local note\n");
  removeCanonicalSources(repoRoot);

  const skipped = [];
  assert.deepEqual(
    generateAgentAdapters({ check: true, onSkip: (path) => skipped.push(path), repoRoot }),
    [
      ".claude/agents/rust-reviewer.md",
      ".claude/skills/review/SKILL.md",
      ".codex/agents/rust-reviewer.toml",
    ],
  );
  assert.deepEqual(skipped, [".claude/skills/review/note.md"]);
  generateAgentAdapters({ repoRoot });
  assert.equal(readFileSync(note, "utf8"), "local note\n");
  assert.equal(existsSync(join(repoRoot, ".claude", "skills", "review", "SKILL.md")), false);
});

test("a checkout nested in another repository judges ownership by its own paths", () => {
  // Git reports paths relative to the top of the repository it answers for, which
  // here is the outer one. Ownership is looked up by a path relative to the
  // checkout, so a checkout that is not itself the repository top would read as
  // entirely untracked: nothing stale, and nothing removed.
  const outer = makeTempDir("fallow-agent-adapters-nested-");
  git(outer, ["init", "--quiet"]);
  const repoRoot = createRepo(join(outer, "inner"));
  generateAgentAdapters({ repoRoot });
  git(outer, ["add", "-f", "--", "."]);
  removeCanonicalSources(repoRoot);

  const skipped = [];
  assert.deepEqual(
    generateAgentAdapters({ check: true, onSkip: (path) => skipped.push(path), repoRoot }),
    [
      ".claude/agents/rust-reviewer.md",
      ".claude/skills/review/SKILL.md",
      ".codex/agents/rust-reviewer.toml",
    ],
  );
  assert.deepEqual(skipped, []);

  generateAgentAdapters({ repoRoot });
  assert.equal(existsSync(join(repoRoot, ".claude", "skills", "review")), false);
  assert.equal(existsSync(join(repoRoot, ".claude", "agents", "rust-reviewer.md")), false);
});

test("companion orphan ownership follows tracked content too", () => {
  const repoRoot = createTrackedRepo();
  generateAgentAdapters({ repoRoot });
  const orphan = join(repoRoot, ".claude", "skills", "review", "references", "local.md");
  mkdirSync(dirname(orphan), { recursive: true });
  writeFileSync(orphan, "local note\n");

  const skipped = [];
  assert.deepEqual(
    generateAgentAdapters({ check: true, onSkip: (path) => skipped.push(path), repoRoot }),
    [],
  );
  assert.deepEqual(skipped, [".claude/skills/review/references/local.md"]);
  generateAgentAdapters({ repoRoot });
  assert.equal(existsSync(orphan), true);

  git(repoRoot, ["add", "-f", "--", ".claude", ".codex"]);
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), [
    ".claude/skills/review/references/local.md",
  ]);
  generateAgentAdapters({ repoRoot });
  assert.equal(existsSync(orphan), false);
});

test("rejects agent filename and frontmatter name drift", () => {
  const repoRoot = createRepo();
  const target = join(repoRoot, ".agents", "agents", "rust-reviewer.md");
  writeFileSync(
    target,
    "---\nname: mcp-reviewer\ndescription: Reviews Rust changes.\ntools: Glob, Grep, Read, Bash\nmodel: sonnet\n---\n\nReview Rust code.\n",
  );
  assert.throws(
    () => generateAgentAdapters({ repoRoot }),
    /name mcp-reviewer does not match file rust-reviewer/,
  );
});

const RELEASED_SKILL = join("npm", "fallow", "skills", "fallow");
const MAINTAINER_SKILL = join(".agents", "skills", "fallow");

const addReleasedSkill = (repoRoot) => {
  const released = join(repoRoot, RELEASED_SKILL);
  mkdirSync(join(released, "references"), { recursive: true });
  mkdirSync(join(released, "agents"), { recursive: true });
  writeFileSync(
    join(released, "SKILL.md"),
    "---\nname: fallow\ndescription: Codebase intelligence.\n---\n\n# Fallow\n",
  );
  writeFileSync(join(released, "references", "gotchas.md"), "# Gotchas\n");
  writeFileSync(join(released, "agents", "openai.yaml"), "interface: {}\n");
};

test("mirrors the released fallow skill into .agents and then into the Claude adapter", () => {
  const repoRoot = createRepo();
  addReleasedSkill(repoRoot);
  assert.deepEqual(generateAgentAdapters({ repoRoot }), [
    ".agents/skills/fallow/SKILL.md",
    ".agents/skills/fallow/references/gotchas.md",
    ".claude/agents/rust-reviewer.md",
    ".claude/skills/fallow/SKILL.md",
    ".claude/skills/fallow/references/gotchas.md",
    ".claude/skills/review/SKILL.md",
    ".codex/agents/rust-reviewer.toml",
  ]);
  assert.equal(
    readFileSync(join(repoRoot, MAINTAINER_SKILL, "references", "gotchas.md"), "utf8"),
    "# Gotchas\n",
  );
  assert.equal(existsSync(join(repoRoot, MAINTAINER_SKILL, "agents", "openai.yaml")), false);
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), []);
});

test("check mode reports a hand edit to a mirrored fallow reference and leaves it in place", () => {
  const repoRoot = createRepo();
  addReleasedSkill(repoRoot);
  generateAgentAdapters({ repoRoot });
  const mirrored = join(repoRoot, MAINTAINER_SKILL, "references", "gotchas.md");
  writeFileSync(mirrored, "# Gotchas\n\nA fact only this copy has.\n");
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), [
    ".agents/skills/fallow/references/gotchas.md",
    ".claude/skills/fallow/references/gotchas.md",
  ]);
  assert.equal(readFileSync(mirrored, "utf8"), "# Gotchas\n\nA fact only this copy has.\n");
  generateAgentAdapters({ repoRoot });
  assert.equal(readFileSync(mirrored, "utf8"), "# Gotchas\n");
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), []);
});

test("refuses to overwrite an edit made only in the generated copy", () => {
  const repoRoot = createRepo();
  addReleasedSkill(repoRoot);
  generateAgentAdapters({ repoRoot });
  git(repoRoot, ["init", "--quiet"]);
  git(repoRoot, ["add", "-f", "--", "."]);
  git(repoRoot, ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "--quiet", "-m", "init"]);
  const mirrored = join(repoRoot, MAINTAINER_SKILL, "references", "gotchas.md");
  writeFileSync(mirrored, "# Gotchas\n\nA fact only this copy has.\n");

  assert.throws(
    () => generateAgentAdapters({ repoRoot }),
    /\.agents\/skills\/fallow\/references\/gotchas\.md -> edit npm\/fallow\/skills\/fallow\/references\/gotchas\.md/,
  );
  assert.equal(readFileSync(mirrored, "utf8"), "# Gotchas\n\nA fact only this copy has.\n");

  writeFileSync(join(repoRoot, RELEASED_SKILL, "references", "gotchas.md"), "# Gotchas\n\nNew.\n");
  generateAgentAdapters({ repoRoot });
  assert.equal(readFileSync(mirrored, "utf8"), "# Gotchas\n\nNew.\n");
});

test("removes a fallow reference that only the .agents copy has", () => {
  const repoRoot = createRepo();
  addReleasedSkill(repoRoot);
  generateAgentAdapters({ repoRoot });
  const orphan = join(repoRoot, MAINTAINER_SKILL, "references", "stale.md");
  writeFileSync(orphan, "# Stale\n");
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), [
    ".agents/skills/fallow/references/stale.md",
    ".claude/skills/fallow/references/stale.md",
  ]);
  generateAgentAdapters({ repoRoot });
  assert.equal(existsSync(orphan), false);
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), []);
});

test("mirrors every released skill, not only fallow", () => {
  const repoRoot = createRepo();
  addReleasedSkill(repoRoot);
  const setup = join(repoRoot, "npm", "fallow", "skills", "fallow-setup");
  mkdirSync(join(setup, "references"), { recursive: true });
  writeFileSync(
    join(setup, "SKILL.md"),
    "---\nname: fallow-setup\ndescription: Set up tooling.\n---\n\n# Fallow setup\n",
  );
  writeFileSync(join(setup, "references", "ci-gate.md"), "# CI gate\n");
  mkdirSync(join(repoRoot, "npm", "fallow", "skills", "_artifacts"), { recursive: true });
  assert.deepEqual(generateAgentAdapters({ repoRoot }), [
    ".agents/skills/fallow-setup/SKILL.md",
    ".agents/skills/fallow-setup/references/ci-gate.md",
    ".agents/skills/fallow/SKILL.md",
    ".agents/skills/fallow/references/gotchas.md",
    ".claude/agents/rust-reviewer.md",
    ".claude/skills/fallow-setup/SKILL.md",
    ".claude/skills/fallow-setup/references/ci-gate.md",
    ".claude/skills/fallow/SKILL.md",
    ".claude/skills/fallow/references/gotchas.md",
    ".claude/skills/review/SKILL.md",
    ".codex/agents/rust-reviewer.toml",
  ]);
  assert.equal(existsSync(join(repoRoot, ".agents", "skills", "_artifacts")), false);
  assert.deepEqual(generateAgentAdapters({ check: true, repoRoot }), []);
});

// An unknown argument stops the script before it reads or writes any adapter.
test("the script starts as CI runs it and rejects an unknown argument", () => {
  const result = spawnSync(
    process.execPath,
    ["scripts/generate-agent-adapters.mjs", "--check", "--no-such-flag"],
    {
      cwd: join(import.meta.dirname, ".."),
      encoding: "utf8",
      env: { PATH: process.env.PATH ?? "" },
    },
  );
  assert.equal(result.status, 1);
  assert.equal(result.stdout, "");
  assert.equal(result.stderr, "generate-agent-adapters: unknown argument: --no-such-flag\n");
});
