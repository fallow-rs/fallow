import assert from "node:assert/strict";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  symlinkSync,
  truncateSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { createApi, withReadScope } from "../src/backend.mjs";
import {
  createReadScope,
  isWithin,
  MAX_CHECKER_READ_BYTES,
  parseBaseSnapshot,
  resolvesInside,
} from "../src/read-scope.mjs";
import { parseRequest } from "../src/protocol.mjs";
import { refusedPackageWarnings } from "../src/refused-packages.mjs";
import { analyzeSemanticQueries, createSemanticSession } from "../src/semantic.mjs";
import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";

const OUTSIDE_TEXT = 'export const value = "text-of-the-other-file";\n';

const withLayout = (callback) => {
  const base = mkdtempSync(path.join(tmpdir(), "fallow-read-scope-"));
  // The path of the project contains the name of the package `dep`.
  const root = path.join(base, "dep-project");
  const outside = path.join(base, "elsewhere");
  mkdirSync(path.join(root, ".git"), { recursive: true });
  mkdirSync(path.join(root, "src"), { recursive: true });
  mkdirSync(outside, { recursive: true });
  writeFileSync(path.join(outside, "other.ts"), OUTSIDE_TEXT);
  symlinkSync(path.join(outside, "other.ts"), path.join(root, "src", "linked.ts"));
  writeFileSync(path.join(root, "src", "own.ts"), "export const own = 1;\n");
  try {
    return callback({ base, root, outside });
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
    assert.equal(headOnly, real(path.join(checkout, "packages", "new", "index.ts")));
    assert.equal(scope.readable(headOnly), false, "the base has no version of this file");
    assert.equal(
      realpath(path.join(root, "src", "linked.ts")),
      real(path.join(outside, "other.ts")),
    );
    assert.equal(realpath(path.join(root, "missing.ts")), undefined);
    assert.equal(createReadScope(root, [], "", null).realpath, null);
  });
});

const COMPILER_OPTIONS = { module: "esnext", moduleResolution: "bundler" };

const TYPE_COUPLING = {
  projects: [],
  queries: [{ id: "1", operation: "type-coupling", entryPoints: [] }],
  evidenceLimit: 10,
};

const writeConfig = (root, config) =>
  writeFileSync(path.join(root, "tsconfig.json"), JSON.stringify(config));

/** A project that imports `dep`, a link to a package in `dependencyDir`. */
const withLinkedDependency = (dependencyDir, callback) =>
  withLayout(({ base, root, outside }) => {
    const target = path.join(dependencyDir === "outside" ? outside : root, "store", "dep");
    mkdirSync(target, { recursive: true });
    writeFileSync(path.join(target, "package.json"), '{"name":"dep","types":"index.d.ts"}');
    writeFileSync(path.join(target, "index.d.ts"), "export declare const dep: string;\n");
    mkdirSync(path.join(root, "node_modules"));
    symlinkSync(target, path.join(root, "node_modules", "dep"), "junction");
    const file = path.join(root, "src", "own.ts");
    writeFileSync(file, 'import { dep } from "dep";\nexport const own = dep;\n');
    writeConfig(root, { compilerOptions: COMPILER_OPTIONS, files: ["src/own.ts"] });
    return callback({ base, root, target, file });
  });

const analyze = (root) => analyzeSemanticQueries({ ...TYPE_COUPLING, root });

const withSession = (root, callback) => {
  const session = createSemanticSession(root);
  let revision = 0;
  try {
    return callback((fileChanges) => {
      revision += 1;
      return session.analyze({ ...TYPE_COUPLING, root }, { revision, fileChanges });
    });
  } finally {
    session.close();
  }
};

const namedPackages = ({ warnings }) => {
  assert.ok(warnings.length <= 1);
  return warnings.map((warning) => /Packages: (.*)\.$/u.exec(warning)?.[1]);
};

test("the result names a package whose types the read scope refused", () => {
  withLinkedDependency("outside", ({ root }) => {
    const result = analyze(root);
    assert.equal(result.projectResults[0].status, "complete");
    assert.match(result.warnings[0], /types of 1 package outside the project/u);
    assert.deepEqual(namedPackages(result), ["dep"]);
  });
});

