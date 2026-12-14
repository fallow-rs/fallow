import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { devNull, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

import { GIT_LOCATION_VARIABLES } from "./vendor-skills.mjs";
import { prNumbers, run, runCompanionBuilds } from "./sync-skills-companion.mjs";

const SCRIPT = join(dirname(fileURLToPath(import.meta.url)), "sync-skills-companion.mjs");
const OLD_VERSION = "1.2.3";
const NEW_VERSION = "1.2.4";
const SOURCE_SKILL = "---\nname: fallow\nmetadata:\n  version: 1.0.0\n---\n# Fallow\n";
const PUBLISHED_SKILL = "---\nname: fallow\n---\n# Fallow\n";
const CLI_REFERENCE = "npm/fallow/skills/fallow/references/cli.md";
const PUBLISHED_CLI_REFERENCE = "fallow/skills/fallow/references/cli.md";
const MANIFESTS = [
  "fallow/.codex-plugin/plugin.json",
  "fallow/.claude-plugin/plugin.json",
  ".claude-plugin/marketplace.json",
  "fallow/.cursor-plugin/plugin.json",
];

// The temp repositories must not read the global or system git config of the
// person who runs the tests, and a git hook must not point git elsewhere.
const GIT_ENV = (() => {
  const env = {
    ...process.env,
    GIT_CONFIG_GLOBAL: devNull,
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_AUTHOR_NAME: "Test",
    GIT_AUTHOR_EMAIL: "test@example.com",
    GIT_COMMITTER_NAME: "Test",
    GIT_COMMITTER_EMAIL: "test@example.com",
  };
  for (const name of [...GIT_LOCATION_VARIABLES, "FALLOW_SKILLS_DIR"]) {
    delete env[name];
  }
  return env;
})();

const git = (cwd, ...args) =>
  execFileSync("git", args, {
    cwd,
    env: GIT_ENV,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  }).trim();

const write = (root, files) => {
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), content);
  }
};

const commitAll = (cwd, message) => {
  git(cwd, "add", "-A");
  git(cwd, "commit", "-q", "-m", message);
  return git(cwd, "rev-parse", "HEAD");
};

const sourceLock = (commit) =>
  `${JSON.stringify(
    {
      schemaVersion: 2,
      repository: "https://github.com/fallow-rs/fallow",
      commit,
      skills: [{ name: "fallow", sourceRoot: "npm/fallow/skills/fallow" }],
    },
    null,
    2,
  )}\n`;

const manifestFiles = (versions) => ({
  [MANIFESTS[0]]: `{\n  "name": "fallow",\n  "version": "${versions[0]}",\n  "skills": "./skills/"\n}\n`,
  [MANIFESTS[1]]: `{\n  "name": "fallow",\n  "version": "${versions[1]}"\n}\n`,
  [MANIFESTS[2]]:
    `{\n  "name": "fallow",\n  "metadata": {\n    "version": "${versions[2]}"\n  },\n` +
    `  "plugins": [\n    {\n      "name": "fallow",\n      "version": "${versions[3]}"\n    }\n  ]\n}\n`,
  [MANIFESTS[3]]: `{\n  "name": "fallow",\n  "version": "${versions[4] ?? versions[0]}"\n}\n`,
});

const MOD_MANIFEST = "fallow-mod/.claude-plugin/plugin.json";

/** A companion that also ships the Claude-only `fallow-mod` plugin: a second marketplace entry and its manifest. */
const addModPlugin = (skills, version = OLD_VERSION) => {
  const marketplace = JSON.parse(readFileSync(join(skills, MANIFESTS[2]), "utf8"));
  marketplace.plugins.push({ name: "fallow-mod", version });
  write(skills, {
    [MANIFESTS[2]]: `${JSON.stringify(marketplace, null, 2)}\n`,
    [MOD_MANIFEST]: `{\n  "name": "fallow-mod",\n  "version": "${version}"\n}\n`,
  });
  commitAll(skills, "feat: add the mod plugin");
  git(skills, "push", "-q", "origin", "main");
};

