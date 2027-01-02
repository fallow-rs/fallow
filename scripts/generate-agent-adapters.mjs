#!/usr/bin/env node
/**
 * Generate skill and reviewer-agent adapters from the client-neutral
 * `.agents/skills` and `.agents/agents` source trees.
 *
 * Codex and other Agent Skills clients consume `.agents/skills` directly.
 * Claude receives byte-stable generated copies under `.claude/skills` and
 * `.claude/agents`. Codex loads custom agents only from `.codex/agents/*.toml`,
 * so each reviewer agent also gets a generated TOML file there.
 *
 * Some maintainer skills are themselves generated: `.agents/skills/<name>`
 * mirrors each released skill under `npm/fallow/skills/<name>`.
 */

import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  rmdirSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { RELEASED_SKILLS_ROOT, releasedSkillNames } from "./released-skills.mjs";
import { isDirectInvocation } from "./lib/cli-entry.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SKILL_GENERATED_MARKER = "<!-- Generated from .agents/skills. Do not edit. -->";
const AGENT_GENERATED_MARKER = "<!-- Generated from .agents/agents. Do not edit. -->";
const CODEX_AGENT_GENERATED_MARKER = "# Generated from .agents/agents. Do not edit.";
const ADAPTER_ROOTS = [".claude", ".codex"];
const AGENT_TEMPLATE_NAME = "_template.md";
const MAINTAINER_SKILLS_ROOT = [".agents", "skills"];