test("a dependency link that stays inside the project gives no warning", () => {
  withLinkedDependency("inside", ({ root }) => {
    assert.deepEqual(analyze(root).warnings, []);
    withSession(root, (next) => {
      assert.deepEqual(next().warnings, []);
      assert.deepEqual(next().warnings, []);
    });
  });
});

test("a session names a refused package as long as a program can use it", () => {
  withLinkedDependency("outside", ({ root, file }) => {
    withSession(root, (next) => {
      assert.deepEqual(namedPackages(next()), ["dep"]);
      assert.deepEqual(namedPackages(next()), ["dep"], "no new request for the file");
      writeFileSync(file, "export const own = 1;\n");
      assert.deepEqual(namedPackages(next({ changed: [file] })), []);
      writeFileSync(file, 'export { dep } from "dep";\n');
      assert.deepEqual(namedPackages(next({ changed: [file] })), ["dep"]);
      writeFileSync(file, "export const own = import(`dep`);\n");
      assert.deepEqual(namedPackages(next({ changed: [file] })), ["dep"]);
      assert.deepEqual(namedPackages(next()), ["dep"], "a dynamic import");
    });
  });
});

test("a session names a refused package that only the compiler options name", () => {
  withLinkedDependency("outside", ({ root, file }) => {
    writeFileSync(file, "export const own = 1;\n");
    writeConfig(root, {
      compilerOptions: { ...COMPILER_OPTIONS, types: ["dep"] },
      files: ["src/own.ts"],
    });
    withSession(root, (next) => {
      assert.deepEqual(namedPackages(next()), ["dep"]);
      assert.deepEqual(namedPackages(next()), ["dep"]);
    });
  });
});

test("a session matches the full package name in a path of the compiler options", () => {
  for (const [mapped, expected] of [
    ["dep", ["dep"]],
    ["dep-extra", []],
  ]) {
    withLinkedDependency("outside", ({ root, file }) => {
      const alias = [`./node_modules/${mapped}/index.d.ts`];
      writeConfig(root, {
        compilerOptions: { ...COMPILER_OPTIONS, paths: { alias } },
        files: ["src/own.ts"],
      });
      withSession(root, (next) => {
        assert.deepEqual(namedPackages(next()), ["dep"]);
        writeFileSync(file, "export const own = 1;\n");
        assert.deepEqual(namedPackages(next({ changed: [file] })), expected, mapped);
      });
    });
  }
});

test("a path mapping to a linked package gives the path of the refused file", () => {
  withLinkedDependency("outside", ({ root, target }) => {
    writeConfig(root, {
      compilerOptions: { ...COMPILER_OPTIONS, paths: { dep: ["./node_modules/dep/index.d.ts"] } },
      files: ["src/own.ts"],
    });
    const refused = path.relative(
      realpathSync(root),
      path.join(realpathSync(target), "index.d.ts"),
    );
    assert.deepEqual(namedPackages(analyze(realpathSync(root))), [
      refused.replaceAll(path.sep, "/"),
    ]);
  });
});

test("a config without files names the package that it extends", () => {
  withLinkedDependency("outside", ({ root, target }) => {
    writeFileSync(path.join(target, "tsconfig.json"), "{}");
    writeConfig(root, { extends: "dep/tsconfig.json", files: [] });
    assert.deepEqual(namedPackages(analyze(root)), ["dep"]);
  });
});

test("a base snapshot names a refused package, but not a source file of the checkout", () => {
  withLinkedDependency("outside", ({ base, root }) => {
    const snapshot = path.join(base, "snapshot");
    mkdirSync(snapshot);
    const links = [
      { snapshot: path.join(snapshot, "node_modules"), checkout: path.join(root, "node_modules") },
    ];
    symlinkSync(links[0].checkout, links[0].snapshot, "junction");
    const write = (...names) => {
      const file = path.join(root, ...names);
      mkdirSync(path.dirname(file), { recursive: true });
      writeFileSync(file, "export {};\n");
      return file;
    };
    const headOnly = write("packages", "a", "index.ts");
    const stored = write("store", "entry", "node_modules", "stored", "index.d.ts");
    symlinkSync(path.dirname(stored), path.join(root, "node_modules", "stored"), "junction");
    const scope = createReadScope(snapshot, [], "", {
      links,
      tree: { snapshot, checkout: realpathSync(root) },
    });
    assert.equal(scope.readable(headOnly), false);
    for (const name of ["dep", "stored"]) {
      assert.equal(scope.readable(path.join(snapshot, "node_modules", name, "index.d.ts")), false);
    }
    assert.deepEqual(
      scope.refusedFiles().map(({ name }) => name),
      ["dep", "stored"],
    );
  });
});