const versionsOf = (skills) => {
  const codex = JSON.parse(readFileSync(join(skills, MANIFESTS[0]), "utf8"));
  const claude = JSON.parse(readFileSync(join(skills, MANIFESTS[1]), "utf8"));
  const marketplace = JSON.parse(readFileSync(join(skills, MANIFESTS[2]), "utf8"));
  const cursor = JSON.parse(readFileSync(join(skills, MANIFESTS[3]), "utf8"));
  return [
    codex.version,
    claude.version,
    marketplace.metadata.version,
    marketplace.plugins[0].version,
    cursor.version,
  ];
};

/**
 * Build a fallow repository and a companion repository, each with a bare
 * `origin`, under one temp directory. The companion signs with a throwaway
 * SSH key, so `git commit -S` works without the keys of the person who runs
 * the tests.
 */
const makeFixture = (
  versions = [OLD_VERSION, OLD_VERSION, OLD_VERSION, OLD_VERSION, OLD_VERSION],
) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "sync-skills-companion-")));
  const fallow = join(root, "fallow");
  const skills = join(root, "fallow-skills");

  git(root, "init", "-q", "--bare", "-b", "main", "fallow-origin.git");
  git(root, "init", "-q", "-b", "main", "fallow");
  git(fallow, "remote", "add", "origin", join(root, "fallow-origin.git"));
  write(fallow, {
    "npm/fallow/skills/fallow/SKILL.md": SOURCE_SKILL,
    [CLI_REFERENCE]: "one\n",
    "README.md": "readme\n",
  });
  const firstPin = commitAll(fallow, "feat: add the skill (#10)");
  git(fallow, "push", "-q", "origin", "main");

  git(root, "init", "-q", "--bare", "-b", "main", "skills-origin.git");
  git(root, "init", "-q", "-b", "main", "fallow-skills");
  git(skills, "remote", "add", "origin", join(root, "skills-origin.git"));
  execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", join(root, "key")]);
  git(skills, "config", "gpg.format", "ssh");
  git(skills, "config", "gpg.ssh.program", "ssh-keygen");
  git(skills, "config", "user.signingkey", join(root, "key"));
  git(skills, "config", "commit.gpgsign", "false");
  write(skills, {
    "fallow/skills/fallow/SKILL.md": PUBLISHED_SKILL,
    [PUBLISHED_CLI_REFERENCE]: "one\n",
    "source-lock.json": sourceLock(firstPin),
    ...manifestFiles(versions),
  });
  commitAll(skills, "chore: start the companion");
  git(skills, "push", "-q", "origin", "main");

  return { root, fallow, skills, firstPin };
};

/** Run the script in process with the fixture paths and collect its output. */
const sync = (fixture, argv = [], { skipChecks = true, env = {} } = {}) => {
  const lines = [];
  const code = run({
    argv,
    repoRoot: fixture.fallow,
    env: { ...GIT_ENV, FALLOW_SKILLS_DIR: fixture.skills, ...env },
    skipChecks,
    log: (line) => lines.push(line),
    error: (line) => lines.push(line),
  });
  return { code, output: lines.join("\n") };
};

const changeSkill = (fixture, content, message) => {
  write(fixture.fallow, { [CLI_REFERENCE]: content });
  const sha = commitAll(fixture.fallow, message);
  git(fixture.fallow, "push", "-q", "origin", "main");
  return sha;
};

const companionState = (skills) => ({
  head: git(skills, "rev-parse", "HEAD"),
  status: git(skills, "status", "--porcelain"),
});

const withFixture = (body, versions) => () => {
  const fixture = makeFixture(versions);
  try {
    body(fixture);
  } finally {
    rmSync(fixture.root, { recursive: true, force: true });
  }
};

test("prNumbers reads every pull request number from the subjects once", () => {
  assert.deepEqual(prNumbers(["fix: b (#43)", "chore: x", "feat: a (#42) (#7)", "docs: c (#43)"]), [
    "43",
    "42",
    "7",
  ]);
});

test(
  "refuses a companion with uncommitted changes",
  withFixture((fixture) => {
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    write(fixture.skills, { "notes.txt": "draft\n" });
    const { code, output } = sync(fixture);
    assert.equal(code, 1);
    assert.match(output, /uncommitted changes/u);
    assert.equal(readFileSync(join(fixture.skills, PUBLISHED_CLI_REFERENCE), "utf8"), "one\n");
  }),
);

