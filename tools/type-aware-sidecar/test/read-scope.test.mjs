import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { createApi, withReadScope } from "../src/backend.mjs";
import {
  createReadScope,
  isWithin,
  parseBaseSnapshot,
  resolvesInside,
} from "../src/read-scope.mjs";
import { parseRequest } from "../src/protocol.mjs";
import { refusedPackagesByProject } from "../src/refused-packages.mjs";
import { analyzeSemanticQueries, createSemanticSession } from "../src/semantic.mjs";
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

const ENTRY_HASH = "0a".repeat(32);

const writeDependency = (dir) => {
  mkdirSync(dir, { recursive: true });
  writeFileSync(path.join(dir, "package.json"), '{"name":"dep","types":"index.d.ts"}');
  writeFileSync(path.join(dir, "index.d.ts"), "export declare const dep: string;\n");
};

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
    writeDependency(target);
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

const REFUSED_PACKAGE = /^Fallow does not read the types of package '(.*)', because/u;

/** The packages that the diagnostics of one project name. */
const namedPackages = ({ projectResults }, config = "tsconfig.json") => {
  const project = projectResults.find((result) => result.config === config);
  const messages = (project.blocking_diagnostics ?? []).map(({ message }) => message);
  assert.equal(project.status, messages.length > 0 ? "unavailable" : "complete");
  return messages.map((message) => REFUSED_PACKAGE.exec(message)?.[1]);
};

test("only the project that needs a refused package is not complete", () => {
  withLinkedDependency("outside", ({ root }) => {
    writeFileSync(path.join(root, "other.ts"), "export const other = 1;\n");
    writeFileSync(
      path.join(root, "tsconfig.other.json"),
      JSON.stringify({ compilerOptions: COMPILER_OPTIONS, files: ["other.ts"] }),
    );
    const configs = ["tsconfig.json", "tsconfig.other.json"];
    const result = analyzeSemanticQueries({
      ...TYPE_COUPLING,
      root,
      projects: configs.map((config) => ({
        path: config,
        absolutePath: path.join(root, config),
      })),
    });
    assert.deepEqual(namedPackages(result, configs[0]), ["dep"]);
    assert.deepEqual(namedPackages(result, configs[1]), []);
  });
});

test("a refused package that no text names counts for the project", () => {
  withLinkedDependency("outside", ({ root, file }) => {
    writeFileSync(file, 'import { dep } from "alias";\nexport const own = dep;\n');
    writeConfig(root, {
      compilerOptions: { ...COMPILER_OPTIONS, paths: { alias: ["./linked"] } },
      files: ["src/own.ts"],
    });
    symlinkSync(path.join(root, "node_modules", "dep"), path.join(root, "linked"), "junction");
    assert.equal(analyze(root).projectResults[0].status, "unavailable");
  });
});

