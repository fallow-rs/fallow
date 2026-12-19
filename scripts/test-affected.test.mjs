import assert from "node:assert/strict";
import { test } from "node:test";

import {
  mcpBinaryArgs,
  nextestArgs,
  parseArgs,
  selectTests,
  workspacePackages,
} from "./test-affected.mjs";

const root = "/repo";
const manifest = (dir) => `${root}/${dir}/Cargo.toml`;
const dep = (name, kind = null) => ({ name, kind });

// types <- config <- core <- cli; testkit dev-depends on core; napi stands alone.
const packages = workspacePackages(
  {
    packages: [
      { name: "types", manifest_path: manifest("crates/types"), dependencies: [dep("serde")] },
      { name: "config", manifest_path: manifest("crates/config"), dependencies: [dep("types")] },
      {
        name: "core",
        manifest_path: manifest("crates/core"),
        dependencies: [dep("config"), dep("types", "build")],
      },
      { name: "cli", manifest_path: manifest("crates/cli"), dependencies: [dep("core")] },
      {
        name: "testkit",
        manifest_path: manifest("crates/testkit"),
        dependencies: [dep("core", "dev")],
      },
      { name: "napi", manifest_path: manifest("crates/napi"), dependencies: [] },
      { name: "nested", manifest_path: manifest("crates/cli/nested"), dependencies: [] },
    ],
  },
  root,
);

test("a change in a leaf package tests only that package", () => {
  assert.deepEqual(selectTests(["crates/napi/src/lib.rs"], packages), {
    scope: "packages",
    packages: ["napi"],
  });
});

test("a change in a shared package tests each package that depends on it", () => {
  assert.deepEqual(selectTests(["crates/config/src/lib.rs"], packages), {
    scope: "packages",
    packages: ["cli", "config", "core", "testkit"],
  });
});

test("a build dependency counts as a dependency", () => {
  assert.deepEqual(selectTests(["crates/types/build.rs"], packages).packages, [
    "cli",
    "config",
    "core",
    "testkit",
    "types",
  ]);
});

test("a dev-dependency does not pass the change on to the dependents of the package", () => {
  const withUser = workspacePackages(
    {
      packages: [
        { name: "base", manifest_path: manifest("crates/base"), dependencies: [] },
        { name: "mid", manifest_path: manifest("crates/mid"), dependencies: [dep("base", "dev")] },
        { name: "top", manifest_path: manifest("crates/top"), dependencies: [dep("mid")] },
      ],
    },
    root,
  );
  assert.deepEqual(selectTests(["crates/base/src/lib.rs"], withUser).packages, ["base", "mid"]);
});

test("the deepest package folder owns a file", () => {
  assert.deepEqual(selectTests(["crates/cli/nested/src/lib.rs"], packages).packages, ["nested"]);
});

test("a file outside the packages selects the whole workspace", () => {
  const selection = selectTests(["crates/napi/src/lib.rs", "tests/fixtures/a/index.ts"], packages);
  assert.equal(selection.scope, "workspace");
  assert.match(selection.reason, /tests\/fixtures\/a\/index\.ts/);
});

test("a folder whose name starts like a package folder is not that package", () => {
  assert.equal(selectTests(["crates/cli-extra/x.rs"], packages).scope, "workspace");
});

test("no changed files selects the whole workspace", () => {
  assert.equal(selectTests([], packages).scope, "workspace");
});

test("the nextest command uses the local profile and passes extra arguments last", () => {
  assert.deepEqual(
    nextestArgs(
      { scope: "packages", packages: ["cli", "core"] },
      { slow: false, extra: ["-E", "test(x)"] },
    ),
    [
      "nextest",
      "run",
      "--profile",
      "local",
      "-p",
      "cli",
      "-p",
      "core",
      "--lib",
      "--bins",
      "--tests",
      "--examples",
      "--no-tests=pass",
      "-E",
      "test(x)",
    ],
  );
  assert.deepEqual(
    nextestArgs({ scope: "workspace", reason: "--all" }, { slow: true, extra: [] }).slice(4),
    [
      "--workspace",
      "--lib",
      "--bins",
      "--tests",
      "--examples",
      "--no-tests=pass",
      "--ignore-default-filter",
    ],
  );
});

test("arguments after -- go to nextest", () => {
  assert.deepEqual(parseArgs(["--base", "upstream/main", "--slow", "--", "--no-fail-fast"]), {
    base: "upstream/main",
    all: false,
    slow: true,
    dryRun: false,
    help: false,
    nextestArgs: ["--no-fail-fast"],
  });
  assert.throws(() => parseArgs(["--base"]), /--base needs a ref/);
  assert.throws(() => parseArgs(["--fast"]), /Unknown argument: --fast/);
});

test("a selection with the MCP tests first builds the executables that they start", () => {
  const build =
    "build --locked --workspace --bin fallow --bin fallow-connect --bin fallow-coverage";
  assert.equal(mcpBinaryArgs({ scope: "workspace" }).join(" "), build);
  assert.equal(mcpBinaryArgs({ scope: "packages", packages: ["fallow-mcp"] }).join(" "), build);
  assert.equal(mcpBinaryArgs({ scope: "packages", packages: ["fallow-types"] }), null);
});