test(
  "refuses a companion that is behind its origin",
  withFixture((fixture) => {
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    const other = join(fixture.root, "other");
    git(fixture.root, "clone", "-q", join(fixture.root, "skills-origin.git"), "other");
    write(other, { "README.md": "newer\n" });
    commitAll(other, "docs: newer readme");
    git(other, "push", "-q", "origin", "main");
    const before = companionState(fixture.skills);
    const { code, output } = sync(fixture);
    assert.equal(code, 1);
    assert.match(output, /origin\/main/u);
    assert.deepEqual(companionState(fixture.skills), before);
  }),
);

test(
  "refuses a pin that is not on origin/main",
  withFixture((fixture) => {
    write(fixture.fallow, { [CLI_REFERENCE]: "local\n" });
    const local = commitAll(fixture.fallow, "fix: local only (#50)");
    const before = companionState(fixture.skills);

    const head = sync(fixture);
    assert.equal(head.code, 1);
    assert.match(head.output, /not on origin\/main/u);

    git(fixture.fallow, "reset", "-q", "--hard", "origin/main");
    const pinned = sync(fixture, ["--pin", local]);
    assert.equal(pinned.code, 1);
    assert.match(pinned.output, /not on origin\/main/u);
    assert.deepEqual(companionState(fixture.skills), before);
  }),
);

test(
  "a pin older than the published source lock changes nothing",
  withFixture((fixture) => {
    const older = changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    changeSkill(fixture, "three\n", "docs: reword the reference (#43)");
    assert.equal(sync(fixture).code, 0);
    git(fixture.skills, "push", "-q", "origin", "HEAD:main");
    const before = companionState(fixture.skills);

    const { code, output } = sync(fixture, ["--pin", older]);
    assert.equal(code, 0, output);
    assert.match(output, /already publishes a newer commit/u);
    assert.deepEqual(companionState(fixture.skills), before);
    assert.equal(readFileSync(join(fixture.skills, PUBLISHED_CLI_REFERENCE), "utf8"), "three\n");
  }),
);

test(
  "refuses a published source lock that the fallow checkout does not have",
  withFixture((fixture) => {
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    write(fixture.skills, { "source-lock.json": sourceLock("1".repeat(40)) });
    commitAll(fixture.skills, "chore: pin an unknown commit");
    git(fixture.skills, "push", "-q", "origin", "main");
    const before = companionState(fixture.skills);

    const { code, output } = sync(fixture);
    assert.equal(code, 1);
    assert.match(output, /is not in .*fetch/u);
    assert.deepEqual(companionState(fixture.skills), before);
  }),
);

test(
  "refuses uncommitted changes under npm/fallow/skills",
  withFixture((fixture) => {
    write(fixture.fallow, { [CLI_REFERENCE]: "edited\n" });
    const { code, output } = sync(fixture);
    assert.equal(code, 1);
    assert.match(output, /npm\/fallow\/skills/u);
  }),
);

test(
  "does nothing when the trees already match",
  withFixture((fixture) => {
    const before = companionState(fixture.skills);
    const { code, output } = sync(fixture);
    assert.equal(code, 0);
    assert.match(output, /nothing to sync/u);
    assert.deepEqual(companionState(fixture.skills), before);
  }),
);

test(
  "a sync vendors the skill, raises the versions, repins, and commits once",
  withFixture((fixture) => {
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    write(fixture.fallow, { "README.md": "elsewhere\n" });
    commitAll(fixture.fallow, "chore: unrelated (#99)");
    const pin = changeSkill(fixture, "three\n", "docs: reword the reference (#43)");
    const before = git(fixture.skills, "rev-parse", "HEAD");

    const { code, output } = sync(fixture);
    assert.equal(code, 0, output);

    const skills = fixture.skills;
    assert.equal(readFileSync(join(skills, PUBLISHED_CLI_REFERENCE), "utf8"), "three\n");
    assert.deepEqual(versionsOf(skills), [
      NEW_VERSION,
      NEW_VERSION,
      NEW_VERSION,
      NEW_VERSION,
      NEW_VERSION,
    ]);
    const lock = JSON.parse(readFileSync(join(skills, "source-lock.json"), "utf8"));
    assert.equal(lock.commit, pin);
    assert.equal(lock.skills[0].sourceRoot, "npm/fallow/skills/fallow");

    assert.equal(git(skills, "rev-parse", "HEAD~1"), before);
    assert.equal(
      git(skills, "log", "-1", "--format=%s"),
      "docs: sync the Fallow skill from fallow (#42, #43)",
    );
    assert.match(git(skills, "cat-file", "commit", "HEAD"), /^gpgsig /mu);
    // The companion repository requires a DCO sign-off on each commit.
    assert.match(git(skills, "log", "-1", "--format=%B"), /^Signed-off-by: .+ <.+>$/mu);
    assert.equal(git(skills, "status", "--porcelain"), "");
    assert.equal(git(skills, "rev-parse", "origin/main"), before);
    assert.doesNotMatch(output, /push origin main/u, "the companion main branch is protected");
    assert.match(output, /push origin HEAD:refs\/heads\/docs\/sync-fallow-/u);
    // `gh pr create --fill` reads the local branch, and the push above creates
    // only the remote branch, so the hint gives the title and body itself.
    assert.doesNotMatch(output, /--fill/u);
    assert.match(
      output,
      /gh pr create .*--title 'docs: sync the Fallow skill from fallow \(#42, #43\)' --body '.+'/u,
    );
    assert.match(output, /Public skills contract/u);
  }),
);