test("a manifest above the project is not a refused package", () => {
  withLayout(({ base, root }) => {
    writeFileSync(path.join(base, "package.json"), "{}");
    const scope = createReadScope(root, [], "", null);
    assert.equal(scope.readable(path.join(base, "package.json")), false);
    assert.deepEqual(scope.refusedFiles(), []);
  });
});

test("the warning names five packages and counts the rest", () => {
  assert.deepEqual(refusedPackageWarnings([]), []);
  const [warning] = refusedPackageWarnings(["a", "b", "c", "d", "e", "f", "g"]);
  assert.match(warning, /types of 7 packages .* Packages: a, b, c, d, e, and 2 more\.$/u);
  assert.match(warning, /install the packages inside the project/u);
});

const withPnpmGlobalVirtualStore = (callback) =>
  withLayout(({ base, root, outside }) => {
    const storeRoot = path.join(outside, "pnpm-store", "v11");
    mkdirSync(path.join(storeRoot, "files"), { recursive: true });
    writeFileSync(path.join(storeRoot, "index.db"), "sqlite-stub");
    const hashA = "a".repeat(64);
    const hashB = "b".repeat(64);
    const depDir = path.join(storeRoot, "links", "@", "dep", "1.0.0", hashA, "node_modules", "dep");
    const subDir = path.join(
      storeRoot,
      "links",
      "@scope",
      "sub",
      "2.0.0",
      hashB,
      "node_modules",
      "@scope",
      "sub",
    );
    mkdirSync(depDir, { recursive: true });
    mkdirSync(subDir, { recursive: true });
    writeFileSync(path.join(depDir, "package.json"), '{"name":"dep","types":"index.d.ts"}');
    writeFileSync(
      path.join(depDir, "index.d.ts"),
      'import type { Sub } from "@scope/sub";\nexport declare const dep: Sub;\n',
    );
    writeFileSync(path.join(subDir, "package.json"), '{"name":"@scope/sub","types":"index.d.ts"}');
    writeFileSync(path.join(subDir, "index.d.ts"), "export interface Sub { ok: true; }\n");
    const depModules = path.dirname(depDir);
    mkdirSync(path.join(depModules, "@scope"), { recursive: true });
    symlinkSync(subDir, path.join(depModules, "@scope", "sub"), "junction");
    mkdirSync(path.join(root, "node_modules"));
    symlinkSync(depDir, path.join(root, "node_modules", "dep"), "junction");
    const file = path.join(root, "src", "own.ts");
    writeFileSync(file, 'import { dep } from "dep";\nexport const own = dep;\n');
    writeConfig(root, { compilerOptions: COMPILER_OPTIONS, files: ["src/own.ts"] });
    return callback({ base, root, outside, storeRoot, depDir, subDir, file });
  });

test("the read scope allows dependency types in a verified pnpm global virtual store", () => {
  withPnpmGlobalVirtualStore(({ root, storeRoot, depDir, subDir }) => {
    const result = analyze(root);
    assert.deepEqual(result.warnings, []);
    assert.equal(result.projectResults[0].status, "complete");
    assert.ok(
      result.projectResults[0].source_file_count >= 3,
      `expected dependency and transitive types to load, got ${result.projectResults[0].source_file_count}`,
    );

    const scope = createReadScope(root);
    assert.equal(
      scope.readable(path.join(depDir, "index.d.ts")),
      false,
      "direct store path is refused before a project node_modules link verifies the store",
    );
    assert.equal(scope.readable(path.join(root, "node_modules", "dep", "index.d.ts")), true);
    assert.equal(scope.readable(path.join(subDir, "index.d.ts")), true);
    assert.equal(scope.readable(path.join(storeRoot, "index.db")), false);
  });
});