test("a dependency link that stays inside the project is complete", () => {
  withLinkedDependency("inside", ({ root }) => {
    assert.deepEqual(namedPackages(analyze(root)), []);
    withSession(root, (next) => {
      assert.deepEqual(namedPackages(next()), []);
      assert.deepEqual(namedPackages(next()), []);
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

const analyzeConfigs = (root, configs) =>
  analyzeSemanticQueries({
    ...TYPE_COUPLING,
    root,
    projects: configs.map((config) => ({ path: config, absolutePath: path.join(root, config) })),
  });

/**
 * The packages that the diagnostics name for a project with the text `source`,
 * and for a second project with the text `other`. Each of `packages` is a link
 * to a directory outside the project.
 */
const refusedFor = ({ file = "own.ts", packages, source, other, options = {}, manifest = {} }) =>
  withLayout(({ root, outside }) => {
    for (const name of packages) {
      const target = path.join(outside, name);
      writeDependency(target);
      const link = path.join(root, "node_modules", name);
      mkdirSync(path.dirname(link), { recursive: true });
      symlinkSync(target, link, "junction");
    }
    writeFileSync(path.join(root, "package.json"), JSON.stringify(manifest));
    const configs = ["tsconfig.json", "tsconfig.other.json"];
    const write = (config, name, text, compilerOptions) => {
      writeFileSync(path.join(root, "src", name), text);
      writeFileSync(
        path.join(root, config),
        JSON.stringify({ compilerOptions, files: [`src/${name}`] }),
      );
    };
    write(configs[0], file, source, { ...COMPILER_OPTIONS, ...options });
    write(configs[1], "other.ts", other ?? "export const other = 1;\n", COMPILER_OPTIONS);
    const result = analyzeConfigs(root, configs);
    return configs.map((config) => namedPackages(result, config));
  });

test("a project needs a refused package only when a request of its program names it", () => {
  const cases = {
    "a scoped entry of the option types": {
      packages: ["@scope/dep"],
      source: "export const own = 1;\n",
      options: { types: ["@scope/dep"] },
      expected: [["@scope/dep"], []],
    },
    "a subpath import of the manifest": {
      packages: ["dep"],
      source: 'import { dep } from "#local";\nexport const own = dep;\n',
      manifest: { name: "project", imports: { "#local": "dep" } },
      expected: [["dep"], []],
    },
    "a string that is not an import": {
      packages: ["dep"],
      source: 'export { dep } from "dep";\n',
      other: 'export const other = "dep";\n',
      expected: [["dep"], []],
    },
    "a name that starts with the name of another package": {
      packages: ["react", "react-dom"],
      source: 'export { dep } from "react-dom";\n',
      other: 'export { dep } from "react";\n',
      expected: [["react-dom"], ["react"]],
    },
    "the JSX runtime of the option jsxImportSource": {
      packages: ["preact"],
      file: "own.tsx",
      source: "export const own = <a />;\n",
      options: { jsx: "react-jsx", jsxImportSource: "preact" },
      expected: [["preact"], []],
    },
  };
  for (const [name, { expected, ...project }] of Object.entries(cases)) {
    assert.deepEqual(refusedFor(project), expected, name);
  }
});

test("a project needs a refused package only from its own node_modules", () => {
  withLinkedDependency("outside", ({ root, target }) => {
    const apps = ["inside", "refused", "missing"].map((name) => {
      const app = path.join(root, "packages", name);
      mkdirSync(path.join(app, "node_modules"), { recursive: true });
      writeFileSync(path.join(app, "app.ts"), 'export { dep } from "dep";\n');
      writeFileSync(
        path.join(app, "tsconfig.json"),
        JSON.stringify({ compilerOptions: COMPILER_OPTIONS, files: ["app.ts"] }),
      );
      return app;
    });
    writeDependency(path.join(apps[0], "node_modules", "dep"));
    symlinkSync(target, path.join(apps[1], "node_modules", "dep"), "junction");
    const configs = apps.map((app) => path.relative(root, path.join(app, "tsconfig.json")));
    const named = () => {
      const result = analyzeConfigs(root, configs);
      return configs.map((config) => namedPackages(result, config));
    };
    assert.deepEqual(named(), [[], ["dep"], ["dep"]]);
    rmSync(path.join(root, "node_modules", "dep"));
    assert.deepEqual(named(), [[], ["dep"], []], "a package that is not installed");
  });
});

test("a refused package without a request counts for all projects", () => {
  withLayout(({ root }) => {
    writeConfig(root, { compilerOptions: COMPILER_OPTIONS, files: ["src/own.ts"] });
    const config = path.join(root, "tsconfig.json");
    const api = createApi({ cwd: root, scopeRoot: "", baseSnapshot: null });
    const snapshot = api.updateSnapshot({ openProjects: [config] });
    try {
      const project = snapshot.getProject(config);
      const file = path.join(root, "node_modules", "dep", "index.d.ts");
      const refused = { file, real: file, name: "dep", holder: root, explained: false };
      const named = (files) => refusedPackagesByProject(root, [project], files).get(project);
      assert.deepEqual(named([refused]), ["dep"]);
      assert.deepEqual(named([{ ...refused, explained: true }]), []);
    } finally {
      snapshot.dispose();
      api.close();
    }
  });
});

test("a session forgets a refused path when no program asks for it", () => {
  withLinkedDependency("outside", ({ root, file }) => {
    symlinkSync(path.join(root, "node_modules", "dep"), path.join(root, "linked"), "junction");
    writeFileSync(file, 'export { dep } from "../linked/index";\n');
    withSession(root, (next) => {
      assert.equal(namedPackages(next()).length, 1);
      assert.equal(namedPackages(next()).length, 1);
      writeFileSync(file, "export const own = 1;\n");
      assert.deepEqual(namedPackages(next({ changed: [file] })), []);
    });
  });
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
    const { projectResults, warnings } = analyze(root);
    assert.deepEqual(projectResults, []);
    assert.match(warnings.at(-1), /inside the project: dep\.$/u);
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

const withStore = (callback) =>
  withLayout(({ base, root, outside }) => {
    const links = path.join(realpathSync(base), "store", "v11", "links");
    const entry = (name, hash = ENTRY_HASH) =>
      path.join(links, "@", name, "1.0.0", hash, "node_modules", name);
    mkdirSync(path.join(root, "node_modules"));
    const link = (name, target) => {
      const file = path.join(root, "node_modules", name);
      symlinkSync(target, file, "junction");
      return path.join(file, "index.d.ts");
    };
    const scope = (store = links) => createReadScope(root, [], "", null, store);
    return callback({ root, outside, links, entry, link, scope });
  });

test("the read scope covers an entry of the package store that fallow names", () => {
  withStore(({ links, entry, link, scope }) => {
    writeDependency(entry("dep"));
    const file = link("dep", entry("dep"));
    assert.equal(scope().readable(file), true);
    assert.equal(scope("").readable(file), false, "no store");
    assert.equal(scope(path.join(links, "..", "other")).readable(file), false, "another store");
  });
});

test("a link to a store path that is not an entry stays refused", () => {
  withStore(({ links, entry, link, scope }) => {
    const wrongHash = entry("short", "0a".repeat(31));
    const upperCase = entry("upper", "0A".repeat(32));
    const noScope = path.join(links, "dep", "1.0.0", ENTRY_HASH, "node_modules", "dep");
    const noModules = path.join(links, "@", "dep", "1.0.0", ENTRY_HASH, "files", "dep");
    const store = path.join(links, "..", "files", "dep");
    for (const [name, target] of Object.entries({
      wrongHash,
      upperCase,
      noScope,
      noModules,
      store,
    })) {
      writeDependency(target);
      assert.equal(scope().readable(link(name, target)), false, name);
    }
  });
});

test("a link inside a store entry does not open a file outside the store", () => {
  withStore(({ outside, entry, scope }) => {
    writeDependency(entry("dep"));
    writeDependency(entry("peer"));
    const modules = path.dirname(entry("dep"));
    symlinkSync(entry("peer"), path.join(modules, "peer"), "junction");
    symlinkSync(outside, path.join(modules, "elsewhere"), "junction");
    symlinkSync(path.join(outside, "other.ts"), path.join(entry("dep"), "linked.ts"));
    assert.equal(scope().readable(path.join(modules, "peer", "index.d.ts")), true);
    assert.equal(scope().readable(path.join(modules, "elsewhere", "other.ts")), false);
    assert.equal(scope().readable(path.join(entry("dep"), "linked.ts")), false);
    assert.equal(scope().readable(path.join(modules, "..", "..", "..", "other.ts")), false);
  });
});