test(
  "--no-gpg-sign commits with the DCO sign-off and without a signature",
  withFixture((fixture) => {
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    // No signing key: a commit with -S fails, so only an unsigned commit passes.
    git(fixture.skills, "config", "user.signingkey", join(fixture.root, "missing-key"));

    const { code, output } = sync(fixture, ["--no-gpg-sign"]);
    assert.equal(code, 0, output);

    const skills = fixture.skills;
    assert.doesNotMatch(git(skills, "cat-file", "commit", "HEAD"), /^gpgsig /mu);
    // The companion DCO check needs a sign-off with the email of the author.
    const author = git(skills, "log", "-1", "--format=%ae");
    const signOff = /^Signed-off-by: .+ <(.+)>$/mu.exec(git(skills, "log", "-1", "--format=%B"));
    assert.equal(signOff?.[1], author);
    assert.equal(git(skills, "status", "--porcelain"), "");
  }),
);

test(
  "--pin vendors the tree of that commit, not the working tree",
  withFixture((fixture) => {
    const pin = changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    changeSkill(fixture, "three\n", "docs: reword the reference (#43)");
    const { code, output } = sync(fixture, ["--pin", pin, "--message", "docs: custom sync"]);
    assert.equal(code, 0, output);
    assert.equal(readFileSync(join(fixture.skills, PUBLISHED_CLI_REFERENCE), "utf8"), "two\n");
    const lock = JSON.parse(readFileSync(join(fixture.skills, "source-lock.json"), "utf8"));
    assert.equal(lock.commit, pin);
    assert.equal(git(fixture.skills, "log", "-1", "--format=%s"), "docs: custom sync");
  }),
);

test(
  "the printed gh pr create hint survives a shell for any --message",
  withFixture((fixture) => {
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    const message = "\n\ndocs: it's $HOME `id`\nsecond line\n\nbody";
    const { code, output } = sync(fixture, ["--message", message]);
    assert.equal(code, 0, output);
    const hint = output.split("\n").find((line) => line.includes("gh pr create"));
    assert.ok(hint, output);
    // Parse the hint with a real shell: print each argument after `gh pr create`.
    const args = execFileSync(
      "sh",
      ["-c", `set -- ${hint.replace("gh pr create", "")}; printf '%s\\0' "$@"`],
      {
        encoding: "utf8",
      },
    ).split("\0");
    assert.equal(
      args[args.indexOf("--title") + 1],
      git(fixture.skills, "log", "-1", "--format=%s"),
    );
    assert.equal(args[args.indexOf("--title") + 1], "docs: it's $HOME `id` second line");
  }),
);

test(
  "a sync raises the versions of the fallow-mod plugin too",
  withFixture((fixture) => {
    addModPlugin(fixture.skills);
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");

    const { code, output } = sync(fixture);
    assert.equal(code, 0, output);

    const skills = fixture.skills;
    const marketplace = JSON.parse(readFileSync(join(skills, MANIFESTS[2]), "utf8"));
    assert.deepEqual(
      marketplace.plugins.map((plugin) => plugin.version),
      [NEW_VERSION, NEW_VERSION],
    );
    assert.equal(JSON.parse(readFileSync(join(skills, MOD_MANIFEST), "utf8")).version, NEW_VERSION);
    assert.deepEqual(versionsOf(skills), Array(5).fill(NEW_VERSION));
    assert.equal(git(skills, "status", "--porcelain"), "");
  }),
);