test("the read scope allows a linked Bun global store only with an item that Bun writes", () => {
  withLayout(({ root, outside }) => {
    const cache = path.join(outside, "bun-cache");
    const install = (entry, name) => {
      const dir = path.join(cache, "links", entry, "node_modules", name);
      mkdirSync(dir, { recursive: true });
      writeFileSync(path.join(dir, "index.d.ts"), "export {};\n");
      return dir;
    };
    const dep = install("dep@1.0.0+f4eacebf2041cd4f-82478634913774ae", "dep");
    const transitive = install("@scope+sub@2.0.0-0123456789abcdef", path.join("@scope", "sub"));
    const staged = install("dep@1.0.0-0123456789abcdef.tmp-1f", "dep");
    // Bun links the entry into `.bun`, and the package through that link.
    const local = path.join(root, "node_modules", ".bun", "dep@1.0.0+f4eacebf2041cd4f");
    mkdirSync(path.dirname(local), { recursive: true });
    symlinkSync(path.dirname(path.dirname(dep)), local, "junction");
    const localDep = path.join(local, "node_modules", "dep");
    symlinkSync(localDep, path.join(root, "node_modules", "dep"), "junction");
    const readable = (file) => {
      const [linked, ...others] = [path.join(root, "node_modules", "dep"), localDep].map((dir) => {
        const scope = createReadScope(root);
        const isLinked = scope.readable(path.join(dir, "index.d.ts"));
        return [isLinked, scope.readable(file)];
      });
      assert.deepEqual(others, [linked], "the link through .bun gives the same result");
      return linked;
    };
    const declaration = path.join(transitive, "index.d.ts");

    writeFileSync(path.join(cache, "dep@1.0.0@@@1"), "");
    writeFileSync(path.join(cache, "notes.npm"), "");
    assert.deepEqual(readable(declaration), [false, false], "no item of a Bun cache");

    for (const item of ["other@1.0.0@@@1", path.join("@scope", "sub@2.0.0@@@1")]) {
      mkdirSync(path.join(cache, item), { recursive: true });
      assert.deepEqual(readable(declaration), [true, true], item);
      rmSync(path.join(cache, item), { recursive: true });
    }
    const customRegistry = path.join(cache, "11e2af7323ef853b-989bedd61b5fc47e.npm");
    writeFileSync(customRegistry, "");
    assert.deepEqual(readable(declaration), [true, true], "a manifest of a custom registry");
    rmSync(customRegistry);
    const manifest = path.join(cache, "11e2af7323ef853b.npm");
    writeFileSync(manifest, "");
    assert.deepEqual(readable(declaration), [true, true], "a registry manifest");
    assert.deepEqual(readable(path.join(staged, "index.d.ts")), [true, false]);
    assert.deepEqual(readable(manifest), [true, false]);
  });
});

test("a reset checks the project link of a pnpm store again", () => {
  withPnpmGlobalVirtualStore(({ root, subDir }) => {
    const scope = createReadScope(root);
    const linked = path.join(root, "node_modules", "dep", "index.d.ts");
    const transitive = path.join(subDir, "index.d.ts");
    assert.equal(scope.readable(linked), true);
    scope.reset();
    assert.equal(scope.readable(transitive), true, "the project still links to the store");
    rmSync(path.join(root, "node_modules", "dep"));
    scope.reset();
    assert.equal(scope.readable(transitive), false, "no project link leads into the store");
  });
});

test("a pnpm store path with another case is the same store only on Windows", () => {
  withPnpmGlobalVirtualStore(({ root, storeRoot, subDir }) => {
    // A second directory stands in for the same store on a file system that
    // ignores case.
    const otherCase = path.join(path.dirname(storeRoot), path.basename(storeRoot).toUpperCase());
    if (!existsSync(otherCase)) cpSync(storeRoot, otherCase, { recursive: true });
    const linked = path.join(root, "node_modules", "dep", "index.d.ts");
    const transitive = path.join(otherCase, path.relative(storeRoot, subDir), "index.d.ts");
    for (const [platform, expected] of [
      ["win32", true],
      ["linux", false],
    ]) {
      const scope = createReadScope(root, [], undefined, null, platform);
      assert.equal(scope.readable(linked), true);
      assert.equal(scope.readable(transitive), expected, platform);
      scope.reset();
      assert.equal(scope.readable(transitive), expected, `${platform} after a reset`);
    }
  });
});

