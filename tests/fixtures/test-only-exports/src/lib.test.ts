import { describe, expect, it } from "vitest";
import {
  expectedUnusedTestOnly,
  internalTestOnly,
  testOnly,
  usedInProd,
  type SharedShape,
  type TestOnlyShape,
} from "./lib";
import {
  EntryPublicGreeter,
  publicApi,
  type EntryBarrelShape,
  type EntryPublicShape,
} from "./index";

describe("lib", () => {
  it("works", () => {
    const shape: TestOnlyShape & SharedShape = { id: "a" };
    const pub: EntryPublicShape = { ok: true };
    const viaBarrelEntry: EntryBarrelShape = { via: "barrel" };
    const greeter: EntryPublicGreeter = new EntryPublicGreeter();
    expect([
      testOnly(),
      usedInProd(),
      internalTestOnly(),
      expectedUnusedTestOnly(),
      publicApi(),
      shape.id,
      pub.ok,
      viaBarrelEntry.via,
      greeter.greet(),
    ]).toBeTruthy();
  });
});
