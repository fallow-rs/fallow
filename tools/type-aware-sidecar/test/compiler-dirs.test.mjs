import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { compilerDirs } from "../src/compiler-dirs.mjs";
import { createReadScope } from "../src/read-scope.mjs";

const withBase = (callback) => {
  const base = realpathSync(mkdtempSync(path.join(tmpdir(), "fallow-compiler-dirs-")));
  try {
    callback(base);
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
};

const PLATFORM = "@compiler/compiler-platform";

const writeCompiler = (dir) => {
  mkdirSync(dir, { recursive: true });
  const optionalDependencies = { [PLATFORM]: "1.0.0", "@compiler/compiler-other": "1.0.0" };
  const manifest = path.join(dir, "package.json");
  writeFileSync(manifest, JSON.stringify({ name: "compiler", optionalDependencies }));
  return manifest;
};

const writePlatform = (dir) => {
  mkdirSync(path.join(dir, "lib"), { recursive: true });
  writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: PLATFORM }));
  const library = path.join(dir, "lib", "lib.d.ts");
  writeFileSync(library, "interface Array<T> {}\n");
  return library;
};

const readable = (base, manifest, file) => {
  const root = path.join(base, "project");
  mkdirSync(root, { recursive: true });
  return createReadScope(root, compilerDirs(manifest), "", null).readable(file);
};

test("the read scope covers the library files of a compiler in a shared package store", () => {
  withBase((base) => {
    const store = (name) => path.join(base, "store", name, "hash", "node_modules");
    const manifest = writeCompiler(path.join(store("compiler"), "compiler"));
    const platformDir = path.join(store("platform"), PLATFORM);
    const library = writePlatform(platformDir);
    const link = path.join(store("compiler"), PLATFORM);
    mkdirSync(path.dirname(link), { recursive: true });
    symlinkSync(platformDir, link, "junction");
    const other = path.join(store("other"), "other", "index.d.ts");
    mkdirSync(path.dirname(other), { recursive: true });
    writeFileSync(other, "export {};\n");

    assert.equal(readable(base, manifest, library), true);
    assert.equal(readable(base, manifest, path.join(link, "lib", "lib.d.ts")), true);
    assert.equal(readable(base, manifest, other), false, "no other package of the store");
  });
});

test("the compiler directories of a flat install are the install and its packages", () => {
  withBase((base) => {
    const modules = path.join(base, "install", "node_modules");
    const manifest = writeCompiler(path.join(modules, "compiler"));
    writePlatform(path.join(modules, PLATFORM));
    assert.deepEqual(compilerDirs(manifest), [
      path.join(modules, "compiler"),
      modules,
      path.join(modules, PLATFORM),
    ]);
  });
});
