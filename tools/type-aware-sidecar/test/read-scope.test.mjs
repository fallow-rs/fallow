import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { createApi, withReadScope } from "../src/backend.mjs";
import { gitIgnoredPaths } from "../src/base-view.mjs";
import {
  createReadScope,
  isWithin,
  parseBaseSnapshot,
  resolvesInside,
} from "../src/read-scope.mjs";
import { parseRequest } from "../src/protocol.mjs";
import { analyzeSemanticQueries } from "../src/semantic.mjs";
import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";

const OUTSIDE_TEXT = 'export const value = "text-of-the-other-file";\n';

const withLayout = (callback) => {
  const base = mkdtempSync(path.join(tmpdir(), "fallow-read-scope-"));
  const root = path.join(base, "project");
  const outside = path.join(base, "elsewhere");
  mkdirSync(path.join(root, ".git"), { recursive: true });
  mkdirSync(path.join(root, "src"), { recursive: true });
  mkdirSync(outside, { recursive: true });
  writeFileSync(path.join(outside, "other.ts"), OUTSIDE_TEXT);
  symlinkSync(path.join(outside, "other.ts"), path.join(root, "src", "linked.ts"));
  writeFileSync(path.join(root, "src", "own.ts"), "export const own = 1;\n");
  try {
    callback({ base, root, outside });
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
};

test("the read scope refuses files outside the work tree, also through links", () => {
  withLayout(({ root, outside }) => {
    const scope = createReadScope(root);
    assert.equal(scope.readable(path.join(root, "src", "own.ts")), true);
    assert.equal(scope.readable(path.join(root, "src", "linked.ts")), false);
    assert.equal(scope.readable(path.join(outside, "other.ts")), false);
    assert.equal(scope.readable(path.join(root, "src")), false, "a directory is not a file");
    assert.equal(scope.inScope(path.join(root, "src")), true);
    assert.equal(scope.readable("bundled:///libs/lib.d.ts"), true);
  });
});

test("the checker does not read a linked file outside the root", () => {
  withLayout(({ root }) => {
    writeFileSync(
      path.join(root, "tsconfig.json"),
      JSON.stringify({ files: ["src/own.ts", "src/linked.ts"] }),
    );
    const api = createApi({ cwd: root });
    const config = path.join(root, "tsconfig.json");
    const snapshot = api.updateSnapshot({ openProjects: [config] });
    try {
      const program = snapshot.getProject(config).program;
      const linked = program.getSourceFile(path.join(root, "src", "linked.ts"));
      assert.ok(!linked?.text?.includes("text-of-the-other-file"));
      assert.ok(program.getSourceFile(path.join(root, "src", "own.ts")));
    } finally {
      snapshot.dispose();
      api.close();
    }
  });
});

test("a project path must resolve inside the root", () => {
  withLayout(({ root, outside }) => {
    symlinkSync(outside, path.join(root, "linked-dir"));
    assert.equal(resolvesInside(root, path.join(root, "tsconfig.json")), true);
    assert.equal(resolvesInside(root, path.join(root, "..", "tsconfig.json")), false);
    assert.equal(resolvesInside(root, path.join(root, "linked-dir", "tsconfig.json")), false);
  });
});

test("a Git work tree above the root widens the scope only when fallow names it", () => {
  withLayout(({ base, root }) => {
    rmSync(path.join(root, ".git"), { recursive: true, force: true });
    mkdirSync(path.join(base, ".git"), { recursive: true });
    writeFileSync(path.join(base, "parent.ts"), OUTSIDE_TEXT);
    assert.equal(createReadScope(root, [], "").readable(path.join(base, "parent.ts")), false);
    assert.equal(createReadScope(root, [], base).readable(path.join(base, "parent.ts")), true);
    const elsewhere = path.join(root, "src");
    assert.equal(
      createReadScope(root, [], elsewhere).readable(path.join(base, "parent.ts")),
      false,
      "a scope root below the root is ignored",
    );
  });
});

test("a node_modules link does not open its target", () => {
  withLayout(({ root, outside }) => {
    symlinkSync(outside, path.join(root, "node_modules"));
    const scope = createReadScope(root, [], "");
    assert.equal(scope.readable(path.join(root, "node_modules", "other.ts")), false);
    assert.equal(scope.readable(path.join(outside, "other.ts")), false);
  });
});

test("only the content callbacks of the checker go through the read scope", () => {
  withLayout(({ root }) => {
    const scoped = withReadScope(createReadScope(root, [], ""));
    assert.deepEqual(Object.keys(scoped).toSorted(), ["getAccessibleEntries", "readFile"]);
  });
});

test("the scope check follows links", () => {
  withLayout(({ root, outside }) => {
    const scope = createReadScope(root, [], "");
    assert.equal(scope.inScope(outside), false);
    assert.equal(scope.inScope(path.join(root, "src", "linked.ts")), false);
    assert.equal(scope.inScope(path.join(root, "src", "own.ts")), true);
  });
});

test("a subpackage reads the shared tsconfig and a workspace package of its work tree", () => {
  withLayout(({ base }) => {
    const top = path.join(base, "repo");
    const app = path.join(top, "packages", "app");
    const lib = path.join(top, "packages", "lib");
    mkdirSync(path.join(top, ".git"), { recursive: true });
    mkdirSync(path.join(app, "src"), { recursive: true });
    mkdirSync(lib, { recursive: true });
    mkdirSync(path.join(top, "node_modules", "@scope"), { recursive: true });
    symlinkSync(lib, path.join(top, "node_modules", "@scope", "lib"));
    writeFileSync(
      path.join(top, "tsconfig.base.json"),
      JSON.stringify({
        compilerOptions: { strict: true, moduleResolution: "bundler", module: "esnext" },
      }),
    );
    writeFileSync(
      path.join(app, "tsconfig.json"),
      JSON.stringify({ extends: "../../tsconfig.base.json", include: ["src/**/*.ts"] }),
    );
    writeFileSync(
      path.join(lib, "package.json"),
      JSON.stringify({ name: "@scope/lib", types: "index.d.ts" }),
    );
    writeFileSync(path.join(lib, "index.d.ts"), "export declare const shared: number;\n");
    writeFileSync(
      path.join(app, "src", "main.ts"),
      'import { shared } from "@scope/lib";\nexport const value: number = shared;\n',
    );
    const api = createApi({ cwd: app, scopeRoot: top });
    const config = path.join(app, "tsconfig.json");
    const snapshot = api.updateSnapshot({ openProjects: [config] });
    try {
      const program = snapshot.getProject(config).program;
      assert.equal(program.getCompilerOptions().strict, true, "the shared tsconfig applies");
      const files = program.getSourceFileNames();
      assert.ok(
        files.some((file) => file.endsWith("lib/index.d.ts")),
        `the workspace package loads: ${files.filter((f) => !f.includes("lib.")).join(", ")}`,
      );
    } finally {
      snapshot.dispose();
      api.close();
    }
  });
});

test("a link to an outside directory named node_modules stays out of scope", () => {
  withLayout(({ root, outside }) => {
    const store = path.join(outside, "store", "node_modules", "pkg");
    mkdirSync(store, { recursive: true });
    writeFileSync(path.join(store, "index.d.ts"), OUTSIDE_TEXT);
    mkdirSync(path.join(root, "node_modules"), { recursive: true });
    symlinkSync(store, path.join(root, "node_modules", "pkg"));
    symlinkSync(path.join(store, "index.d.ts"), path.join(root, "node_modules", "pkg.d.ts"));
    const scope = createReadScope(root, [], "");
    assert.equal(scope.readable(path.join(root, "node_modules", "pkg", "index.d.ts")), false);
    assert.equal(scope.readable(path.join(root, "node_modules", "pkg.d.ts")), false);
  });
});

test("a directory that appears after a first miss is resolved again", () => {
  withLayout(({ root, outside }) => {
    const scope = createReadScope(root, [], "");
    const later = path.join(root, "later");
    assert.equal(scope.readable(path.join(later, "other.ts")), true, "a missing file");
    symlinkSync(outside, later);
    assert.equal(scope.readable(path.join(later, "other.ts")), false);
  });
});

test("a reset drops the resolved directories of an earlier snapshot", () => {
  withLayout(({ root, outside }) => {
    const scope = createReadScope(root, [], "");
    const swapped = path.join(root, "swapped");
    mkdirSync(swapped);
    writeFileSync(path.join(swapped, "other.ts"), OUTSIDE_TEXT);
    assert.equal(scope.readable(path.join(swapped, "other.ts")), true);
    rmSync(swapped, { recursive: true, force: true });
    symlinkSync(outside, swapped);
    scope.reset();
    assert.equal(scope.readable(path.join(swapped, "other.ts")), false);
  });
});

test("a project config outside the root drops only that project", () => {
  withLayout(({ root, outside }) => {
    writeFileSync(path.join(outside, "tsconfig.json"), "{}");
    symlinkSync(path.join(outside, "tsconfig.json"), path.join(root, "linked.json"));
    const request = parseRequest({
      protocol_version: WIRE_PROTOCOL_VERSION,
      operation: ANALYSIS_OPERATION,
      root,
      projects: ["tsconfig.json", "linked.json", "../elsewhere/tsconfig.json"],
      evidence_limit: 1,
      queries: [],
    });
    assert.deepEqual(
      request.projects.map((project) => project.path),
      ["tsconfig.json"],
    );
  });
});

test("a path check ignores case only on Windows", () => {
  const dir = path.join(path.sep, "Repo", "App");
  const file = path.join(path.sep, "repo", "app", "src", "a.ts");
  assert.equal(isWithin(dir, file, "win32"), true);
  assert.equal(isWithin(dir, file, "linux"), false);
  assert.equal(isWithin(dir, path.join(path.sep, "repo", "apps", "a.ts"), "win32"), false);
});

test("a node_modules directory above the scope base stays out of scope", () => {
  withLayout(({ base, root }) => {
    const above = path.join(base, "node_modules", "pkg");
    mkdirSync(above, { recursive: true });
    writeFileSync(path.join(above, "index.d.ts"), OUTSIDE_TEXT);
    const scope = createReadScope(root, [], "");
    assert.equal(scope.readable(path.join(above, "index.d.ts")), false);
  });
});

test("a request whose named projects all leave the root opens no project", () => {
  withLayout(({ root, outside }) => {
    writeFileSync(path.join(outside, "tsconfig.json"), "{}");
    writeFileSync(path.join(root, "tsconfig.json"), JSON.stringify({ include: ["src"] }));
    writeFileSync(
      path.join(root, "src", "use.ts"),
      'import { own } from "./own";\nexport const v = own;\n',
    );
    const request = parseRequest({
      protocol_version: WIRE_PROTOCOL_VERSION,
      operation: ANALYSIS_OPERATION,
      root,
      projects: ["../elsewhere/tsconfig.json"],
      evidence_limit: 5,
      queries: [
        {
          id: 0,
          operation: "symbol-use",
          symbol: {
            path: "src/own.ts",
            namespace: "value",
            declaration_kind: "export",
            exported_name: "own",
            local_name: "own",
            line: 1,
            col: 13,
          },
          framework_contracts: [],
        },
      ],
    });
    const result = analyzeSemanticQueries(request);
    assert.deepEqual(result.selectedTsconfigs, []);
    assert.equal(result.results[0].status, "unavailable");
    assert.equal(result.results[0].evidence.length, 0);
  });
});

/**
 * A base snapshot layout: `root` is the snapshot, and its `node_modules`
 * links to the `node_modules` directory of `checkout`. `relation` is the
 * checkout relation that fallow gives for this snapshot.
 */
const withSnapshotLayout = (callback) => {
  withLayout(({ base, root, outside }) => {
    const checkout = path.join(base, "checkout");
    const dep = path.join(checkout, "node_modules", "dep");
    mkdirSync(dep, { recursive: true });
    writeFileSync(path.join(dep, "package.json"), '{"name":"dep","types":"index.d.ts"}');
    writeFileSync(path.join(dep, "index.d.ts"), "export declare function make(): { a: string };\n");
    symlinkSync(path.join(checkout, "node_modules"), path.join(root, "node_modules"));
    const realRoot = realpathSync(root);
    const realCheckout = realpathSync(checkout);
    const relation = {
      links: [
        {
          snapshot: path.join(realRoot, "node_modules"),
          checkout: path.join(realCheckout, "node_modules"),
        },
      ],
      tree: { snapshot: realRoot, checkout: realCheckout },
    };
    callback({ base, root, outside, checkout, relation });
  });
};

test("the base snapshot relation takes only absolute pairs", () => {
  assert.equal(parseBaseSnapshot(undefined), null);
  assert.equal(parseBaseSnapshot("not json"), null);
  assert.equal(parseBaseSnapshot('{"links":[["relative","/abs"]],"tree":null}'), null);
  assert.deepEqual(parseBaseSnapshot('{"links":[["/snap/node_modules","/co/node_modules"]]}'), {
    links: [
      {
        snapshot: path.resolve("/snap/node_modules"),
        checkout: path.resolve("/co/node_modules"),
      },
    ],
    tree: null,
  });
});

test("a base snapshot reads the linked node_modules of the checkout", () => {
  withSnapshotLayout(({ root, checkout, relation }) => {
    const linked = path.join(root, "node_modules", "dep", "index.d.ts");
    assert.equal(createReadScope(root, [], "", null).readable(linked), false);
    const scope = createReadScope(root, [], "", relation);
    assert.equal(scope.readable(linked), true);
    assert.equal(scope.readable(path.join(checkout, "node_modules", "dep", "index.d.ts")), true);
  });
});

test("a base snapshot does not read a path outside the snapshot and the linked directories", () => {
  withSnapshotLayout(({ base, root, outside, checkout, relation }) => {
    symlinkSync(outside, path.join(root, "elsewhere"));
    writeFileSync(path.join(base, "beside.ts"), OUTSIDE_TEXT);
    writeFileSync(path.join(checkout, "head-only.ts"), OUTSIDE_TEXT);
    const scope = createReadScope(root, [], "", relation);
    assert.equal(scope.readable(path.join(root, "src", "linked.ts")), false);
    assert.equal(scope.readable(path.join(root, "elsewhere", "other.ts")), false);
    assert.equal(scope.readable(path.join(outside, "other.ts")), false);
    assert.equal(scope.readable(path.join(base, "beside.ts")), false);
    assert.equal(scope.readable(path.join(root, "..", "beside.ts")), false);
    assert.equal(
      scope.readable(path.join(checkout, "head-only.ts")),
      false,
      "a checkout file outside the linked directories is not readable",
    );
  });
});

test("the checker of a base snapshot reads the dependency types of the checkout", () => {
  withSnapshotLayout(({ root, relation }) => {
    writeFileSync(
      path.join(root, "src", "own.ts"),
      'import { make } from "dep";\nexport const h = make();\n',
    );
    writeFileSync(
      path.join(root, "tsconfig.json"),
      JSON.stringify({
        compilerOptions: { strict: true, module: "esnext", moduleResolution: "bundler" },
        files: ["src/own.ts"],
      }),
    );
    const config = path.join(root, "tsconfig.json");
    const depTypes = (baseSnapshot) => {
      const api = createApi({ cwd: root, scopeRoot: "", baseSnapshot });
      const snapshot = api.updateSnapshot({ openProjects: [config] });
      try {
        const program = snapshot.getProject(config).program;
        // The checker keys a dependency file of the checkout by its path in
        // the snapshot (see `createSnapshotRealpath`).
        const inSnapshot = path.join(realpathSync(root), "node_modules", "dep", "index.d.ts");
        return program.getSourceFile(inSnapshot)?.text ?? null;
      } finally {
        snapshot.dispose();
        api.close();
      }
    };
    assert.ok(depTypes(relation)?.includes("make"));
    assert.ok(!depTypes(null)?.includes("make"));
  });
});

test("a base snapshot maps a resolved checkout path back into the snapshot", () => {
  withSnapshotLayout(({ root, outside, checkout, relation }) => {
    // A workspace package of the checkout, linked from `node_modules`, with
    // its base version at the same path in the snapshot.
    mkdirSync(path.join(checkout, "packages", "sib"), { recursive: true });
    writeFileSync(path.join(checkout, "packages", "sib", "index.ts"), OUTSIDE_TEXT);
    mkdirSync(path.join(root, "packages", "sib"), { recursive: true });
    writeFileSync(path.join(root, "packages", "sib", "index.ts"), "export const own = 2;\n");
    symlinkSync("../packages/sib", path.join(checkout, "node_modules", "sib"));
    // A workspace package that exists only in the checkout.
    mkdirSync(path.join(checkout, "packages", "new"), { recursive: true });
    writeFileSync(path.join(checkout, "packages", "new", "index.ts"), OUTSIDE_TEXT);
    symlinkSync("../packages/new", path.join(checkout, "node_modules", "new"));
    const real = (file) => realpathSync(file);
    const scope = createReadScope(root, [], "", relation);
    const { realpath } = scope;

    const linked = path.join(root, "node_modules", "dep", "index.d.ts");
    assert.equal(realpath(linked), path.join(real(root), "node_modules", "dep", "index.d.ts"));
    const sibling = realpath(path.join(root, "node_modules", "sib", "index.ts"));
    assert.equal(sibling, path.join(real(root), "packages", "sib", "index.ts"));
    assert.equal(scope.readable(sibling), true);
    const headOnly = realpath(path.join(root, "node_modules", "new", "index.ts"));
    assert.equal(headOnly, undefined, "the base has no version of this file");
    assert.equal(
      realpath(path.join(root, "src", "linked.ts")),
      real(path.join(outside, "other.ts")),
    );
    assert.equal(realpath(path.join(root, "missing.ts")), undefined);
    assert.equal(createReadScope(root, [], "", null).realpath, null);
  });
});

/**
 * A workspace package `sib` of the checkout, linked from `node_modules`. Git
 * tracks its `package.json`, and the snapshot holds its base version. Its
 * `types` name the build output `dist/index.d.ts`, which Git ignores, so the
 * snapshot has no version of it. `new.d.ts` is tracked only in the checkout.
 */
const withIgnoredBuildOutput = (callback) => {
  withSnapshotLayout(({ root, checkout, relation }) => {
    const manifest = '{"name":"sib","types":"dist/index.d.ts"}';
    for (const dir of [checkout, root]) {
      mkdirSync(path.join(dir, "packages", "sib"), { recursive: true });
      writeFileSync(path.join(dir, "packages", "sib", "package.json"), manifest);
    }
    mkdirSync(path.join(checkout, "packages", "sib", "dist"));
    writeFileSync(
      path.join(checkout, "packages", "sib", "dist", "index.d.ts"),
      "export declare function built(): { b: number };\n",
    );
    writeFileSync(
      path.join(checkout, "packages", "sib", "new.d.ts"),
      "export declare const fresh: 1;\n",
    );
    writeFileSync(path.join(checkout, ".gitignore"), "node_modules\ndist\n");
    symlinkSync("../packages/sib", path.join(checkout, "node_modules", "sib"));
    execFileSync("git", ["init", "-q"], { cwd: checkout });
    execFileSync("git", ["add", "-A"], { cwd: checkout });
    callback({ root, checkout, relation });
  });
};

const sibOf = (dir, ...parts) => path.join(dir, "packages", "sib", ...parts);
const gitAddAll = (checkout) => execFileSync("git", ["add", "-A"], { cwd: checkout });

test("a base snapshot resolves a linked workspace package to its base version", () => {
  withIgnoredBuildOutput(({ root, checkout, relation }) => {
    const scope = createReadScope(root, [], "", relation);
    const real = realpathSync(root);
    const viaLink = (...parts) =>
      scope.baseView.resolve(path.join(root, "node_modules", "sib", ...parts));
    const manifest = viaLink("package.json");
    assert.equal(manifest.kind, "plain");
    assert.equal(manifest.path, sibOf(real, "package.json"));
    assert.equal(manifest.mapped, true);
    const built = viaLink("dist", "index.d.ts");
    assert.equal(built.kind, "shared");
    assert.equal(built.path, sibOf(real, "dist", "index.d.ts"));
    assert.equal(
      built.source,
      sibOf(realpathSync(checkout), "dist", "index.d.ts"),
      "Git ignores the build output, so the base reads it from the checkout",
    );
    assert.equal(
      scope.realpath(path.join(root, "node_modules", "sib", "dist", "index.d.ts")),
      built.path,
    );
    assert.equal(viaLink("new.d.ts").kind, "missing", "a tracked file of the head only");
    const own = scope.baseView.resolve(sibOf(root, "package.json"));
    assert.equal(own.mapped, false, "a snapshot path resolves as the file system does");
  });
});

test("the base view resolves each name in the snapshot, not in the checkout", () => {
  withIgnoredBuildOutput(({ root, checkout, relation }) => {
    // The base has `index.d.ts` and `old.d.ts`. The head renamed `old.d.ts`
    // and made `index.d.ts` a link to `new.d.ts`.
    writeFileSync(sibOf(root, "index.d.ts"), "export declare const base: 1;\n");
    writeFileSync(sibOf(root, "old.d.ts"), "export declare const old: 1;\n");
    symlinkSync("new.d.ts", sibOf(checkout, "index.d.ts"));
    // A base directory that the head made a link to a directory outside.
    mkdirSync(sibOf(root, "lib"));
    writeFileSync(sibOf(root, "lib", "keep.d.ts"), "");
    const outsideLib = path.join(checkout, "..", "outside-lib");
    mkdirSync(outsideLib);
    writeFileSync(path.join(outsideLib, "secret.d.ts"), "");
    symlinkSync(outsideLib, sibOf(checkout, "lib"));
    gitAddAll(checkout);
    let listings = 0;
    const listIgnored = (dir) => {
      listings += 1;
      return gitIgnoredPaths(dir);
    };
    const scope = createReadScope(root, [], "", relation, listIgnored);
    const viaLink = (...parts) =>
      scope.baseView.resolve(path.join(root, "node_modules", "sib", ...parts));

    assert.equal(viaLink("index.d.ts").path, sibOf(realpathSync(root), "index.d.ts"));
    assert.equal(viaLink("old.d.ts").kind, "plain", "the renamed base file stays");
    assert.equal(viaLink("lib", "secret.d.ts").kind, "missing");
    assert.deepEqual(scope.baseView.sharedEntries(viaLink("lib")), { files: [], directories: [] });
    assert.equal(viaLink("dist", "index.d.ts").kind, "shared");
    assert.equal(listings, 1, "one Git process lists the ignored paths");
  });
});

test("the base view shares only ignored paths without a link", () => {
  withIgnoredBuildOutput(({ root, checkout, relation }) => {
    // A directory with an untracked file and an ignored file.
    mkdirSync(sibOf(checkout, "gen"));
    writeFileSync(sibOf(checkout, "gen", "notes.txt"), "");
    writeFileSync(sibOf(checkout, "gen", "types.gen.d.ts"), "export declare const g: 1;\n");
    // An ignored link to a tracked file, and an ignored dependency directory.
    writeFileSync(sibOf(checkout, "tracked.d.ts"), "");
    symlinkSync("../tracked.d.ts", sibOf(checkout, "dist", "alias.d.ts"));
    mkdirSync(sibOf(checkout, "node_modules", "dep"), { recursive: true });
    writeFileSync(sibOf(checkout, "node_modules", "dep", "index.d.ts"), "");
    appendFileSync(path.join(checkout, ".gitignore"), "*.gen.d.ts\nnotes.txt\n");
    gitAddAll(checkout);
    const scope = createReadScope(root, [], "", relation);
    const viaLink = (...parts) =>
      scope.baseView.resolve(path.join(root, "node_modules", "sib", ...parts));

    assert.equal(viaLink("gen").kind, "shared", "a directory that holds an ignored file");
    assert.equal(viaLink("gen", "types.gen.d.ts").kind, "shared");
    assert.equal(viaLink("dist", "alias.d.ts").kind, "missing", "an ignored link");
    assert.equal(viaLink("node_modules", "dep", "index.d.ts").kind, "missing");
    if (process.platform === "darwin") {
      assert.equal(viaLink("gen", "TYPES.gen.d.ts").kind, "shared", "the file system ignores case");
    }
  });
});

test("the base checker callbacks follow the base view", () => {
  withIgnoredBuildOutput(({ root, checkout, relation }) => {
    // A tracked directory with a tracked link and an ignored file.
    for (const dir of [checkout, root]) {
      mkdirSync(sibOf(dir, "types"));
      writeFileSync(sibOf(dir, "types", "real.d.ts"), "");
      symlinkSync("real.d.ts", sibOf(dir, "types", "alias.d.ts"));
    }
    writeFileSync(sibOf(checkout, "types", "built.gen.d.ts"), "");
    appendFileSync(path.join(checkout, ".gitignore"), "*.gen.d.ts\n");
    gitAddAll(checkout);
    const scoped = withReadScope(createReadScope(root, [], "", relation));
    const viaLink = (...parts) => path.join(root, "node_modules", "sib", ...parts);
    assert.equal(scoped.fileExists(viaLink("new.d.ts")), false);
    assert.equal(scoped.readFile(viaLink("new.d.ts")), scoped.readFile(viaLink("absent.d.ts")));
    assert.equal(scoped.fileExists(viaLink("package.json")), true);
    assert.match(scoped.readFile(viaLink("dist", "index.d.ts")), /built/u);
    assert.ok(scoped.directoryExists(viaLink("dist")));
    assert.deepEqual(scoped.getAccessibleEntries(viaLink("dist")).files, ["index.d.ts"]);
    assert.deepEqual(scoped.getAccessibleEntries(sibOf(root, "types")).files.toSorted(), [
      "alias.d.ts",
      "built.gen.d.ts",
      "real.d.ts",
    ]);
  });
});

test("the checker of a base snapshot reads the ignored build output of a workspace package", () => {
  withIgnoredBuildOutput(({ root, relation }) => {
    writeFileSync(
      path.join(root, "src", "own.ts"),
      'import { built } from "sib";\nexport const h = built();\n',
    );
    writeFileSync(
      path.join(root, "tsconfig.json"),
      JSON.stringify({
        compilerOptions: { strict: true, module: "esnext", moduleResolution: "bundler" },
        files: ["src/own.ts"],
      }),
    );
    const config = path.join(root, "tsconfig.json");
    const builtTypes = (baseSnapshot) => {
      const api = createApi({ cwd: root, scopeRoot: "", baseSnapshot });
      const snapshot = api.updateSnapshot({ openProjects: [config] });
      try {
        const program = snapshot.getProject(config).program;
        const inSnapshot = path.join(realpathSync(root), "packages", "sib", "dist", "index.d.ts");
        return program.getSourceFile(inSnapshot)?.text ?? null;
      } finally {
        snapshot.dispose();
        api.close();
      }
    };
    assert.ok(builtTypes(relation)?.includes("built"));
    assert.equal(builtTypes(null), null);
  });
});
