import assert from "node:assert/strict";
import { test } from "node:test";

import { drain, pause, settle, shout, spin, wallSpin } from "../src/faults.ts";

test("settles", () => {
  assert.equal(settle(1), 1);
});

test("pauses", async () => {
  await pause();
});

test("shouts", () => {
  assert.equal(shout("a"), "A");
});

test("spins", () => {
  assert.equal(spin(3), 3);
});

test("drains", () => {
  assert.equal(drain(3), 3);
});

test("wall spins", () => {
  assert.equal(wallSpin(), 1);
});
