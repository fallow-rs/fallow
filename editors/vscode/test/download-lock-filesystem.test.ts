import * as fs from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, it, vi } from "vitest";

vi.mock("node:fs", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:fs")>();
  return { ...actual, writeSync: vi.fn(actual.writeSync) };
});
vi.mock("vscode", () => ({}));

import { tryAcquireInstallLock, withInstallLock, writeVersionMarker } from "../src/download.js";

const LOCK_TOKEN_RE = new RegExp(`^${process.pid}:[0-9a-f-]{36}$`);

it("removes its own lock when writing its owner fails", ({ onTestFinished }) => {
  const directory = fs.mkdtempSync(join(tmpdir(), "fallow-install-lock-"));
  onTestFinished(() => fs.rmSync(directory, { recursive: true, force: true }));
  const lock = join(directory, ".install.lock");
  const failure = Object.assign(new Error("disk full"), { code: "ENOSPC" });
  vi.mocked(fs.writeSync).mockImplementationOnce(() => {
    throw failure;
  });

  expect(() => tryAcquireInstallLock(lock)).toThrow(failure);
  expect(fs.existsSync(lock)).toBe(false);
  expect(tryAcquireInstallLock(lock)).toBe(true);
  expect(tryAcquireInstallLock(lock)).toBe(false);
  expect(fs.readFileSync(lock, "utf8")).toMatch(LOCK_TOKEN_RE);
});

it("cleans up before falling back to an unlocked install", async ({ onTestFinished }) => {
  const directory = fs.mkdtempSync(join(tmpdir(), "fallow-install-lock-"));
  onTestFinished(() => fs.rmSync(directory, { recursive: true, force: true }));
  const lock = join(directory, ".install.lock");
  vi.mocked(fs.writeSync).mockImplementationOnce(() => {
    throw Object.assign(new Error("disk full"), { code: "ENOSPC" });
  });

  await withInstallLock(directory, async () => {
    expect(fs.existsSync(lock)).toBe(false);
  });
  await withInstallLock(directory, async () => {
    expect(fs.readFileSync(lock, "utf8")).toMatch(LOCK_TOKEN_RE);
  });
  expect(fs.existsSync(lock)).toBe(false);
});

it("atomically replaces a symlinked version marker without overwriting its target", ({
  onTestFinished,
}) => {
  const directory = fs.mkdtempSync(join(tmpdir(), "fallow-version-marker-"));
  onTestFinished(() => fs.rmSync(directory, { recursive: true, force: true }));
  const target = join(directory, "outside-target.txt");
  const marker = join(directory, ".fallow-version");
  fs.writeFileSync(target, "untouched", "utf8");
  fs.symlinkSync(target, marker);

  writeVersionMarker(directory, "4.1.0");

  expect(fs.lstatSync(marker).isSymbolicLink()).toBe(false);
  expect(fs.readFileSync(marker, "utf8")).toBe("4.1.0");
  expect(fs.readFileSync(target, "utf8")).toBe("untouched");
});

it("steals an unreadable stale lock without freezing the extension host", async ({
  onTestFinished,
}) => {
  const directory = fs.mkdtempSync(join(tmpdir(), "fallow-unreadable-lock-"));
  onTestFinished(() => fs.rmSync(directory, { recursive: true, force: true }));
  const lock = join(directory, ".install.lock");
  fs.writeFileSync(lock, "999:stale", "utf8");
  const past = new Date(Date.now() - 300_000);
  fs.utimesSync(lock, past, past);
  fs.chmodSync(lock, 0o000);

  const result = await withInstallLock(directory, async () => {
    expect(fs.readFileSync(lock, "utf8")).toMatch(LOCK_TOKEN_RE);
    return "recovered";
  });

  expect(result).toBe("recovered");
  expect(fs.existsSync(lock)).toBe(false);
});