const plainYamlScalarHazard = (value) => {
  if (/^["'>|]/.test(value)) {
    return null;
  }
  if (/^(?:[&*!%`@{}[\],#]|[-?:](?:\s|$))/.test(value)) {
    return "unquoted value starts with a YAML indicator character";
  }
  if (/:(?:\s|$)/.test(value)) {
    return "unquoted ': ' starts a nested YAML mapping";
  }
  if (/\s#/.test(value)) {
    return "unquoted ' #' starts a YAML comment";
  }
  return null;
};

const validateFrontmatterDescription = (frontmatter, sourcePath) => {
  const lines = frontmatter.split("\n");
  const index = lines.findIndex((line) => /^description:[ \t]*(.*)$/.test(line));
  if (index === -1) {
    throw new Error(`${sourcePath}: missing description`);
  }
  const value = lines[index].replace(/^description:[ \t]*/, "").trim();
  if (value.length === 0) {
    throw new Error(`${sourcePath}: empty description`);
  }
  const nextLine = lines[index + 1];
  if (nextLine !== undefined && /^[ \t]+\S/.test(nextLine) && !/^[>|]/.test(value)) {
    throw new Error(`${sourcePath}: description must be a single line`);
  }
  const hazard = plainYamlScalarHazard(value);
  if (hazard !== null) {
    throw new Error(`${sourcePath}: invalid YAML description (${hazard})`);
  }
};

const parseFrontmatter = (text, sourcePath) => {
  const match = text.match(/^---\n([\s\S]*?)\n---\n([\s\S]*)$/);
  if (!match) {
    throw new Error(`${sourcePath}: missing YAML frontmatter`);
  }
  const nameMatch = match[1].match(/^name:[ \t]*([a-z0-9-]+)[ \t]*$/m);
  if (!nameMatch) {
    throw new Error(`${sourcePath}: missing valid name`);
  }
  validateFrontmatterDescription(match[1], sourcePath);
  return { body: match[2], frontmatter: match[1], name: nameMatch[1] };
};

const renderAdapter = ({ body, frontmatter }, marker) =>
  `---\n${frontmatter}\n---\n${marker}\n${body}`;

/**
 * Repository-relative paths under the adapter roots that the index tracks, or `null`
 * when git cannot answer.
 *
 * Ownership of an adapter is a property of repository content, not of what
 * happens to sit on disk. A host keeps its own skill and agent directories
 * under `.claude` and `.codex`, and those carry the same generated marker once they were
 * copied from a released contract, so the marker alone cannot tell a stale
 * adapter from someone's local file. `null` means unknown, never "nothing is
 * tracked": the caller then falls back to judging by marker alone.
 *
 * `GIT_DIR`, `GIT_WORK_TREE` and `GIT_INDEX_FILE` are stripped so an ambient
 * value from a hook or a wrapping tool cannot point the query at another
 * repository's index. Paths come back relative to `repoRoot`, which is what the
 * lookup key is: a checkout that sits inside another repository is not that
 * repository's top level, so a top-relative spelling would match nothing.
 */
const trackedAdapterPaths = (repoRoot) => {
  const result = spawnSync("git", ["ls-files", "-z", "--", ...ADAPTER_ROOTS], {
    cwd: repoRoot,
    encoding: "utf8",
    env: gitEnv(),
    maxBuffer: 8 * 1024 * 1024,
  });
  if (result.error || result.status !== 0) {
    return null;
  }
  return new Set(result.stdout.split("\0").filter((path) => path.length > 0));
};

/**
 * The environment for a git child process. A git hook exports these variables,
 * and they would point the child at the hook's repository instead of `repoRoot`.
 */
const gitEnv = () => {
  const env = { ...process.env };
  delete env.GIT_DIR;
  delete env.GIT_WORK_TREE;
  delete env.GIT_INDEX_FILE;
  return env;
};

/**
 * Whether `path` differs from `HEAD`. `null` when git cannot answer, for
 * example outside a repository or before the first commit.
 */
const changedSinceHead = (repoRoot, path) => {
  const result = spawnSync("git", ["diff", "--quiet", "HEAD", "--", repoPath(repoRoot, path)], {
    cwd: repoRoot,
    env: gitEnv(),
  });
  if (result.error || (result.status !== 0 && result.status !== 1)) {
    return null;
  }
  return result.status === 1;
};

/** Repository-relative path in the forward-slash spelling git reports. */
const repoPath = (repoRoot, path) => relative(repoRoot, path).replaceAll("\\", "/");

/**
 * Whether a generated file that has no canonical source is this repository's to
 * report and to delete. An untracked file is not repository content.
 */
const isTracked = (tracked, relativePath) => tracked === null || tracked.has(relativePath);

const canonicalSkills = (repoRoot = REPO_ROOT) => {
  const sourceRoot = join(repoRoot, ".agents", "skills");
  if (!existsSync(sourceRoot)) {
    throw new Error(`missing canonical skill root: ${relative(repoRoot, sourceRoot)}`);
  }
  return readdirSync(sourceRoot, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => {
      const sourcePath = join(sourceRoot, entry.name, "SKILL.md");
      if (!existsSync(sourcePath)) {
        throw new Error(`missing canonical skill: ${relative(repoRoot, sourcePath)}`);
      }
      const source = readFileSync(sourcePath, "utf8");
      const parsed = parseFrontmatter(source, relative(repoRoot, sourcePath));
      if (parsed.name !== entry.name) {
        throw new Error(
          `${relative(repoRoot, sourcePath)}: name ${parsed.name} does not match directory ${entry.name}`,
        );
      }
      return { ...parsed, sourcePath };
    })
    .toSorted((left, right) => left.name.localeCompare(right.name));
};

const skillAdapterPath = (repoRoot, name) => join(repoRoot, ".claude", "skills", name, "SKILL.md");

const staleGeneratedSkillAdapters = (repoRoot, names) => {
  const root = join(repoRoot, ".claude", "skills");
  if (!existsSync(root)) {
    return [];
  }
  return readdirSync(root, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && !names.has(entry.name))
    .map((entry) => join(root, entry.name, "SKILL.md"))
    .filter(
      (path) => existsSync(path) && readFileSync(path, "utf8").includes(SKILL_GENERATED_MARKER),
    );
};

/// Files a skill ships alongside its SKILL.md, relative to the skill directory.
/// A skill whose SKILL.md links to `references/x.md` is broken in the adapter
/// tree unless those files travel with it.
const companionFiles = (skillDir, prefix = "") => {
  const root = join(skillDir, prefix);
  if (!existsSync(root)) {
    return [];
  }
  return readdirSync(root, { withFileTypes: true }).flatMap((entry) => {
    const relativePath = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      return companionFiles(skillDir, relativePath);
    }
    return relativePath === "SKILL.md" ? [] : [relativePath];
  });
};

const generateSkillAdapters = (repoRoot, check, tracked, onSkip) => {
  const skills = canonicalSkills(repoRoot);
  const drifted = [];
  for (const skill of skills) {
    const destination = skillAdapterPath(repoRoot, skill.name);
    const expected = renderAdapter(skill, SKILL_GENERATED_MARKER);
    const current = existsSync(destination) ? readFileSync(destination, "utf8") : null;
    if (current !== expected) {
      drifted.push(relative(repoRoot, destination));
      if (!check) {
        mkdirSync(dirname(destination), { recursive: true });
        writeFileSync(destination, expected);
      }
    }

    const sourceDir = dirname(skill.sourcePath);
    for (const companion of companionFiles(sourceDir)) {
      const companionSource = readFileSync(join(sourceDir, companion), "utf8");
      const companionDestination = join(dirname(destination), companion);
      const companionCurrent = existsSync(companionDestination)
        ? readFileSync(companionDestination, "utf8")
        : null;
      if (companionCurrent === companionSource) {
        continue;
      }
      drifted.push(relative(repoRoot, companionDestination));
      if (!check) {
        mkdirSync(dirname(companionDestination), { recursive: true });
        writeFileSync(companionDestination, companionSource);
      }
    }

    // A companion deleted from the source would otherwise linger in the
    // generated tree forever, since the loop above only visits source files.
    const expectedCompanions = new Set(companionFiles(sourceDir));
    for (const orphan of companionFiles(dirname(destination))) {
      if (expectedCompanions.has(orphan)) {
        continue;
      }
      const orphanPath = join(dirname(destination), orphan);
      const orphanRelative = repoPath(repoRoot, orphanPath);
      if (!isTracked(tracked, orphanRelative)) {
        onSkip(orphanRelative);
        continue;
      }
      drifted.push(orphanRelative);
      if (!check) {
        rmSync(orphanPath, { force: true });
      }
    }
  }

  const names = new Set(skills.map(({ name }) => name));
  drifted.push(...retireStaleSkillAdapters(repoRoot, names, check, tracked, onSkip));
  return drifted;
};

/**
 * Remove the tracked files of each generated skill adapter whose canonical skill
 * is gone. An untracked file in that folder is local work: it stays, and the
 * caller hears about it through `onSkip`.
 */
const retireStaleSkillAdapters = (repoRoot, names, check, tracked, onSkip) => {
  const drifted = [];
  for (const stalePath of staleGeneratedSkillAdapters(repoRoot, names)) {
    const staleRelative = repoPath(repoRoot, stalePath);
    if (!isTracked(tracked, staleRelative)) {
      onSkip(staleRelative);
      continue;
    }
    const staleDir = dirname(stalePath);
    // `SKILL.md` goes last: a run that fails on a companion keeps the marker, so
    // the next run finds the folder again. Without Git, the marker is the only
    // ownership evidence, so companions stay.
    for (const file of [...companionFiles(staleDir), "SKILL.md"]) {
      const fileRelative = repoPath(repoRoot, join(staleDir, file));
      const owned = file === "SKILL.md" || (tracked !== null && tracked.has(fileRelative));
      if (!owned) {
        onSkip(fileRelative);
        continue;
      }
      drifted.push(fileRelative);
      if (!check) {
        rmSync(join(staleDir, file), { force: true });
      }
    }
    if (!check) {
      pruneEmptyDirs(staleDir);
    }
  }
  return drifted;
};

/** Remove `dir` and its subfolders bottom-up, keeping any folder that still holds a file. */
const pruneEmptyDirs = (dir) => {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      pruneEmptyDirs(join(dir, entry.name));
    }
  }
  if (readdirSync(dir).length === 0) {
    rmdirSync(dir);
  }
};

/**
 * Mirror each released Fallow skill into the maintainer skill tree.
 *
 * `npm/fallow/skills/<name>` is the released skill contract. Codex reads
 * `.agents/skills/<name>` directly, so that copy must state the same facts. The
 * two trees drifted when an edit landed in only one of them. `SKILL.md` and every
 * file under `references/` are byte copies of the released tree, and a
 * reference that only the maintainer copy has is drift. Host interface files
 * such as `agents/openai.yaml` stay with the released package. A checkout
 * without the released tree has nothing to mirror.
 */
const mirrorReleasedSkills = (repoRoot, check) =>
  releasedSkillNames(repoRoot).flatMap((name) => mirrorReleasedSkill(repoRoot, name, check));

const mirrorReleasedSkill = (repoRoot, name, check) => {
  const releasedDir = join(repoRoot, ...RELEASED_SKILLS_ROOT, name);
  const maintainerDir = join(repoRoot, ...MAINTAINER_SKILLS_ROOT, name);
  const mirroredFiles = (skillDir) => [
    ...(existsSync(join(skillDir, "SKILL.md")) ? ["SKILL.md"] : []),
    ...companionFiles(skillDir, "references"),
  ];
  const expected = mirroredFiles(releasedDir);
  if (!check) {
    refuseMirrorHandEdits(repoRoot, releasedDir, maintainerDir, expected);
  }
  const drifted = [];
  for (const file of expected) {
    const source = readFileSync(join(releasedDir, file), "utf8");
    const destination = join(maintainerDir, file);
    const current = existsSync(destination) ? readFileSync(destination, "utf8") : null;
    if (current === source) {
      continue;
    }
    drifted.push(repoPath(repoRoot, destination));
    if (!check) {
      mkdirSync(dirname(destination), { recursive: true });
      writeFileSync(destination, source);
    }
  }
  const expectedSet = new Set(expected);
  for (const orphan of mirroredFiles(maintainerDir)) {
    if (expectedSet.has(orphan)) {
      continue;
    }
    const orphanPath = join(maintainerDir, orphan);
    drifted.push(repoPath(repoRoot, orphanPath));
    if (!check) {
      rmSync(orphanPath, { force: true });
    }
  }
  return drifted;
};

/**
 * Stop before a regeneration discards an edit made in the generated copy.
 *
 * An edit in `.agents/skills/<name>` while the released file is unchanged is a
 * change in the wrong tree: the mirror would overwrite it without a word.
 */
const refuseMirrorHandEdits = (repoRoot, releasedDir, maintainerDir, files) => {
  const misplaced = files.filter((file) => {
    const mirror = join(maintainerDir, file);
    return (
      existsSync(mirror) &&
      readFileSync(mirror, "utf8") !== readFileSync(join(releasedDir, file), "utf8") &&
      changedSinceHead(repoRoot, mirror) === true &&
      changedSinceHead(repoRoot, join(releasedDir, file)) === false
    );
  });
  if (misplaced.length === 0) {
    return;
  }
  const lines = misplaced.map(
    (file) =>
      `  ${repoPath(repoRoot, join(maintainerDir, file))} -> edit ${repoPath(repoRoot, join(releasedDir, file))}`,
  );
  throw new Error(
    `the generated skill copy has edits that its released source does not have. Move each edit to the released file, then run the generator again:\n${lines.join("\n")}`,
  );
};

const canonicalAgents = (repoRoot = REPO_ROOT) => {
  const sourceRoot = join(repoRoot, ".agents", "agents");
  if (!existsSync(sourceRoot)) {
    throw new Error(`missing canonical agent root: ${relative(repoRoot, sourceRoot)}`);
  }
  return readdirSync(sourceRoot, { withFileTypes: true })
    .filter(
      (entry) => entry.isFile() && entry.name.endsWith(".md") && entry.name !== AGENT_TEMPLATE_NAME,
    )
    .map((entry) => {
      const sourcePath = join(sourceRoot, entry.name);
      const expectedName = basename(entry.name, ".md");
      const source = readFileSync(sourcePath, "utf8");
      const parsed = parseFrontmatter(source, relative(repoRoot, sourcePath));
      if (parsed.name !== expectedName) {
        throw new Error(
          `${relative(repoRoot, sourcePath)}: name ${parsed.name} does not match file ${expectedName}`,
        );
      }
      return { ...parsed, sourcePath };
    })
    .toSorted((left, right) => left.name.localeCompare(right.name));
};

/**
 * Render a Codex custom agent. Codex requires `name`, `description` and
 * `developer_instructions`. The Claude-only `tools` and `model` keys have no
 * Codex equivalent, so the agent inherits them from the parent session.
 */
/**
 * The generator reads the raw frontmatter text, not a parsed YAML value. A
 * quoted or block scalar would reach Codex with its YAML syntax, so only a
 * plain one-line value is accepted.
 */
const codexDescription = (frontmatter, sourcePath) => {
  const description = frontmatter.match(/^description:[ \t]*(.+?)[ \t]*$/m)?.[1];
  if (description === undefined) {
    throw new Error(`${sourcePath}: missing description`);
  }
  if (/^["'>|]/.test(description)) {
    throw new Error(`${sourcePath}: description must be a plain one-line value`);
  }
  return description;
};

/** A TOML literal string cannot hold `'''` or a control character other than tab and newline. */
const codexInstructions = (body, sourcePath) => {
  const instructions = body.replace(/^\n+/, "");
  if (instructions.includes("'''")) {
    throw new Error(`${sourcePath}: body contains ''', which ends a TOML literal string`);
  }
  // oxlint-disable-next-line no-control-regex
  if (/[\u0000-\u0008\u000b-\u001f\u007f]/.test(instructions)) {
    throw new Error(`${sourcePath}: body contains a control character, which TOML does not allow`);
  }
  return instructions;
};

const renderCodexAgent = ({ body, frontmatter, name }, sourcePath) => {
  const description = codexDescription(frontmatter, sourcePath);
  const instructions = codexInstructions(body, sourcePath);
  const terminated = instructions.endsWith("\n") ? instructions : `${instructions}\n`;
  // JSON string escapes are a subset of TOML basic string escapes.
  return [
    CODEX_AGENT_GENERATED_MARKER,
    `name = ${JSON.stringify(name)}`,
    `description = ${JSON.stringify(description)}`,
    `developer_instructions = '''\n${terminated}'''`,
    "",
  ].join("\n");
};

const AGENT_TARGETS = [
  {
    extension: ".md",
    marker: AGENT_GENERATED_MARKER,
    render: (agent) => renderAdapter(agent, AGENT_GENERATED_MARKER),
    root: [".claude", "agents"],
  },
  {
    extension: ".toml",
    marker: CODEX_AGENT_GENERATED_MARKER,
    render: renderCodexAgent,
    root: [".codex", "agents"],
  },
];

const staleGeneratedAgentAdapters = (repoRoot, names, target) => {
  const root = join(repoRoot, ...target.root);
  if (!existsSync(root)) {
    return [];
  }
  return readdirSync(root, { withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(target.extension))
    .filter((entry) => !names.has(basename(entry.name, target.extension)))
    .map((entry) => join(root, entry.name))
    .filter((path) => readFileSync(path, "utf8").includes(target.marker));
};

const writeAgentAdapters = (repoRoot, agents, target, check) => {
  const drifted = [];
  for (const agent of agents) {
    const destination = join(repoRoot, ...target.root, `${agent.name}${target.extension}`);
    const expected = target.render(agent, repoPath(repoRoot, agent.sourcePath));
    const current = existsSync(destination) ? readFileSync(destination, "utf8") : null;
    if (current === expected) {
      continue;
    }
    drifted.push(repoPath(repoRoot, destination));
    if (!check) {
      mkdirSync(dirname(destination), { recursive: true });
      writeFileSync(destination, expected);
    }
  }
  return drifted;
};

const retireStaleAgentAdapters = (repoRoot, names, target, check, tracked, onSkip) => {
  const drifted = [];
  for (const stalePath of staleGeneratedAgentAdapters(repoRoot, names, target)) {
    const staleRelative = repoPath(repoRoot, stalePath);
    if (!isTracked(tracked, staleRelative)) {
      onSkip(staleRelative);
      continue;
    }
    drifted.push(staleRelative);
    if (!check) {
      rmSync(stalePath, { force: true });
    }
  }
  return drifted;
};

const generateAgentDefinitionAdapters = (repoRoot, check, tracked, onSkip) => {
  const agents = canonicalAgents(repoRoot);
  const names = new Set(agents.map(({ name }) => name));
  return AGENT_TARGETS.flatMap((target) => [
    ...writeAgentAdapters(repoRoot, agents, target, check),
    ...retireStaleAgentAdapters(repoRoot, names, target, check, tracked, onSkip),
  ]);
};

export const generateAgentAdapters = ({
  check = false,
  onSkip = () => {},
  repoRoot = REPO_ROOT,
} = {}) => {
  const tracked = trackedAdapterPaths(repoRoot);
  // The mirror runs first so the Claude adapter of each released skill is
  // generated from the refreshed maintainer copy in the same run.
  const drifted = [
    ...mirrorReleasedSkills(repoRoot, check),
    ...generateSkillAdapters(repoRoot, check, tracked, onSkip),
    ...generateAgentDefinitionAdapters(repoRoot, check, tracked, onSkip),
  ];
  return drifted.toSorted();
};

const main = (argv = process.argv.slice(2)) => {
  const unknown = argv.filter((arg) => arg !== "--check");
  if (unknown.length > 0) {
    throw new Error(`unknown argument: ${unknown[0]}`);
  }
  const check = argv.includes("--check");
  const skipped = [];
  const drifted = generateAgentAdapters({ check, onSkip: (path) => skipped.push(path) });
  for (const path of skipped.toSorted()) {
    console.log(`untracked, left alone: ${path}`);
  }
  for (const path of drifted) {
    console.log(`${check ? "stale" : "generated"}: ${path}`);
  }
  return check && drifted.length > 0 ? 1 : 0;
};

if (isDirectInvocation(import.meta.url)) {
  try {
    process.exitCode = main();
  } catch (error) {
    console.error(`generate-agent-adapters: ${error.message}`);
    process.exitCode = 1;
  }
}