test(
  "refuses a fallow-mod version that differs from the other manifests",
  withFixture((fixture) => {
    addModPlugin(fixture.skills, "1.2.0");
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    const before = companionState(fixture.skills);

    const { code, output } = sync(fixture);
    assert.equal(code, 1);
    assert.match(output, /versions differ/u);
    assert.deepEqual(companionState(fixture.skills), before);
  }),
);

test(
  "refuses manifest versions that differ",
  withFixture(
    (fixture) => {
      changeSkill(fixture, "two\n", "fix: update the reference (#42)");
      const before = companionState(fixture.skills);
      const { code, output } = sync(fixture);
      assert.equal(code, 1);
      assert.match(output, /versions differ/u);
      assert.deepEqual(companionState(fixture.skills), before);
    },
    [OLD_VERSION, OLD_VERSION, OLD_VERSION, "1.2.0"],
  ),
);

test(
  "a missing companion check prerequisite refuses before any write, also in a dry run",
  withFixture((fixture) => {
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    const bin = join(fixture.root, "bin");
    mkdirSync(bin);
    writeFileSync(join(bin, "python3"), "#!/bin/sh\nexit 1\n");
    chmodSync(join(bin, "python3"), 0o755);
    const before = companionState(fixture.skills);
    for (const argv of [["--dry-run"], []]) {
      const { code, output } = sync(fixture, argv, {
        skipChecks: false,
        env: { PATH: `${bin}:${GIT_ENV.PATH}` },
      });
      assert.equal(code, 1, output);
      assert.match(output, /PyYAML/u);
      assert.deepEqual(companionState(fixture.skills), before);
    }
  }),
);

test(
  "--dry-run reports the change and writes nothing",
  withFixture((fixture) => {
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    const before = companionState(fixture.skills);
    const { code, output } = sync(fixture, ["--dry-run"]);
    assert.equal(code, 0, output);
    assert.match(output, /references\/cli\.md/u);
    assert.match(output, /1\.2\.3 -> 1\.2\.4/u);
    assert.deepEqual(companionState(fixture.skills), before);
  }),
);

test("an unknown argument exits 2 with the usage", () => {
  const result = spawnSync(process.execPath, [SCRIPT, "--bogus"], {
    encoding: "utf8",
    env: { ...GIT_ENV, FALLOW_SKILLS_DIR: join(tmpdir(), "missing-companion") },
  });
  assert.equal(result.status, 2);
  assert.match(result.stderr, /unknown argument: --bogus/u);
  assert.match(result.stderr, /Usage:/u);
});

test(
  "refuses an unexpected source-lock shape before it writes any file",
  withFixture((fixture) => {
    const lockPath = join(fixture.skills, "source-lock.json");
    const lock = JSON.parse(readFileSync(lockPath, "utf8"));
    lock.previous = { commit: lock.commit };
    writeFileSync(lockPath, `${JSON.stringify(lock, null, 2)}\n`);
    commitAll(fixture.skills, "chore: keep the previous pin");
    git(fixture.skills, "push", "-q", "origin", "main");
    changeSkill(fixture, "two\n", "fix: update the reference (#42)");
    const before = companionState(fixture.skills);
    const { code, output } = sync(fixture);
    assert.equal(code, 1, output);
    assert.match(output, /expected 1 "commit" value/u);
    assert.deepEqual(companionState(fixture.skills), before);
  }),
);

test("the sync rebuilds each companion build folder that exists", () => {
  const companion = mkdtempSync(join(tmpdir(), "sync-builds-"));
  const log = () => {};
  try {
    assert.deepEqual(runCompanionBuilds(companion, process.env, log), []);
    mkdirSync(join(companion, "claude-directory"));
    mkdirSync(join(companion, "scripts"));
    writeFileSync(
      join(companion, "scripts", "plugin_release.py"),
      "import pathlib, sys\npathlib.Path('claude-directory/built').write_text(' '.join(sys.argv[1:]))\n",
    );
    assert.deepEqual(runCompanionBuilds(companion, process.env, log), ["claude-directory"]);
    assert.equal(
      readFileSync(join(companion, "claude-directory", "built"), "utf8"),
      "directory-bundle",
    );
  } finally {
    rmSync(companion, { recursive: true, force: true });
  }
});