test("a file above the size limit in a verified pnpm store is recorded and named", () => {
  withPnpmGlobalVirtualStore(({ root, subDir }) => {
    const linked = path.join(root, "node_modules", "dep", "index.d.ts");
    const transitive = path.join(subDir, "index.d.ts");
    const size = MAX_CHECKER_READ_BYTES + 1;
    truncateSync(linked, size);
    truncateSync(transitive, size);

    const scope = createReadScope(root);
    assert.equal(scope.readable(linked), false);
    assert.equal(scope.readable(transitive), false);
    const recorded = [
      { file: linked, size },
      { file: transitive, size },
    ];
    assert.deepEqual(scope.oversizedFiles(), recorded);
    assert.deepEqual(scope.refusedFiles(), []);
    scope.reset();
    assert.deepEqual(scope.oversizedFiles(), recorded, "a reset keeps the record");

    const [project] = analyze(root).projectResults;
    assert.deepEqual(project.unresolved_requests.causes, { "too-large": 1 });
    assert.match(project.blocking_diagnostics[0].message, /64 MiB/u);

    rmSync(path.join(root, "node_modules", "dep"));
    scope.reset();
    assert.deepEqual(scope.oversizedFiles(), [], "no project link leads into the store");
  });
});

test("resolveRealOrLexical maps a linked workspace output in a base snapshot back to the snapshot", async () => {
  const { resolveRealOrLexical } = await import("../src/unresolved-requests.mjs");
  withSnapshotLayout(({ root, checkout }) => {
    const realRoot = realpathSync(root);
    const realCheckout = realpathSync(checkout);
    const checkoutDist = path.join(realCheckout, "packages", "types", "dist", "src");
    mkdirSync(checkoutDist, { recursive: true });
    writeFileSync(
      path.join(checkoutDist, "index.d.ts"),
      "export declare const enum Kind { Open = 1, Closed = 2 }\n",
    );
    mkdirSync(path.join(realRoot, "packages", "types"), { recursive: true });
    symlinkSync(
      path.join(realCheckout, "packages", "types", "dist"),
      path.join(realRoot, "packages", "types", "dist"),
    );

    const previous = process.env.FALLOW_TYPE_AWARE_BASE_SNAPSHOT;
    process.env.FALLOW_TYPE_AWARE_BASE_SNAPSHOT = JSON.stringify({
      links: [
        [path.join(realRoot, "packages", "types"), path.join(realCheckout, "packages", "types")],
      ],
      tree: [realRoot, realCheckout],
    });
    try {
      const snapshotDts = path.join(realRoot, "packages", "types", "dist", "src", "index.d.ts");
      assert.equal(
        resolveRealOrLexical(snapshotDts),
        snapshotDts.replaceAll("\\", "/"),
        "linked workspace output resolves inside the base snapshot",
      );
    } finally {
      if (previous === undefined) {
        delete process.env.FALLOW_TYPE_AWARE_BASE_SNAPSHOT;
      } else {
        process.env.FALLOW_TYPE_AWARE_BASE_SNAPSHOT = previous;
      }
    }
  });
});

test("the read scope forgets a refused file that is gone, and each one on a full reset", () => {
  withLayout(({ root, outside }) => {
    const scope = createReadScope(root, [], "", null);
    const linked = path.join(root, "src", "linked.ts");
    const files = () => scope.refusedFiles().map(({ file }) => file);
    assert.equal(scope.readable(linked), false);
    assert.deepEqual(files(), [linked]);
    rmSync(path.join(outside, "other.ts"));
    scope.reset();
    assert.deepEqual(files(), []);
    writeFileSync(path.join(outside, "other.ts"), OUTSIDE_TEXT);
    scope.reset();
    assert.deepEqual(files(), [], "only a new request adds the file again");
    assert.equal(scope.readable(linked), false);
    scope.reset();
    assert.deepEqual(files(), [linked], "a plain reset keeps the file");
    const large = path.join(root, "src", "large.d.ts");
    writeFileSync(large, "");
    truncateSync(large, MAX_CHECKER_READ_BYTES + 1);
    assert.equal(scope.readable(large), false);
    assert.equal(scope.oversizedFiles().length, 1);
    scope.resetAll();
    assert.deepEqual(files(), []);
    assert.deepEqual(scope.oversizedFiles(), []);
  });
});

test("a session names a refused package again after it invalidates all files", () => {
  withLinkedDependency("outside", ({ root }) => {
    withSession(root, (next) => {
      assert.deepEqual(namedPackages(next()), ["dep"]);
      assert.deepEqual(namedPackages(next({ invalidateAll: true })), ["dep"]);
      assert.deepEqual(namedPackages(next()), ["dep"]);
    });
  });
});