test(
  "--fallow-version updates the companion release pin without rolling back a newer skill commit",
  withFixture((fixture) => {
    const releasePin = changeSkill(fixture, "release\n", "chore: release v3.59.0");
    const newerPin = changeSkill(fixture, "newer\n", "docs: tweak skill (#99)");
    // Companion already synced to newerPin with fallowVersion 3.58.0.
    write(fixture.skills, {
      "source-lock.json": `${JSON.stringify(
        {
          schemaVersion: 2,
          repository: "https://github.com/fallow-rs/fallow",
          commit: newerPin,
          fallowVersion: "3.58.0",
          skills: [{ name: "fallow", sourceRoot: "npm/fallow/skills/fallow" }],
        },
        null,
        2,
      )}\n`,
      [PUBLISHED_CLI_REFERENCE]: "newer\n",
      "scripts/plugin_release.py": [
        "import json, pathlib, sys",
        "cmd, arg = sys.argv[1], sys.argv[2]",
        "if cmd == 'set-fallow-version':",
        "    p = pathlib.Path('source-lock.json')",
        "    data = json.loads(p.read_text())",
        "    data['fallowVersion'] = arg",
        "    p.write_text(json.dumps(data, indent=2) + '\\n')",
        "elif cmd == 'set-version':",
        "    for rel in ['.claude-plugin/marketplace.json', 'fallow/.claude-plugin/plugin.json', 'fallow/.codex-plugin/plugin.json', 'fallow/.cursor-plugin/plugin.json']:",
        "        p = pathlib.Path(rel)",
        "        p.write_text(p.read_text().replace('1.2.3', arg))",
      ].join("\n"),
    });
    commitAll(fixture.skills, "chore: sync newer pin at 3.58.0");
    git(fixture.skills, "push", "-q", "origin", "main");

    const { code, output } = sync(fixture, ["--pin", releasePin, "--fallow-version", "3.59.0"]);
    assert.equal(code, 0, output);
    const lock = JSON.parse(readFileSync(join(fixture.skills, "source-lock.json"), "utf8"));
    assert.equal(lock.commit, newerPin, "must not roll back a newer synced skill commit");
    assert.equal(lock.fallowVersion, "3.59.0");
    assert.equal(readFileSync(join(fixture.skills, PUBLISHED_CLI_REFERENCE), "utf8"), "newer\n");
    assert.deepEqual(versionsOf(fixture.skills), Array(5).fill(NEW_VERSION));
    assert.equal(
      git(fixture.skills, "log", "-1", "--format=%s"),
      "chore: release plugin for fallow v3.59.0",
    );
  }),
);

test("--fallow-version rejects non-exact versions with exit 2", () => {
  const result = spawnSync(process.execPath, [SCRIPT, "--fallow-version", "3.59.0-rc.1"], {
    encoding: "utf8",
    env: { ...GIT_ENV, FALLOW_SKILLS_DIR: join(tmpdir(), "missing-companion") },
  });
  assert.equal(result.status, 2);
  assert.match(result.stderr, /MAJOR\.MINOR\.PATCH/u);
});

test(
  "--fallow-version refuses to downgrade an already newer companion fallowVersion",
  withFixture((fixture) => {
    write(fixture.skills, {
      "source-lock.json": `${JSON.stringify(
        {
          schemaVersion: 2,
          repository: "https://github.com/fallow-rs/fallow",
          commit: fixture.firstPin,
          fallowVersion: "3.59.0",
          skills: [{ name: "fallow", sourceRoot: "npm/fallow/skills/fallow" }],
        },
        null,
        2,
      )}\n`,
      "scripts/plugin_release.py": "raise SystemExit(0)\n",
    });
    commitAll(fixture.skills, "chore: set fallowVersion 3.59.0");
    git(fixture.skills, "push", "-q", "origin", "main");
    const before = companionState(fixture.skills);

    const { code, output } = sync(fixture, ["--fallow-version", "3.58.0"]);
    assert.equal(code, 1, output);
    assert.match(output, /cannot downgrade fallowVersion from 3\.59\.0 to 3\.58\.0/u);
    assert.deepEqual(companionState(fixture.skills), before);
  }),
);
